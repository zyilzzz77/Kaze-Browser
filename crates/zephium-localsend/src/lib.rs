//! Pure-Rust LocalSend Protocol v2.2 engine for Zephium.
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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

pub use client::{TransferDirection, TransferProgress};
pub use discovery::LanInterface;
pub use protocol::{
    normalize_fingerprint, sanitize_filename, unique_destination_path, AnnouncementMessage,
    DeviceType, FileMetadata, InfoDto, LocalSendDiagnostics, LocalSendError, PeerInfo,
    ProtocolKind, RegisterDto, DEFAULT_PORT, MULTICAST_ADDR, PROTOCOL_VERSION,
};
pub use server::{IncomingOffer, OfferDecision, ReceivedItem, ServerSettings};
pub use tls::DeviceIdentity;

const MAX_KNOWN_PEER_IPS: usize = 32;
const STAGED_FALLBACK_GRACE: Duration = Duration::from_millis(900);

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
    multicast: Option<discovery::MulticastController>,
    scan_cancel_tx: Option<watch::Sender<bool>>,
    scan_handle: Option<tokio::task::JoinHandle<()>>,
}

pub struct LocalSendService {
    config: Mutex<LocalSendConfig>,
    peers: Arc<Mutex<HashMap<String, PeerInfo>>>,
    known_peer_ips: Arc<Mutex<Vec<String>>>,
    received: Arc<Mutex<Vec<ReceivedItem>>>,
    diagnostics: Arc<discovery::DiagnosticsCounters>,
    lifecycle_lock: tokio::sync::Mutex<()>,
    running: Mutex<Option<RunningState>>,
    active_send_cancel: Mutex<Option<Arc<AtomicBool>>>,
    callbacks: ServiceCallbacks,
}

impl LocalSendService {
    pub fn new(config: LocalSendConfig, callbacks: ServiceCallbacks) -> Self {
        Self {
            config: Mutex::new(config),
            peers: Arc::new(Mutex::new(HashMap::new())),
            known_peer_ips: Arc::new(Mutex::new(Vec::new())),
            received: Arc::new(Mutex::new(Vec::new())),
            diagnostics: Arc::new(discovery::DiagnosticsCounters::default()),
            lifecycle_lock: tokio::sync::Mutex::new(()),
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

    pub fn diagnostics(&self) -> LocalSendDiagnostics {
        self.diagnostics.snapshot()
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

    fn make_on_peer_callback(&self) -> Arc<dyn Fn(PeerInfo) + Send + Sync> {
        let peers_store = self.peers.clone();
        let known_ips = self.known_peer_ips.clone();
        let peers_cb = self.callbacks.on_peers_changed.clone();
        Arc::new(move |mut peer: PeerInfo| {
            peer.fingerprint = normalize_fingerprint(&peer.fingerprint);
            if peer.fingerprint.is_empty() {
                return;
            }
            {
                let mut ips = known_ips
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if !ips.contains(&peer.ip) {
                    ips.insert(0, peer.ip.clone());
                    ips.truncate(MAX_KNOWN_PEER_IPS);
                }
            }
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
        })
    }

    /// Starts the embedded HTTPS receive server and optional multi-interface
    /// UDP multicast discovery. Serialized with `stop()` and idempotent if
    /// already running.
    pub async fn start(&self) -> Result<(String, u16, String), LocalSendError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        if let Some(ep) = self.running_endpoint() {
            return Ok(ep);
        }

        self.diagnostics.reset_session();
        let cfg = self.config();
        let identity = DeviceIdentity::load_or_generate(&cfg.identity_dir)?;
        let lan_ip = discovery::detect_lan_ipv4();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let on_peer = self.make_on_peer_callback();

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

        let multicast = if cfg.enable_multicast {
            Some(discovery::start_multicast_listeners(
                DEFAULT_PORT,
                identity.clone(),
                local_register,
                shutdown_rx,
                on_peer,
                now_fn,
                self.diagnostics.clone(),
            ))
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
                multicast,
                scan_cancel_tx: None,
                scan_handle: None,
            });
        }

        tracing::info!(lan_ip = %lan_ip, port, "localsend service started");
        Ok((lan_ip, port, fp))
    }

    /// Stops all listeners, active scans, and background tasks, releasing every
    /// socket and returning to 0 MB idle footprint.
    pub async fn stop(&self) {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let taken = {
            self.running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        if let Some(state) = taken {
            if let Some(scan_cancel) = state.scan_cancel_tx {
                let _ = scan_cancel.send(true);
            }
            let _ = state.shutdown_tx.send(true);
            if let Some(sh) = state.scan_handle {
                sh.abort();
                let _ = sh.await;
            }
            state.server_handle.abort();
            let _ = state.server_handle.await;
            if let Some(mc) = state.multicast {
                mc.stop().await;
            }
            tracing::info!("localsend service stopped");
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

    /// Triggers staged discovery:
    /// 1. 3x UDP multicast announcement burst across all bound physical LAN interfaces.
    /// 2. After a short grace period (if multicast found no peers or multicast is unavailable),
    ///    runs a bounded, cancellable HTTP/HTTPS `/register` probe on known IPs, active ARP
    ///    neighbors, and the local physical `/24` block.
    pub async fn scan(&self) -> Result<(), LocalSendError> {
        let _lifecycle = self.lifecycle_lock.lock().await;
        let cfg = self.config();
        let (identity, port, sockets, prev_cancel, prev_handle) = {
            let mut guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(state) = guard.as_mut() else {
                return Err(LocalSendError::NotRunning);
            };
            let sockets = state
                .multicast
                .as_ref()
                .map(discovery::MulticastController::sockets)
                .unwrap_or_default();
            (
                state.identity.clone(),
                state.port,
                sockets,
                state.scan_cancel_tx.take(),
                state.scan_handle.take(),
            )
        };

        if let Some(cancel) = prev_cancel {
            let _ = cancel.send(true);
        }
        if let Some(handle) = prev_handle {
            handle.abort();
            let _ = handle.await;
        }

        let local_info = RegisterDto {
            alias: cfg.alias.clone(),
            version: PROTOCOL_VERSION.to_owned(),
            device_model: Some(cfg.device_model.clone()),
            device_type: DeviceType::Desktop,
            fingerprint: identity.fingerprint.clone(),
            port,
            protocol: ProtocolKind::Https,
            download: false,
        };
        let announce = AnnouncementMessage {
            alias: cfg.alias,
            version: PROTOCOL_VERSION.to_owned(),
            device_model: Some(cfg.device_model),
            device_type: DeviceType::Desktop,
            fingerprint: identity.fingerprint.clone(),
            port,
            protocol: ProtocolKind::Https,
            download: false,
            announce: Some(true),
        };

        let (scan_cancel_tx, scan_cancel_rx) = watch::channel(false);
        let on_peer = self.make_on_peer_callback();
        let now_fn: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(now_ms);
        let diagnostics = self.diagnostics.clone();
        let peers_store = self.peers.clone();
        let known_ips = self
            .known_peer_ips
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let enable_fallback = cfg.enable_multicast && !cfg.bind_loopback_only;

        let handle = tokio::spawn(async move {
            let initial_peer_count = peers_store
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .len();

            let burst_cancel = scan_cancel_rx.clone();
            let burst_diag = diagnostics.clone();
            let burst_task = async move {
                if !sockets.is_empty() {
                    let _ = discovery::send_multicast_burst(
                        &sockets,
                        &announce,
                        burst_cancel,
                        &burst_diag,
                    )
                    .await;
                }
            };

            let fallback_cancel = scan_cancel_rx.clone();
            let fallback_task = async move {
                if !enable_fallback {
                    return;
                }
                let mut wait_cancel = fallback_cancel.clone();
                tokio::select! {
                    _ = wait_cancel.changed() => {
                        if *wait_cancel.borrow() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(STAGED_FALLBACK_GRACE) => {}
                }
                let current_count = peers_store
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .len();
                if current_count == 0 || current_count == initial_peer_count {
                    discovery::run_staged_fallback_scan(
                        identity,
                        local_info,
                        known_ips,
                        on_peer,
                        now_fn,
                        diagnostics,
                        fallback_cancel,
                    )
                    .await;
                }
            };

            tokio::join!(burst_task, fallback_task);
        });

        {
            let mut guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(state) = guard.as_mut() {
                state.scan_cancel_tx = Some(scan_cancel_tx);
                state.scan_handle = Some(handle);
            } else {
                let _ = scan_cancel_tx.send(true);
                handle.abort();
            }
        }

        Ok(())
    }

    /// Manually registers a peer by IP (supporting `ip` or `ip:port`, defaulting
    /// to port 53317), trying HTTPS with mTLS first and falling back to HTTP.
    pub async fn add_peer_ip(
        &self,
        raw_ip: &str,
        port: Option<u16>,
    ) -> Result<PeerInfo, LocalSendError> {
        let (ip, parsed_port) = parse_host_port(raw_ip);
        let target_port = port.or(parsed_port).unwrap_or(DEFAULT_PORT);
        let (identity, local_info) = self.local_identity_and_dto()?;

        let peer = match client::register_peer(
            &ip,
            target_port,
            ProtocolKind::Https,
            &identity,
            &local_info,
            now_ms(),
        )
        .await
        {
            Ok(p) => p,
            Err(https_err) => {
                match client::register_peer(
                    &ip,
                    target_port,
                    ProtocolKind::Http,
                    &identity,
                    &local_info,
                    now_ms(),
                )
                .await
                {
                    Ok(p) => p,
                    Err(http_err) => {
                        // If plain HTTP returned `invalid HTTP version parsed`, the peer is
                        // actually speaking TLS on this port; surface the real HTTPS error.
                        if client::is_invalid_http_version_error(&http_err) {
                            return Err(https_err);
                        }
                        return Err(http_err);
                    }
                }
            }
        };

        let on_peer = self.make_on_peer_callback();
        on_peer(peer.clone());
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
        let (identity, local_info) = self.local_identity_and_dto()?;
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
            &identity,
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
        let (identity, local_info) = self.local_identity_and_dto()?;
        client::send_text(&peer, text, pin, &identity, &local_info).await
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
        let key = normalize_fingerprint(fingerprint);
        self.peers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned()
            .ok_or_else(|| LocalSendError::Protocol(format!("unknown peer: {fingerprint}")))
    }

    fn local_identity_and_dto(&self) -> Result<(DeviceIdentity, RegisterDto), LocalSendError> {
        let cfg = self.config();
        let (port, identity) = {
            let guard = self
                .running
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match guard.as_ref() {
                Some(s) => (s.port, s.identity.clone()),
                None => return Err(LocalSendError::NotRunning),
            }
        };
        let dto = RegisterDto {
            alias: cfg.alias,
            version: PROTOCOL_VERSION.to_owned(),
            device_model: Some(cfg.device_model),
            device_type: DeviceType::Desktop,
            fingerprint: identity.fingerprint.clone(),
            port,
            protocol: ProtocolKind::Https,
            download: false,
        };
        Ok((identity, dto))
    }
}

fn parse_host_port(raw: &str) -> (String, Option<u16>) {
    let trimmed = raw.trim();
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if !host.is_empty() && !host.contains(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                if port > 0 {
                    return (host.to_owned(), Some(port));
                }
            }
        }
    }
    (trimmed.to_owned(), None)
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

    #[test]
    fn v22_wire_parsing_handles_null_device_type_missing_announce_and_alias() {
        let null_type_json = r#"{
            "alias": "Efficient Raspberry",
            "version": "2.2",
            "deviceModel": null,
            "deviceType": null,
            "fingerprint": "4BADDE53A7F7CDEEED93189FD898E02BF6B4806CA4C05DE0ACE08319B86552FA",
            "port": 53317,
            "protocol": "https",
            "download": false
        }"#;
        let msg: AnnouncementMessage = serde_json::from_str(null_type_json).unwrap();
        assert_eq!(msg.version, "2.2");
        assert_eq!(msg.device_type, DeviceType::Desktop);
        assert!(msg.should_reply());

        let unknown_type_json = r#"{
            "alias": "Smart Fridge",
            "version": "2.2",
            "deviceType": "fridge",
            "fingerprint": "ABCDEF",
            "port": 53317,
            "protocol": "HTTP",
            "announcement": false
        }"#;
        let msg2: AnnouncementMessage = serde_json::from_str(unknown_type_json).unwrap();
        assert_eq!(msg2.device_type, DeviceType::Desktop);
        assert_eq!(msg2.protocol, ProtocolKind::Http);
        assert!(!msg2.should_reply());

        let info_without_fp = r#"{
            "alias": "NoFpPeer",
            "version": "2.2",
            "deviceType": null
        }"#;
        let info: InfoDto = serde_json::from_str(info_without_fp).unwrap();
        assert_eq!(info.alias, "NoFpPeer");
        assert_eq!(info.fingerprint, "");
        assert_eq!(info.device_type, DeviceType::Desktop);
    }

    #[test]
    fn multi_interface_filter_and_bounded_fallback_targets_skip_virtual_and_cap_slash20() {
        assert!(discovery::is_virtual_adapter_name(
            "VirtualBox Host-Only Ethernet Adapter"
        ));
        assert!(discovery::is_virtual_adapter_name(
            "vEthernet (Default Switch)"
        ));
        assert!(discovery::is_virtual_adapter_name("Tailscale Tunnel"));
        assert!(!discovery::is_virtual_adapter_name(
            "Realtek RTL8852BE WiFi 6 802.11ax PCIe Adapter"
        ));

        let interfaces = vec![
            LanInterface {
                name: "Wi-Fi".to_owned(),
                ip: std::net::Ipv4Addr::new(172, 10, 59, 115),
                prefix_len: 20,
                is_physical: true,
            },
            LanInterface {
                name: "Ethernet 4".to_owned(),
                ip: std::net::Ipv4Addr::new(10, 10, 34, 1),
                prefix_len: 24,
                is_physical: false,
            },
        ];
        let known = vec!["172.10.57.207".to_owned()];
        let arp = vec![
            std::net::Ipv4Addr::new(172, 10, 57, 207),
            std::net::Ipv4Addr::new(172, 10, 50, 12),
        ];

        let targets = discovery::build_fallback_scan_targets(&interfaces, &known, &arp);
        // Priority order: known IP first, then ARP neighbor from /20, then local /24 (253 hosts).
        assert_eq!(targets[0], std::net::Ipv4Addr::new(172, 10, 57, 207));
        assert_eq!(targets[1], std::net::Ipv4Addr::new(172, 10, 50, 12));
        // Must NOT scan all 4,094 hosts of /20 and must NOT include VirtualBox 10.10.34.x.
        assert!(
            targets.len() <= 260,
            "expected bounded target list, got {}",
            targets.len()
        );
        assert!(!targets.contains(&std::net::Ipv4Addr::new(10, 10, 34, 2)));
        assert!(!targets.contains(&std::net::Ipv4Addr::new(172, 10, 59, 115)));
    }

    #[tokio::test]
    async fn strict_mtls_v22_server_accepts_zephium_client_cert_and_alpn() {
        use rustls::client::danger::HandshakeSignatureValid;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, UnixTime};
        use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
        use rustls::{DigitallySignedStruct, DistinguishedName, SignatureScheme};

        #[derive(Debug)]
        struct MandatorySelfSignedVerifier {
            provider: Arc<rustls::crypto::CryptoProvider>,
        }
        impl ClientCertVerifier for MandatorySelfSignedVerifier {
            fn offer_client_auth(&self) -> bool {
                true
            }
            fn client_auth_mandatory(&self) -> bool {
                true
            }
            fn root_hint_subjects(&self) -> &[DistinguishedName] {
                &[]
            }
            fn verify_client_cert(
                &self,
                end_entity: &CertificateDer<'_>,
                _intermediates: &[CertificateDer<'_>],
                _now: UnixTime,
            ) -> Result<ClientCertVerified, rustls::Error> {
                if end_entity.as_ref().is_empty() {
                    return Err(rustls::Error::InvalidCertificate(
                        rustls::CertificateError::BadEncoding,
                    ));
                }
                Ok(ClientCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self,
                message: &[u8],
                cert: &CertificateDer<'_>,
                dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                rustls::crypto::verify_tls12_signature(
                    message,
                    cert,
                    dss,
                    &self.provider.signature_verification_algorithms,
                )
            }
            fn verify_tls13_signature(
                &self,
                message: &[u8],
                cert: &CertificateDer<'_>,
                dss: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, rustls::Error> {
                rustls::crypto::verify_tls13_signature(
                    message,
                    cert,
                    dss,
                    &self.provider.signature_verification_algorithms,
                )
            }
            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                self.provider
                    .signature_verification_algorithms
                    .supported_schemes()
            }
        }

        let server_id = DeviceIdentity::generate_ephemeral().unwrap();
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut server_cfg = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_client_cert_verifier(Arc::new(MandatorySelfSignedVerifier { provider }))
            .with_single_cert(
                vec![CertificateDer::from(server_id.cert_der.clone())],
                PrivateKeyDer::try_from(server_id.key_der.clone()).unwrap(),
            )
            .unwrap();
        server_cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(server_cfg));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let observed_client_fp = Arc::new(Mutex::new(None::<String>));
        let observed_alpn = Arc::new(Mutex::new(None::<Vec<u8>>));
        let fp_clone = observed_client_fp.clone();
        let alpn_clone = observed_alpn.clone();

        let server_task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let tls_stream = acceptor.accept(tcp).await.unwrap();
            {
                let (_, conn) = tls_stream.get_ref();
                let client_fp = conn
                    .peer_certificates()
                    .and_then(|c| c.first())
                    .map(|der| protocol::hex_lower(&Sha256::digest(der.as_ref())));
                *fp_clone.lock().unwrap() = client_fp;
                *alpn_clone.lock().unwrap() = conn.alpn_protocol().map(<[u8]>::to_vec);
            }
            let io = hyper_util::rt::TokioIo::new(tls_stream);
            let service = hyper::service::service_fn(
                |_req: http::Request<hyper::body::Incoming>| async {
                    let body = r#"{"alias":"Strict-v22-Peer","version":"2.2","deviceModel":"Redmi","deviceType":null,"download":false}"#;
                    Ok::<_, std::convert::Infallible>(
                        http::Response::builder()
                            .status(http::StatusCode::OK)
                            .header("content-type", "application/json")
                            .body(http_body_util::Full::new(bytes::Bytes::from_static(
                                body.as_bytes(),
                            )))
                            .unwrap(),
                    )
                },
            );
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });

        let tx_id_dir = tempfile::tempdir().unwrap();
        let tx_save_dir = tempfile::tempdir().unwrap();
        let sender = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Zephium-v22".to_owned(),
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
        let (_, _, sender_fp) = sender.start().await.unwrap();

        // Supports `ip:port` directly and completes strict mTLS + ALPN http/1.1.
        let peer = sender
            .add_peer_ip(&format!("127.0.0.1:{port}"), None)
            .await
            .unwrap();
        let _ = server_task.await;

        assert_eq!(peer.alias, "Strict-v22-Peer");
        assert_eq!(peer.version, "2.2");
        assert_eq!(peer.device_type, DeviceType::Desktop);
        // Peer fingerprint was derived from the server TLS cert despite empty JSON fingerprint.
        assert_eq!(peer.fingerprint, server_id.fingerprint);
        // Strict mTLS server received Zephium's exact client certificate + ALPN http/1.1.
        assert_eq!(
            observed_client_fp.lock().unwrap().as_deref(),
            Some(sender_fp.as_str())
        );
        assert_eq!(
            observed_alpn.lock().unwrap().as_deref(),
            Some(b"http/1.1".as_slice())
        );

        sender.stop().await;
        assert!(!sender.is_running());
    }

    #[tokio::test]
    async fn rapid_start_stop_lifecycle_leaves_zero_bound_sockets() {
        let id_dir = tempfile::tempdir().unwrap();
        let save_dir = tempfile::tempdir().unwrap();
        let svc = Arc::new(LocalSendService::new(
            LocalSendConfig {
                alias: "Lifecycle-Test".to_owned(),
                device_model: "Zephium Browser".to_owned(),
                save_dir: save_dir.path().to_path_buf(),
                identity_dir: id_dir.path().to_path_buf(),
                pin: None,
                quick_save: false,
                preferred_port: 0,
                enable_multicast: false,
                bind_loopback_only: true,
            },
            noop_callbacks(),
        ));

        let (_, bound_port, _) = svc.start().await.unwrap();
        svc.scan().await.unwrap();
        svc.stop().await;
        assert!(!svc.is_running());

        // Port must be completely released immediately after stop().
        let rebind = tokio::net::TcpListener::bind(("127.0.0.1", bound_port)).await;
        assert!(
            rebind.is_ok(),
            "TCP port {bound_port} was still held after stop()"
        );
    }
}
