//! Pure-Rust Start Page customization engine:
//! - 5 curated built-in Start Page themes
//! - 844 MIT-licensed color themes (`startpage_catalog.json`, lazy-loaded via `OnceLock`)
//!   with WCAG 2.1 relative luminance auto-contrast
//! - Secure local Wallpaper & Animated GIF storage (`%APPDATA%\app.zephium\startpage\`)
//!   with magic-byte validation (PNG/JPEG/WebP/AVIF/GIF), `image::Limits` anti-pixel-bomb
//!   frame-0 GIF poster extraction (`?still=1`), and automatic orphan cleanup
//! - Declarative `.ztheme.json` + pure-Rust Chrome/Edge/Brave (`.crx` CRX3 / `.zip`) &
//!   Firefox (`.xpi`) Theme-Only Importer (zero arbitrary JS/HTML/CSS, anti-zip-slip,
//!   64 MiB multi-file zip-bomb cap)

use std::collections::HashSet;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use image::{AnimationDecoder as _, ImageDecoder as _, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tauri::{AppHandle, Manager as _, WebviewWindow};
use tauri_plugin_dialog::DialogExt as _;

use crate::{authorize, CallerPolicy};

/// Max static image upload/download size: 15 MiB.
pub(crate) const MAX_STATIC_IMAGE_BYTES: u64 = 15 * 1024 * 1024;
/// Max animated GIF upload/download size: 25 MiB.
pub(crate) const MAX_GIF_BYTES: u64 = 25 * 1024 * 1024;
/// Max theme pack archive size (`.ztheme.json` / `.zip` / `.crx` / `.xpi`): 30 MiB.
pub(crate) const MAX_PACK_BYTES: u64 = 30 * 1024 * 1024;
/// Max cumulative decompressed bytes across all entries in a ZIP/CRX/XPI archive: 64 MiB.
const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 64 * 1024 * 1024;
/// Max CRX3 protobuf header length: 1 MiB.
const MAX_CRX3_HEADER_BYTES: usize = 1024 * 1024;
/// Max entries permitted in an imported theme archive.
const MAX_ARCHIVE_ENTRIES: usize = 128;
/// Max image width/height for decode safety.
const MAX_DECODE_DIM: u32 = 8192;
/// Max allocation for image decoding (64 MiB) to defeat pixel bombs.
const MAX_DECODE_ALLOC_BYTES: u64 = 64 * 1024 * 1024;

const CATALOG_JSON: &str = include_str!("startpage_catalog.json");

const FORBIDDEN_EXTENSION_KEYS: &[&str] = &[
    "background",
    "content_scripts",
    "permissions",
    "host_permissions",
    "optional_permissions",
    "action",
    "browser_action",
    "page_action",
    "devtools_page",
    "chrome_url_overrides",
    "sandbox",
    "web_accessible_resources",
    "externally_connectable",
    "oauth2",
    "commands",
    "side_panel",
    "omnibox",
    "content_security_policy",
];

const FORBIDDEN_FILE_EXTS: &[&str] = &[
    "js", "mjs", "cjs", "ts", "jsx", "tsx", "html", "htm", "xhtml", "svg", "svgz", "wasm", "exe",
    "dll", "so", "dylib", "ps1", "bat", "cmd", "sh", "vbs", "scr", "msi", "com", "pif", "reg",
    "css",
];

const WINDOWS_RESERVED_NAMES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

// ── Public IPC & Storage Types ──────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StartPageMediaKind {
    Png,
    Jpeg,
    Webp,
    Avif,
    Gif,
}

impl StartPageMediaKind {
    pub(crate) fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Gif => "gif",
        }
    }

    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Avif => "image/avif",
            Self::Gif => "image/gif",
        }
    }

    pub(crate) fn is_gif(self) -> bool {
        matches!(self, Self::Gif)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartPageScrim {
    pub dim_pct: u8,
    pub blur_px: u8,
    pub vignette_pct: u8,
}

impl Default for StartPageScrim {
    fn default() -> Self {
        Self {
            dim_pct: 28,
            blur_px: 0,
            vignette_pct: 25,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartPageThemeView {
    /// Stable ID: built-in (`midnight-clouds`), catalog (`catalog:<id>`), or addon (`addon:<pack_id>`).
    pub id: String,
    pub name: String,
    pub source: String,
    pub author: Option<String>,
    pub description: Option<String>,
    /// `"auto"`, `"day"`, or `"night"`.
    pub scene: String,
    /// `"sky"`, `"weather_sky"`, `"gradient"`, or `"addon_media"`.
    pub background_kind: String,
    /// Hex color stops for `"gradient"` themes (2..=3 validated `#rrggbb` values).
    pub gradient_stops: Vec<String>,
    pub gradient_angle_deg: u16,
    /// Accent color (`#rrggbb`) for preview swatch / subtle tint.
    pub accent_hex: String,
    pub fg_hex: String,
    /// Optional relative addon asset file served via `zephium-media://localhost/startpage/addon/<pack_id>/<asset>`.
    pub addon_pack_id: Option<String>,
    pub addon_asset_file: Option<String>,
    pub addon_asset_is_gif: bool,
    pub scrim: StartPageScrim,
    pub weather_atmosphere: bool,
    pub removable: bool,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogThemeItem {
    pub id: String,
    pub name: String,
    /// `"catppuccin"`, `"tinted"`, or `"iterm2"`.
    pub source: String,
    /// `"dark"` or `"light"` (computed via WCAG 2.1 luminance).
    pub scene: String,
    pub bg_hex: String,
    pub fg_hex: String,
    pub accent_hex: String,
    pub gradient_stops: Vec<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogThemePage {
    pub items: Vec<CatalogThemeItem>,
    pub total: u32,
    pub page: u32,
    pub has_more: bool,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartPageBackgroundResult {
    pub ok: bool,
    pub cancelled: bool,
    pub bg_id: Option<String>,
    pub is_gif: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartPageAddonImportResult {
    pub ok: bool,
    pub cancelled: bool,
    pub theme: Option<StartPageThemeView>,
    pub error: Option<String>,
}

// ── On-Disk Addon Manifest (Strict Declarative JSON) ────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredAddonManifest {
    schema_version: u32,
    id: String,
    name: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
    scene: String,
    background: StoredAddonBackground,
    #[serde(default)]
    scrim: StartPageScrim,
    #[serde(default)]
    accent_hex: Option<String>,
    #[serde(default)]
    fg_hex: Option<String>,
    #[serde(default)]
    weather_atmosphere: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredAddonBackground {
    /// `"gradient"` or `"media"`.
    kind: String,
    #[serde(default)]
    stops: Vec<String>,
    #[serde(default = "default_angle")]
    angle_deg: u16,
    #[serde(default)]
    asset: Option<String>,
    #[serde(default)]
    asset_is_gif: bool,
}

fn default_angle() -> u16 {
    155
}

// ── Strict Security & Validation Helpers ────────────────────────────────

/// Strict `image::Limits` (`<= 8192x8192`, `<= 64 MiB` decode allocation) to defeat pixel bombs.
pub(crate) fn strict_image_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_DIM);
    limits.max_image_height = Some(MAX_DECODE_DIM);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    limits
}

/// Magic-byte sniffing for PNG, JPEG, WebP, AVIF (ISO-BMFF `ftyp`), and GIF.
/// Rejects SVG, HTML, scripts, PDF, and unknown containers.
pub(crate) fn sniff_startpage_media(bytes: &[u8]) -> Option<StartPageMediaKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(StartPageMediaKind::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(StartPageMediaKind::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(StartPageMediaKind::Gif)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(StartPageMediaKind::Webp)
    } else if is_avif_magic(bytes) {
        Some(StartPageMediaKind::Avif)
    } else {
        None
    }
}

fn is_avif_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    if !(16..=1024).contains(&box_size) || box_size > bytes.len() {
        return false;
    }
    let major = &bytes[8..12];
    if major == b"avif" || major == b"avis" {
        return true;
    }
    // Check compatible brands starting at offset 16 (4 bytes each).
    let mut offset = 16;
    while offset + 4 <= box_size {
        let brand = &bytes[offset..offset + 4];
        if brand == b"avif" || brand == b"avis" {
            return true;
        }
        offset += 4;
    }
    false
}

/// Strict `pack_id`: `^[a-z0-9][a-z0-9-]{0,47}$`.
pub(crate) fn valid_pack_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 48
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Strict plain filename without path separators, colon/ADS, trailing dot/space, or Windows device names.
pub(crate) fn valid_plain_filename(name: &str) -> bool {
    if name.is_empty() || name.len() > 80 || name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if matches!(name, "." | "..") {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("");
    if stem.is_empty()
        || WINDOWS_RESERVED_NAMES
            .iter()
            .any(|res| stem.eq_ignore_ascii_case(res))
    {
        return false;
    }
    true
}

fn valid_hex(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let digits = trimmed.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", digits.to_ascii_lowercase()))
}

fn parse_rgb_hex(hex: &str) -> Option<[u8; 3]> {
    let digits = hex.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&digits[0..2], 16).ok()?;
    let g = u8::from_str_radix(&digits[2..4], 16).ok()?;
    let b = u8::from_str_radix(&digits[4..6], 16).ok()?;
    Some([r, g, b])
}

/// WCAG 2.1 relative luminance in `[0.0, 1.0]`.
pub(crate) fn wcag_luminance(rgb: [u8; 3]) -> f64 {
    let chan = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * chan(rgb[0]) + 0.7152 * chan(rgb[1]) + 0.0722 * chan(rgb[2])
}

fn scene_from_bg(bg_hex: &str) -> &'static str {
    match parse_rgb_hex(bg_hex) {
        Some(rgb) if wcag_luminance(rgb) >= 0.42 => "day",
        _ => "night",
    }
}

fn mix_hex(a: [u8; 3], b: [u8; 3], t: f64) -> String {
    let ch = |x: u8, y: u8| -> u8 {
        ((f64::from(x) * (1.0 - t) + f64::from(y) * t)
            .round()
            .clamp(0.0, 255.0)) as u8
    };
    format!(
        "#{:02x}{:02x}{:02x}",
        ch(a[0], b[0]),
        ch(a[1], b[1]),
        ch(a[2], b[2])
    )
}

fn slugify_pack_id(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 40 {
            break;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "custom-theme".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Extract ONLY frame 0 of an animated GIF under strict `image::Limits` (`<= 8192x8192`, `<= 64 MiB`).
/// Never decodes subsequent frames into memory.
pub(crate) fn extract_gif_first_frame_png(gif_bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(gif_bytes))
        .map_err(|_| "invalid GIF stream".to_owned())?;
    decoder
        .set_limits(strict_image_limits())
        .map_err(|_| "GIF exceeds safe dimensions or memory limits".to_owned())?;
    let mut frames = decoder.into_frames();
    let first = frames
        .next()
        .ok_or_else(|| "GIF contains no frames".to_owned())?
        .map_err(|_| "failed to decode first GIF frame".to_owned())?;
    let rgba = first.into_buffer();
    if rgba.width() > MAX_DECODE_DIM || rgba.height() > MAX_DECODE_DIM {
        return Err("GIF dimensions exceed 8192px limit".to_owned());
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|_| "failed to encode GIF still poster".to_owned())?;
    Ok(out)
}

/// Validate image dimensions for PNG/JPEG/WebP under `strict_image_limits`.
/// AVIF passes ISO-BMFF magic-byte + size cap checks and is decoded natively by WebView2/WebKit.
pub(crate) fn validate_image_bytes(bytes: &[u8]) -> Result<StartPageMediaKind, String> {
    let kind = sniff_startpage_media(bytes)
        .ok_or_else(|| "unsupported image format (use PNG, JPG, WebP, AVIF, or GIF)".to_owned())?;
    let cap = if kind.is_gif() {
        MAX_GIF_BYTES
    } else {
        MAX_STATIC_IMAGE_BYTES
    };
    if bytes.len() as u64 > cap {
        return Err(if kind.is_gif() {
            "GIF exceeds 25 MiB limit".to_owned()
        } else {
            "image exceeds 15 MiB limit".to_owned()
        });
    }
    match kind {
        StartPageMediaKind::Png | StartPageMediaKind::Jpeg | StartPageMediaKind::Webp => {
            let fmt = match kind {
                StartPageMediaKind::Png => ImageFormat::Png,
                StartPageMediaKind::Jpeg => ImageFormat::Jpeg,
                StartPageMediaKind::Webp => ImageFormat::WebP,
                _ => return Ok(kind),
            };
            let mut reader = ImageReader::with_format(Cursor::new(bytes), fmt);
            reader.limits(strict_image_limits());
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| "corrupt or oversized image header".to_owned())?;
            if w == 0 || h == 0 || w > MAX_DECODE_DIM || h > MAX_DECODE_DIM {
                return Err("image dimensions exceed 8192px limit".to_owned());
            }
        }
        StartPageMediaKind::Gif => {
            // Validated during frame-0 decode as well, but check header quickly here.
            let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Gif);
            reader.limits(strict_image_limits());
            let (w, h) = reader
                .into_dimensions()
                .map_err(|_| "corrupt or oversized GIF header".to_owned())?;
            if w == 0 || h == 0 || w > MAX_DECODE_DIM || h > MAX_DECODE_DIM {
                return Err("GIF dimensions exceed 8192px limit".to_owned());
            }
        }
        StartPageMediaKind::Avif => {}
    }
    Ok(kind)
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

fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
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

// ── Storage Paths ───────────────────────────────────────────────────────

pub(crate) fn startpage_root(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("startpage"))
}

pub(crate) fn backgrounds_dir(app: &AppHandle) -> Option<PathBuf> {
    startpage_root(app).map(|d| d.join("backgrounds"))
}

pub(crate) fn addons_dir(app: &AppHandle) -> Option<PathBuf> {
    startpage_root(app).map(|d| d.join("addons"))
}

/// Persist validated wallpaper or GIF bytes into `<app_data_dir>/startpage/backgrounds/`,
/// extract frame-0 poster if GIF, and remove any orphaned previous background/poster files.
pub(crate) fn store_background_in_dir(
    dir: &Path,
    bytes: &[u8],
    keep_bg_ids: &HashSet<String>,
) -> Result<(String, bool), String> {
    let kind = validate_image_bytes(bytes)?;
    std::fs::create_dir_all(dir).map_err(|_| "cannot create backgrounds folder".to_owned())?;
    let digest = sha256_hex(bytes);
    let bg_id = format!("{digest}.{}", kind.ext());
    let dest = dir.join(&bg_id);
    if kind.is_gif() {
        let poster = extract_gif_first_frame_png(bytes)?;
        let poster_path = dir.join(format!("{bg_id}.still.png"));
        write_atomic_bytes(&poster_path, &poster)
            .map_err(|_| "cannot write GIF still poster".to_owned())?;
    }
    write_atomic_bytes(&dest, bytes).map_err(|_| "cannot write background file".to_owned())?;

    let mut active = keep_bg_ids.clone();
    active.insert(bg_id.clone());
    cleanup_orphan_backgrounds(dir, &active);
    Ok((bg_id, kind.is_gif()))
}

/// Remove background and still-poster files not in `keep_bg_ids`.
pub(crate) fn cleanup_orphan_backgrounds(dir: &Path, keep_bg_ids: &HashSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let owner = name.strip_suffix(".still.png").unwrap_or(&name);
        if !keep_bg_ids.contains(owner) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ── Built-in Themes & 844 MIT Catalog ───────────────────────────────────

pub(crate) fn builtin_themes() -> Vec<StartPageThemeView> {
    vec![
        StartPageThemeView {
            id: "midnight-clouds".into(),
            name: "Midnight Clouds".into(),
            source: "builtin".into(),
            author: Some("Zephium".into()),
            description: Some(
                "Default halftone Zephium sky adapting to light and dark mode".into(),
            ),
            scene: "auto".into(),
            background_kind: "sky".into(),
            gradient_stops: vec!["#0a1e36".into(), "#162d4d".into(), "#1a1a1d".into()],
            gradient_angle_deg: 180,
            accent_hex: "#7fb3f5".into(),
            fg_hex: "#f4f4f6".into(),
            addon_pack_id: None,
            addon_asset_file: None,
            addon_asset_is_gif: false,
            scrim: StartPageScrim {
                dim_pct: 0,
                blur_px: 0,
                vignette_pct: 0,
            },
            weather_atmosphere: false,
            removable: false,
        },
        StartPageThemeView {
            id: "dynamic-weather-sky".into(),
            name: "Dynamic Weather Sky".into(),
            source: "builtin".into(),
            author: Some("Zephium".into()),
            description: Some("Live sky atmosphere synced to your local Open-Meteo weather".into()),
            scene: "auto".into(),
            background_kind: "weather_sky".into(),
            gradient_stops: vec!["#0d2442".into(), "#1c3b63".into(), "#1a1a1d".into()],
            gradient_angle_deg: 175,
            accent_hex: "#8fbcf7".into(),
            fg_hex: "#f4f4f6".into(),
            addon_pack_id: None,
            addon_asset_file: None,
            addon_asset_is_gif: false,
            scrim: StartPageScrim {
                dim_pct: 12,
                blur_px: 0,
                vignette_pct: 18,
            },
            weather_atmosphere: true,
            removable: false,
        },
        StartPageThemeView {
            id: "minimal-monochrome".into(),
            name: "Minimal Monochrome".into(),
            source: "builtin".into(),
            author: Some("Zephium".into()),
            description: Some("Quiet neutral canvas with zero visual distraction".into()),
            scene: "night".into(),
            background_kind: "gradient".into(),
            gradient_stops: vec!["#17171a".into(), "#1c1c20".into(), "#222227".into()],
            gradient_angle_deg: 160,
            accent_hex: "#ededf0".into(),
            fg_hex: "#f4f4f6".into(),
            addon_pack_id: None,
            addon_asset_file: None,
            addon_asset_is_gif: false,
            scrim: StartPageScrim {
                dim_pct: 0,
                blur_px: 0,
                vignette_pct: 12,
            },
            weather_atmosphere: false,
            removable: false,
        },
        StartPageThemeView {
            id: "dawn-mist".into(),
            name: "Dawn Mist".into(),
            source: "builtin".into(),
            author: Some("Zephium".into()),
            description: Some("Soft morning horizon in muted slate and warm mist".into()),
            scene: "day".into(),
            background_kind: "gradient".into(),
            gradient_stops: vec!["#dbe4f0".into(), "#e8e3e0".into(), "#f2ece6".into()],
            gradient_angle_deg: 165,
            accent_hex: "#4f6d9a".into(),
            fg_hex: "#1c1c1f".into(),
            addon_pack_id: None,
            addon_asset_file: None,
            addon_asset_is_gif: false,
            scrim: StartPageScrim {
                dim_pct: 0,
                blur_px: 0,
                vignette_pct: 10,
            },
            weather_atmosphere: false,
            removable: false,
        },
        StartPageThemeView {
            id: "deep-space".into(),
            name: "Deep Space".into(),
            source: "builtin".into(),
            author: Some("Zephium".into()),
            description: Some("Deep nocturnal indigo fading into obsidian".into()),
            scene: "night".into(),
            background_kind: "gradient".into(),
            gradient_stops: vec!["#070914".into(), "#11162b".into(), "#1b1c36".into()],
            gradient_angle_deg: 150,
            accent_hex: "#9da8ff".into(),
            fg_hex: "#f0f2ff".into(),
            addon_pack_id: None,
            addon_asset_file: None,
            addon_asset_is_gif: false,
            scrim: StartPageScrim {
                dim_pct: 0,
                blur_px: 0,
                vignette_pct: 25,
            },
            weather_atmosphere: false,
            removable: false,
        },
    ]
}

static CATALOG: OnceLock<Vec<CatalogThemeItem>> = OnceLock::new();

fn load_catalog() -> &'static [CatalogThemeItem] {
    CATALOG.get_or_init(|| {
        let Ok(rows) = serde_json::from_str::<Vec<[String; 8]>>(CATALOG_JSON) else {
            return Vec::new();
        };
        rows.into_iter()
            .filter_map(|[id, name, source, bg, fg, accent, stop2, stop3]| {
                let bg_hex = valid_hex(&bg)?;
                let fg_hex = valid_hex(&fg)?;
                let accent_hex = valid_hex(&accent)?;
                let s2 = valid_hex(&stop2)?;
                let s3 = valid_hex(&stop3)?;
                let scene = if scene_from_bg(&bg_hex) == "day" {
                    "light"
                } else {
                    "dark"
                };
                Some(CatalogThemeItem {
                    id: format!("catalog:{id}"),
                    name,
                    source,
                    scene: scene.to_owned(),
                    bg_hex: bg_hex.clone(),
                    fg_hex,
                    accent_hex,
                    gradient_stops: vec![bg_hex, s2, s3],
                })
            })
            .collect()
    })
}

fn catalog_item_to_view(item: &CatalogThemeItem) -> StartPageThemeView {
    let scene = if item.scene == "light" {
        "day"
    } else {
        "night"
    };
    StartPageThemeView {
        id: item.id.clone(),
        name: item.name.clone(),
        source: item.source.clone(),
        author: Some(match item.source.as_str() {
            "catppuccin" => "Catppuccin (MIT)".into(),
            "tinted" => "Tinted Theming (MIT)".into(),
            _ => "iTerm2 Color Schemes (MIT)".into(),
        }),
        description: None,
        scene: scene.to_owned(),
        background_kind: "gradient".into(),
        gradient_stops: item.gradient_stops.clone(),
        gradient_angle_deg: 155,
        accent_hex: item.accent_hex.clone(),
        fg_hex: item.fg_hex.clone(),
        addon_pack_id: None,
        addon_asset_file: None,
        addon_asset_is_gif: false,
        scrim: StartPageScrim {
            dim_pct: 0,
            blur_px: 0,
            vignette_pct: 18,
        },
        weather_atmosphere: false,
        removable: false,
    }
}

// ── Addon Pack Storage & Importer (.ztheme.json, .crx CRX3, .zip, .xpi) ─

fn addon_manifest_to_view(m: StoredAddonManifest) -> StartPageThemeView {
    let (bg_kind, pack_id, asset_file, asset_is_gif) =
        if m.background.kind == "media" && m.background.asset.is_some() {
            (
                "addon_media".to_owned(),
                Some(m.id.clone()),
                m.background.asset.clone(),
                m.background.asset_is_gif,
            )
        } else {
            ("gradient".to_owned(), None, None, false)
        };
    let fg_hex = m.fg_hex.unwrap_or_else(|| {
        if m.scene == "day" {
            "#1c1c1f".into()
        } else {
            "#f4f4f6".into()
        }
    });
    let accent_hex = m.accent_hex.unwrap_or_else(|| "#7fb3f5".into());
    StartPageThemeView {
        id: format!("addon:{}", m.id),
        name: m.name,
        source: "addon".into(),
        author: m.author,
        description: m.description,
        scene: m.scene,
        background_kind: bg_kind,
        gradient_stops: if m.background.stops.len() >= 2 {
            m.background.stops
        } else {
            vec!["#1a1a1d".into(), "#26262a".into()]
        },
        gradient_angle_deg: m.background.angle_deg % 360,
        accent_hex,
        fg_hex,
        addon_pack_id: pack_id,
        addon_asset_file: asset_file,
        addon_asset_is_gif: asset_is_gif,
        scrim: StartPageScrim {
            dim_pct: m.scrim.dim_pct.min(85),
            blur_px: m.scrim.blur_px.min(24),
            vignette_pct: m.scrim.vignette_pct.min(80),
        },
        weather_atmosphere: m.weather_atmosphere,
        removable: true,
    }
}

fn list_addons_in_dir(dir: &Path) -> Vec<StartPageThemeView> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let pack_id = entry.file_name().to_string_lossy().into_owned();
        if !valid_pack_id(&pack_id) {
            continue;
        }
        let manifest_path = entry.path().join("manifest.json");
        let Ok(bytes) = std::fs::read(&manifest_path) else {
            continue;
        };
        if let Ok(mut parsed) = serde_json::from_slice::<StoredAddonManifest>(&bytes) {
            parsed.id = pack_id;
            out.push(addon_manifest_to_view(parsed));
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Strip CRX3 binary header (`Cr24`, version 3, bounded protobuf header length) and return the ZIP slice.
fn strip_crx3_header(bytes: &[u8]) -> Result<&[u8], String> {
    if !bytes.starts_with(b"Cr24") {
        return Ok(bytes);
    }
    if bytes.len() < 12 {
        return Err("truncated CRX3 header".to_owned());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 3 {
        return Err(format!("unsupported CRX version {version} (expected CRX3)"));
    }
    let header_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if header_len > MAX_CRX3_HEADER_BYTES {
        return Err("CRX3 header exceeds 1 MiB limit".to_owned());
    }
    let zip_offset = 12usize
        .checked_add(header_len)
        .ok_or_else(|| "CRX3 header overflow".to_owned())?;
    if zip_offset + 4 > bytes.len() {
        return Err("CRX3 archive payload truncated".to_owned());
    }
    let zip_slice = &bytes[zip_offset..];
    if !zip_slice.starts_with(b"PK\x03\x04") {
        return Err("CRX3 payload is not a valid ZIP archive".to_owned());
    }
    Ok(zip_slice)
}

/// Parse color from either Chrome `[R, G, B]` / `[R, G, B, A]` array or Firefox `#rrggbb` / `rgb(r,g,b)` string.
fn parse_manifest_color(value: &serde_json::Value) -> Option<[u8; 3]> {
    match value {
        serde_json::Value::Array(arr) if arr.len() >= 3 => {
            let r = arr[0].as_u64().and_then(|v| u8::try_from(v).ok())?;
            let g = arr[1].as_u64().and_then(|v| u8::try_from(v).ok())?;
            let b = arr[2].as_u64().and_then(|v| u8::try_from(v).ok())?;
            Some([r, g, b])
        }
        serde_json::Value::String(s) => {
            let s = s.trim();
            if let Some(hex) = valid_hex(s) {
                return parse_rgb_hex(&hex);
            }
            if let Some(short) = s.strip_prefix('#') {
                if short.len() == 3 && short.bytes().all(|b| b.is_ascii_hexdigit()) {
                    let expanded: String = short.chars().flat_map(|c| [c, c]).collect();
                    return parse_rgb_hex(&format!("#{expanded}"));
                }
            }
            let lower = s.to_ascii_lowercase();
            let inner = lower
                .strip_prefix("rgb(")
                .or_else(|| lower.strip_prefix("rgba("))
                .and_then(|rest| rest.strip_suffix(')'))?;
            let parts: Vec<u8> = inner
                .split([',', '/', ' '])
                .filter(|p| !p.is_empty())
                .take(3)
                .filter_map(|p| p.trim().parse::<u8>().ok())
                .collect();
            if parts.len() == 3 {
                Some([parts[0], parts[1], parts[2]])
            } else {
                None
            }
        }
        _ => None,
    }
}

fn rgb_to_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// Verify every path component in a ZIP entry is `Component::Normal` (anti zip-slip / drive / UNC / ADS).
fn is_safe_archive_path(name: &str) -> bool {
    if name.is_empty() || name.contains(':') || name.contains('\\') || name.starts_with('/') {
        return false;
    }
    let path = Path::new(name);
    let mut count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if s.is_empty() || s.contains('\0') {
                    return false;
                }
                count += 1;
            }
            _ => return false,
        }
    }
    count > 0 && count <= 12
}

fn has_forbidden_extension(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            FORBIDDEN_FILE_EXTS
                .iter()
                .any(|bad| ext.eq_ignore_ascii_case(bad))
        })
}

fn resolve_msg_name(raw_name: &str, locale_json: Option<&[u8]>, fallback_stem: &str) -> String {
    if let Some(key) = raw_name
        .strip_prefix("__MSG_")
        .and_then(|rest| rest.strip_suffix("__"))
    {
        if let Some(bytes) = locale_json {
            if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice(bytes) {
                for (k, v) in map {
                    if k.eq_ignore_ascii_case(key) {
                        if let Some(msg) = v.get("message").and_then(serde_json::Value::as_str) {
                            let clean = msg.trim();
                            if !clean.is_empty() {
                                return clean.chars().take(48).collect();
                            }
                        }
                    }
                }
            }
        }
        return fallback_stem.chars().take(48).collect();
    }
    let clean = raw_name.trim();
    if clean.is_empty() {
        fallback_stem.chars().take(48).collect()
    } else {
        clean.chars().take(48).collect()
    }
}

/// Import a declarative `.ztheme.json` OR a standard `.crx`/`.zip`/`.xpi` theme pack into `addons_dir`.
pub(crate) fn import_addon_bytes(
    addons_root: &Path,
    file_name: &str,
    raw_bytes: &[u8],
) -> Result<StartPageThemeView, String> {
    if raw_bytes.len() as u64 > MAX_PACK_BYTES {
        return Err("theme pack exceeds 30 MiB limit".to_owned());
    }
    let fallback_stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Custom Theme");

    // Case 1: Standalone declarative `.ztheme.json`
    let trimmed_start = raw_bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(0);
    if raw_bytes.get(trimmed_start) == Some(&b'{') {
        return import_ztheme_json(addons_root, raw_bytes);
    }

    // Case 2: CRX3 / ZIP / XPI archive
    let zip_bytes = strip_crx3_header(raw_bytes)?;
    if !zip_bytes.starts_with(b"PK\x03\x04") {
        return Err("unsupported theme file (use .ztheme.json, .crx, .zip, or .xpi)".to_owned());
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|_| "invalid ZIP/CRX/XPI archive".to_owned())?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err("theme archive contains too many entries".to_owned());
    }

    // Pre-scan ALL entries for path traversal, forbidden file types, and cumulative zip-bomb cap.
    let mut total_uncompressed: u64 = 0;
    let mut manifest_bytes: Option<Vec<u8>> = None;
    let mut locale_en_bytes: Option<Vec<u8>> = None;
    let mut entries_map: std::collections::HashMap<String, Vec<u8>> =
        std::collections::HashMap::new();

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|_| "failed to read archive entry".to_owned())?;
        let name = entry
            .name()
            .map_err(|_| "theme archive rejected: non-UTF8 entry name".to_owned())?
            .into_owned();
        if entry.is_dir() {
            continue;
        }
        if !is_safe_archive_path(&name) {
            return Err("theme archive rejected: unsafe entry path".to_owned());
        }
        if has_forbidden_extension(&name) {
            return Err("theme archive rejected: contains executable or script file".to_owned());
        }
        if entry.size() > MAX_GIF_BYTES {
            return Err("theme archive entry exceeds size limit".to_owned());
        }
        let remaining = MAX_ZIP_UNCOMPRESSED_BYTES.saturating_sub(total_uncompressed);
        let mut buf = Vec::new();
        entry
            .by_ref()
            .take(remaining.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|_| "failed to decompress archive entry".to_owned())?;
        total_uncompressed = total_uncompressed.saturating_add(buf.len() as u64);
        if total_uncompressed > MAX_ZIP_UNCOMPRESSED_BYTES {
            return Err("theme archive rejected: exceeds 64 MiB decompressed cap".to_owned());
        }
        let lower = name.to_ascii_lowercase();
        if lower == "manifest.json" {
            manifest_bytes = Some(buf);
        } else if lower == "_locales/en/messages.json" || lower == "_locales/en_us/messages.json" {
            if locale_en_bytes.is_none() {
                locale_en_bytes = Some(buf);
            }
        } else {
            entries_map.insert(name, buf);
        }
    }

    let manifest_raw =
        manifest_bytes.ok_or_else(|| "theme archive is missing manifest.json".to_owned())?;
    let manifest_val: serde_json::Value = serde_json::from_slice(&manifest_raw)
        .map_err(|_| "manifest.json is not valid JSON".to_owned())?;
    let Some(root_obj) = manifest_val.as_object() else {
        return Err("manifest.json root must be a JSON object".to_owned());
    };

    // If this ZIP is a native Zephium `.ztheme.json` pack (has `schema_version` + `background`):
    if root_obj.contains_key("schema_version") && !root_obj.contains_key("theme") {
        return import_ztheme_zip(addons_root, &manifest_raw, &entries_map);
    }

    // Strict Theme-Only Guard for Chrome/Edge/Brave/Firefox themes:
    for forbidden in FORBIDDEN_EXTENSION_KEYS {
        if root_obj.contains_key(*forbidden) {
            return Err(format!(
                "rejected: archive is a browser extension (contains `{forbidden}`), not a pure theme"
            ));
        }
    }
    let theme_obj = root_obj
        .get("theme")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "manifest.json has no `theme` definition".to_owned())?;

    let raw_name = root_obj
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(fallback_stem);
    let name = resolve_msg_name(raw_name, locale_en_bytes.as_deref(), fallback_stem);
    let author = root_obj
        .get("author")
        .and_then(serde_json::Value::as_str)
        .map(|s| s.trim().chars().take(64).collect());
    let description = root_obj
        .get("description")
        .and_then(serde_json::Value::as_str)
        .map(|s| resolve_msg_name(s, locale_en_bytes.as_deref(), ""));

    let colors = theme_obj
        .get("colors")
        .and_then(serde_json::Value::as_object);
    let pick_color = |keys: &[&str]| -> Option<[u8; 3]> {
        let map = colors?;
        keys.iter()
            .find_map(|k| map.get(*k).and_then(parse_manifest_color))
    };

    let bg_rgb = pick_color(&["ntp_background", "frame", "toolbar", "tab_background"])
        .unwrap_or([0x1a, 0x1a, 0x1d]);
    let fg_rgb = pick_color(&["ntp_text", "tab_text", "toolbar_text", "bookmark_text"])
        .unwrap_or_else(|| {
            if wcag_luminance(bg_rgb) >= 0.42 {
                [0x1c, 0x1c, 0x1f]
            } else {
                [0xf4, 0xf4, 0xf6]
            }
        });
    let accent_rgb = pick_color(&[
        "ntp_link",
        "tab_line",
        "toolbar_field_border_focus",
        "frame_inactive",
        "toolbar",
    ])
    .unwrap_or([0x7f, 0xb3, 0xf5]);

    let bg_hex = rgb_to_hex(bg_rgb);
    let fg_hex = rgb_to_hex(fg_rgb);
    let accent_hex = rgb_to_hex(accent_rgb);
    let scene = scene_from_bg(&bg_hex).to_owned();
    let stops = vec![
        bg_hex.clone(),
        mix_hex(bg_rgb, accent_rgb, 0.22),
        mix_hex(bg_rgb, fg_rgb, 0.14),
    ];

    // Look for Chrome `theme_ntp_background` / `theme_frame` OR Firefox `additional_backgrounds`
    let images_obj = theme_obj
        .get("images")
        .and_then(serde_json::Value::as_object);
    let image_rel = images_obj.and_then(|imgs| {
        imgs.get("theme_ntp_background")
            .or_else(|| imgs.get("theme_frame"))
            .or_else(|| imgs.get("headerURL"))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                imgs.get("additional_backgrounds")
                    .and_then(serde_json::Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
    });

    let pack_id = slugify_pack_id(&name);
    if !valid_pack_id(&pack_id) {
        return Err("could not derive valid pack_id".to_owned());
    }
    let pack_dir = addons_root.join(&pack_id);
    std::fs::create_dir_all(&pack_dir).map_err(|_| "cannot create addon directory".to_owned())?;

    let (bg_kind, asset_file, asset_is_gif) = if let Some(rel) = image_rel {
        let normalized = rel.trim_start_matches("./").trim_start_matches('/');
        if let Some(img_bytes) = entries_map
            .get(normalized)
            .or_else(|| {
                entries_map
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(normalized))
                    .map(|(_, v)| v)
            })
            .cloned()
        {
            let media_kind = validate_image_bytes(&img_bytes)?;
            let out_name = format!("bg.{}", media_kind.ext());
            if media_kind.is_gif() {
                let still = extract_gif_first_frame_png(&img_bytes)?;
                write_atomic_bytes(&pack_dir.join(format!("{out_name}.still.png")), &still)
                    .map_err(|_| "cannot save addon GIF poster".to_owned())?;
            }
            write_atomic_bytes(&pack_dir.join(&out_name), &img_bytes)
                .map_err(|_| "cannot save addon image".to_owned())?;
            ("media".to_owned(), Some(out_name), media_kind.is_gif())
        } else {
            ("gradient".to_owned(), None, false)
        }
    } else {
        ("gradient".to_owned(), None, false)
    };

    let stored = StoredAddonManifest {
        schema_version: 1,
        id: pack_id,
        name,
        author,
        version: root_obj
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        description,
        scene,
        background: StoredAddonBackground {
            kind: bg_kind,
            stops,
            angle_deg: 155,
            asset: asset_file,
            asset_is_gif,
        },
        scrim: StartPageScrim::default(),
        accent_hex: Some(accent_hex),
        fg_hex: Some(fg_hex),
        weather_atmosphere: false,
    };
    let serialized = serde_json::to_vec_pretty(&stored)
        .map_err(|_| "cannot serialize addon manifest".to_owned())?;
    write_atomic_bytes(&pack_dir.join("manifest.json"), &serialized)
        .map_err(|_| "cannot write addon manifest".to_owned())?;
    Ok(addon_manifest_to_view(stored))
}

fn import_ztheme_json(addons_root: &Path, raw_bytes: &[u8]) -> Result<StartPageThemeView, String> {
    let mut parsed: StoredAddonManifest = serde_json::from_slice(raw_bytes)
        .map_err(|_| "invalid .ztheme.json schema (unknown or malformed fields)".to_owned())?;
    validate_ztheme_manifest(&mut parsed, false)?;
    let pack_dir = addons_root.join(&parsed.id);
    std::fs::create_dir_all(&pack_dir).map_err(|_| "cannot create addon directory".to_owned())?;
    let serialized = serde_json::to_vec_pretty(&parsed)
        .map_err(|_| "cannot serialize addon manifest".to_owned())?;
    write_atomic_bytes(&pack_dir.join("manifest.json"), &serialized)
        .map_err(|_| "cannot write addon manifest".to_owned())?;
    Ok(addon_manifest_to_view(parsed))
}

fn import_ztheme_zip(
    addons_root: &Path,
    manifest_raw: &[u8],
    entries: &std::collections::HashMap<String, Vec<u8>>,
) -> Result<StartPageThemeView, String> {
    let mut parsed: StoredAddonManifest = serde_json::from_slice(manifest_raw)
        .map_err(|_| "invalid Zephium theme pack manifest".to_owned())?;
    validate_ztheme_manifest(&mut parsed, true)?;
    let pack_dir = addons_root.join(&parsed.id);
    std::fs::create_dir_all(&pack_dir).map_err(|_| "cannot create addon directory".to_owned())?;

    if parsed.background.kind == "media" {
        let asset_name = parsed
            .background
            .asset
            .as_deref()
            .ok_or_else(|| "media theme pack missing asset name".to_owned())?;
        if !valid_plain_filename(asset_name) {
            return Err("invalid addon asset filename".to_owned());
        }
        let img_bytes = entries
            .get(asset_name)
            .ok_or_else(|| "referenced asset missing from theme pack".to_owned())?;
        let kind = validate_image_bytes(img_bytes)?;
        let out_name = format!("bg.{}", kind.ext());
        if kind.is_gif() {
            let still = extract_gif_first_frame_png(img_bytes)?;
            write_atomic_bytes(&pack_dir.join(format!("{out_name}.still.png")), &still)
                .map_err(|_| "cannot save addon GIF poster".to_owned())?;
        }
        write_atomic_bytes(&pack_dir.join(&out_name), img_bytes)
            .map_err(|_| "cannot save addon media".to_owned())?;
        parsed.background.asset = Some(out_name);
        parsed.background.asset_is_gif = kind.is_gif();
    }

    let serialized = serde_json::to_vec_pretty(&parsed)
        .map_err(|_| "cannot serialize addon manifest".to_owned())?;
    write_atomic_bytes(&pack_dir.join("manifest.json"), &serialized)
        .map_err(|_| "cannot write addon manifest".to_owned())?;
    Ok(addon_manifest_to_view(parsed))
}

fn validate_ztheme_manifest(m: &mut StoredAddonManifest, allow_media: bool) -> Result<(), String> {
    if m.schema_version != 1 {
        return Err("unsupported .ztheme.json schema_version (expected 1)".to_owned());
    }
    if !valid_pack_id(&m.id) {
        return Err("invalid theme pack id (use lowercase letters, digits, hyphens)".to_owned());
    }
    m.name = m.name.trim().chars().take(48).collect();
    if m.name.is_empty() {
        return Err("theme pack name cannot be empty".to_owned());
    }
    if !matches!(m.scene.as_str(), "auto" | "day" | "night") {
        return Err("scene must be auto, day, or night".to_owned());
    }
    if m.background.kind == "media" {
        if !allow_media {
            return Err("standalone .ztheme.json cannot reference external media files".to_owned());
        }
    } else if m.background.kind == "gradient" {
        if m.background.stops.len() < 2 || m.background.stops.len() > 4 {
            return Err("gradient theme must specify 2 to 4 #rrggbb color stops".to_owned());
        }
        let mut clean = Vec::with_capacity(m.background.stops.len());
        for stop in &m.background.stops {
            clean.push(valid_hex(stop).ok_or_else(|| "invalid #rrggbb gradient stop".to_owned())?);
        }
        m.background.stops = clean;
        m.background.asset = None;
        m.background.asset_is_gif = false;
    } else {
        return Err("background.kind must be gradient or media".to_owned());
    }
    if let Some(hex) = &m.accent_hex {
        m.accent_hex = Some(valid_hex(hex).ok_or_else(|| "invalid accent_hex".to_owned())?);
    }
    if let Some(hex) = &m.fg_hex {
        m.fg_hex = Some(valid_hex(hex).ok_or_else(|| "invalid fg_hex".to_owned())?);
    }
    m.scrim.dim_pct = m.scrim.dim_pct.min(85);
    m.scrim.blur_px = m.scrim.blur_px.min(24);
    m.scrim.vignette_pct = m.scrim.vignette_pct.min(80);
    Ok(())
}

// ── Media Protocol Serving Helpers (called by desktop/src/media.rs) ─────

/// Serve `startpage/bg/<file>` (with optional `?still=1` for GIF frame-0 poster).
pub(crate) fn serve_background(
    app: &AppHandle,
    file: &str,
    still: bool,
) -> Option<(Vec<u8>, &'static str)> {
    if !valid_plain_filename(file) {
        return None;
    }
    let dir = backgrounds_dir(app)?;
    if still && file.ends_with(".gif") {
        let poster_name = format!("{file}.still.png");
        let poster_path = dir.join(&poster_name);
        if let Ok(meta) = std::fs::symlink_metadata(&poster_path) {
            if meta.file_type().is_file() && meta.len() <= MAX_STATIC_IMAGE_BYTES {
                if let Ok(bytes) = std::fs::read(&poster_path) {
                    if let Some(kind) = sniff_startpage_media(&bytes) {
                        return Some((bytes, kind.mime()));
                    }
                }
            }
        }
    }
    let path = dir.join(file);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_GIF_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let kind = sniff_startpage_media(&bytes)?;
    Some((bytes, kind.mime()))
}

/// Serve `startpage/addon/<pack_id>/<asset_file>` (with optional `?still=1` for GIF frame-0 poster).
pub(crate) fn serve_addon_asset(
    app: &AppHandle,
    pack_id: &str,
    file: &str,
    still: bool,
) -> Option<(Vec<u8>, &'static str)> {
    if !valid_pack_id(pack_id) || !valid_plain_filename(file) {
        return None;
    }
    let dir = addons_dir(app)?.join(pack_id);
    if still && file.ends_with(".gif") {
        let poster_path = dir.join(format!("{file}.still.png"));
        if let Ok(meta) = std::fs::symlink_metadata(&poster_path) {
            if meta.file_type().is_file() && meta.len() <= MAX_STATIC_IMAGE_BYTES {
                if let Ok(bytes) = std::fs::read(&poster_path) {
                    if let Some(kind) = sniff_startpage_media(&bytes) {
                        return Some((bytes, kind.mime()));
                    }
                }
            }
        }
    }
    let path = dir.join(file);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_GIF_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let kind = sniff_startpage_media(&bytes)?;
    Some((bytes, kind.mime()))
}

// ── Tauri Specta IPC Commands ───────────────────────────────────────────

/// Return the 5 built-in Start Page themes plus any installed user Theme Add-ons.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_list_themes(
    caller: WebviewWindow,
    app: AppHandle,
) -> Option<Vec<StartPageThemeView>> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_list_themes") {
        return None;
    }
    let mut themes = builtin_themes();
    if let Some(dir) = addons_dir(&app) {
        themes.extend(list_addons_in_dir(&dir));
    }
    Some(themes)
}

/// Resolve any Start Page theme ID (`midnight-clouds`, `catalog:<id>`, `addon:<pack_id>`).
/// Falls back gracefully to `midnight-clouds` if a synced addon is not installed on this device.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_resolve_theme(
    caller: WebviewWindow,
    app: AppHandle,
    theme_id: String,
) -> Option<StartPageThemeView> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_resolve_theme") {
        return None;
    }
    let builtins = builtin_themes();
    if let Some(found) = builtins.iter().find(|t| t.id == theme_id) {
        return Some(found.clone());
    }
    if theme_id.starts_with("catalog:") {
        if let Some(item) = load_catalog().iter().find(|c| c.id == theme_id) {
            return Some(catalog_item_to_view(item));
        }
    }
    if let Some(pack_id) = theme_id.strip_prefix("addon:") {
        if valid_pack_id(pack_id) {
            if let Some(dir) = addons_dir(&app) {
                let manifest_path = dir.join(pack_id).join("manifest.json");
                if let Ok(bytes) = std::fs::read(&manifest_path) {
                    if let Ok(mut parsed) = serde_json::from_slice::<StoredAddonManifest>(&bytes) {
                        parsed.id = pack_id.to_owned();
                        return Some(addon_manifest_to_view(parsed));
                    }
                }
            }
        }
    }
    builtins.into_iter().next()
}

#[derive(Clone, Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogThemeQuery {
    pub query: String,
    pub source: String,
    pub scene: String,
    pub favorites_only: bool,
    pub favorite_ids: Vec<String>,
    pub page: u32,
    pub page_size: u32,
}

/// Lazy search, filter, and paginate across the 844 MIT color themes.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_catalog_query(
    caller: WebviewWindow,
    filter: CatalogThemeQuery,
) -> Option<CatalogThemePage> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_catalog_query") {
        return None;
    }
    let q = filter.query.trim().to_ascii_lowercase();
    let fav_set: HashSet<&str> = filter.favorite_ids.iter().map(String::as_str).collect();
    let per_page = filter.page_size.clamp(6, 60) as usize;
    let page_idx = filter.page as usize;

    let filtered: Vec<&CatalogThemeItem> = load_catalog()
        .iter()
        .filter(|item| {
            if !filter.source.is_empty() && filter.source != "all" && item.source != filter.source {
                return false;
            }
            if !filter.scene.is_empty() && filter.scene != "all" && item.scene != filter.scene {
                return false;
            }
            if filter.favorites_only && !fav_set.contains(item.id.as_str()) {
                return false;
            }
            if !q.is_empty() && !item.name.to_ascii_lowercase().contains(&q) {
                return false;
            }
            true
        })
        .collect();

    let total = filtered.len() as u32;
    let start = page_idx.saturating_mul(per_page);
    let items: Vec<CatalogThemeItem> = filtered
        .into_iter()
        .skip(start)
        .take(per_page)
        .cloned()
        .collect();
    let has_more = (start + items.len()) < total as usize;

    Some(CatalogThemePage {
        items,
        total,
        page: filter.page,
        has_more,
    })
}

/// Open native file picker to import a local static image (`PNG`/`JPG`/`WebP`/`AVIF`) or animated `GIF`.
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_pick_background(
    caller: WebviewWindow,
    app: AppHandle,
) -> Option<StartPageBackgroundResult> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_pick_background") {
        return None;
    }
    let picker = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter(
                "Images & GIFs",
                &["png", "jpg", "jpeg", "webp", "avif", "gif"],
            )
            .blocking_pick_file()
    })
    .await
    .ok()?;
    let Some(picked) = picked else {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: true,
            bg_id: None,
            is_gif: false,
            error: None,
        });
    };
    let path = match picked {
        tauri_plugin_dialog::FilePath::Path(p) => p,
        tauri_plugin_dialog::FilePath::Url(u) => match u.to_file_path() {
            Ok(p) => p,
            Err(()) => {
                return Some(StartPageBackgroundResult {
                    ok: false,
                    cancelled: false,
                    bg_id: None,
                    is_gif: false,
                    error: Some("invalid file path".to_owned()),
                });
            }
        },
    };
    let Some(dir) = backgrounds_dir(&app) else {
        return Some(StartPageBackgroundResult {
            ok: false,
            cancelled: false,
            bg_id: None,
            is_gif: false,
            error: Some("app data directory unavailable".to_owned()),
        });
    };

    let outcome = tokio::task::spawn_blocking(move || -> Result<(String, bool), String> {
        let meta = std::fs::symlink_metadata(&path).map_err(|_| "cannot read file".to_owned())?;
        if !meta.file_type().is_file() {
            return Err("selected path is not a regular file".to_owned());
        }
        if meta.len() > MAX_GIF_BYTES {
            return Err("file exceeds 25 MiB limit".to_owned());
        }
        let file = std::fs::File::open(&path).map_err(|_| "cannot open file".to_owned())?;
        let mut bytes = Vec::new();
        file.take(MAX_GIF_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| "failed reading file".to_owned())?;
        if bytes.len() as u64 > MAX_GIF_BYTES {
            return Err("file exceeds 25 MiB limit".to_owned());
        }
        store_background_in_dir(&dir, &bytes, &HashSet::new())
    })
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

/// Delete all orphaned/active custom Start Page background files from `%APPDATA%\app.zephium\startpage\backgrounds\`.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_clear_background(caller: WebviewWindow, app: AppHandle) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "startpage_clear_background") {
        return false;
    }
    if let Some(dir) = backgrounds_dir(&app) {
        cleanup_orphan_backgrounds(&dir, &HashSet::new());
    }
    true
}

/// Open native file picker to import a `.ztheme.json`, Chrome/Edge/Brave `.crx`/`.zip`, or Firefox `.xpi` theme pack.
#[tauri::command]
#[specta::specta]
pub(crate) async fn startpage_import_addon(
    caller: WebviewWindow,
    app: AppHandle,
) -> Option<StartPageAddonImportResult> {
    if !authorize(&caller, CallerPolicy::Main, "startpage_import_addon") {
        return None;
    }
    let picker = app.clone();
    let picked = tokio::task::spawn_blocking(move || {
        picker
            .dialog()
            .file()
            .add_filter("Theme Packs", &["json", "crx", "zip", "xpi"])
            .blocking_pick_file()
    })
    .await
    .ok()?;
    let Some(picked) = picked else {
        return Some(StartPageAddonImportResult {
            ok: false,
            cancelled: true,
            theme: None,
            error: None,
        });
    };
    let path = match picked {
        tauri_plugin_dialog::FilePath::Path(p) => p,
        tauri_plugin_dialog::FilePath::Url(u) => match u.to_file_path() {
            Ok(p) => p,
            Err(()) => {
                return Some(StartPageAddonImportResult {
                    ok: false,
                    cancelled: false,
                    theme: None,
                    error: Some("invalid file path".to_owned()),
                });
            }
        },
    };
    let Some(dir) = addons_dir(&app) else {
        return Some(StartPageAddonImportResult {
            ok: false,
            cancelled: false,
            theme: None,
            error: Some("app data directory unavailable".to_owned()),
        });
    };

    let outcome = tokio::task::spawn_blocking(move || -> Result<StartPageThemeView, String> {
        let meta = std::fs::symlink_metadata(&path).map_err(|_| "cannot read file".to_owned())?;
        if !meta.file_type().is_file() {
            return Err("selected path is not a regular file".to_owned());
        }
        if meta.len() > MAX_PACK_BYTES {
            return Err("theme pack exceeds 30 MiB limit".to_owned());
        }
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "theme.zip".to_owned());
        let file = std::fs::File::open(&path).map_err(|_| "cannot open file".to_owned())?;
        let mut bytes = Vec::new();
        file.take(MAX_PACK_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| "failed reading theme pack".to_owned())?;
        import_addon_bytes(&dir, &file_name, &bytes)
    })
    .await
    .ok()?;

    Some(match outcome {
        Ok(theme) => StartPageAddonImportResult {
            ok: true,
            cancelled: false,
            theme: Some(theme),
            error: None,
        },
        Err(error) => StartPageAddonImportResult {
            ok: false,
            cancelled: false,
            theme: None,
            error: Some(error),
        },
    })
}

/// Remove an installed Theme Add-on pack and all of its local files.
#[tauri::command]
#[specta::specta]
pub(crate) fn startpage_remove_addon(
    caller: WebviewWindow,
    app: AppHandle,
    pack_id: String,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "startpage_remove_addon") {
        return false;
    }
    if !valid_pack_id(&pack_id) {
        return false;
    }
    let Some(dir) = addons_dir(&app) else {
        return false;
    };
    let target = dir.join(&pack_id);
    if target.is_dir() {
        let _ = std::fs::remove_dir_all(&target);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    fn make_crx3(zip_bytes: &[u8]) -> Vec<u8> {
        let fake_proto_header = b"\x0a\x02hi";
        let mut out = Vec::new();
        out.extend_from_slice(b"Cr24");
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&(fake_proto_header.len() as u32).to_le_bytes());
        out.extend_from_slice(fake_proto_header);
        out.extend_from_slice(zip_bytes);
        out
    }

    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 40, 80, 255]))
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn tiny_gif() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut out);
            let frame1 = image::Frame::new(image::RgbaImage::from_pixel(
                4,
                4,
                image::Rgba([10, 20, 30, 255]),
            ));
            let frame2 = image::Frame::new(image::RgbaImage::from_pixel(
                4,
                4,
                image::Rgba([200, 100, 50, 255]),
            ));
            enc.encode_frame(frame1).unwrap();
            enc.encode_frame(frame2).unwrap();
        }
        out
    }

    #[test]
    fn catalog_loads_500_plus_mit_themes_with_wcag_scenes() {
        let items = load_catalog();
        assert!(
            items.len() >= 500,
            "expected >= 500 themes, got {}",
            items.len()
        );
        assert!(items.iter().any(|t| t.source == "catppuccin"));
        assert!(items.iter().any(|t| t.source == "tinted"));
        assert!(items.iter().any(|t| t.source == "iterm2"));
        assert!(items.iter().any(|t| t.scene == "light"));
        assert!(items.iter().any(|t| t.scene == "dark"));
    }

    #[test]
    fn validates_pack_id_and_plain_filename_strictly() {
        assert!(valid_pack_id("nordic-aurora-2"));
        assert!(!valid_pack_id(""));
        assert!(!valid_pack_id("../escape"));
        assert!(!valid_pack_id("UpperCase"));
        assert!(!valid_pack_id("-leading-dash"));

        assert!(valid_plain_filename("bg_01.webp"));
        assert!(!valid_plain_filename("CON.png"));
        assert!(!valid_plain_filename("nul.gif"));
        assert!(!valid_plain_filename("a/b.png"));
        assert!(!valid_plain_filename("a.png:ads"));
        assert!(!valid_plain_filename("trailing."));
    }

    #[test]
    fn sniffs_avif_and_rejects_svg() {
        let avif = b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00avifmif1miaf";
        assert_eq!(sniff_startpage_media(avif), Some(StartPageMediaKind::Avif));
        assert_eq!(
            sniff_startpage_media(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            None
        );
    }

    #[test]
    fn gif_extracts_frame_0_poster_and_cleans_up_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let gif = tiny_gif();
        let (first_id, is_gif) =
            store_background_in_dir(dir.path(), &gif, &HashSet::new()).unwrap();
        assert!(is_gif);
        assert!(dir.path().join(&first_id).is_file());
        assert!(dir.path().join(format!("{first_id}.still.png")).is_file());

        // Replacing with a PNG removes both the old GIF and its still poster.
        let png = tiny_png();
        let (second_id, is_gif2) =
            store_background_in_dir(dir.path(), &png, &HashSet::new()).unwrap();
        assert!(!is_gif2);
        assert!(!dir.path().join(&first_id).exists());
        assert!(!dir.path().join(format!("{first_id}.still.png")).exists());
        assert!(dir.path().join(&second_id).is_file());
    }

    #[test]
    fn imports_crx3_chrome_theme_with_msg_resolution_and_rgb_arrays() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = br#"{
            "manifest_version": 3,
            "name": "__MSG_themeName__",
            "version": "1.0",
            "theme": {
                "images": { "theme_ntp_background": "images/bg.png" },
                "colors": {
                    "frame": [16, 24, 48],
                    "ntp_background": [12, 18, 36],
                    "ntp_text": [240, 244, 255]
                }
            }
        }"#;
        let locale = br#"{ "themeName": { "message": "Ocean Breeze" } }"#;
        let png = tiny_png();
        let zip = make_zip(&[
            ("manifest.json", manifest),
            ("_locales/en/messages.json", locale),
            ("images/bg.png", &png),
        ]);
        let crx = make_crx3(&zip);
        let view = import_addon_bytes(dir.path(), "ocean.crx", &crx).unwrap();
        assert_eq!(view.name, "Ocean Breeze");
        assert_eq!(view.id, "addon:ocean-breeze");
        assert_eq!(view.background_kind, "addon_media");
        assert_eq!(view.addon_asset_file.as_deref(), Some("bg.png"));
        assert_eq!(view.scene, "night");
    }

    #[test]
    fn imports_firefox_xpi_with_hex_colors_and_additional_backgrounds() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = br##"{
            "manifest_version": 2,
            "name": "Firefox Pastel",
            "version": "1.2",
            "theme": {
                "images": { "additional_backgrounds": ["art/sky.png"] },
                "colors": {
                    "frame": "#f5f0e6",
                    "ntp_text": "rgb(28, 28, 31)",
                    "tab_line": "#3b82e6"
                }
            }
        }"##;
        let png = tiny_png();
        let xpi = make_zip(&[("manifest.json", manifest), ("art/sky.png", &png)]);
        let view = import_addon_bytes(dir.path(), "pastel.xpi", &xpi).unwrap();
        assert_eq!(view.name, "Firefox Pastel");
        assert_eq!(view.scene, "day");
        assert_eq!(view.accent_hex, "#3b82e6");
        assert_eq!(view.addon_asset_file.as_deref(), Some("bg.png"));
    }

    #[test]
    fn rejects_extensions_executables_and_zip_slip() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Extension manifest key
        let ext_manifest = br#"{
            "name": "Sneaky",
            "permissions": ["tabs"],
            "theme": { "colors": { "frame": [0, 0, 0] } }
        }"#;
        let ext_zip = make_zip(&[("manifest.json", ext_manifest)]);
        assert!(import_addon_bytes(dir.path(), "sneaky.zip", &ext_zip).is_err());

        // 2. Executable/JS file inside theme archive
        let js_zip = make_zip(&[
            (
                "manifest.json",
                br#"{"name":"JS","theme":{"colors":{"frame":[0,0,0]}}}"#,
            ),
            ("evil.js", b"alert(1)"),
        ]);
        assert!(import_addon_bytes(dir.path(), "js.zip", &js_zip).is_err());

        // 3. Zip-slip traversal
        let slip_zip = make_zip(&[
            (
                "manifest.json",
                br#"{"name":"Slip","theme":{"colors":{"frame":[0,0,0]}}}"#,
            ),
            ("../escape.png", &tiny_png()),
        ]);
        assert!(import_addon_bytes(dir.path(), "slip.zip", &slip_zip).is_err());
    }
}
