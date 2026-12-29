//! Pure-Rust On-Demand Start Page Media Gallery:
//! - Bing Daily UHD Wallpaper (`www.bing.com`, 6-hour atomic metadata cache, strict `urlbase` guard)
//! - Wallhaven Public SFW Search (`wallhaven.cc`, hardcoded `purity=100` SFW-only)
//! - Curated GitHub Lightweight WebP & Animated GIF collections (`raw.githubusercontent.com` static index)
//! - Bounded `<= 50 MiB` LRU thumbnail cache served via `zephium-media://localhost/startpage/thumb/<key>`
//! - Zero background polling, lazy `OnceLock<reqwest::Client>` (`rustls`, `pool_idle_timeout(30s)`),
//!   per-hop redirect guard, streaming size caps, and magic-byte + `image::Limits` verification.

use std::collections::HashSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tauri::{AppHandle, WebviewWindow};
use url::Url;

use crate::startpage_theme::{
    backgrounds_dir, extract_gif_first_frame_png, sniff_startpage_media, startpage_root,
    store_background_in_dir, valid_plain_filename, validate_image_bytes, StartPageBackgroundResult,
    MAX_GIF_BYTES, MAX_STATIC_IMAGE_BYTES,
};
use crate::{authorize, CallerPolicy};

const GALLERY_INDEX_JSON: &str = include_str!("startpage_gallery_index.json");

/// Hard streaming cap for JSON API responses: 1 MiB.
const MAX_JSON_BYTES: usize = 1024 * 1024;
/// Hard streaming cap for thumbnails: 2 MiB.
const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
/// Maximum thumbnail LRU cache disk budget: 50 MiB.
const MAX_THUMB_CACHE_BYTES: u64 = 50 * 1024 * 1024;
/// Bing Daily metadata cache TTL: 6 hours.
const BING_CACHE_TTL_SECS: u64 = 6 * 60 * 60;
/// Maximum HTTP redirects allowed within strict host allowlist.
const MAX_REDIRECT_HOPS: usize = 3;
/// Hard HTTP request timeout: 12 seconds.
const REQUEST_TIMEOUT_SECS: u64 = 12;

const ALLOWED_FULL_HOSTS: &[&str] = &[
    "www.bing.com",
    "wallhaven.cc",
    "th.wallhaven.cc",
    "w.wallhaven.cc",
    "raw.githubusercontent.com",
];

const ALLOWED_THUMB_HOSTS: &[&str] = &[
    "www.bing.com",
    "th.wallhaven.cc",
    "raw.githubusercontent.com",
];

static GALLERY_HTTP: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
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
    /// `"webp"` or `"gif"`.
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

// ── Internal Index & Cache Structs ──────────────────────────────────────

#[derive(Deserialize)]
struct CuratedIndex {
    #[allow(dead_code)]
    schema_version: u32,
    webp: Vec<CuratedEntry>,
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
}

#[derive(Serialize, Deserialize)]
struct BingCacheFile {
    schema_version: u32,
    fetched_at_unix: u64,
    items: Vec<GalleryMediaItem>,
}

// ── Security Guards ─────────────────────────────────────────────────────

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

fn build_http_client(allow_test_loopback: bool) -> Result<reqwest::Client, String> {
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
    reqwest::Client::builder()
        .user_agent(concat!("Zephium/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .pool_idle_timeout(Duration::from_secs(30))
        .redirect(policy)
        .build()
        .map_err(|e| e.to_string())
}

fn shared_http() -> Result<reqwest::Client, String> {
    GALLERY_HTTP
        .get_or_init(|| build_http_client(false))
        .clone()
}

async fn fetch_bounded(
    client: &reqwest::Client,
    url: Url,
    max_bytes: usize,
    allow_test_loopback: bool,
    thumb_only: bool,
) -> Result<Vec<u8>, String> {
    if !allow_test_loopback {
        let ok = if thumb_only {
            is_allowed_thumb_url(&url)
        } else {
            is_allowed_gallery_url(&url)
        };
        if !ok {
            return Err("gallery URL host refused by security policy".to_owned());
        }
    }
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("network error: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("server returned HTTP {}", resp.status().as_u16()));
    }
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err("RESPONSE_TOO_LARGE".to_owned());
        }
    }
    let mut buf = Vec::with_capacity(8192.min(max_bytes));
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("stream error: {e}"))?
    {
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

// ── Thumbnail LRU Cache (<= 50 MiB) ─────────────────────────────────────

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
        serde_json::from_slice(bytes).map_err(|_| "invalid Bing Daily JSON".to_owned())?;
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
    if search_term.is_empty() && !q.category.is_empty() && q.category != "all" {
        let preset = match q.category.as_str() {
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
        serde_json::from_slice(bytes).map_err(|_| "invalid Wallhaven JSON".to_owned())?;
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
            title: format!("Wallhaven {}", item.id),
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
            schema_version: 1,
            webp: Vec::new(),
            gifs: Vec::new(),
        })
    })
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
    let cache_path = startpage_root(&app).map(|d| d.join("bing-cache.json"));
    let now = now_unix();
    if !force_refresh {
        if let Some(path) = cache_path.as_deref() {
            if let Some(items) = read_bing_cache(path, now) {
                let total = items.len() as u32;
                return Some(GalleryPageView {
                    items,
                    total,
                    page: 1,
                    has_more: false,
                    error: None,
                });
            }
        }
    }
    let client = match shared_http() {
        Ok(c) => c,
        Err(error) => {
            return Some(GalleryPageView {
                items: Vec::new(),
                total: 0,
                page: 1,
                has_more: false,
                error: Some(error),
            });
        }
    };
    let Ok(url) =
        Url::parse("https://www.bing.com/HPImageArchive.aspx?format=js&idx=0&n=8&mkt=en-US")
    else {
        return None;
    };
    match fetch_bounded(&client, url, MAX_JSON_BYTES, false, false).await {
        Ok(bytes) => match parse_bing_response(&bytes) {
            Ok(items) => {
                if let Some(path) = cache_path.as_deref() {
                    if let Ok(encoded) = serde_json::to_vec(&BingCacheFile {
                        schema_version: 1,
                        fetched_at_unix: now,
                        items: items.clone(),
                    }) {
                        let _ = write_atomic(path, &encoded);
                    }
                }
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
        },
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
    let client = match shared_http() {
        Ok(c) => c,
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
    match fetch_bounded(&client, url, MAX_JSON_BYTES, false, false).await {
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

/// Paginate curated GitHub WebP wallpapers or Animated GIFs from the static zero-API-rate-limit index.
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
    let list = if is_gif { &idx.gifs } else { &idx.webp };
    let q = query.query.trim().to_ascii_lowercase();
    let max_per_page = if is_gif { 8 } else { 24 };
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
            if !q.is_empty() && !item.title.to_ascii_lowercase().contains(&q) {
                return false;
            }
            true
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
            resolution: None,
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

/// Download and cache a gallery thumbnail (`<= 2 MiB`) into `%APPDATA%\app.zephium\startpage\thumb-cache\`.
/// If the thumbnail is a GIF, extracts ONLY frame-0 PNG under `image::Limits` so grid cards use 0% animation CPU.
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
    for ext in ["webp", "jpg", "png", "avif"] {
        let candidate = format!("{url_hash}.{ext}");
        if dir.join(&candidate).is_file() {
            return Some(GalleryThumbResult {
                ok: true,
                thumb_key: Some(candidate),
                too_large: false,
            });
        }
    }
    let Ok(client) = shared_http() else {
        return Some(GalleryThumbResult {
            ok: false,
            thumb_key: None,
            too_large: false,
        });
    };
    let bytes = match fetch_bounded(&client, url, MAX_THUMB_BYTES, false, true).await {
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
        let kind = validate_image_bytes(&bytes).ok()?;
        let (store_bytes, ext) = if kind.is_gif() {
            let poster = extract_gif_first_frame_png(&bytes).ok()?;
            (poster, "png")
        } else {
            (bytes, kind.ext())
        };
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
            error: Some("invalid media URL".to_owned()),
        });
    };
    if !is_allowed_gallery_url(&url) {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("media host refused by security policy".to_owned()),
        });
    }
    let Some(dir) = backgrounds_dir(&app) else {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("app data directory unavailable".to_owned()),
        });
    };
    let client = match shared_http() {
        Ok(c) => c,
        Err(error) => {
            return Some(StartPageBackgroundResult {
                ok: false,
                cancelled: false,
                bg_id: None,
                is_gif: false,
                error: Some(error),
            });
        }
    };
    let cap = if expect_gif {
        MAX_GIF_BYTES as usize
    } else {
        MAX_STATIC_IMAGE_BYTES as usize
    };
    let bytes = match fetch_bounded(&client, url, cap, false, false).await {
        Ok(b) => b,
        Err(err) => {
            let msg = if err == "RESPONSE_TOO_LARGE" {
                if expect_gif {
                    "GIF exceeds 25 MiB limit".to_owned()
                } else {
                    "wallpaper exceeds 15 MiB limit".to_owned()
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
    fn host_allowlist_enforces_https_and_rejects_ssrf() {
        assert!(is_allowed_gallery_url(
            &Url::parse("https://www.bing.com/HPImageArchive.aspx").unwrap()
        ));
        assert!(is_allowed_gallery_url(
            &Url::parse("https://w.wallhaven.cc/full/6l/wallhaven-6l7zv6.png").unwrap()
        ));
        assert!(is_allowed_thumb_url(
            &Url::parse("https://th.wallhaven.cc/lg/6l/6l7zv6.jpg").unwrap()
        ));
        assert!(!is_allowed_thumb_url(
            &Url::parse("https://w.wallhaven.cc/full/6l/wallhaven-6l7zv6.png").unwrap()
        ));
        assert!(!is_allowed_gallery_url(
            &Url::parse("http://www.bing.com/th?id=1").unwrap()
        ));
        assert!(!is_allowed_gallery_url(
            &Url::parse("https://127.0.0.1/secret").unwrap()
        ));
        assert!(!is_allowed_gallery_url(
            &Url::parse("https://evil.example.com/a.jpg").unwrap()
        ));
    }

    #[test]
    fn wallhaven_url_always_hardcodes_purity_100_sfw() {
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
    fn curated_index_contains_webp_and_lightweight_gifs() {
        let idx = curated_index();
        assert!(idx.webp.len() >= 40);
        assert!(idx.gifs.len() >= 20);
        assert!(idx
            .gifs
            .iter()
            .all(|g| g.size_bytes.unwrap_or(0) <= MAX_GIF_BYTES));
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
}
