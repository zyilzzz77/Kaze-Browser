//! Pure-Rust LocalSend Protocol v2.1 engine for Zephium.
//!
//! Strictly on-demand: when stopped (the default), zero UDP/TCP sockets are
//! open and zero background tasks or buffers exist in memory.

pub mod client;
pub mod discovery;
pub mod protocol;
pub mod server;
pub mod tls;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

pub use client::{TransferDirection, TransferProgress};
pub use protocol::{
    sanitize_filename, unique_destination_path, AnnouncementMessage, DeviceType, FileMetadata,
    InfoDto, LocalSendError, PeerInfo, ProtocolKind, RegisterDto, DEFAULT_PORT, MULTICAST_ADDR,
    PROTOCOL_VERSION,
};
pub use server::{IncomingOffer, OfferDecision, ReceivedItem, ServerSettings};
pub use tls::DeviceIdentity;

#[derive(Clone, Debug)]
pub struct LocalSendConfig {
    pub alias: String,
    pub device_model: String,
    pub save_dir: PathBuf,
    pub identity_dir: PathBuf,
    pub pin: Option<String>,
    pub quick_save: bool,
    pub preferred_port: u16,
    pub enable_multicast: bool,
    pub bind_loopback_only: bool,
}

#[derive(Clone)]
pub struct ServiceCallbacks {
    pub on_peers_changed: Arc<dyn Fn(Vec<PeerInfo>) + Send + Sync>,
    pub on_incoming_offer: Arc<dyn Fn(IncomingOffer) + Send + Sync>,
    pub on_progress: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    pub on_received: Arc<dyn Fn(ReceivedItem) + Send + Sync>,
}

struct RunningState {
    port: u16,
    lan_ip: String,
    identity: DeviceIdentity,
    shutdown_tx: watch::Sender<bool>,
    server: Arc<server::ServerShared>,
    server_handle: tokio::task::JoinHandle<()>,
    discovery_handle: Option<tokio::task::JoinHandle<()>>,
}

pub struct LocalSendService {
    config: Mutex<LocalSendConfig>,
    peers: Arc<Mutex<HashMap<String, PeerInfo>>>,
    received: Arc<Mutex<Vec<ReceivedItem>>>,
    running: Mutex<Option<RunningState>>,
    active_send_cancel: Mutex<Option<Arc<AtomicBool>>>,
    callbacks: ServiceCallbacks,
}

impl LocalSendService {
    pub fn new(config: LocalSendConfig, callbacks: ServiceCallbacks) -> Self {
        Self {
            config: Mutex::new(config),
            peers: Arc::new(Mutex::new(HashMap::new())),
            received: Arc::new(Mutex::new(Vec::new())),
            running: Mutex::new(None),
            active_send_cancel: Mutex::new(None),
            callbacks,
        }
    }

    pub fn is_running(&self) -> bool {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    pub fn running_endpoint(&self) -> Option<(String, u16, String)> {
        let guard = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .as_ref()
            .map(|r| (r.lan_ip.clone(), r.port, r.identity.fingerprint.clone()))
    }

    pub fn config(&self) -> LocalSendConfig {
        self.config
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn update_config(&self, next: LocalSendConfig) {
        {
            let mut cfg = self
                .config
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *cfg = next.clone();
        }
        let guard = self
            .running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(running) = guard.as_ref() {
            let mut s = running
                .server
                .settings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            s.alias = next.alias;
            s.device_model = next.device_model;
            s.save_dir = next.save_dir;
            s.pin = next.pin;
            s.quick_save = next.quick_save;
        }
    }

    pub fn peers(&self) -> Vec<PeerInfo> {
        let map = self
            .peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut list: Vec<PeerInfo> = map.values().cloned().collect();
        list.sort_by_key(|b| std::cmp::Reverse(b.last_seen_ms));
        list
    }

    pub fn recent_received(&self) -> Vec<ReceivedItem> {
        self.received
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Starts the embedded HTTPS receive server and optional UDP multicast
    /// discovery. Idempotent if already running.
    pub async fn start(&self) -> Result<(String, u16, String), LocalSendError> {
        if let Some(ep) = self.running_endpoint() {
            return Ok(ep);
        }

        let cfg = self.config();
        let identity = DeviceIdentity::load_or_generate(&cfg.identity_dir)?;
        let lan_ip = discovery::detect_lan_ipv4();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let peers_store = self.peers.clone();
        let peers_cb = self.callbacks.on_peers_changed.clone();
        let on_peer: Arc<dyn Fn(PeerInfo) + Send + Sync> = Arc::new(move |peer: PeerInfo| {
            let list = {
                let mut map = peers_store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                map.insert(peer.fingerprint.clone(), peer);
                let mut v: Vec<PeerInfo> = map.values().cloned().collect();
                v.sort_by_key(|b| std::cmp::Reverse(b.last_seen_ms));
                v
            };
            peers_cb(list);
        });

        let received_store = self.received.clone();
        let received_cb = self.callbacks.on_received.clone();
        let on_received: Arc<dyn Fn(ReceivedItem) + Send + Sync> =
            Arc::new(move |item: ReceivedItem| {
                {
                    let mut list = received_store
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    list.insert(0, item.clone());
                    list.truncate(50);
                }
                received_cb(item);
            });

        let now_fn: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(now_ms);
        let server_callbacks = server::ServerCallbacks {
            on_peer: on_peer.clone(),
            on_offer: self.callbacks.on_incoming_offer.clone(),
            on_progress: self.callbacks.on_progress.clone(),
            on_received,
            now_ms: now_fn.clone(),
        };

        let running_server = server::start_https_server(
            identity.clone(),
            cfg.preferred_port,
            cfg.bind_loopback_only,
            ServerSettings {
                alias: cfg.alias.clone(),
                device_model: cfg.device_model.clone(),
                save_dir: cfg.save_dir.clone(),
                pin: cfg.pin.clone(),
                quick_save: cfg.quick_save,
            },
            server_callbacks,
            shutdown_rx.clone(),
        )
        .await?;

        let port = running_server.port;
        let local_register = RegisterDto {
            alias: cfg.alias.clone(),
            version: PROTOCOL_VERSION.to_owned(),
            device_model: Some(cfg.device_model.clone()),
            device_type: DeviceType::Desktop,
            fingerprint: identity.fingerprint.clone(),
            port,
            protocol: ProtocolKind::Https,
            download: false,
        };

        let discovery_handle = if cfg.enable_multicast {
            let h = discovery::spawn_multicast_listener(
                local_register.clone(),
                shutdown_rx,
                Arc::new(move |p| on_peer(p)),
                now_fn,
            );
            let announce = AnnouncementMessage {
                alias: cfg.alias,
                version: PROTOCOL_VERSION.to_owned(),
                device_model: Some(cfg.device_model),
                device_type: DeviceType::Desktop,
                fingerprint: identity.fingerprint.clone(),
                port,
                protocol: ProtocolKind::Https,
                download: false,
                announce: true,
            };
            let _ = discovery::send_multicast_announcement(&announce).await;
            h
        } else {
            None
        };

        let fp = identity.fingerprint.clone();
        {
            let mut guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(RunningState {
                port,
                lan_ip: lan_ip.clone(),
                identity,
                shutdown_tx,
                server: running_server.shared,
                server_handle: running_server.handle,
                discovery_handle,
            });
        }

        Ok((lan_ip, port, fp))
    }

    /// Stops all listeners and background tasks, releasing every socket and
    /// returning to 0 MB idle footprint.
    pub async fn stop(&self) {
        let taken = {
            self.running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        if let Some(state) = taken {
            let _ = state.shutdown_tx.send(true);
            state.server_handle.abort();
            let _ = state.server_handle.await;
            if let Some(dh) = state.discovery_handle {
                dh.abort();
                let _ = dh.await;
            }
        }
        {
            let mut peers = self
                .peers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            peers.clear();
        }
        (self.callbacks.on_peers_changed)(Vec::new());
    }

    pub async fn scan(&self) -> Result<(), LocalSendError> {
        let announce = {
            let guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(state) = guard.as_ref() else {
                return Err(LocalSendError::NotRunning);
            };
            let cfg = self.config();
            AnnouncementMessage {
                alias: cfg.alias,
                version: PROTOCOL_VERSION.to_owned(),
                device_model: Some(cfg.device_model),
                device_type: DeviceType::Desktop,
                fingerprint: state.identity.fingerprint.clone(),
                port: state.port,
                protocol: ProtocolKind::Https,
                download: false,
                announce: true,
            }
        };
        discovery::send_multicast_announcement(&announce).await
    }

    /// Manually registers a peer by IP (and optional port, defaulting to 53317),
    /// trying HTTPS first and falling back to HTTP.
    pub async fn add_peer_ip(
        &self,
        ip: &str,
        port: Option<u16>,
    ) -> Result<PeerInfo, LocalSendError> {
        let local_info = self.local_register_dto()?;
        let target_port = port.unwrap_or(DEFAULT_PORT);
        let peer = match client::register_peer(
            ip,
            target_port,
            ProtocolKind::Https,
            &local_info,
            now_ms(),
        )
        .await
        {
            Ok(p) => p,
            Err(_) => {
                client::register_peer(ip, target_port, ProtocolKind::Http, &local_info, now_ms())
                    .await?
            }
        };

        let list = {
            let mut map = self
                .peers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.insert(peer.fingerprint.clone(), peer.clone());
            let mut v: Vec<PeerInfo> = map.values().cloned().collect();
            v.sort_by_key(|b| std::cmp::Reverse(b.last_seen_ms));
            v
        };
        (self.callbacks.on_peers_changed)(list);
        Ok(peer)
    }

    pub fn respond_incoming(&self, offer_id: &str, decision: OfferDecision) -> bool {
        let server = {
            let guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.as_ref().map(|s| s.server.clone())
        };
        server.is_some_and(|s| s.respond_offer(offer_id, decision))
    }

    pub async fn send_files(
        &self,
        peer_fingerprint: &str,
        paths: &[PathBuf],
        pin: Option<&str>,
    ) -> Result<(), LocalSendError> {
        let peer = self.find_peer(peer_fingerprint)?;
        let local_info = self.local_register_dto()?;
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut guard = self
                .active_send_cancel
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = Some(cancel.clone());
        }
        let progress_cb = self.callbacks.on_progress.clone();
        let transfer_id = uuid::Uuid::new_v4().to_string();
        let result = client::send_files(
            transfer_id,
            &peer,
            paths,
            pin,
            &local_info,
            cancel,
            move |p| progress_cb(p),
        )
        .await;
        {
            let mut guard = self
                .active_send_cancel
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *guard = None;
        }
        result
    }

    pub async fn send_text(
        &self,
        peer_fingerprint: &str,
        text: &str,
        pin: Option<&str>,
    ) -> Result<(), LocalSendError> {
        let peer = self.find_peer(peer_fingerprint)?;
        let local_info = self.local_register_dto()?;
        client::send_text(&peer, text, pin, &local_info).await
    }

    pub fn cancel_active_send(&self) -> bool {
        let guard = self
            .active_send_cancel
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(flag) = guard.as_ref() {
            flag.store(true, Ordering::Release);
            return true;
        }
        false
    }

    fn find_peer(&self, fingerprint: &str) -> Result<PeerInfo, LocalSendError> {
        self.peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(fingerprint)
            .cloned()
            .ok_or_else(|| LocalSendError::Protocol(format!("unknown peer: {fingerprint}")))
    }

    fn local_register_dto(&self) -> Result<RegisterDto, LocalSendError> {
        let cfg = self.config();
        let (port, fp) = {
            let guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                Some(s) => (s.port, s.identity.fingerprint.clone()),
                None => return Err(LocalSendError::NotRunning),
            }
        };
        Ok(RegisterDto {
            alias: cfg.alias,
            version: PROTOCOL_VERSION.to_owned(),
            device_model: Some(cfg.device_model),
            device_type: DeviceType::Desktop,
            fingerprint: fp,
            port,
            protocol: ProtocolKind::Https,
            download: false,
        })
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn sanitize_filename_blocks_traversal_and_windows_reserved_names() {
        assert!(sanitize_filename("../../evil.exe").is_err());
        assert!(sanitize_filename("..\\evil.exe").is_err());
        assert!(sanitize_filename("").is_err());
        assert!(sanitize_filename("..").is_err());
        assert_eq!(sanitize_filename("CON.txt").unwrap(), "_CON.txt");
        assert_eq!(sanitize_filename("nul").unwrap(), "_nul");
        assert_eq!(sanitize_filename("photo:1?.jpg").unwrap(), "photo_1_.jpg");
        assert_eq!(sanitize_filename("report.pdf").unwrap(), "report.pdf");
    }

    #[test]
    fn unique_destination_path_auto_renames_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let first = unique_destination_path(dir.path(), "photo.jpg");
        assert_eq!(first.file_name().unwrap(), "photo.jpg");
        std::fs::write(&first, b"1").unwrap();
        let second = unique_destination_path(dir.path(), "photo.jpg");
        assert_eq!(second.file_name().unwrap(), "photo (1).jpg");
        std::fs::write(&second, b"2").unwrap();
        let third = unique_destination_path(dir.path(), "photo.jpg");
        assert_eq!(third.file_name().unwrap(), "photo (2).jpg");
    }

    fn noop_callbacks() -> ServiceCallbacks {
        ServiceCallbacks {
            on_peers_changed: Arc::new(|_| {}),
            on_incoming_offer: Arc::new(|_| {}),
            on_progress: Arc::new(|_| {}),
            on_received: Arc::new(|_| {}),
        }
    }

    #[tokio::test]
    async fn loopback_tls_v21_file_text_pin_decline_and_shutdown() {
        let rx_id_dir = tempfile::tempdir().unwrap();
        let rx_save_dir = tempfile::tempdir().unwrap();
        let tx_id_dir = tempfile::tempdir().unwrap();
        let tx_save_dir = tempfile::tempdir().unwrap();

        let received_items = Arc::new(Mutex::new(Vec::<ReceivedItem>::new()));
        let received_clone = received_items.clone();

        let receiver = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Phone-Receiver".to_owned(),
                device_model: "Pixel 9".to_owned(),
                save_dir: rx_save_dir.path().to_path_buf(),
                identity_dir: rx_id_dir.path().to_path_buf(),
                pin: Some("1234".to_owned()),
                quick_save: true,
                preferred_port: 0,
                enable_multicast: false,
                bind_loopback_only: true,
            },
            ServiceCallbacks {
                on_peers_changed: Arc::new(|_| {}),
                on_incoming_offer: Arc::new(|_| {}),
                on_progress: Arc::new(|_| {}),
                on_received: Arc::new(move |item| {
                    received_clone.lock().unwrap().push(item);
                }),
            },
        ));

        let sender = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Zephium-Laptop".to_owned(),
                device_model: "Zephium Browser".to_owned(),
                save_dir: tx_save_dir.path().to_path_buf(),
                identity_dir: tx_id_dir.path().to_path_buf(),
                pin: None,
                quick_save: false,
                preferred_port: 0,
                enable_multicast: false,
                bind_loopback_only: true,
            },
            noop_callbacks(),
        ));

        let (_, rx_port, rx_fp) = receiver.start().await.unwrap();
        let _ = sender.start().await.unwrap();

        // 1. Register handshake over real self-signed TLS
        let peer = sender
            .add_peer_ip("127.0.0.1", Some(rx_port))
            .await
            .unwrap();
        assert_eq!(peer.fingerprint, rx_fp);
        assert_eq!(peer.alias, "Phone-Receiver");

        // 2. Wrong PIN -> 401 PinRequired
        let err = sender
            .send_text(&peer.fingerprint, "https://example.com", Some("9999"))
            .await
            .unwrap_err();
        assert!(matches!(err, LocalSendError::PinRequired));

        // 3. Correct PIN text/URL -> 204 immediate delivery
        sender
            .send_text(&peer.fingerprint, "https://example.com/hello", Some("1234"))
            .await
            .unwrap();
        {
            let items = received_items.lock().unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(
                items[0].text_content.as_deref(),
                Some("https://example.com/hello")
            );
        }

        // 4. Multi-MB binary file streaming transfer with SHA-256 verification
        let src_dir = tempfile::tempdir().unwrap();
        let src_file = src_dir.path().join("video_sample.bin");
        let payload: Vec<u8> = (0..(2 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src_file, &payload).unwrap();
        let expected_sha = Sha256::digest(&payload);

        sender
            .send_files(&peer.fingerprint, &[src_file], Some("1234"))
            .await
            .unwrap();

        let saved_path = {
            let items = received_items.lock().unwrap();
            assert_eq!(items.len(), 2);
            items[1].saved_path.clone().unwrap()
        };
        let received_bytes = std::fs::read(&saved_path).unwrap();
        assert_eq!(Sha256::digest(&received_bytes), expected_sha);

        // 5. Explicit user Decline -> 403 Declined
        let receiver_decline = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Decline-Peer".to_owned(),
                device_model: "iPhone".to_owned(),
                save_dir: rx_save_dir.path().to_path_buf(),
                identity_dir: rx_id_dir.path().to_path_buf(),
                pin: None,
                quick_save: false,
                preferred_port: 0,
                enable_multicast: false,
                bind_loopback_only: true,
            },
            ServiceCallbacks {
                on_peers_changed: Arc::new(|_| {}),
                on_incoming_offer: Arc::new(|_| {}),
                on_progress: Arc::new(|_| {}),
                on_received: Arc::new(|_| {}),
            },
        ));
        let decline_ref = receiver_decline.clone();
        // Rebuild with auto-decline callback
        let (offer_tx, mut offer_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let receiver_manual = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Manual-Peer".to_owned(),
                device_model: "iPhone".to_owned(),
                save_dir: rx_save_dir.path().to_path_buf(),
                identity_dir: rx_id_dir.path().to_path_buf(),
                pin: None,
                quick_save: false,
                preferred_port: 0,
                enable_multicast: false,
                bind_loopback_only: true,
            },
            ServiceCallbacks {
                on_peers_changed: Arc::new(|_| {}),
                on_incoming_offer: Arc::new(move |offer| {
                    let _ = offer_tx.send(offer.offer_id);
                }),
                on_progress: Arc::new(|_| {}),
                on_received: Arc::new(|_| {}),
            },
        ));
        let _ = decline_ref;
        let (_, manual_port, _) = receiver_manual.start().await.unwrap();
        let manual_peer = sender
            .add_peer_ip("127.0.0.1", Some(manual_port))
            .await
            .unwrap();

        let rm_clone = receiver_manual.clone();
        tokio::spawn(async move {
            if let Some(offer_id) = offer_rx.recv().await {
                rm_clone.respond_incoming(&offer_id, OfferDecision::Decline);
            }
        });
        let decline_err = sender
            .send_text(&manual_peer.fingerprint, "declined text", None)
            .await
            .unwrap_err();
        assert!(matches!(decline_err, LocalSendError::Declined));

        // 6. Clean stop() drops all ports and tasks immediately
        receiver.stop().await;
        receiver_manual.stop().await;
        sender.stop().await;
        assert!(!receiver.is_running());
        assert!(!sender.is_running());
    }
}
