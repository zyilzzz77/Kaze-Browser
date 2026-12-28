//! Tauri IPC composition for native Rust LocalSend Protocol v2.1.
//!
//! Strictly on-demand: OFF by default so idle RAM, open ports, and background
//! threads remain strictly 0 until the user enables Discoverable / Receive Mode.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, WebviewWindow};
use zephium_localsend::{
    DeviceType, IncomingOffer, LocalSendConfig, LocalSendService, OfferDecision, PeerInfo,
    ProtocolKind, ReceivedItem, ServiceCallbacks, TransferDirection, TransferProgress,
    DEFAULT_PORT,
};

use crate::{authorize, emit_to_privileged, CallerPolicy, MAIN_LABEL};

pub(crate) const EVENT_LOCALSEND_PEERS: &str = "zephium:localsend-peers";
pub(crate) const EVENT_LOCALSEND_INCOMING: &str = "zephium:localsend-incoming";
pub(crate) const EVENT_LOCALSEND_PROGRESS: &str = "zephium:localsend-progress";
pub(crate) const EVENT_LOCALSEND_STATUS: &str = "zephium:localsend-status";
pub(crate) const EVENT_LOCALSEND_RECEIVED: &str = "zephium:localsend-received";

static SERVICE: OnceLock<Arc<LocalSendService>> = OnceLock::new();

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendPeerView {
    pub fingerprint: String,
    pub alias: String,
    pub version: String,
    pub device_model: Option<String>,
    pub device_type: String,
    pub ip: String,
    pub port: u16,
    pub protocol: String,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendOfferFileView {
    pub id: String,
    pub file_name: String,
    pub size: f64,
    pub file_type: String,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendIncomingView {
    pub offer_id: String,
    pub sender_alias: String,
    pub sender_model: Option<String>,
    pub sender_ip: String,
    pub files: Vec<LocalSendOfferFileView>,
    pub total_bytes: f64,
    pub is_text_only: bool,
    pub text_preview: Option<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendProgressView {
    pub transfer_id: String,
    pub direction: String,
    pub peer_alias: String,
    pub file_name: String,
    pub file_index: u32,
    pub file_count: u32,
    pub bytes_transferred: f64,
    pub total_bytes: f64,
    pub bytes_per_sec: f64,
    pub percent: u8,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendReceivedView {
    pub id: String,
    pub sender_alias: String,
    pub file_name: String,
    pub file_type: String,
    pub size: f64,
    pub saved_path: Option<String>,
    pub text_content: Option<String>,
    pub received_at_ms: f64,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendDiagnosticsView {
    pub multicast_interfaces: Vec<String>,
    pub multicast_error: Option<String>,
    pub packets_sent: f64,
    pub packets_received: f64,
    pub parse_errors: f64,
    pub register_ok: f64,
    pub register_failed: f64,
    pub subnet_scan_hits: f64,
    pub last_discovery_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendStateView {
    pub running: bool,
    pub alias: String,
    pub save_dir: String,
    pub pin_enabled: bool,
    pub quick_save: bool,
    pub lan_ip: Option<String>,
    pub port: Option<u16>,
    pub fingerprint: Option<String>,
    pub multicast_warning: Option<String>,
    pub diagnostics: LocalSendDiagnosticsView,
    pub peers: Vec<LocalSendPeerView>,
    pub received: Vec<LocalSendReceivedView>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendPickedFileView {
    pub path: String,
    pub name: String,
    pub size: f64,
    pub mime: String,
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalSendConfigInput {
    pub alias: Option<String>,
    pub save_dir: Option<String>,
    pub pin: Option<String>,
    pub quick_save: Option<bool>,
}

fn default_alias() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "PC".to_owned());
    format!("Zephium ({host})")
}

fn default_save_dir(app: &AppHandle) -> PathBuf {
    if let Ok(downloads) = app.path().download_dir() {
        return downloads.join("LocalSend");
    }
    std::env::temp_dir().join("Zephium-LocalSend")
}

fn default_identity_dir(app: &AppHandle) -> PathBuf {
    if let Ok(data_dir) = app.path().app_local_data_dir() {
        return data_dir.join("localsend");
    }
    std::env::temp_dir().join("zephium-localsend-id")
}

fn peer_view(p: &PeerInfo) -> LocalSendPeerView {
    let dt = match p.device_type {
        DeviceType::Mobile => "mobile",
        DeviceType::Desktop => "desktop",
        DeviceType::Web => "web",
        DeviceType::Headless => "headless",
        DeviceType::Server => "server",
    };
    let proto = match p.protocol {
        ProtocolKind::Http => "http",
        ProtocolKind::Https => "https",
    };
    LocalSendPeerView {
        fingerprint: p.fingerprint.clone(),
        alias: p.alias.clone(),
        version: p.version.clone(),
        device_model: p.device_model.clone(),
        device_type: dt.to_owned(),
        ip: p.ip.clone(),
        port: p.port,
        protocol: proto.to_owned(),
    }
}

fn received_view(r: &ReceivedItem) -> LocalSendReceivedView {
    LocalSendReceivedView {
        id: r.id.clone(),
        sender_alias: r.sender_alias.clone(),
        file_name: r.file_name.clone(),
        file_type: r.file_type.clone(),
        size: r.size as f64,
        saved_path: r.saved_path.as_ref().map(|p| p.display().to_string()),
        text_content: r.text_content.clone(),
        received_at_ms: r.received_at_ms as f64,
    }
}

fn service(app: &AppHandle) -> Arc<LocalSendService> {
    SERVICE
        .get_or_init(|| {
            let app_peers = app.clone();
            let app_offer = app.clone();
            let app_progress = app.clone();
            let app_received = app.clone();

            let callbacks = ServiceCallbacks {
                on_peers_changed: Arc::new(move |peers: Vec<PeerInfo>| {
                    let views: Vec<LocalSendPeerView> = peers.iter().map(peer_view).collect();
                    emit_to_privileged(&app_peers, MAIN_LABEL, EVENT_LOCALSEND_PEERS, &views);
                }),
                on_incoming_offer: Arc::new(move |offer: IncomingOffer| {
                    let view = LocalSendIncomingView {
                        offer_id: offer.offer_id,
                        sender_alias: offer.sender_alias,
                        sender_model: offer.sender_model,
                        sender_ip: offer.sender_ip,
                        files: offer
                            .files
                            .into_iter()
                            .map(|f| LocalSendOfferFileView {
                                id: f.id,
                                file_name: f.file_name,
                                size: f.size as f64,
                                file_type: f.file_type,
                            })
                            .collect(),
                        total_bytes: offer.total_bytes as f64,
                        is_text_only: offer.is_text_only,
                        text_preview: offer.text_preview,
                    };
                    emit_to_privileged(&app_offer, MAIN_LABEL, EVENT_LOCALSEND_INCOMING, &view);
                }),
                on_progress: Arc::new(move |p: TransferProgress| {
                    let dir = match p.direction {
                        TransferDirection::Send => "send",
                        TransferDirection::Receive => "receive",
                    };
                    let view = LocalSendProgressView {
                        transfer_id: p.transfer_id,
                        direction: dir.to_owned(),
                        peer_alias: p.peer_alias,
                        file_name: p.file_name,
                        file_index: p.file_index,
                        file_count: p.file_count,
                        bytes_transferred: p.bytes_transferred as f64,
                        total_bytes: p.total_bytes as f64,
                        bytes_per_sec: p.bytes_per_sec as f64,
                        percent: p.percent,
                    };
                    emit_to_privileged(&app_progress, MAIN_LABEL, EVENT_LOCALSEND_PROGRESS, &view);
                }),
                on_received: Arc::new(move |item: ReceivedItem| {
                    let view = received_view(&item);
                    emit_to_privileged(&app_received, MAIN_LABEL, EVENT_LOCALSEND_RECEIVED, &view);
                }),
            };

            Arc::new(LocalSendService::new(
                LocalSendConfig {
                    alias: default_alias(),
                    device_model: "Zephium Browser".to_owned(),
                    save_dir: default_save_dir(app),
                    identity_dir: default_identity_dir(app),
                    pin: None,
                    quick_save: false,
                    preferred_port: DEFAULT_PORT,
                    enable_multicast: true,
                    bind_loopback_only: false,
                },
                callbacks,
            ))
        })
        .clone()
}

fn state_view(svc: &LocalSendService) -> LocalSendStateView {
    let cfg = svc.config();
    let endpoint = svc.running_endpoint();
    let diag = svc.diagnostics();
    let multicast_warning = endpoint.as_ref().and_then(|_| diag.multicast_error.clone());
    LocalSendStateView {
        running: endpoint.is_some(),
        alias: cfg.alias,
        save_dir: cfg.save_dir.display().to_string(),
        pin_enabled: cfg.pin.as_ref().is_some_and(|p| !p.is_empty()),
        quick_save: cfg.quick_save,
        lan_ip: endpoint.as_ref().map(|(ip, _, _)| ip.clone()),
        port: endpoint.as_ref().map(|(_, port, _)| *port),
        fingerprint: endpoint.map(|(_, _, fp)| fp),
        multicast_warning,
        diagnostics: LocalSendDiagnosticsView {
            multicast_interfaces: diag.multicast_interfaces,
            multicast_error: diag.multicast_error,
            packets_sent: diag.packets_sent as f64,
            packets_received: diag.packets_received as f64,
            parse_errors: diag.parse_errors as f64,
            register_ok: diag.register_ok as f64,
            register_failed: diag.register_failed as f64,
            subnet_scan_hits: diag.subnet_scan_hits as f64,
            last_discovery_error: diag.last_discovery_error,
        },
        peers: svc.peers().iter().map(peer_view).collect(),
        received: svc.recent_received().iter().map(received_view).collect(),
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_get_state(caller: WebviewWindow) -> Option<LocalSendStateView> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_get_state") {
        return None;
    }
    let svc = service(caller.app_handle());
    Some(state_view(&svc))
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_set_config(
    caller: WebviewWindow,
    input: LocalSendConfigInput,
) -> Option<LocalSendStateView> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_set_config") {
        return None;
    }
    let svc = service(caller.app_handle());
    let mut cfg = svc.config();
    if let Some(alias) = input
        .alias
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        cfg.alias = alias.chars().take(48).collect();
    }
    if let Some(save_dir) = input
        .save_dir
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        cfg.save_dir = PathBuf::from(save_dir);
    }
    if let Some(pin) = input.pin {
        let trimmed = pin.trim().to_owned();
        cfg.pin = (!trimmed.is_empty()).then_some(trimmed);
    }
    if let Some(quick_save) = input.quick_save {
        cfg.quick_save = quick_save;
    }
    svc.update_config(cfg);
    let view = state_view(&svc);
    emit_to_privileged(
        caller.app_handle(),
        MAIN_LABEL,
        EVENT_LOCALSEND_STATUS,
        &view,
    );
    Some(view)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_start(caller: WebviewWindow) -> Result<LocalSendStateView, String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_start") {
        return Err("Unauthorized caller.".to_owned());
    }
    let app = caller.app_handle().clone();
    let svc = service(&app);
    svc.start().await.map_err(|e| e.to_string())?;
    let view = state_view(&svc);
    emit_to_privileged(&app, MAIN_LABEL, EVENT_LOCALSEND_STATUS, &view);
    Ok(view)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_stop(caller: WebviewWindow) -> Result<LocalSendStateView, String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_stop") {
        return Err("Unauthorized caller.".to_owned());
    }
    let app = caller.app_handle().clone();
    let svc = service(&app);
    svc.stop().await;
    let view = state_view(&svc);
    emit_to_privileged(&app, MAIN_LABEL, EVENT_LOCALSEND_STATUS, &view);
    Ok(view)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_scan(caller: WebviewWindow) -> Result<(), String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_scan") {
        return Err("Unauthorized caller.".to_owned());
    }
    let svc = service(caller.app_handle());
    svc.scan().await.map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_add_peer_ip(
    caller: WebviewWindow,
    ip: String,
    port: Option<u16>,
) -> Result<LocalSendPeerView, String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_add_peer_ip") {
        return Err("Unauthorized caller.".to_owned());
    }
    let trimmed = ip.trim().to_owned();
    if trimmed.is_empty() {
        return Err("Please enter a valid IP address.".to_owned());
    }
    let svc = service(caller.app_handle());
    let peer = svc
        .add_peer_ip(&trimmed, port)
        .await
        .map_err(|e| e.to_string())?;
    Ok(peer_view(&peer))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_send_files(
    caller: WebviewWindow,
    peer_fingerprint: String,
    paths: Vec<String>,
    pin: Option<String>,
) -> Result<(), String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_send_files") {
        return Err("Unauthorized caller.".to_owned());
    }
    let file_paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let svc = service(caller.app_handle());
    svc.send_files(&peer_fingerprint, &file_paths, pin.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_send_text(
    caller: WebviewWindow,
    peer_fingerprint: String,
    text: String,
    pin: Option<String>,
) -> Result<(), String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_send_text") {
        return Err("Unauthorized caller.".to_owned());
    }
    if text.trim().is_empty() {
        return Err("Message text cannot be empty.".to_owned());
    }
    let svc = service(caller.app_handle());
    svc.send_text(&peer_fingerprint, &text, pin.as_deref())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_cancel_transfer(caller: WebviewWindow) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "localsend_cancel_transfer") {
        return false;
    }
    SERVICE.get().is_some_and(|svc| svc.cancel_active_send())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_respond_incoming(
    caller: WebviewWindow,
    offer_id: String,
    accept: bool,
    file_ids: Option<Vec<String>>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "localsend_respond_incoming") {
        return false;
    }
    let decision = if accept {
        OfferDecision::Accept { file_ids }
    } else {
        OfferDecision::Decline
    };
    SERVICE
        .get()
        .is_some_and(|svc| svc.respond_incoming(&offer_id, decision))
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_open_received_folder(caller: WebviewWindow) -> bool {
    if !authorize(
        &caller,
        CallerPolicy::Main,
        "localsend_open_received_folder",
    ) {
        return false;
    }
    let svc = service(caller.app_handle());
    let dir = svc.config().save_dir;
    let _ = std::fs::create_dir_all(&dir);
    open_path_in_os(&dir)
}

#[tauri::command]
#[specta::specta]
pub(crate) fn localsend_open_received_file(caller: WebviewWindow, path: String) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "localsend_open_received_file") {
        return false;
    }
    let target = PathBuf::from(path);
    if !target.is_file() {
        return false;
    }
    open_path_in_os(&target)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_pick_files(caller: WebviewWindow) -> Vec<LocalSendPickedFileView> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_pick_files") {
        return Vec::new();
    }
    #[cfg(not(target_os = "linux"))]
    {
        let files = rfd::AsyncFileDialog::new().pick_files().await;
        files
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| {
                let path = f.path().to_path_buf();
                let meta = std::fs::metadata(&path).ok()?;
                if !meta.is_file() {
                    return None;
                }
                let name = path.file_name()?.to_str()?.to_owned();
                let mime = zephium_localsend::protocol::guess_mime_type(&name).to_owned();
                Some(LocalSendPickedFileView {
                    path: path.display().to_string(),
                    name,
                    size: meta.len() as f64,
                    mime,
                })
            })
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        Vec::new()
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn localsend_pick_save_dir(caller: WebviewWindow) -> Option<String> {
    if !authorize(&caller, CallerPolicy::Main, "localsend_pick_save_dir") {
        return None;
    }
    #[cfg(not(target_os = "linux"))]
    {
        rfd::AsyncFileDialog::new()
            .pick_folder()
            .await
            .map(|d| d.path().display().to_string())
    }
    #[cfg(target_os = "linux")]
    {
        None
    }
}

fn open_path_in_os(path: &std::path::Path) -> bool {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer.exe")
            .arg(path)
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn().is_ok()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        false
    }
}
