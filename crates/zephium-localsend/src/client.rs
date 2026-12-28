//! LocalSend Protocol v2.2 sender client (Laptop -> Phone / Peer).
//!
//! Uses streaming 64 KiB file chunks directly from `tokio::fs::File` into
//! hyper HTTP/1.1 bodies so large files never buffer in RAM, and presents our
//! self-signed X.509 client certificate (mTLS) with ALPN `http/1.1`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Frame;
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::protocol::{
    guess_mime_type, normalize_fingerprint, FileMetadata, LocalSendError, PeerInfo,
    PrepareUploadRequest, PrepareUploadResponse, ProtocolKind, RegisterDto, STREAM_CHUNK_BYTES,
};
use crate::tls::{build_client_config, DeviceIdentity};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub transfer_id: String,
    pub direction: TransferDirection,
    pub peer_alias: String,
    pub file_name: String,
    pub file_index: u32,
    pub file_count: u32,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub bytes_per_sec: u64,
    pub percent: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferDirection {
    Send,
    Receive,
}

enum PeerStream {
    Plain(TokioIo<TcpStream>),
    Tls(Box<TokioIo<tokio_rustls::client::TlsStream<TcpStream>>>),
}

pub fn is_invalid_http_version_error(err: &LocalSendError) -> bool {
    matches!(err, LocalSendError::Network(msg) if msg.contains("invalid HTTP version"))
}

async fn connect_peer(
    ip: &str,
    port: u16,
    protocol: ProtocolKind,
    identity: &DeviceIdentity,
    expected_fingerprint: Option<String>,
    timeout: Duration,
) -> Result<(PeerStream, Option<String>), LocalSendError> {
    let addr = format!("{ip}:{port}");
    let tcp = tokio::time::timeout(timeout, TcpStream::connect(&addr))
        .await
        .map_err(|_| LocalSendError::Network(format!("connection to {addr} timed out")))?
        .map_err(|e| LocalSendError::Network(format!("failed to connect to {addr}: {e}")))?;
    let _ = tcp.set_nodelay(true);

    match protocol {
        ProtocolKind::Http => Ok((PeerStream::Plain(TokioIo::new(tcp)), None)),
        ProtocolKind::Https => {
            let (cfg, captured_fp) = build_client_config(identity, expected_fingerprint)?;
            let connector = TlsConnector::from(cfg);
            let server_name = ServerName::try_from("localhost")
                .map_err(|e| LocalSendError::Tls(e.to_string()))?;
            let tls = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
                .await
                .map_err(|_| LocalSendError::Tls(format!("TLS handshake to {addr} timed out")))?
                .map_err(|e| LocalSendError::Tls(format!("TLS handshake failed: {e}")))?;
            let peer_fp = captured_fp
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            Ok((PeerStream::Tls(Box::new(TokioIo::new(tls))), peer_fp))
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_json_request(
    ip: &str,
    port: u16,
    protocol: ProtocolKind,
    identity: &DeviceIdentity,
    expected_fingerprint: Option<String>,
    method: Method,
    path_and_query: &str,
    body: Bytes,
    connect_timeout: Duration,
    response_timeout: Option<Duration>,
) -> Result<(StatusCode, Bytes, Option<String>), LocalSendError> {
    let req = Request::builder()
        .method(method)
        .uri(path_and_query)
        .header("host", format!("{ip}:{port}"))
        .header("content-type", "application/json")
        .header("content-length", body.len().to_string())
        .body(Full::new(body))
        .map_err(|e| LocalSendError::Protocol(e.to_string()))?;

    let (stream, peer_cert_fp) = connect_peer(
        ip,
        port,
        protocol,
        identity,
        expected_fingerprint,
        connect_timeout,
    )
    .await?;

    let exchange = async move {
        match stream {
            PeerStream::Plain(io) => {
                let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                let resp = sender
                    .send_request(req)
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?;
                let status = resp.status();
                let bytes = resp
                    .into_body()
                    .collect()
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?
                    .to_bytes();
                Ok((status, bytes, peer_cert_fp))
            }
            PeerStream::Tls(io) => {
                let (mut sender, conn) = hyper::client::conn::http1::handshake(*io)
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?;
                tokio::spawn(async move {
                    let _ = conn.await;
                });
                let resp = sender
                    .send_request(req)
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?;
                let status = resp.status();
                let bytes = resp
                    .into_body()
                    .collect()
                    .await
                    .map_err(|e| LocalSendError::Network(e.to_string()))?
                    .to_bytes();
                Ok((status, bytes, peer_cert_fp))
            }
        }
    };

    if let Some(limit) = response_timeout {
        tokio::time::timeout(limit, exchange)
            .await
            .map_err(|_| LocalSendError::Network(format!("request to {ip}:{port} timed out")))?
    } else {
        exchange.await
    }
}

/// Sends `POST /api/localsend/v2/register` to a peer with explicit timeout
/// (used for multicast replies, subnet fallback probes, and manual IP).
pub async fn register_peer_with_timeout(
    ip: &str,
    port: u16,
    protocol: ProtocolKind,
    identity: &DeviceIdentity,
    local_info: &RegisterDto,
    now_ms: u64,
    timeout: Duration,
) -> Result<PeerInfo, LocalSendError> {
    let payload =
        serde_json::to_vec(local_info).map_err(|e| LocalSendError::Protocol(e.to_string()))?;
    let (status, bytes, peer_cert_fp) = send_json_request(
        ip,
        port,
        protocol,
        identity,
        None,
        Method::POST,
        "/api/localsend/v2/register",
        Bytes::from(payload),
        timeout,
        Some(timeout),
    )
    .await?;

    if !status.is_success() {
        return Err(LocalSendError::Protocol(format!(
            "peer register returned HTTP {}",
            status.as_u16()
        )));
    }
    let info: crate::protocol::InfoDto = serde_json::from_slice(&bytes)
        .map_err(|e| LocalSendError::Protocol(format!("invalid register response: {e}")))?;

    // Per LocalSend v2.1/v2.2 §2 & §3.2, in HTTPS mode the peer's TLS certificate
    // SHA-256 is authoritative; the JSON fingerprint field is ignored.
    let fingerprint = match protocol {
        ProtocolKind::Https => peer_cert_fp
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| normalize_fingerprint(&info.fingerprint)),
        ProtocolKind::Http => normalize_fingerprint(&info.fingerprint),
    };

    Ok(PeerInfo {
        fingerprint,
        alias: info.alias,
        version: info.version,
        device_model: info.device_model,
        device_type: info.device_type,
        ip: ip.to_owned(),
        port,
        protocol,
        last_seen_ms: now_ms,
    })
}

/// Sends `POST /api/localsend/v2/register` with default 5-second timeout.
pub async fn register_peer(
    ip: &str,
    port: u16,
    protocol: ProtocolKind,
    identity: &DeviceIdentity,
    local_info: &RegisterDto,
    now_ms: u64,
) -> Result<PeerInfo, LocalSendError> {
    register_peer_with_timeout(
        ip,
        port,
        protocol,
        identity,
        local_info,
        now_ms,
        DEFAULT_CONNECT_TIMEOUT,
    )
    .await
}

/// Sends plain text or a URL to a peer using LocalSend v2.2 `text/plain` with
/// inline `preview`.
pub async fn send_text(
    peer: &PeerInfo,
    text: &str,
    pin: Option<&str>,
    identity: &DeviceIdentity,
    local_info: &RegisterDto,
) -> Result<(), LocalSendError> {
    let file_id = uuid::Uuid::new_v4().to_string();
    let mut files = BTreeMap::new();
    files.insert(
        file_id.clone(),
        FileMetadata {
            id: file_id.clone(),
            file_name: "message.txt".to_owned(),
            size: text.len() as u64,
            file_type: "text/plain".to_owned(),
            sha256: None,
            preview: Some(text.to_owned()),
        },
    );

    let req_body = PrepareUploadRequest {
        info: local_info.clone(),
        files,
    };
    let path = match pin.filter(|p| !p.is_empty()) {
        Some(p) => format!(
            "/api/localsend/v2/prepare-upload?pin={}",
            url_encode_component(p)
        ),
        None => "/api/localsend/v2/prepare-upload".to_owned(),
    };

    let expected_fp = (peer.protocol == ProtocolKind::Https && !peer.fingerprint.is_empty())
        .then(|| peer.fingerprint.clone());
    let payload =
        serde_json::to_vec(&req_body).map_err(|e| LocalSendError::Protocol(e.to_string()))?;
    let (status, bytes, _) = send_json_request(
        &peer.ip,
        peer.port,
        peer.protocol,
        identity,
        expected_fp.clone(),
        Method::POST,
        &path,
        Bytes::from(payload),
        DEFAULT_CONNECT_TIMEOUT,
        None,
    )
    .await?;

    match status {
        StatusCode::NO_CONTENT => return Ok(()),
        StatusCode::UNAUTHORIZED => return Err(LocalSendError::PinRequired),
        StatusCode::FORBIDDEN => return Err(LocalSendError::Declined),
        StatusCode::CONFLICT => return Err(LocalSendError::Busy),
        StatusCode::TOO_MANY_REQUESTS => return Err(LocalSendError::RateLimited),
        s if !s.is_success() => {
            return Err(LocalSendError::Protocol(format!(
                "prepare-upload failed (HTTP {})",
                s.as_u16()
            )))
        }
        _ => {}
    }

    let prep: PrepareUploadResponse = serde_json::from_slice(&bytes)
        .map_err(|e| LocalSendError::Protocol(format!("invalid prepare-upload response: {e}")))?;

    if let Some(token) = prep.files.get(&file_id) {
        let upload_path = format!(
            "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
            url_encode_component(&prep.session_id),
            url_encode_component(&file_id),
            url_encode_component(token),
        );
        let (up_status, _, _) = send_json_request(
            &peer.ip,
            peer.port,
            peer.protocol,
            identity,
            expected_fp,
            Method::POST,
            &upload_path,
            Bytes::copy_from_slice(text.as_bytes()),
            DEFAULT_CONNECT_TIMEOUT,
            None,
        )
        .await?;
        if !up_status.is_success() {
            return Err(LocalSendError::Protocol(format!(
                "text upload failed (HTTP {})",
                up_status.as_u16()
            )));
        }
    }

    Ok(())
}

/// Streams one or more local files to a LocalSend v2.2 peer with fixed 64 KiB
/// chunks (zero full-file RAM buffering) and live progress callbacks.
#[allow(clippy::too_many_arguments)]
pub async fn send_files<F>(
    transfer_id: String,
    peer: &PeerInfo,
    paths: &[PathBuf],
    pin: Option<&str>,
    identity: &DeviceIdentity,
    local_info: &RegisterDto,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<(), LocalSendError>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    if paths.is_empty() {
        return Ok(());
    }

    let mut files = BTreeMap::new();
    let mut id_to_path: BTreeMap<String, (PathBuf, String, u64)> = BTreeMap::new();

    for path in paths {
        let meta = tokio::fs::metadata(path)
            .await
            .map_err(|e| LocalSendError::Io(e.to_string()))?;
        if !meta.is_file() {
            return Err(LocalSendError::Io(format!(
                "not a regular file: {}",
                path.display()
            )));
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| LocalSendError::InvalidFilename(path.display().to_string()))?
            .to_owned();
        let id = uuid::Uuid::new_v4().to_string();
        let size = meta.len();
        files.insert(
            id.clone(),
            FileMetadata {
                id: id.clone(),
                file_name: file_name.clone(),
                size,
                file_type: guess_mime_type(&file_name).to_owned(),
                sha256: None,
                preview: None,
            },
        );
        id_to_path.insert(id, (path.clone(), file_name, size));
    }

    let req_body = PrepareUploadRequest {
        info: local_info.clone(),
        files,
    };
    let path = match pin.filter(|p| !p.is_empty()) {
        Some(p) => format!(
            "/api/localsend/v2/prepare-upload?pin={}",
            url_encode_component(p)
        ),
        None => "/api/localsend/v2/prepare-upload".to_owned(),
    };
    let expected_fp = (peer.protocol == ProtocolKind::Https && !peer.fingerprint.is_empty())
        .then(|| peer.fingerprint.clone());

    let payload =
        serde_json::to_vec(&req_body).map_err(|e| LocalSendError::Protocol(e.to_string()))?;
    let (status, bytes, _) = send_json_request(
        &peer.ip,
        peer.port,
        peer.protocol,
        identity,
        expected_fp.clone(),
        Method::POST,
        &path,
        Bytes::from(payload),
        DEFAULT_CONNECT_TIMEOUT,
        None,
    )
    .await?;

    match status {
        StatusCode::NO_CONTENT => return Ok(()),
        StatusCode::UNAUTHORIZED => return Err(LocalSendError::PinRequired),
        StatusCode::FORBIDDEN => return Err(LocalSendError::Declined),
        StatusCode::CONFLICT => return Err(LocalSendError::Busy),
        StatusCode::TOO_MANY_REQUESTS => return Err(LocalSendError::RateLimited),
        s if !s.is_success() => {
            return Err(LocalSendError::Protocol(format!(
                "prepare-upload failed (HTTP {})",
                s.as_u16()
            )))
        }
        _ => {}
    }

    let prep: PrepareUploadResponse = serde_json::from_slice(&bytes)
        .map_err(|e| LocalSendError::Protocol(format!("invalid prepare-upload response: {e}")))?;

    let accepted_count = u32::try_from(prep.files.len()).unwrap_or(u32::MAX);
    let progress_cb = Arc::new(on_progress);

    for (idx, (file_id, token)) in prep.files.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            let _ = cancel_session(peer, &prep.session_id, identity, expected_fp.clone()).await;
            return Err(LocalSendError::Cancelled);
        }
        let Some((file_path, file_name, total_bytes)) = id_to_path.get(file_id) else {
            continue;
        };

        let upload_path = format!(
            "/api/localsend/v2/upload?sessionId={}&fileId={}&token={}",
            url_encode_component(&prep.session_id),
            url_encode_component(file_id),
            url_encode_component(token),
        );

        let result = stream_single_file(
            peer,
            identity,
            expected_fp.clone(),
            &upload_path,
            file_path,
            *total_bytes,
            transfer_id.clone(),
            file_name.clone(),
            u32::try_from(idx + 1).unwrap_or(1),
            accepted_count,
            cancel.clone(),
            progress_cb.clone(),
        )
        .await;

        if let Err(err) = result {
            let _ = cancel_session(peer, &prep.session_id, identity, expected_fp).await;
            return Err(err);
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn stream_single_file<F>(
    peer: &PeerInfo,
    identity: &DeviceIdentity,
    expected_fp: Option<String>,
    upload_path: &str,
    file_path: &PathBuf,
    total_bytes: u64,
    transfer_id: String,
    file_name: String,
    file_index: u32,
    file_count: u32,
    cancel: Arc<AtomicBool>,
    on_progress: Arc<F>,
) -> Result<(), LocalSendError>
where
    F: Fn(TransferProgress) + Send + Sync + 'static,
{
    let mut file = tokio::fs::File::open(file_path)
        .await
        .map_err(|e| LocalSendError::Io(e.to_string()))?;

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Frame<Bytes>, std::io::Error>>(4);
    let peer_alias = peer.alias.clone();
    let cancel_reader = cancel.clone();

    let reader_task = tokio::spawn(async move {
        let mut buf = vec![0u8; STREAM_CHUNK_BYTES];
        let mut sent: u64 = 0;
        let mut last_emit: u64 = 0;
        let started = Instant::now();

        loop {
            if cancel_reader.load(Ordering::Acquire) {
                let _ = tx
                    .send(Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "cancelled",
                    )))
                    .await;
                return;
            }
            match file.read(&mut buf).await {
                Ok(0) => {
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    on_progress(TransferProgress {
                        transfer_id,
                        direction: TransferDirection::Send,
                        peer_alias,
                        file_name,
                        file_index,
                        file_count,
                        bytes_transferred: sent,
                        total_bytes,
                        bytes_per_sec: (sent as f64 / elapsed) as u64,
                        percent: 100,
                    });
                    return;
                }
                Ok(n) => {
                    sent = sent.saturating_add(n as u64);
                    let chunk = Bytes::copy_from_slice(&buf[..n]);
                    if tx.send(Ok(Frame::data(chunk))).await.is_err() {
                        return;
                    }
                    if sent.saturating_sub(last_emit) >= 128 * 1024 {
                        last_emit = sent;
                        let elapsed = started.elapsed().as_secs_f64().max(0.001);
                        let pct = sent
                            .saturating_mul(100)
                            .checked_div(total_bytes)
                            .map_or(100, |v| u8::try_from(v.min(100)).unwrap_or(100));
                        on_progress(TransferProgress {
                            transfer_id: transfer_id.clone(),
                            direction: TransferDirection::Send,
                            peer_alias: peer_alias.clone(),
                            file_name: file_name.clone(),
                            file_index,
                            file_count,
                            bytes_transferred: sent,
                            total_bytes,
                            bytes_per_sec: (sent as f64 / elapsed) as u64,
                            percent: pct,
                        });
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(err)).await;
                    return;
                }
            }
        }
    });

    let body_stream = futures_stream_from_mpsc(rx);
    let req = Request::builder()
        .method(Method::POST)
        .uri(upload_path)
        .header("host", format!("{}:{}", peer.ip, peer.port))
        .header("content-type", "application/octet-stream")
        .header("content-length", total_bytes.to_string())
        .body(StreamBody::new(body_stream))
        .map_err(|e| LocalSendError::Protocol(e.to_string()))?;

    let (stream, _) = connect_peer(
        &peer.ip,
        peer.port,
        peer.protocol,
        identity,
        expected_fp,
        DEFAULT_CONNECT_TIMEOUT,
    )
    .await?;
    let status = match stream {
        PeerStream::Plain(io) => {
            let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
                .await
                .map_err(|e| LocalSendError::Network(e.to_string()))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| LocalSendError::Network(e.to_string()))?;
            resp.status()
        }
        PeerStream::Tls(io) => {
            let (mut sender, conn) = hyper::client::conn::http1::handshake(*io)
                .await
                .map_err(|e| LocalSendError::Network(e.to_string()))?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            let resp = sender
                .send_request(req)
                .await
                .map_err(|e| LocalSendError::Network(e.to_string()))?;
            resp.status()
        }
    };

    let _ = reader_task.await;

    if cancel.load(Ordering::Acquire) {
        return Err(LocalSendError::Cancelled);
    }
    if status == StatusCode::UNPROCESSABLE_ENTITY {
        return Err(LocalSendError::ChecksumMismatch);
    }
    if !status.is_success() {
        return Err(LocalSendError::Protocol(format!(
            "file upload failed (HTTP {})",
            status.as_u16()
        )));
    }
    Ok(())
}

async fn cancel_session(
    peer: &PeerInfo,
    session_id: &str,
    identity: &DeviceIdentity,
    expected_fp: Option<String>,
) -> Result<(), LocalSendError> {
    let path = format!(
        "/api/localsend/v2/cancel?sessionId={}",
        url_encode_component(session_id)
    );
    let _ = send_json_request(
        &peer.ip,
        peer.port,
        peer.protocol,
        identity,
        expected_fp,
        Method::POST,
        &path,
        Bytes::new(),
        DEFAULT_CONNECT_TIMEOUT,
        Some(DEFAULT_CONNECT_TIMEOUT),
    )
    .await;
    Ok(())
}

struct MpscStream<T>(tokio::sync::mpsc::Receiver<T>);

fn futures_stream_from_mpsc<T>(rx: tokio::sync::mpsc::Receiver<T>) -> MpscStream<T> {
    MpscStream(rx)
}

impl<T> futures_core::Stream for MpscStream<T> {
    type Item = T;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        self.0.poll_recv(cx)
    }
}

pub fn url_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
