//! Embedded LocalSend Protocol v2.2 HTTPS receive server (Phone -> Laptop).
//!
//! Streams incoming file uploads directly to `tokio::fs::File` in fixed chunks
//! with optional SHA-256 verification and strict filename sanitization.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytes::Bytes;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio_rustls::TlsAcceptor;

use crate::client::{TransferDirection, TransferProgress};
use crate::protocol::{
    hex_lower, normalize_fingerprint, sanitize_filename, unique_destination_path, FileMetadata,
    InfoDto, LocalSendError, PeerInfo, PrepareUploadRequest, PrepareUploadResponse, RegisterDto,
};
use crate::tls::{build_server_config, DeviceIdentity};

const MAX_JSON_BODY_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug)]
pub struct IncomingOffer {
    pub offer_id: String,
    pub sender_alias: String,
    pub sender_model: Option<String>,
    pub sender_ip: String,
    pub files: Vec<FileMetadata>,
    pub total_bytes: u64,
    pub is_text_only: bool,
    pub text_preview: Option<String>,
}

#[derive(Clone, Debug)]
pub enum OfferDecision {
    Accept { file_ids: Option<Vec<String>> },
    Decline,
}

#[derive(Clone, Debug)]
pub struct ReceivedItem {
    pub id: String,
    pub sender_alias: String,
    pub file_name: String,
    pub file_type: String,
    pub size: u64,
    pub saved_path: Option<PathBuf>,
    pub text_content: Option<String>,
    pub received_at_ms: u64,
}

#[derive(Clone)]
pub struct ServerCallbacks {
    pub on_peer: Arc<dyn Fn(PeerInfo) + Send + Sync>,
    pub on_offer: Arc<dyn Fn(IncomingOffer) + Send + Sync>,
    pub on_progress: Arc<dyn Fn(TransferProgress) + Send + Sync>,
    pub on_received: Arc<dyn Fn(ReceivedItem) + Send + Sync>,
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

#[derive(Clone, Debug)]
pub struct ServerSettings {
    pub alias: String,
    pub device_model: String,
    pub save_dir: PathBuf,
    pub pin: Option<String>,
    pub quick_save: bool,
}

struct ActiveSession {
    session_id: String,
    peer_ip: String,
    sender_alias: String,
    files: HashMap<String, (FileMetadata, String)>,
    completed_count: u32,
    total_files: u32,
    cancelled: bool,
}

pub struct ServerShared {
    pub identity: DeviceIdentity,
    pub port: u16,
    pub settings: Mutex<ServerSettings>,
    pending_offers: Mutex<HashMap<String, oneshot::Sender<OfferDecision>>>,
    active_session: Mutex<Option<ActiveSession>>,
    pub callbacks: ServerCallbacks,
}

impl ServerShared {
    pub fn respond_offer(&self, offer_id: &str, decision: OfferDecision) -> bool {
        let sender = {
            let mut map = self
                .pending_offers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.remove(offer_id)
        };
        if let Some(tx) = sender {
            tx.send(decision).is_ok()
        } else {
            false
        }
    }

    pub fn info_dto(&self) -> InfoDto {
        let settings = self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        InfoDto {
            alias: settings.alias.clone(),
            version: crate::protocol::PROTOCOL_VERSION.to_owned(),
            device_model: Some(settings.device_model.clone()),
            device_type: crate::protocol::DeviceType::Desktop,
            fingerprint: self.identity.fingerprint.clone(),
            download: false,
        }
    }
}

pub struct RunningServer {
    pub port: u16,
    pub shared: Arc<ServerShared>,
    pub handle: tokio::task::JoinHandle<()>,
}

/// Binds the embedded LocalSend v2.1 HTTPS server on `preferred_port` (falling
/// back to an OS-assigned port if `preferred_port` is occupied).
pub async fn start_https_server(
    identity: DeviceIdentity,
    preferred_port: u16,
    bind_loopback_only: bool,
    settings: ServerSettings,
    callbacks: ServerCallbacks,
    mut shutdown: watch::Receiver<bool>,
) -> Result<RunningServer, LocalSendError> {
    let bind_ip = if bind_loopback_only {
        "127.0.0.1"
    } else {
        "0.0.0.0"
    };
    let listener = match TcpListener::bind((bind_ip, preferred_port)).await {
        Ok(l) => l,
        Err(_) if preferred_port != 0 => TcpListener::bind((bind_ip, 0))
            .await
            .map_err(|e| LocalSendError::Network(format!("TCP bind failed: {e}")))?,
        Err(e) => return Err(LocalSendError::Network(format!("TCP bind failed: {e}"))),
    };
    let port = listener
        .local_addr()
        .map_err(|e| LocalSendError::Network(e.to_string()))?
        .port();

    let tls_cfg = build_server_config(&identity)?;
    let acceptor = TlsAcceptor::from(tls_cfg);

    let shared = Arc::new(ServerShared {
        identity,
        port,
        settings: Mutex::new(settings),
        pending_offers: Mutex::new(HashMap::new()),
        active_session: Mutex::new(None),
        callbacks,
    });
    let shared_loop = shared.clone();

    let handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    let Ok((tcp, remote_addr)) = accepted else {
                        break;
                    };
                    let acceptor = acceptor.clone();
                    let shared = shared_loop.clone();
                    tokio::spawn(async move {
                        let tls_stream = match acceptor.accept(tcp).await {
                            Ok(stream) => stream,
                            Err(err) => {
                                tracing::debug!(
                                    remote = %remote_addr.ip(),
                                    error = %err,
                                    "localsend incoming TLS handshake failed"
                                );
                                return;
                            }
                        };
                        let peer_cert_fp = tls_stream
                            .get_ref()
                            .1
                            .peer_certificates()
                            .and_then(|certs| certs.first())
                            .map(|der| hex_lower(&Sha256::digest(der.as_ref())));
                        let io = TokioIo::new(tls_stream);
                        let service = service_fn(move |req| {
                            let shared = shared.clone();
                            let peer_cert_fp = peer_cert_fp.clone();
                            async move {
                                Ok::<_, std::convert::Infallible>(
                                    handle_request(req, remote_addr, peer_cert_fp, shared).await,
                                )
                            }
                        });
                        if let Err(err) = hyper::server::conn::http1::Builder::new()
                            .serve_connection(io, service)
                            .await
                        {
                            tracing::debug!(
                                remote = %remote_addr.ip(),
                                error = %err,
                                "localsend HTTP/1.1 connection ended with error"
                            );
                        }
                    });
                }
            }
        }
    });

    Ok(RunningServer {
        port,
        shared,
        handle,
    })
}

async fn handle_request(
    req: Request<Incoming>,
    remote_addr: SocketAddr,
    peer_cert_fp: Option<String>,
    shared: Arc<ServerShared>,
) -> Response<Full<Bytes>> {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or("").to_owned();
    let peer_ip = remote_addr.ip().to_string();

    match (method, path.as_str()) {
        (Method::GET, "/api/localsend/v2/info") | (Method::GET, "/api/localsend/v1/info") => {
            json_response(StatusCode::OK, &shared.info_dto())
        }
        (Method::POST, "/api/localsend/v2/register") => {
            handle_register(req, peer_ip, peer_cert_fp, shared).await
        }
        (Method::POST, "/api/localsend/v2/prepare-upload") => {
            handle_prepare_upload(req, &query, peer_ip, shared).await
        }
        (Method::POST, "/api/localsend/v2/upload") => {
            handle_upload(req, &query, peer_ip, shared).await
        }
        (Method::POST, "/api/localsend/v2/cancel") => handle_cancel(&query, shared),
        _ => empty_response(StatusCode::NOT_FOUND),
    }
}

async fn handle_register(
    req: Request<Incoming>,
    peer_ip: String,
    peer_cert_fp: Option<String>,
    shared: Arc<ServerShared>,
) -> Response<Full<Bytes>> {
    let Ok(body) = read_bounded_body(req.into_body(), MAX_JSON_BODY_BYTES).await else {
        tracing::debug!(remote = %peer_ip, "localsend /register body read failed");
        return empty_response(StatusCode::BAD_REQUEST);
    };
    let dto = match serde_json::from_slice::<RegisterDto>(&body) {
        Ok(dto) => dto,
        Err(err) => {
            tracing::debug!(remote = %peer_ip, error = %err, "localsend /register JSON parse failed");
            return empty_response(StatusCode::BAD_REQUEST);
        }
    };
    let resolved_fp = peer_cert_fp.unwrap_or_else(|| normalize_fingerprint(&dto.fingerprint));
    let own_fp = normalize_fingerprint(&shared.identity.fingerprint);
    if !resolved_fp.is_empty() && resolved_fp != own_fp {
        tracing::info!(
            remote = %peer_ip,
            alias = %dto.alias,
            version = %dto.version,
            port = dto.port,
            "localsend peer registered via HTTP"
        );
        (shared.callbacks.on_peer)(PeerInfo {
            fingerprint: resolved_fp,
            alias: dto.alias,
            version: dto.version,
            device_model: dto.device_model,
            device_type: dto.device_type,
            ip: peer_ip,
            port: dto.port,
            protocol: dto.protocol,
            last_seen_ms: (shared.callbacks.now_ms)(),
        });
    }
    json_response(StatusCode::OK, &shared.info_dto())
}

async fn handle_prepare_upload(
    req: Request<Incoming>,
    query: &str,
    peer_ip: String,
    shared: Arc<ServerShared>,
) -> Response<Full<Bytes>> {
    let params = parse_query(query);
    let (required_pin, quick_save) = {
        let s = shared
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (s.pin.clone(), s.quick_save)
    };
    if let Some(expected_pin) = required_pin.filter(|p| !p.is_empty()) {
        if params.get("pin").map(String::as_str) != Some(expected_pin.as_str()) {
            return empty_response(StatusCode::UNAUTHORIZED);
        }
    }

    {
        let active = shared
            .active_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.as_ref().is_some_and(|s| !s.cancelled) {
            return empty_response(StatusCode::CONFLICT);
        }
    }

    let Ok(body) = read_bounded_body(req.into_body(), MAX_JSON_BODY_BYTES).await else {
        return empty_response(StatusCode::BAD_REQUEST);
    };
    let Ok(prep_req) = serde_json::from_slice::<PrepareUploadRequest>(&body) else {
        return empty_response(StatusCode::BAD_REQUEST);
    };
    if prep_req.files.is_empty() {
        return empty_response(StatusCode::BAD_REQUEST);
    }

    let files_vec: Vec<FileMetadata> = prep_req.files.values().cloned().collect();
    let total_bytes: u64 = files_vec.iter().map(|f| f.size).sum();
    let is_text_only = files_vec
        .iter()
        .all(|f| f.file_type == "text/plain" && f.preview.is_some());
    let text_preview = if is_text_only {
        files_vec.first().and_then(|f| f.preview.clone())
    } else {
        None
    };

    let decision = if quick_save {
        OfferDecision::Accept { file_ids: None }
    } else {
        let offer_id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        {
            let mut map = shared
                .pending_offers
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.insert(offer_id.clone(), tx);
        }
        (shared.callbacks.on_offer)(IncomingOffer {
            offer_id: offer_id.clone(),
            sender_alias: prep_req.info.alias.clone(),
            sender_model: prep_req.info.device_model.clone(),
            sender_ip: peer_ip.clone(),
            files: files_vec.clone(),
            total_bytes,
            is_text_only,
            text_preview,
        });

        match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await {
            Ok(Ok(d)) => d,
            _ => {
                let mut map = shared
                    .pending_offers
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                map.remove(&offer_id);
                OfferDecision::Decline
            }
        }
    };

    let accepted_ids: Vec<String> = match decision {
        OfferDecision::Decline => return empty_response(StatusCode::FORBIDDEN),
        OfferDecision::Accept { file_ids: None } => prep_req.files.keys().cloned().collect(),
        OfferDecision::Accept {
            file_ids: Some(ids),
        } => ids,
    };

    if accepted_ids.is_empty() {
        return empty_response(StatusCode::FORBIDDEN);
    }

    // Inline text-only messages are immediately completed with HTTP 204 per spec §4.1.
    let all_inline_text = accepted_ids.iter().all(|id| {
        prep_req
            .files
            .get(id)
            .is_some_and(|f| f.file_type == "text/plain" && f.preview.is_some())
    });
    if all_inline_text {
        let now = (shared.callbacks.now_ms)();
        for id in &accepted_ids {
            if let Some(meta) = prep_req.files.get(id) {
                (shared.callbacks.on_received)(ReceivedItem {
                    id: uuid::Uuid::new_v4().to_string(),
                    sender_alias: prep_req.info.alias.clone(),
                    file_name: meta.file_name.clone(),
                    file_type: meta.file_type.clone(),
                    size: meta.size,
                    saved_path: None,
                    text_content: meta.preview.clone(),
                    received_at_ms: now,
                });
            }
        }
        return empty_response(StatusCode::NO_CONTENT);
    }

    let session_id = uuid::Uuid::new_v4().to_string();
    let mut response_tokens = BTreeMap::new();
    let mut session_files = HashMap::new();

    for id in accepted_ids {
        if let Some(meta) = prep_req.files.get(&id) {
            let token = uuid::Uuid::new_v4().to_string();
            response_tokens.insert(id.clone(), token.clone());
            session_files.insert(id, (meta.clone(), token));
        }
    }

    let total_files = u32::try_from(session_files.len()).unwrap_or(1);
    {
        let mut active = shared
            .active_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *active = Some(ActiveSession {
            session_id: session_id.clone(),
            peer_ip,
            sender_alias: prep_req.info.alias,
            files: session_files,
            completed_count: 0,
            total_files,
            cancelled: false,
        });
    }

    json_response(
        StatusCode::OK,
        &PrepareUploadResponse {
            session_id,
            files: response_tokens,
        },
    )
}

async fn handle_upload(
    req: Request<Incoming>,
    query: &str,
    peer_ip: String,
    shared: Arc<ServerShared>,
) -> Response<Full<Bytes>> {
    let params = parse_query(query);
    let (Some(session_id), Some(file_id), Some(token)) = (
        params.get("sessionId"),
        params.get("fileId"),
        params.get("token"),
    ) else {
        return empty_response(StatusCode::BAD_REQUEST);
    };

    let (file_meta, sender_alias, file_index, total_files) = {
        let active = shared
            .active_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(session) = active.as_ref() else {
            return empty_response(StatusCode::FORBIDDEN);
        };
        if session.cancelled || session.session_id != *session_id || session.peer_ip != peer_ip {
            return empty_response(StatusCode::FORBIDDEN);
        }
        let Some((meta, expected_token)) = session.files.get(file_id) else {
            return empty_response(StatusCode::FORBIDDEN);
        };
        if expected_token != token {
            return empty_response(StatusCode::FORBIDDEN);
        }
        (
            meta.clone(),
            session.sender_alias.clone(),
            session.completed_count.saturating_add(1),
            session.total_files,
        )
    };

    let Ok(safe_name) = sanitize_filename(&file_meta.file_name) else {
        return empty_response(StatusCode::BAD_REQUEST);
    };

    let save_dir = {
        shared
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .save_dir
            .clone()
    };
    if tokio::fs::create_dir_all(&save_dir).await.is_err() {
        return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
    }

    let final_path = unique_destination_path(&save_dir, &safe_name);
    let part_path = final_path.with_extension(format!(
        "{}.part",
        final_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("bin")
    ));

    let Ok(mut file) = tokio::fs::File::create(&part_path).await else {
        return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
    };

    let mut body = req.into_body();
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut last_emit: u64 = 0;
    let started = Instant::now();

    while let Some(frame_res) = body.frame().await {
        let is_cancelled = shared
            .active_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_none_or(|s| s.cancelled);
        if is_cancelled {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return empty_response(StatusCode::CONFLICT);
        }

        let Ok(frame) = frame_res else {
            drop(file);
            let _ = tokio::fs::remove_file(&part_path).await;
            return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
        };
        if let Ok(data) = frame.into_data() {
            hasher.update(&data);
            if file.write_all(&data).await.is_err() {
                drop(file);
                let _ = tokio::fs::remove_file(&part_path).await;
                return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
            }
            received = received.saturating_add(data.len() as u64);
            if received.saturating_sub(last_emit) >= 128 * 1024 {
                last_emit = received;
                let elapsed = started.elapsed().as_secs_f64().max(0.001);
                let pct = received
                    .saturating_mul(100)
                    .checked_div(file_meta.size)
                    .map_or(100, |v| u8::try_from(v.min(100)).unwrap_or(100));
                (shared.callbacks.on_progress)(TransferProgress {
                    transfer_id: session_id.clone(),
                    direction: TransferDirection::Receive,
                    peer_alias: sender_alias.clone(),
                    file_name: safe_name.clone(),
                    file_index,
                    file_count: total_files,
                    bytes_transferred: received,
                    total_bytes: file_meta.size,
                    bytes_per_sec: (received as f64 / elapsed) as u64,
                    percent: pct,
                });
            }
        }
    }

    if file.flush().await.is_err() || file.sync_all().await.is_err() {
        drop(file);
        let _ = tokio::fs::remove_file(&part_path).await;
        return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
    }
    drop(file);

    if let Some(expected_sha) = &file_meta.sha256 {
        let actual_sha = hex_lower(&hasher.finalize());
        if !actual_sha.eq_ignore_ascii_case(expected_sha) {
            let _ = tokio::fs::remove_file(&part_path).await;
            return empty_response(StatusCode::UNPROCESSABLE_ENTITY);
        }
    }

    if tokio::fs::rename(&part_path, &final_path).await.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
        return empty_response(StatusCode::INTERNAL_SERVER_ERROR);
    }

    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    (shared.callbacks.on_progress)(TransferProgress {
        transfer_id: session_id.clone(),
        direction: TransferDirection::Receive,
        peer_alias: sender_alias.clone(),
        file_name: safe_name.clone(),
        file_index,
        file_count: total_files,
        bytes_transferred: received,
        total_bytes: file_meta.size.max(received),
        bytes_per_sec: (received as f64 / elapsed) as u64,
        percent: 100,
    });

    (shared.callbacks.on_received)(ReceivedItem {
        id: uuid::Uuid::new_v4().to_string(),
        sender_alias,
        file_name: safe_name,
        file_type: file_meta.file_type,
        size: received,
        saved_path: Some(final_path),
        text_content: None,
        received_at_ms: (shared.callbacks.now_ms)(),
    });

    {
        let mut active = shared
            .active_session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(session) = active.as_mut() {
            session.files.remove(file_id);
            session.completed_count = session.completed_count.saturating_add(1);
            if session.files.is_empty() {
                *active = None;
            }
        }
    }

    empty_response(StatusCode::OK)
}

fn handle_cancel(query: &str, shared: Arc<ServerShared>) -> Response<Full<Bytes>> {
    let params = parse_query(query);
    let Some(session_id) = params.get("sessionId") else {
        return empty_response(StatusCode::BAD_REQUEST);
    };
    let mut active = shared
        .active_session
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if active.as_ref().is_some_and(|s| s.session_id == *session_id) {
        if let Some(s) = active.as_mut() {
            s.cancelled = true;
        }
        *active = None;
    }
    empty_response(StatusCode::OK)
}

async fn read_bounded_body(body: Incoming, limit: usize) -> Result<Vec<u8>, ()> {
    let mut out = Vec::new();
    let mut stream = body;
    while let Some(frame_res) = stream.frame().await {
        let frame = frame_res.map_err(|_| ())?;
        if let Ok(data) = frame.into_data() {
            if out.len().saturating_add(data.len()) > limit {
                return Err(());
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out)
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(percent_decode(k), percent_decode(v));
        }
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn json_response<T: serde::Serialize>(status: StatusCode, value: &T) -> Response<Full<Bytes>> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(body)))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

fn empty_response(status: StatusCode) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::new()))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}
