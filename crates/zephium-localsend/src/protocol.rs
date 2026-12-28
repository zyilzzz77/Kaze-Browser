//! LocalSend Protocol v2.2 wire types and filename security helpers.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize};
use thiserror::Error;

pub const PROTOCOL_VERSION: &str = "2.2";
pub const DEFAULT_PORT: u16 = 53317;
pub const MULTICAST_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 167);
pub const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum LocalSendError {
    #[error("LocalSend service is not running")]
    NotRunning,
    #[error("PIN is required or invalid")]
    PinRequired,
    #[error("transfer was declined by receiver")]
    Declined,
    #[error("receiver is busy with another transfer")]
    Busy,
    #[error("too many requests")]
    RateLimited,
    #[error("transfer cancelled")]
    Cancelled,
    #[error("checksum mismatch during transfer")]
    ChecksumMismatch,
    #[error("invalid or unsafe filename: {0}")]
    InvalidFilename(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("filesystem error: {0}")]
    Io(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceType {
    Mobile,
    Web,
    Headless,
    Server,
    #[default]
    Desktop,
}

impl<'de> Deserialize<'de> for DeviceType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Option::<String>::deserialize(deserializer)?;
        Ok(
            match raw.as_deref().map(str::to_ascii_lowercase).as_deref() {
                Some("mobile") => Self::Mobile,
                Some("web") => Self::Web,
                Some("headless") => Self::Headless,
                Some("server") => Self::Server,
                Some("desktop") | None | Some(_) => Self::Desktop,
            },
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolKind {
    Http,
    #[default]
    Https,
}

impl<'de> Deserialize<'de> for ProtocolKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Option::<String>::deserialize(deserializer)?;
        Ok(
            match raw.as_deref().map(str::to_ascii_lowercase).as_deref() {
                Some("http") => Self::Http,
                Some("https") | None | Some(_) => Self::Https,
            },
        )
    }
}

impl ProtocolKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
}

/// Normalizes a LocalSend device fingerprint to canonical lowercase hex/string
/// so uppercase v2.2 peers and lowercase peers never duplicate in peer maps.
pub fn normalize_fingerprint(fp: &str) -> String {
    fp.trim().to_ascii_lowercase()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnouncementMessage {
    pub alias: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(default)]
    pub device_type: DeviceType,
    pub fingerprint: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: ProtocolKind,
    #[serde(default)]
    pub download: bool,
    #[serde(
        default,
        alias = "announcement",
        skip_serializing_if = "Option::is_none"
    )]
    pub announce: Option<bool>,
}

impl AnnouncementMessage {
    /// Per LocalSend v2.1/v2.2, peers reply unless `announce` is explicitly `false`.
    pub fn should_reply(&self) -> bool {
        self.announce.unwrap_or(true)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisterDto {
    pub alias: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(default)]
    pub device_type: DeviceType,
    #[serde(default)]
    pub fingerprint: String,
    pub port: u16,
    #[serde(default)]
    pub protocol: ProtocolKind,
    #[serde(default)]
    pub download: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InfoDto {
    pub alias: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_model: Option<String>,
    #[serde(default)]
    pub device_type: DeviceType,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub download: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalSendDiagnostics {
    pub multicast_interfaces: Vec<String>,
    pub multicast_error: Option<String>,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub parse_errors: u64,
    pub register_ok: u64,
    pub register_failed: u64,
    pub subnet_scan_hits: u64,
    pub last_discovery_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileMetadata {
    pub id: String,
    pub file_name: String,
    pub size: u64,
    pub file_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadRequest {
    pub info: RegisterDto,
    pub files: BTreeMap<String, FileMetadata>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareUploadResponse {
    pub session_id: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerInfo {
    pub fingerprint: String,
    pub alias: String,
    pub version: String,
    pub device_model: Option<String>,
    pub device_type: DeviceType,
    pub ip: String,
    pub port: u16,
    pub protocol: ProtocolKind,
    pub last_seen_ms: u64,
}

/// Sanitizes an untrusted incoming filename against path traversal, control
/// characters, Windows forbidden characters, and Windows reserved device names.
pub fn sanitize_filename(raw: &str) -> Result<String, LocalSendError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err(LocalSendError::InvalidFilename(raw.to_owned()));
    }

    let mut clean = String::with_capacity(trimmed.len().min(200));
    for ch in trimmed.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            clean.push('_');
        } else {
            clean.push(ch);
        }
        if clean.len() >= 200 {
            break;
        }
    }

    let clean = clean.trim().trim_end_matches(['.', ' ']).to_owned();
    if clean.is_empty() || clean == "." || clean == ".." {
        return Err(LocalSendError::InvalidFilename(raw.to_owned()));
    }

    let stem = clean
        .split('.')
        .next()
        .unwrap_or(&clean)
        .to_ascii_uppercase();
    if is_windows_reserved_name(&stem) {
        return Ok(format!("_{clean}"));
    }

    Ok(clean)
}

fn is_windows_reserved_name(upper_stem: &str) -> bool {
    matches!(
        upper_stem,
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Picks a non-colliding file path in `dir`, appending ` (1)`, ` (2)`, etc.
pub fn unique_destination_path(dir: &Path, safe_name: &str) -> PathBuf {
    let candidate = dir.join(safe_name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(safe_name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(safe_name);
    let ext = path.extension().and_then(|s| s.to_str());

    for n in 1u32..=10_000 {
        let next_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let next = dir.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{}_{}", uuid::Uuid::new_v4(), safe_name))
}

pub fn guess_mime_type(file_name: &str) -> &'static str {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("txt" | "md" | "log" | "csv") => "text/plain",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}

pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
