//! Pure-Rust On-Demand Start Page Media Gallery:
//! - Bing Daily UHD Wallpaper (official Bing HTTPS allowlist, IPv4 fallback with identical
//!   redirect & anti-SSRF DNS guards, 6-hour atomic metadata cache, strict `urlbase` guard)
//! - Wallhaven Public SFW Search (`wallhaven.cc`, hardcoded `purity=100` SFW-only, `anime_japan` preset)
//! - Curated GitHub Anime Japan, Catppuccin WebP, Nordic (MIT), & Animated GIF static index
//!   (`raw.githubusercontent.com` pinned to audited commit SHAs, zero bundled third-party media)
//! - Unified Cross-Source Search (`startpage_gallery_search_all`) querying local, curated, Bing,
//!   and Wallhaven SFW in parallel via `tokio::join!` with per-source error isolation
//! - Bounded `<= 50 MiB` LRU thumbnail cache (`spawn_blocking` 640px downscale under `image::Limits`)
//!   served via `zephium-media://localhost/startpage/thumb/<key>`

use std::collections::HashSet;
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::{ImageFormat, ImageReader};
use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tauri::{AppHandle, WebviewWindow};
use url::Url;

use crate::startpage_theme::{
    backgrounds_dir, extract_gif_first_frame_png, sniff_startpage_media, startpage_root,
    store_background_in_dir, strict_image_limits, valid_plain_filename, validate_image_bytes,
    StartPageBackgroundResult, MAX_GIF_BYTES, MAX_STATIC_IMAGE_BYTES,
};
use crate::{authorize, CallerPolicy};

const GALLERY_INDEX_JSON: &str = include_str!("startpage_gallery_index.json");

/// Hard streaming cap for JSON API responses: 1 MiB.
const MAX_JSON_BYTES: usize = 1024 * 1024;
/// Hard streaming cap when fetching a static image to generate a downscaled thumbnail: 8 MiB.
const MAX_THUMB_SOURCE_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap for thumbnails stored on disk in `thumb-cache/`: 2 MiB.
const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
/// Target max width for generated JPEG thumbnails in `thumb-cache/`.
const THUMB_MAX_WIDTH: u32 = 640;
/// Maximum thumbnail LRU cache disk budget: 50 MiB.
const MAX_THUMB_CACHE_BYTES: u64 = 50 * 1024 * 1024;
/// Bing Daily metadata cache TTL: 6 hours.
const BING_CACHE_TTL_SECS: u64 = 6 * 60 * 60;
/// Maximum HTTP redirects allowed within strict host allowlist.
const MAX_REDIRECT_HOPS: usize = 3;
/// Realistic connect timeout (handles Akamai/Bing multi-CNAME DNS resolution): 8 seconds.
const CONNECT_TIMEOUT_SECS: u64 = 8;
/// Hard HTTP request timeout: 15 seconds.
const REQUEST_TIMEOUT_SECS: u64 = 15;

const ALLOWED_FULL_HOSTS: &[&str] = &[
    "www.bing.com",
    "bing.com",
    "cn.bing.com",
    "www2.bing.com",
    "www4.bing.com",
    "th.bing.com",
    "wallhaven.cc",
    "th.wallhaven.cc",
    "w.wallhaven.cc",
    "raw.githubusercontent.com",
];

const ALLOWED_THUMB_HOSTS: &[&str] = &[
    "www.bing.com",
    "bing.com",
    "cn.bing.com",
    "www2.bing.com",
    "www4.bing.com",
    "th.bing.com",
    "th.wallhaven.cc",
    "raw.githubusercontent.com",
];

static GALLERY_HTTP: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
static GALLERY_HTTP_IPV4: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
static CURATED_INDEX: OnceLock<CuratedIndex> = OnceLock::new();

// ── Public IPC Types ────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GalleryMediaItem {
    pub id: String,
    pub title: String,
    pub collection: String,
    pub source: String,
    pub source_url: String,
    pub license: String,
    pub thumb_url: String,
    pub full_url: String,
    pub resolution: Option<String>,
    pub is_gif: bool,
    pub size_bytes: Option<f64>,
    pub copyright: Option<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GalleryPageView {
    pub items: Vec<GalleryMediaItem>,
    pub total: u32,
    pub page: u32,
    pub has_more: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WallhavenQuery {
    pub query: String,
    pub category: String,
    pub sorting: String,
    pub page: u32,
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CuratedQuery {
    /// `"anime_japan"`, `"webp"`, or `"gif"`.
    pub kind: String,
    pub collection: String,
    pub query: String,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GalleryThumbResult {
    pub ok: bool,
    /// Relative key served via `zephium-media://localhost/startpage/thumb/<thumb_key>`.
    pub thumb_key: Option<String>,
    pub too_large: bool,
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnifiedGalleryQuery {
    pub query: String,
    /// `"all"`, `"anime_japan"`, `"webp"`, `"gif"`, `"wallhaven"`, `"bing"`, or `"local"`.
    pub source: String,
    /// Optional Wallhaven category preset (`"all"`, `"anime_japan"`, `"minimal"`, `"dark"`, ...).
    pub wallhaven_category: String,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnifiedWallpaperItem {
    pub id: String,
    pub title: String,
    /// `"local"`, `"anime_japan"`, `"catppuccin"`, `"nordic"`, `"gif"`, `"bing"`, or `"wallhaven"`.
    pub source: String,
    /// `"image"` or `"gif"`.
    pub media_kind: String,
    /// Remote thumbnail URL (to hydrate via `startpage_gallery_cache_thumb`) or empty for local items.
    pub thumb_url: String,
    /// Local background filename served via `zephium-media://localhost/startpage/bg/<local_bg_id>`.
    pub local_bg_id: Option<String>,
    /// Full remote URL for online items, or local `bg_id` for local items.
    pub apply_ref: String,
    pub attribution: String,
    pub source_url: String,
    pub license: String,
    pub size_bytes: Option<f64>,
    pub resolution: Option<String>,
    pub copyright: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnifiedSourceCounts {
    pub all: u32,
    pub local: u32,
    pub anime_japan: u32,
    pub webp: u32,
    pub gif: u32,
    pub bing: u32,
    pub wallhaven: u32,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GallerySourceWarning {
    pub source: String,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UnifiedGalleryPage {
    pub items: Vec<UnifiedWallpaperItem>,
    pub total: u32,
    pub page: u32,
    pub has_more: bool,
    pub source_counts: UnifiedSourceCounts,
    pub source_warnings: Vec<GallerySourceWarning>,
}

// ── Internal Index & Cache Structs ──────────────────────────────────────

#[derive(Deserialize)]
struct CuratedIndex {
    #[allow(dead_code)]
    schema_version: u32,
    #[serde(default)]
    anime_japan: Vec<CuratedEntry>,
    #[serde(default)]
    webp: Vec<CuratedEntry>,
    #[serde(default)]
    gifs: Vec<CuratedEntry>,
}

#[derive(Clone, Deserialize)]
struct CuratedEntry {
    id: String,
    title: String,
    collection: String,
    source: String,
    source_url: String,
    license: String,
    thumb_url: String,
    full_url: String,
    is_gif: bool,
    size_bytes: Option<u64>,
    #[serde(default)]
    resolution: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct BingCacheFile {
    schema_version: u32,
    fetched_at_unix: u64,
    items: Vec<GalleryMediaItem>,
}

// ── Security Guards & Anti-SSRF DNS Resolver ────────────────────────────

fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
        }
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_disallowed_ip(IpAddr::V4(v4)))
        }
    }
}

fn is_allowed_host(url: &Url, allowed: &[&str]) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_disallowed_ip(ip) {
            return false;
        }
    }
    allowed.iter().any(|ok| host.eq_ignore_ascii_case(ok))
}

pub(crate) fn is_allowed_gallery_url(url: &Url) -> bool {
    is_allowed_host(url, ALLOWED_FULL_HOSTS)
}

pub(crate) fn is_allowed_thumb_url(url: &Url) -> bool {
    is_allowed_host(url, ALLOWED_THUMB_HOSTS)
}

/// Strict validation of Bing `urlbase` before constructing `https://www.bing.com{urlbase}_UHD.jpg`.
pub(crate) fn valid_bing_urlbase(urlbase: &str) -> bool {
    if !urlbase.starts_with("/th?id=") || urlbase.len() > 240 {
        return false;
    }
    if urlbase.contains("..") || urlbase.contains('@') || urlbase.contains('\\') {
        return false;
    }
    urlbase.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'/' | b'?' | b'=' | b'&' | b'.' | b'_' | b'-')
    })
}

/// DNS resolver shared identically by both primary and IPv4-fallback `reqwest::Client` instances.
/// Rejects any DNS answer that resolves to loopback, private, link-local, CGNAT, or multicast IPs.
struct GalleryDnsResolver {
    ipv4_only: bool,
}

impl reqwest::dns::Resolve for GalleryDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_owned();
        let ipv4_only = self.ipv4_only;
        Box::pin(async move {
            let addrs = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<SocketAddr>> {
                let resolved: Vec<SocketAddr> = (host.as_str(), 0)
                    .to_socket_addrs()?
                    .filter(|addr| !ipv4_only || addr.is_ipv4())
                    .collect();
                if resolved.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "no usable DNS address",
                    ));
                }
                if resolved.iter().any(|addr| is_disallowed_ip(addr.ip())) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "DNS resolved to disallowed non-public IP",
                    ));
                }
                Ok(resolved)
            })
            .await
            .map_err(|_| std::io::Error::other("DNS resolver task failed"))??;
            let iter: reqwest::dns::Addrs = Box::new(addrs.into_iter());
            Ok(iter)
        })
    }
}

fn build_http_client(
    allow_test_loopback: bool,
    ipv4_only: bool,
) -> Result<reqwest::Client, String> {
    let policy = Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("too many redirects");
        }
        let next = attempt.url();
        let allowed = if allow_test_loopback {
            next.host_str() == Some("127.0.0.1")
        } else {
            is_allowed_gallery_url(next)
        };
        if allowed {
            attempt.follow()
        } else {
            attempt.error("redirect host disallowed")
        }
    });
    let mut builder = reqwest::Client::builder()
        .user_agent(concat!("Zephium/", env!("CARGO_PKG_VERSION")))
        .https_only(!allow_test_loopback)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .pool_idle_timeout(Duration::from_secs(30))
        .redirect(policy);
    if !allow_test_loopback {
        builder = builder.dns_resolver(Arc::new(GalleryDnsResolver { ipv4_only }));
    }
    if ipv4_only {
        builder = builder.local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    }
    builder.build().map_err(|e| e.to_string())
}

fn shared_http() -> Result<reqwest::Client, String> {
    GALLERY_HTTP
        .get_or_init(|| build_http_client(false, false))
        .clone()
}

fn shared_http_ipv4() -> Result<reqwest::Client, String> {
    GALLERY_HTTP_IPV4
        .get_or_init(|| build_http_client(false, true))
        .clone()
}

fn friendly_network_error(source_tag: &str) -> String {
    match source_tag {
        "bing" => {
            "Couldn't reach Bing Daily right now. Check your connection or try again.".to_owned()
        }
        "wallhaven" => {
            "Couldn't reach Wallhaven right now. Check your connection or try again.".to_owned()
        }
        _ => {
            "Couldn't download wallpaper right now. Check your connection or try again.".to_owned()
        }
    }
}

async fn send_once(
    client: &reqwest::Client,
    url: &Url,
    accept_json: bool,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut req = client.get(url.clone());
    if accept_json {
        req = req.header(reqwest::header::ACCEPT, "application/json");
    }
    req.send().await
}

async fn fetch_bounded(
    url: Url,
    max_bytes: usize,
    allow_test_loopback: bool,
    thumb_only: bool,
    accept_json: bool,
    source_tag: &str,
) -> Result<Vec<u8>, String> {
    if !allow_test_loopback {
        let ok = if thumb_only {
            is_allowed_thumb_url(&url)
        } else {
            is_allowed_gallery_url(&url)
        };
        if !ok {
            return Err("Gallery URL host refused by security policy.".to_owned());
        }
    }
    let primary = if allow_test_loopback {
        build_http_client(true, false)?
    } else {
        shared_http().map_err(|_| friendly_network_error(source_tag))?
    };

    let mut resp = match send_once(&primary, &url, accept_json).await {
        Ok(r) => r,
        Err(first_err)
            if !allow_test_loopback
                && (first_err.is_connect() || first_err.is_timeout() || first_err.is_request()) =>
        {
            crate::write_diagnostic(format_args!(
                "startpage-gallery source={source_tag} primary_failed={first_err}; retrying_ipv4"
            ));
            let ipv4 = shared_http_ipv4().map_err(|_| friendly_network_error(source_tag))?;
            match send_once(&ipv4, &url, accept_json).await {
                Ok(r) => r,
                Err(second_err) => {
                    crate::write_diagnostic(format_args!(
                        "startpage-gallery source={source_tag} ipv4_failed={second_err}"
                    ));
                    return Err(friendly_network_error(source_tag));
                }
            }
        }
        Err(err) => {
            crate::write_diagnostic(format_args!(
                "startpage-gallery source={source_tag} request_failed={err}"
            ));
            return Err(friendly_network_error(source_tag));
        }
    };

    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        crate::write_diagnostic(format_args!(
            "startpage-gallery source={source_tag} http_status={code}"
        ));
        return Err(friendly_network_error(source_tag));
    }
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err("RESPONSE_TOO_LARGE".to_owned());
        }
    }
    let mut buf = Vec::with_capacity(8192.min(max_bytes));
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        crate::write_diagnostic(format_args!(
            "startpage-gallery source={source_tag} stream_failed={e}"
        ));
        friendly_network_error(source_tag)
    })? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err("RESPONSE_TOO_LARGE".to_owned());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(path);
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    }
    Ok(())
}

// ── Thumbnail LRU Cache (<= 50 MiB, spawn_blocking 640px downscale) ─────

fn thumb_cache_dir(app: &AppHandle) -> Option<PathBuf> {
    startpage_root(app).map(|d| d.join("thumb-cache"))
}

fn prune_thumb_cache(dir: &Path, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let stamp = meta
            .accessed()
            .or_else(|_| meta.modified())
            .unwrap_or(UNIX_EPOCH);
        let len = meta.len();
        total = total.saturating_add(len);
        files.push((stamp, len, entry.path()));
    }
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(stamp, _, _)| *stamp);
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Downscale a validated static image to `<= THUMB_MAX_WIDTH`px JPEG under `strict_image_limits()`.
/// Must only be invoked inside `tokio::task::spawn_blocking`.
fn prepare_thumb_bytes(bytes: Vec<u8>) -> Option<(Vec<u8>, &'static str)> {
    let kind = validate_image_bytes(&bytes).ok()?;
    if kind.is_gif() {
        let poster = extract_gif_first_frame_png(&bytes).ok()?;
        return (poster.len() <= MAX_THUMB_BYTES).then_some((poster, "png"));
    }
    let fmt = match kind {
        crate::startpage_theme::StartPageMediaKind::Png => Some(ImageFormat::Png),
        crate::startpage_theme::StartPageMediaKind::Jpeg => Some(ImageFormat::Jpeg),
        crate::startpage_theme::StartPageMediaKind::Webp => Some(ImageFormat::WebP),
        _ => None,
    };
    if let Some(fmt) = fmt {
        let mut dim_reader = ImageReader::with_format(Cursor::new(&bytes), fmt);
        dim_reader.limits(strict_image_limits());
        if let Ok((w, h)) = dim_reader.into_dimensions() {
            if w > THUMB_MAX_WIDTH || bytes.len() > MAX_THUMB_BYTES {
                let mut dec_reader = ImageReader::with_format(Cursor::new(&bytes), fmt);
                dec_reader.limits(strict_image_limits());
                let decoded = dec_reader.decode().ok()?;
                let target_w = w.clamp(1, THUMB_MAX_WIDTH);
                let target_h = ((u64::from(h) * u64::from(target_w)).div_ceil(u64::from(w.max(1))))
                    .clamp(1, u64::from(THUMB_MAX_WIDTH)) as u32;
                let resized =
                    decoded.resize_exact(target_w, target_h, image::imageops::FilterType::Triangle);
                let mut out = Vec::new();
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
                    .encode_image(&resized.to_rgb8())
                    .ok()?;
                return (out.len() <= MAX_THUMB_BYTES).then_some((out, "jpg"));
            }
        }
    }
    (bytes.len() <= MAX_THUMB_BYTES).then_some((bytes, kind.ext()))
}

/// Serve `startpage/thumb/<key>` from `%APPDATA%\app.zephium\startpage\thumb-cache\`.
pub(crate) fn serve_thumb(app: &AppHandle, key: &str) -> Option<(Vec<u8>, &'static str)> {
    if !valid_plain_filename(key) {
        return None;
    }
    let dir = thumb_cache_dir(app)?;
    let path = dir.join(key);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_THUMB_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let kind = sniff_startpage_media(&bytes)?;
    Some((bytes, kind.mime()))
}

// ── Bing Daily UHD Parser & 6h Atomic Cache ─────────────────────────────

#[derive(Deserialize)]
struct BingApiResponse {
    images: Option<Vec<BingApiImage>>,
}

#[derive(Deserialize)]
struct BingApiImage {
    startdate: Option<String>,
    urlbase: Option<String>,
    title: Option<String>,
    copyright: Option<String>,
}

fn parse_bing_response(bytes: &[u8]) -> Result<Vec<GalleryMediaItem>, String> {
    let parsed: BingApiResponse =
        serde_json::from_slice(bytes).map_err(|_| "Couldn't read Bing Daily feed.".to_owned())?;
    let mut items = Vec::new();
    for img in parsed.images.unwrap_or_default() {
        let Some(urlbase) = img.urlbase.as_deref() else {
            continue;
        };
        if !valid_bing_urlbase(urlbase) {
            continue;
        }
        let date = img.startdate.unwrap_or_else(|| "daily".to_owned());
        let title = img
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("Bing Daily {date}"));
        items.push(GalleryMediaItem {
            id: format!("bing-{date}"),
            title,
            collection: "bing-daily".into(),
            source: "Bing Daily".into(),
            source_url: "https://www.bing.com".into(),
            license: "Bing Daily Wallpaper".into(),
            thumb_url: format!("https://www.bing.com{urlbase}_800x480.jpg"),
            full_url: format!("https://www.bing.com{urlbase}_UHD.jpg"),
            resolution: Some("UHD".into()),
            is_gif: false,
            size_bytes: None,
            copyright: img.copyright,
        });
    }
    Ok(items)
}

fn read_bing_cache(path: &Path, now: u64) -> Option<Vec<GalleryMediaItem>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_JSON_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    let parsed: BingCacheFile = serde_json::from_slice(&bytes).ok()?;
    if parsed.schema_version == 1
        && now.saturating_sub(parsed.fetched_at_unix) < BING_CACHE_TTL_SECS
    {
        Some(parsed.items)
    } else {
        None
    }
}

async fn load_bing_items(
    app: &AppHandle,
    force_refresh: bool,
) -> Result<Vec<GalleryMediaItem>, String> {
    let cache_path = startpage_root(app).map(|d| d.join("bing-cache.json"));
    let now = now_unix();
    if !force_refresh {
        if let Some(path) = cache_path.as_deref() {
            if let Some(items) = read_bing_cache(path, now) {
                return Ok(items);
            }
        }
    }
    let url = Url::parse("https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=8&mkt=en-US")
        .map_err(|_| friendly_network_error("bing"))?;
    let bytes = fetch_bounded(url, MAX_JSON_BYTES, false, false, true, "bing").await?;
    let items = parse_bing_response(&bytes)?;
    if let Some(path) = cache_path.as_deref() {
        if let Ok(encoded) = serde_json::to_vec(&BingCacheFile {
            schema_version: 1,
            fetched_at_unix: now,
            items: items.clone(),
        }) {
            let _ = write_atomic(path, &encoded);
        }
    }
    Ok(items)
}

// ── Wallhaven SFW-Only Parser ───────────────────────────────────────────

#[derive(Deserialize)]
struct WallhavenApiResponse {
    data: Option<Vec<WallhavenApiItem>>,
    meta: Option<WallhavenApiMeta>,
}

#[derive(Deserialize)]
struct WallhavenApiMeta {
    current_page: Option<u32>,
    last_page: Option<u32>,
    total: Option<u32>,
}

#[derive(Deserialize)]
struct WallhavenApiItem {
    id: String,
    url: Option<String>,
    purity: Option<String>,
    category: Option<String>,
    resolution: Option<String>,
    file_size: Option<u64>,
    path: String,
    thumbs: WallhavenApiThumbs,
}

#[derive(Deserialize)]
struct WallhavenApiThumbs {
    large: Option<String>,
    small: Option<String>,
}

fn build_wallhaven_url(base: &str, q: &WallhavenQuery) -> Result<Url, String> {
    let mut url = Url::parse(base).map_err(|_| "invalid Wallhaven base URL".to_owned())?;
    let sorting = match q.sorting.as_str() {
        "favorites" => "favorites",
        "views" => "views",
        _ => "toplist",
    };
    let mut search_term = q.query.trim().chars().take(64).collect::<String>();
    let categories_mask = match q.category.as_str() {
        "anime_japan" | "anime" => Some("010"),
        _ => None,
    };
    if search_term.is_empty() && !q.category.is_empty() && q.category != "all" {
        let preset = match q.category.as_str() {
            "anime_japan" => "japan scenery",
            "minimal" => "minimalism",
            "dark" => "dark",
            "nature" => "nature landscape",
            "scifi" => "sci-fi space",
            "anime" => "anime scenery",
            "pixel" => "pixel art",
            "architecture" => "architecture",
            _ => "",
        };
        search_term = preset.to_owned();
    }
    let page = q.page.clamp(1, 50);
    {
        let mut pairs = url.query_pairs_mut();
        // Hardcoded SFW-only (`purity=100`): non-overridable from frontend.
        pairs.append_pair("purity", "100");
        if let Some(mask) = categories_mask {
            pairs.append_pair("categories", mask);
        }
        pairs.append_pair("sorting", sorting);
        pairs.append_pair("atleast", "1920x1080");
        pairs.append_pair("ratios", "16x9,16x10,21x9");
        pairs.append_pair("page", &page.to_string());
        if !search_term.is_empty() {
            pairs.append_pair("q", &search_term);
        }
    }
    Ok(url)
}

fn parse_wallhaven_response(bytes: &[u8], page: u32) -> Result<GalleryPageView, String> {
    let parsed: WallhavenApiResponse =
        serde_json::from_slice(bytes).map_err(|_| "Couldn't read Wallhaven results.".to_owned())?;
    let mut items = Vec::new();
    for item in parsed.data.unwrap_or_default() {
        // Double-check SFW purity on the response payload as defense in depth.
        if item.purity.as_deref() != Some("sfw") {
            continue;
        }
        let thumb = item
            .thumbs
            .large
            .or(item.thumbs.small)
            .unwrap_or_else(|| item.path.clone());
        let Ok(full_u) = Url::parse(&item.path) else {
            continue;
        };
        let Ok(thumb_u) = Url::parse(&thumb) else {
            continue;
        };
        if !is_allowed_gallery_url(&full_u) || !is_allowed_thumb_url(&thumb_u) {
            continue;
        }
        items.push(GalleryMediaItem {
            id: format!("wh-{}", item.id),
            title: format!("Wallhaven {}", item.id.to_ascii_uppercase()),
            collection: item.category.unwrap_or_else(|| "general".into()),
            source: "Wallhaven SFW".into(),
            source_url: item.url.unwrap_or_else(|| "https://wallhaven.cc".into()),
            license: "Wallhaven Public".into(),
            thumb_url: thumb,
            full_url: item.path,
            resolution: item.resolution,
            is_gif: false,
            size_bytes: item.file_size.map(|s| s as f64),
            copyright: None,
        });
    }
    let meta = parsed.meta;
    let current = meta.as_ref().and_then(|m| m.current_page).unwrap_or(page);
    let last = meta.as_ref().and_then(|m| m.last_page).unwrap_or(current);
    let total = meta
        .as_ref()
        .and_then(|m| m.total)
        .unwrap_or(items.len() as u32);
    Ok(GalleryPageView {
        items,
        total,
        page: current,
        has_more: current < last,
        error: None,
    })
}

fn curated_index() -> &'static CuratedIndex {
    CURATED_INDEX.get_or_init(|| {
        serde_json::from_str(GALLERY_INDEX_JSON).unwrap_or(CuratedIndex {
            schema_version: 2,
            anime_japan: Vec::new(),
            webp: Vec::new(),
            gifs: Vec::new(),
        })
    })
}

fn matches_tokens(tokens: &[String], haystacks: &[&str]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    tokens.iter().all(|tok| {
        haystacks
            .iter()
            .any(|h| h.to_ascii_lowercase().contains(tok.as_str()))
    })
}

fn entry_matches(entry: &CuratedEntry, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    tokens.iter().all(|tok| {
        entry.title.to_ascii_lowercase().contains(tok.as_str())
            || entry.source.to_ascii_lowercase().contains(tok.as_str())
            || entry.collection.to_ascii_lowercase().contains(tok.as_str())
            || entry
                .tags
                .iter()
                .any(|t| t.to_ascii_lowercase().contains(tok.as_str()))
    })
}

fn curated_to_unified(entry: &CuratedEntry, source_key: &str) -> UnifiedWallpaperItem {
    UnifiedWallpaperItem {
        id: entry.id.clone(),
        title: entry.title.clone(),
        source: source_key.to_owned(),
        media_kind: if entry.is_gif {
            "gif".into()
        } else {
            "image".into()
        },
        thumb_url: entry.thumb_url.clone(),
        local_bg_id: None,
        apply_ref: entry.full_url.clone(),
        attribution: entry.source.clone(),
        source_url: entry.source_url.clone(),
        license: entry.license.clone(),
        size_bytes: entry.size_bytes.map(|s| s as f64),
        resolution: entry.resolution.clone(),
        copyright: None,
    }
}

fn list_local_backgrounds_in_dir(dir: &Path, tokens: &[String]) -> Vec<UnifiedWallpaperItem> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(SystemTime, UnifiedWallpaperItem)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".still.png") || name.ends_with(".tmp") || !valid_plain_filename(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.len() > MAX_GIF_BYTES {
            continue;
        }
        let is_gif = name.to_ascii_lowercase().ends_with(".gif");
        let title = if is_gif {
            "Local Animated GIF".to_owned()
        } else {
            "Local Wallpaper".to_owned()
        };
        if !matches_tokens(
            tokens,
            &[&title, &name, "local", if is_gif { "gif" } else { "image" }],
        ) {
            continue;
        }
        let stamp = meta.modified().unwrap_or(UNIX_EPOCH);
        found.push((
            stamp,
            UnifiedWallpaperItem {
                id: format!("local-{name}"),
                title,
                source: "local".into(),
                media_kind: if is_gif { "gif".into() } else { "image".into() },
                thumb_url: String::new(),
                local_bg_id: Some(name.clone()),
                apply_ref: name,
                attribution: "Local Upload".into(),
                source_url: String::new(),
                license: "Local".into(),
                size_bytes: Some(meta.len() as f64),
                resolution: None,
                copyright: None,
            },
        ));
    }
    found.sort_by_key(|b| std::cmp::Reverse(b.0));
    found.into_iter().map(|(_, item)| item).collect()
}

// ── Tauri Specta IPC Commands ───────────────────────────────────────────

/// Fetch the last 8 days of Bing Daily UHD wallpapers (6-hour atomic local cache).
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_gallery_bing(
    caller: WebviewWindow,
    app: AppHandle,
    force_refresh: bool,
) -> Option<GalleryPageView> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_bing") {
        return None;
    }
    match load_bing_items(&app, force_refresh).await {
        Ok(items) => {
            let total = items.len() as u32;
            Some(GalleryPageView {
                items,
                total,
                page: 1,
                has_more: false,
                error: None,
            })
        }
        Err(error) => Some(GalleryPageView {
            items: Vec::new(),
            total: 0,
            page: 1,
            has_more: false,
            error: Some(error),
        }),
    }
}

/// Query Wallhaven Public API strictly locked to SFW (`purity=100`).
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_gallery_wallhaven(
    caller: WebviewWindow,
    query: WallhavenQuery,
) -> Option<GalleryPageView> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_wallhaven") {
        return None;
    }
    let url = match build_wallhaven_url("https://wallhaven.cc/api/v1/search", &query) {
        Ok(u) => u,
        Err(error) => {
            return Some(GalleryPageView {
                items: Vec::new(),
                total: 0,
                page: query.page.max(1),
                has_more: false,
                error: Some(error),
            });
        }
    };
    match fetch_bounded(url, MAX_JSON_BYTES, false, false, true, "wallhaven").await {
        Ok(bytes) => match parse_wallhaven_response(&bytes, query.page.max(1)) {
            Ok(page) => Some(page),
            Err(error) => Some(GalleryPageView {
                items: Vec::new(),
                total: 0,
                page: query.page.max(1),
                has_more: false,
                error: Some(error),
            }),
        },
        Err(error) => Some(GalleryPageView {
            items: Vec::new(),
            total: 0,
            page: query.page.max(1),
            has_more: false,
            error: Some(error),
        }),
    }
}

/// Paginate curated GitHub Anime Japan, WebP wallpapers, or Animated GIFs from the static index.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_gallery_curated(
    caller: WebviewWindow,
    query: CuratedQuery,
) -> Option<GalleryPageView> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_curated") {
        return None;
    }
    let idx = curated_index();
    let is_gif = query.kind == "gif";
    let list = match query.kind.as_str() {
        "anime_japan" => &idx.anime_japan,
        "gif" => &idx.gifs,
        _ => &idx.webp,
    };
    let tokens: Vec<String> = query
        .query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let max_per_page = if is_gif { 12 } else { 24 };
    let per_page = query.page_size.clamp(4, max_per_page) as usize;
    let page_idx = query.page as usize;

    let filtered: Vec<GalleryMediaItem> = list
        .iter()
        .filter(|item| {
            if !query.collection.is_empty()
                && query.collection != "all"
                && item.collection != query.collection
            {
                return false;
            }
            entry_matches(item, &tokens)
        })
        .map(|e| GalleryMediaItem {
            id: e.id.clone(),
            title: e.title.clone(),
            collection: e.collection.clone(),
            source: e.source.clone(),
            source_url: e.source_url.clone(),
            license: e.license.clone(),
            thumb_url: e.thumb_url.clone(),
            full_url: e.full_url.clone(),
            resolution: e.resolution.clone(),
            is_gif: e.is_gif,
            size_bytes: e.size_bytes.map(|s| s as f64),
            copyright: None,
        })
        .collect();

    let total = filtered.len() as u32;
    let start = page_idx.saturating_mul(per_page);
    let items: Vec<GalleryMediaItem> = filtered.into_iter().skip(start).take(per_page).collect();
    let has_more = (start + items.len()) < total as usize;

    Some(GalleryPageView {
        items,
        total,
        page: query.page,
        has_more,
        error: None,
    })
}

/// Unified cross-source wallpaper search across Local, Anime Japan, Catppuccin/Nordic WebP,
/// Animated GIFs, Bing Daily, and Wallhaven SFW (`purity=100`).
/// A single failing network source records a warning in `source_warnings` without breaking other results.
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_gallery_search_all(
    caller: WebviewWindow,
    app: AppHandle,
    query: UnifiedGalleryQuery,
) -> Option<UnifiedGalleryPage> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_search_all") {
        return None;
    }
    let trimmed = query.query.trim();
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let source_filter = query.source.as_str();
    let per_page = query.page_size.clamp(6, 36) as usize;
    let page_idx = query.page as usize;

    // 1. Local + Curated static indexes (instant, 0 network)
    let bg_dir = backgrounds_dir(&app);
    let local_items = match bg_dir.as_deref() {
        Some(dir) => list_local_backgrounds_in_dir(dir, &tokens),
        None => Vec::new(),
    };
    let idx = curated_index();
    let anime_items: Vec<UnifiedWallpaperItem> = idx
        .anime_japan
        .iter()
        .filter(|e| entry_matches(e, &tokens))
        .map(|e| curated_to_unified(e, "anime_japan"))
        .collect();
    let webp_items: Vec<UnifiedWallpaperItem> = idx
        .webp
        .iter()
        .filter(|e| entry_matches(e, &tokens))
        .map(|e| {
            let src = if e.collection == "nordic" {
                "nordic"
            } else {
                "catppuccin"
            };
            curated_to_unified(e, src)
        })
        .collect();
    let gif_items: Vec<UnifiedWallpaperItem> = idx
        .gifs
        .iter()
        .filter(|e| entry_matches(e, &tokens))
        .map(|e| curated_to_unified(e, "gif"))
        .collect();

    // 2. Parallel non-blocking network fetches for Bing Daily & Wallhaven SFW
    let want_bing = source_filter == "bing" || (source_filter == "all" && !tokens.is_empty());
    let want_wallhaven =
        source_filter == "wallhaven" || (source_filter == "all" && trimmed.chars().count() >= 2);

    let bing_fut = async {
        if !want_bing {
            // Still read fresh Bing cache for counts/matching without triggering network on non-Bing tabs
            if let Some(path) = startpage_root(&app).map(|d| d.join("bing-cache.json")) {
                if let Some(cached) = read_bing_cache(&path, now_unix()) {
                    return Ok(cached);
                }
            }
            return Ok(Vec::new());
        }
        load_bing_items(&app, false).await
    };

    let wh_fut = async {
        if !want_wallhaven {
            return Ok(GalleryPageView {
                items: Vec::new(),
                total: 0,
                page: 1,
                has_more: false,
                error: None,
            });
        }
        let wh_query = WallhavenQuery {
            query: trimmed.to_owned(),
            category: query.wallhaven_category.clone(),
            sorting: "toplist".to_owned(),
            page: if source_filter == "wallhaven" {
                query.page.saturating_add(1)
            } else {
                1
            },
        };
        let url = build_wallhaven_url("https://wallhaven.cc/api/v1/search", &wh_query)?;
        let bytes = fetch_bounded(url, MAX_JSON_BYTES, false, false, true, "wallhaven").await?;
        parse_wallhaven_response(&bytes, wh_query.page)
    };

    let (bing_res, wh_res) = tokio::join!(bing_fut, wh_fut);

    let mut source_warnings = Vec::new();
    let bing_items: Vec<UnifiedWallpaperItem> = match bing_res {
        Ok(list) => list
            .into_iter()
            .filter(|item| {
                let copy = item.copyright.as_deref().unwrap_or("");
                matches_tokens(&tokens, &[&item.title, copy, "bing", "daily"])
            })
            .map(|item| UnifiedWallpaperItem {
                id: item.id,
                title: item.title,
                source: "bing".into(),
                media_kind: "image".into(),
                thumb_url: item.thumb_url,
                local_bg_id: None,
                apply_ref: item.full_url,
                attribution: item.source,
                source_url: item.source_url,
                license: item.license,
                size_bytes: item.size_bytes,
                resolution: item.resolution,
                copyright: item.copyright,
            })
            .collect(),
        Err(message) => {
            source_warnings.push(GallerySourceWarning {
                source: "bing".into(),
                message,
            });
            Vec::new()
        }
    };

    let (wh_items, wh_has_more, wh_total) = match wh_res {
        Ok(page) => {
            let mapped: Vec<UnifiedWallpaperItem> = page
                .items
                .into_iter()
                .map(|item| UnifiedWallpaperItem {
                    id: item.id,
                    title: item.title,
                    source: "wallhaven".into(),
                    media_kind: "image".into(),
                    thumb_url: item.thumb_url,
                    local_bg_id: None,
                    apply_ref: item.full_url,
                    attribution: item.source,
                    source_url: item.source_url,
                    license: item.license,
                    size_bytes: item.size_bytes,
                    resolution: item.resolution,
                    copyright: None,
                })
                .collect();
            (mapped, page.has_more, page.total)
        }
        Err(message) => {
            source_warnings.push(GallerySourceWarning {
                source: "wallhaven".into(),
                message,
            });
            (Vec::new(), false, 0)
        }
    };

    let source_counts = UnifiedSourceCounts {
        all: (local_items.len()
            + anime_items.len()
            + webp_items.len()
            + gif_items.len()
            + bing_items.len()
            + wh_items.len()) as u32,
        local: local_items.len() as u32,
        anime_japan: anime_items.len() as u32,
        webp: webp_items.len() as u32,
        gif: gif_items.len() as u32,
        bing: bing_items.len() as u32,
        wallhaven: if source_filter == "wallhaven" {
            wh_total
        } else {
            wh_items.len() as u32
        },
    };

    if source_filter == "wallhaven" {
        return Some(UnifiedGalleryPage {
            items: wh_items,
            total: wh_total,
            page: query.page,
            has_more: wh_has_more,
            source_counts,
            source_warnings,
        });
    }

    let combined: Vec<UnifiedWallpaperItem> = match source_filter {
        "local" => local_items,
        "anime_japan" => anime_items,
        "webp" => webp_items,
        "gif" => gif_items,
        "bing" => bing_items,
        _ => {
            let mut merged = Vec::with_capacity(source_counts.all as usize);
            merged.extend(local_items);
            merged.extend(anime_items);
            merged.extend(webp_items);
            merged.extend(gif_items);
            merged.extend(bing_items);
            merged.extend(wh_items);
            merged
        }
    };

    let total = combined.len() as u32;
    let start = page_idx.saturating_mul(per_page);
    let items: Vec<UnifiedWallpaperItem> =
        combined.into_iter().skip(start).take(per_page).collect();
    let has_more = (start + items.len()) < total as usize;

    Some(UnifiedGalleryPage {
        items,
        total,
        page: query.page,
        has_more,
        source_counts,
        source_warnings,
    })
}

/// Download and cache a gallery thumbnail into `%APPDATA%\app.zephium\startpage\thumb-cache\`.
/// Static images larger than 640px are decoded & downscaled inside `tokio::task::spawn_blocking`
/// under `image::Limits`; animated GIFs extract ONLY frame-0 PNG so grid cards use 0% animation CPU.
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_gallery_cache_thumb(
    caller: WebviewWindow,
    app: AppHandle,
    thumb_url: String,
) -> Option<GalleryThumbResult> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_cache_thumb") {
        return None;
    }
    let Ok(url) = Url::parse(&thumb_url) else {
        return Some(GalleryThumbResult {
            ok: false,
            thumb_key: None,
            too_large: false,
        });
    };
    if !is_allowed_thumb_url(&url) {
        return Some(GalleryThumbResult {
            ok: false,
            thumb_key: None,
            too_large: false,
        });
    }
    let Some(dir) = thumb_cache_dir(&app) else {
        return Some(GalleryThumbResult {
            ok: false,
            thumb_key: None,
            too_large: false,
        });
    };
    let url_hash = sha256_hex(thumb_url.as_bytes());
    // Fast-path: check if already cached on disk.
    for ext in ["jpg", "webp", "png", "avif"] {
        let candidate = format!("{url_hash}.{ext}");
        if dir.join(&candidate).is_file() {
            return Some(GalleryThumbResult {
                ok: true,
                thumb_key: Some(candidate),
                too_large: false,
            });
        }
    }
    let is_gif_url = url.path().to_ascii_lowercase().ends_with(".gif");
    let fetch_cap = if is_gif_url {
        MAX_THUMB_BYTES
    } else {
        MAX_THUMB_SOURCE_BYTES
    };
    let bytes = match fetch_bounded(url, fetch_cap, false, true, false, "thumb").await {
        Ok(b) => b,
        Err(err) => {
            return Some(GalleryThumbResult {
                ok: false,
                thumb_key: None,
                too_large: err == "RESPONSE_TOO_LARGE",
            });
        }
    };
    let outcome = tokio::task::spawn_blocking(move || -> Option<String> {
        let (store_bytes, ext) = prepare_thumb_bytes(bytes)?;
        let key = format!("{url_hash}.{ext}");
        write_atomic(&dir.join(&key), &store_bytes).ok()?;
        prune_thumb_cache(&dir, MAX_THUMB_CACHE_BYTES);
        Some(key)
    })
    .await
    .ok()
    .flatten();

    Some(GalleryThumbResult {
        ok: outcome.is_some(),
        thumb_key: outcome,
        too_large: false,
    })
}

/// Download a full-resolution wallpaper (`<= 15 MiB`) or animated GIF (`<= 25 MiB`) from an allowlisted
/// gallery host, verify magic bytes + `image::Limits`, extract `?still=1` poster if GIF, store in
/// `%APPDATA%\app.zephium\startpage\backgrounds\`, and clean up orphaned backgrounds.
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_gallery_apply(
    caller: WebviewWindow,
    app: AppHandle,
    full_url: String,
    expect_gif: bool,
) -> Option<StartPageBackgroundResult> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_gallery_apply") {
        return None;
    }
    let Ok(url) = Url::parse(&full_url) else {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("Invalid wallpaper URL.".to_owned()),
        });
    };
    if !is_allowed_gallery_url(&url) {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("Wallpaper host refused by security policy.".to_owned()),
        });
    }
    let Some(dir) = backgrounds_dir(&app) else {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("App data directory unavailable.".to_owned()),
        });
    };
    let cap = if expect_gif {
        MAX_GIF_BYTES as usize
    } else {
        MAX_STATIC_IMAGE_BYTES as usize
    };
    let bytes = match fetch_bounded(url, cap, false, false, false, "media").await {
        Ok(b) => b,
        Err(err) => {
            let msg = if err == "RESPONSE_TOO_LARGE" {
                if expect_gif {
                    "GIF exceeds 25 MiB limit.".to_owned()
                } else {
                    "Wallpaper exceeds 15 MiB limit.".to_owned()
                }
            } else {
                err
            };
            return Some(StartPageBackgroundResult {
                ok: false,
                cancelled: false,
                bg_id: None,
                is_gif: false,
                error: Some(msg),
            });
        }
    };
    let outcome =
        tokio::task::spawn_blocking(move || store_background_in_dir(&dir, &bytes, &HashSet::new()))
            .await
            .ok()?;

    Some(match outcome {
        Ok((bg_id, is_gif)) => StartPageBackgroundResult {
            ok: true,
            cancelled: false,
            bg_id: Some(bg_id),
            is_gif,
            error: None,
        },
        Err(error) => StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some(error),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bing_urlbase_rejects_traversal_at_sign_and_invalid_prefix() {
        assert!(valid_bing_urlbase("/th?id=OHR.BoholHills_EN-US7945485029"));
        assert!(!valid_bing_urlbase("/th?id=../../etc/passwd"));
        assert!(!valid_bing_urlbase("/th?id=foo@evil.com"));
        assert!(!valid_bing_urlbase("/th?id=foo bar"));
        assert!(!valid_bing_urlbase("https://evil.com/th?id=1"));
    }

    #[test]
    fn host_allowlist_enforces_https_bing_redirects_and_rejects_ssrf() {
        for ok in [
            "https://www.bing.com/HPImageArchive.aspx",
            "https://bing.com/HPImageArchive.aspx",
            "https://cn.bing.com/HPImageArchive.aspx",
            "https://www4.bing.com/HPImageArchive.aspx",
            "https://th.bing.com/th?id=OHR.Test_UHD.jpg",
            "https://w.wallhaven.cc/full/6l/wallhaven-6l7zv6.png",
        ] {
            assert!(is_allowed_gallery_url(&Url::parse(ok).unwrap()), "{ok}");
        }
        assert!(is_allowed_thumb_url(
            &Url::parse("https://th.bing.com/th?id=OHR.Test_800x480.jpg").unwrap()
        ));
        assert!(is_allowed_thumb_url(
            &Url::parse("https://th.wallhaven.cc/lg/6l/6l7zv6.jpg").unwrap()
        ));
        assert!(!is_allowed_thumb_url(
            &Url::parse("https://w.wallhaven.cc/full/6l/wallhaven-6l7zv6.png").unwrap()
        ));
        for bad in [
            "http://www.bing.com/th?id=1",
            "https://127.0.0.1/secret",
            "https://10.0.0.1/secret",
            "https://evil.example.com/a.jpg",
            "https://user:pass@www.bing.com/th?id=1",
        ] {
            assert!(!is_allowed_gallery_url(&Url::parse(bad).unwrap()), "{bad}");
        }
    }

    #[test]
    fn ipv4_fallback_client_builds_with_same_security_guards() {
        assert!(build_http_client(false, false).is_ok());
        assert!(build_http_client(false, true).is_ok());
    }

    #[test]
    fn wallhaven_url_always_hardcodes_purity_100_and_anime_japan_preset() {
        let q = WallhavenQuery {
            query: "cyberpunk".into(),
            category: "dark".into(),
            sorting: "toplist".into(),
            page: 2,
        };
        let url = build_wallhaven_url("https://wallhaven.cc/api/v1/search", &q).unwrap();
        let s = url.as_str();
        assert!(s.contains("purity=100"));
        assert!(s.contains("atleast=1920x1080"));
        assert!(s.contains("q=cyberpunk"));

        let aj = WallhavenQuery {
            query: String::new(),
            category: "anime_japan".into(),
            sorting: "toplist".into(),
            page: 1,
        };
        let aj_url = build_wallhaven_url("https://wallhaven.cc/api/v1/search", &aj).unwrap();
        let aj_s = aj_url.as_str();
        assert!(aj_s.contains("purity=100"));
        assert!(aj_s.contains("categories=010"));
        assert!(aj_s.contains("atleast=1920x1080"));
        assert!(aj_s.contains("q=japan+scenery"));
    }

    #[test]
    fn parses_bing_and_filters_wallhaven_non_sfw() {
        let bing_json = br#"{"images":[{"startdate":"20261229","urlbase":"/th?id=OHR.Test_1","title":"Test","copyright":"Author"},{"startdate":"20261228","urlbase":"/bad/path","title":"Bad"}]}"#;
        let bing = parse_bing_response(bing_json).unwrap();
        assert_eq!(bing.len(), 1);
        assert_eq!(
            bing[0].full_url,
            "https://www.bing.com/th?id=OHR.Test_1_UHD.jpg"
        );

        let wh_json = br#"{"data":[
            {"id":"aaa","purity":"sfw","category":"general","resolution":"1920x1080","file_size":1234,"path":"https://w.wallhaven.cc/full/aa/wallhaven-aaa.jpg","thumbs":{"large":"https://th.wallhaven.cc/lg/aa/aaa.jpg"}},
            {"id":"bbb","purity":"nsfw","category":"general","resolution":"1920x1080","file_size":1234,"path":"https://w.wallhaven.cc/full/bb/wallhaven-bbb.jpg","thumbs":{"large":"https://th.wallhaven.cc/lg/bb/bbb.jpg"}}
        ],"meta":{"current_page":1,"last_page":3,"total":48}}"#;
        let page = parse_wallhaven_response(wh_json, 1).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "wh-aaa");
        assert!(page.has_more);
    }

    #[test]
    fn curated_index_contains_anime_japan_webp_and_lightweight_gifs() {
        let idx = curated_index();
        assert!(idx.anime_japan.len() >= 60);
        assert!(idx.webp.len() >= 40);
        assert!(idx.gifs.len() >= 20);
        assert!(idx.anime_japan.iter().all(|a| {
            a.full_url.starts_with("https://raw.githubusercontent.com/")
                && a.size_bytes.unwrap_or(0) <= MAX_STATIC_IMAGE_BYTES
                && !a.tags.is_empty()
        }));
        assert!(idx
            .gifs
            .iter()
            .all(|g| g.size_bytes.unwrap_or(0) <= MAX_GIF_BYTES));
    }

    #[test]
    fn prepare_thumb_downscales_large_static_images_to_640px_jpeg() {
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(1920, 1080, image::Rgba([24, 36, 68, 255]))
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let (thumb, ext) = prepare_thumb_bytes(png).unwrap();
        assert_eq!(ext, "jpg");
        let decoded = image::load_from_memory(&thumb).unwrap();
        assert_eq!(decoded.width(), 640);
        assert_eq!(decoded.height(), 360);
    }

    #[test]
    fn thumb_cache_prunes_oldest_files_over_budget() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), vec![1u8; 60]).unwrap();
        std::thread::sleep(Duration::from_millis(15));
        std::fs::write(dir.path().join("b.png"), vec![2u8; 60]).unwrap();
        prune_thumb_cache(dir.path(), 80);
        assert!(!dir.path().join("a.png").exists());
        assert!(dir.path().join("b.png").exists());
    }

    #[test]
    fn friendly_errors_never_leak_raw_urls() {
        for tag in ["bing", "wallhaven", "media"] {
            let msg = friendly_network_error(tag);
            assert!(!msg.contains("http://") && !msg.contains("https://"));
            assert!(!msg.contains("HPImageArchive"));
        }
    }
}
