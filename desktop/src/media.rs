//! Media & Files: native import into the profile's media store, bounded
//! serving of admitted images to privileged chrome, and OS open for the rest.
use std::borrow::Cow;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use zephium_core::ids::{ProfileId, ResourceId};
use zephium_core::resources::{
    MediaAssetV1, MediaImport, MediaKind, MediaOrigin, ResourceCall, ResourceContent,
    ResourceError, ResourceResponse, MAX_MEDIA_FILE_BYTES, MAX_MEDIA_IMAGE_BYTES,
};
use zephium_ipc::MediaImportV1;

pub(crate) const SCHEME: &str = "kaze-media";

/// Blob paths for the custom scheme; bytes are admitted only through the
/// store actor.
pub(crate) struct MediaBlobs(pub(crate) zephium_store::MediaStore);

fn profile_of(value: &str) -> Option<ProfileId> {
    ProfileId::parse(value).filter(|id| id.to_string() == value)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn media_import(
    caller: WebviewWindow,
    app: AppHandle,
    shell: State<'_, zephium_app::Handle>,
    expected_profile: String,
) -> Result<MediaImportV1, ()> {
    let refused = |error| Ok(MediaImportV1::Refused { error });
    if !super::authorize(&caller, super::CallerPolicy::Main, "media_import")
        || super::shutdown_started(&app)
    {
        return refused(ResourceError::Unavailable);
    }
    let Some(profile) = profile_of(&expected_profile) else {
        return refused(ResourceError::Invalid);
    };
    let picker = app.clone();
    let picked = tokio::task::spawn_blocking(move || picker.dialog().file().blocking_pick_file())
        .await
        .map_err(|_| ())?;
    let Some(picked) = picked else {
        return Ok(MediaImportV1::Cancelled);
    };
    let path = match picked {
        tauri_plugin_dialog::FilePath::Path(path) => path,
        tauri_plugin_dialog::FilePath::Url(url) => match url.to_file_path() {
            Ok(path) => path,
            Err(()) => return refused(ResourceError::Invalid),
        },
    };
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let read = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, ResourceError> {
        let file = std::fs::File::open(&path).map_err(|_| ResourceError::NotFound)?;
        let metadata = file.metadata().map_err(|_| ResourceError::Unavailable)?;
        if !metadata.is_file() {
            return Err(ResourceError::Invalid);
        }
        if metadata.len() > u64::from(MAX_MEDIA_FILE_BYTES) {
            return Err(ResourceError::Capacity);
        }
        read_import_bytes(file, u64::from(MAX_MEDIA_FILE_BYTES))
    })
    .await
    .map_err(|_| ())?;
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(error) => return refused(error),
    };
    let receiver = shell.import_media(
        profile,
        MediaImport {
            request_id: format!("media-import-{}", ResourceId::generate()),
            name,
            origin: MediaOrigin::Imported,
            bytes: std::sync::Arc::new(bytes),
        },
    );
    let reply = tokio::task::spawn_blocking(move || receiver.recv_timeout(Duration::from_secs(30)))
        .await
        .map_err(|_| ())?;
    let Ok(reply) = reply else {
        return refused(ResourceError::OutcomeUnknown);
    };
    match reply.response {
        ResourceResponse::Applied { record, .. } => {
            super::emit_media_changed(&app, &profile.to_string(), &record.id, &record.revision);
            Ok(MediaImportV1::Imported {
                record: Box::new(record),
            })
        }
        ResourceResponse::Error { error } => refused(error),
        _ => refused(ResourceError::Invalid),
    }
}

fn read_import_bytes(reader: impl std::io::Read, limit: u64) -> Result<Vec<u8>, ResourceError> {
    use std::io::Read;
    // A selected file can grow after its metadata check. Bound the read itself
    // and keep the same open file, rather than reopening a replaceable path.
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| ResourceError::Unavailable)?;
    if bytes.len() as u64 > limit {
        return Err(ResourceError::Capacity);
    }
    Ok(bytes)
}

async fn media_asset(
    shell: &zephium_app::Handle,
    profile: ProfileId,
    id: &str,
) -> Result<MediaAssetV1, ResourceError> {
    if !zephium_core::resources::valid_id(id) {
        return Err(ResourceError::Invalid);
    }
    let receiver = shell.resource_call(profile, ResourceCall::Get { id: id.to_owned() });
    let reply = tokio::task::spawn_blocking(move || receiver.recv_timeout(Duration::from_secs(8)))
        .await
        .map_err(|_| ResourceError::Unavailable)?
        .map_err(|_| ResourceError::Unavailable)?;
    match reply.response {
        ResourceResponse::Record { record } => match record.draft.content {
            ResourceContent::Media { asset } if !record.trashed => Ok(asset),
            _ => Err(ResourceError::NotFound),
        },
        ResourceResponse::Error { error } => Err(error),
        _ => Err(ResourceError::Invalid),
    }
}

/// Opens a non-image asset with the OS default application. The blob is the
/// profile's own snapshot; nothing outside the media store is reachable.
#[tauri::command]
#[specta::specta]
pub(crate) async fn media_open(
    caller: WebviewWindow,
    app: AppHandle,
    shell: State<'_, zephium_app::Handle>,
    expected_profile: String,
    id: String,
) -> Result<bool, ()> {
    if !super::authorize(&caller, super::CallerPolicy::Main, "media_open")
        || super::shutdown_started(&app)
    {
        return Ok(false);
    }
    let Some(profile) = profile_of(&expected_profile) else {
        return Ok(false);
    };
    let Ok(asset) = media_asset(&shell, profile, &id).await else {
        return Ok(false);
    };
    let Some(blobs) = app.try_state::<MediaBlobs>() else {
        return Ok(false);
    };
    let Some(path) = blobs.0.blob_path(profile, &asset.digest) else {
        return Ok(false);
    };
    if !path.is_file() {
        return Ok(false);
    }
    let opened = tokio::task::spawn_blocking(move || open_with_os(&path))
        .await
        .unwrap_or(false);
    Ok(opened)
}

#[cfg(not(target_os = "windows"))]
fn open_with_os(path: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(path);
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(path);
        command
    };
    command
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "windows")]
fn open_with_os(path: &std::path::Path) -> bool {
    windows_shell_path(path, false)
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_shell_path(path: &std::path::Path, reveal: bool) -> bool {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let Some(path) = windows_shell_wide(path) else {
        return false;
    };
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if initialized.is_err() && initialized != RPC_E_CHANGED_MODE {
        return false;
    }
    let opened = if reveal {
        let mut item = std::ptr::null_mut();
        if unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None) }.is_err() {
            false
        } else {
            let opened = unsafe { SHOpenFolderAndSelectItems(item, None, 0) }.is_ok();
            unsafe { CoTaskMemFree(Some(item.cast())) };
            opened
        }
    } else {
        let result = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(path.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        result.0 as isize > 32
    };
    if initialized.is_ok() {
        unsafe { CoUninitialize() };
    }
    opened
}

/// `path` without the prefix other programs may not read.
#[cfg(target_os = "windows")]
pub(crate) fn plain_windows_path(path: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut wide = windows_shell_wide(path)?;
    wide.pop();
    Some(std::ffi::OsString::from_wide(&wide).into())
}

#[cfg(target_os = "windows")]
pub(crate) fn windows_shell_wide(path: &std::path::Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.len() > 32766 || wide.contains(&0) {
        return None;
    }
    if wide.starts_with(&[92, 92, 63, 92, 85, 78, 67, 92]) {
        wide.drain(..6);
        wide[0] = 92;
    } else if wide.starts_with(&[92, 92, 63, 92]) {
        wide.drain(..4);
    }
    wide.push(0);
    Some(wide)
}

fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn respond(
    status: u16,
    body: Vec<u8>,
    content_type: &str,
) -> tauri::http::Response<Cow<'static, [u8]>> {
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "private, max-age=31536000, immutable")
        .header("Content-Security-Policy", "default-src 'none'; sandbox")
        .body(Cow::Owned(body))
        .unwrap_or_else(|_| tauri::http::Response::new(Cow::Borrowed(b"" as &[u8])))
}

/// Whether the interface itself asks: it only ever loads, and where the engine
/// names the document a request comes from, that is the interface's own.
fn asked_by_interface(method: &tauri::http::Method, headers: &tauri::http::HeaderMap) -> bool {
    method == tauri::http::Method::GET
        && ["origin", "referer"].into_iter().all(|name| {
            headers.get_all(name).iter().all(|from| {
                from.to_str()
                    .ok()
                    .and_then(|from| tauri::Url::parse(from).ok())
                    .is_some_and(|from| super::ui_navigation_allowed(&from))
            })
        })
}

/// The path of a request without its leading slash, when it is made of the
/// names the interface makes. Nothing encoded, climbing, or of another volume,
/// server or file stream gets as far as being looked for.
fn plain_path(path: &str) -> Option<&str> {
    let path = path.strip_prefix('/')?;
    let named = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    };
    (path.len() <= 4096 && path.split('/').all(named)).then_some(path)
}

/// `zephium-media://localhost/<profile>/<digest>[?w=<px>]` from privileged main
/// chrome only. Serves admitted image blobs, scaled down to `w` when the
/// picture is wider and one is asked for; every other request is 404. Work
/// happens off the main thread. The scheme is registered for Zephium's own
/// windows alone: a page's view has no such address to load.
pub(crate) fn serve(
    ctx: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    if ctx.webview_label() != super::MAIN_LABEL
        || !asked_by_interface(request.method(), request.headers())
    {
        return responder.respond(respond(403, Vec::new(), "text/plain"));
    }
    let app = ctx.app_handle().clone();
    let uri = request.uri().clone();
    tauri::async_runtime::spawn_blocking(move || {
        responder.respond(resolve(&app, uri.path(), uri.query()));
    });
}

fn resolve(
    app: &AppHandle,
    path: &str,
    query: Option<&str>,
) -> tauri::http::Response<Cow<'static, [u8]>> {
    let Some(path) = plain_path(path) else {
        return respond(404, Vec::new(), "text/plain");
    };
    if let Some(rest) = path.strip_prefix("avatar/") {
        return super::profiles::serve_avatar(app, rest);
    }
    if let Some(rest) = path.strip_prefix("account-avatar/") {
        return super::account::avatar::serve(rest);
    }
    if let Some(file) = path.strip_prefix("clipboard/") {
        let Some(bytes) = super::clipboard::serve(file) else {
            return respond(404, Vec::new(), "text/plain");
        };
        // Deleting an entry must not leave its picture in the cache.
        let mut reply = respond(200, bytes, "image/png");
        reply.headers_mut().insert(
            "Cache-Control",
            tauri::http::HeaderValue::from_static("private, no-store"),
        );
        return reply;
    }
    if let Some(rest) = path.strip_prefix("screenshot/") {
        let Some(bytes) = super::screenshot::serve(rest) else {
            return respond(404, Vec::new(), "text/plain");
        };
        let Some(mime) = sniff_image(&bytes) else {
            return respond(404, Vec::new(), "text/plain");
        };
        let mut reply = respond(200, bytes, mime);
        reply.headers_mut().insert(
            "Cache-Control",
            tauri::http::HeaderValue::from_static("private, no-store"),
        );
        return reply;
    }
    if let Some(rest) = path.strip_prefix("startpage/") {
        let still = query.is_some_and(|q| q.split('&').any(|pair| pair == "still=1"));
        if let Some(file) = rest.strip_prefix("bg/") {
            let Some((bytes, mime)) = super::startpage_theme::serve_background(app, file, still)
            else {
                return respond(404, Vec::new(), "text/plain");
            };
            return respond(200, bytes, mime);
        }
        if let Some(addon_rest) = rest.strip_prefix("addon/") {
            let Some((pack_id, file)) = addon_rest.split_once('/') else {
                return respond(404, Vec::new(), "text/plain");
            };
            let Some((bytes, mime)) =
                super::startpage_theme::serve_addon_asset(app, pack_id, file, still)
            else {
                return respond(404, Vec::new(), "text/plain");
            };
            return respond(200, bytes, mime);
        }
        if let Some(key) = rest.strip_prefix("thumb/") {
            let Some((bytes, mime)) = super::startpage_gallery::serve_thumb(app, key) else {
                return respond(404, Vec::new(), "text/plain");
            };
            return respond(200, bytes, mime);
        }
        return respond(404, Vec::new(), "text/plain");
    }
    let width = thumb::width(query);
    let Some((profile_text, digest)) = path.split_once('/') else {
        return respond(404, Vec::new(), "text/plain");
    };
    let Some(profile) = profile_of(profile_text) else {
        return respond(404, Vec::new(), "text/plain");
    };
    let Some(blobs) = app.try_state::<MediaBlobs>() else {
        return respond(503, Vec::new(), "text/plain");
    };
    if let Some(width) = width {
        if let Some(hit) = thumb::cached(app, profile_text, digest, width) {
            return respond(200, hit.0, hit.1);
        }
    }
    let Some(bytes) = blobs
        .0
        .read(profile, digest, MAX_MEDIA_IMAGE_BYTES as usize)
    else {
        return respond(404, Vec::new(), "text/plain");
    };
    let Some(mime) = sniff_image(&bytes) else {
        return respond(404, Vec::new(), "text/plain");
    };
    if let Some(width) = width {
        if let Some((small, small_mime)) = thumb::scaled(&bytes, width) {
            thumb::keep(app, profile_text, digest, width, &small, small_mime);
            return respond(200, small, small_mime);
        }
    }
    respond(200, bytes, mime)
}

/// Scaled copies of pictures at the width the canvas draws them: a picture
/// decoded at 1600 px costs six megabytes of the interface's memory to show
/// at 300, so the interface asks for the small one. Made once, kept on disk.
pub(crate) fn retire_profile_thumbnails(
    app: &AppHandle,
    profile: zephium_core::ids::ProfileId,
) -> std::io::Result<()> {
    thumb::retire(app, &profile.to_string())
}

mod thumb {
    use super::{AppHandle, Manager};
    use std::path::PathBuf;

    static LIFECYCLE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);

    pub(super) fn retire(app: &AppHandle, profile: &str) -> std::io::Result<()> {
        let mut retired = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        retired.insert(profile.into());
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(std::io::Error::other)?
            .join("media-thumbs")
            .join(profile);
        let root = dir
            .parent()
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        match std::fs::symlink_metadata(root) {
            Ok(meta) if meta.file_type().is_dir() => {}
            Ok(_) => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        match std::fs::symlink_metadata(&dir) {
            Ok(meta) if meta.file_type().is_dir() => std::fs::remove_dir_all(&dir),
            Ok(_) => std::fs::remove_file(&dir),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }?;
        #[cfg(unix)]
        std::fs::File::open(root)?.sync_all()?;
        match std::fs::symlink_metadata(dir) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(std::io::Error::other("profile thumbnails remain")),
        }
    }

    /// The widths a copy is made at, so a few variants exist per picture.
    const WIDTHS: [u32; 8] = [160, 240, 360, 540, 800, 1200, 1600, 2560];
    /// What the copies may hold on disk before the oldest go.
    const CACHE_BYTES: u64 = 96 * 1024 * 1024;
    /// More than any one copy at the widest step.
    const COPY_BYTES: usize = 32 * 1024 * 1024;

    pub(super) fn width(query: Option<&str>) -> Option<u32> {
        let asked: u32 = query?
            .split('&')
            .find_map(|pair| pair.strip_prefix("w=")?.parse().ok())?;
        WIDTHS.iter().copied().find(|step| *step >= asked)
    }

    /// The folder of every copy, and what the one asked for is called.
    fn place(app: &AppHandle, digest: &str, width: u32) -> Option<(PathBuf, String)> {
        let plain = digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit());
        if !plain {
            return None;
        }
        let root = app.path().app_cache_dir().ok()?.join("media-thumbs");
        Some((root, format!("{digest}-{width}")))
    }

    pub(super) fn cached(
        app: &AppHandle,
        profile: &str,
        digest: &str,
        width: u32,
    ) -> Option<(Vec<u8>, &'static str)> {
        let retired = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        if retired.contains(profile) {
            return None;
        }
        let (root, name) = place(app, digest, width)?;
        [("jpg", "image/jpeg"), ("png", "image/png")]
            .into_iter()
            .find_map(|(extension, mime)| {
                let name = format!("{name}.{extension}");
                let bytes = zephium_store::read_contained(&root, &[profile, &name], COPY_BYTES)?;
                Some((bytes, mime))
            })
    }

    pub(super) fn keep(
        app: &AppHandle,
        profile: &str,
        digest: &str,
        width: u32,
        bytes: &[u8],
        mime: &str,
    ) {
        let retired = LIFECYCLE.lock().unwrap_or_else(|p| p.into_inner());
        if retired.contains(profile) {
            return;
        }
        use std::sync::atomic::{AtomicU32, Ordering};
        static WRITES: AtomicU32 = AtomicU32::new(0);
        let Some((root, name)) = place(app, digest, width) else {
            return;
        };
        let extension = if mime == "image/png" { "png" } else { "jpg" };
        let file = root.join(profile).join(format!("{name}.{extension}"));
        let Some(dir) = file.parent() else { return };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let temporary = file.with_extension("tmp");
        if std::fs::write(&temporary, bytes).is_ok() && std::fs::rename(&temporary, &file).is_err()
        {
            let _ = std::fs::remove_file(&temporary);
        }
        if WRITES.fetch_add(1, Ordering::Relaxed).is_multiple_of(32) {
            if let Some(root) = dir.parent() {
                prune(root);
            }
        }
    }

    /// The oldest copies go until what is kept fits the cache.
    fn prune(root: &std::path::Path) {
        let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
        for profile in std::fs::read_dir(root).into_iter().flatten().flatten() {
            for entry in std::fs::read_dir(profile.path())
                .into_iter()
                .flatten()
                .flatten()
            {
                if let Ok(meta) = entry.metadata() {
                    let stamp = meta
                        .accessed()
                        .or_else(|_| meta.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    files.push((stamp, meta.len(), entry.path()));
                }
            }
        }
        let mut total: u64 = files.iter().map(|file| file.1).sum();
        files.sort_by_key(|file| file.0);
        for (_, size, path) in files {
            if total <= CACHE_BYTES {
                break;
            }
            if std::fs::remove_file(path).is_ok() {
                total -= size;
            }
        }
    }

    /// The picture at `width`, or None where it is already that narrow (or cannot be
    /// scaled: an animation keeps its frames): JPEG, PNG where it has transparency.
    pub(super) fn scaled(bytes: &[u8], width: u32) -> Option<(Vec<u8>, &'static str)> {
        use image::{GenericImageView, ImageFormat, ImageReader};
        use std::io::Cursor;
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let format = image::guess_format(bytes).ok()?;
        if format == ImageFormat::Gif {
            return None;
        }
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(zephium_core::resources::MAX_MEDIA_DIMENSION);
        limits.max_image_height = Some(zephium_core::resources::MAX_MEDIA_DIMENSION);
        limits.max_alloc = Some(256 * 1024 * 1024);
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        reader.limits(limits.clone());
        let (natural, height) = reader.into_dimensions().ok()?;
        if natural <= width {
            return None;
        }
        let _turn = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        reader.limits(limits);
        let decoded = reader.decode().ok()?;
        let target = (u64::from(height) * u64::from(width)).div_ceil(u64::from(natural));
        let small = decoded.resize_exact(
            width,
            u32::try_from(target).ok()?.max(1),
            image::imageops::FilterType::Triangle,
        );
        let alpha =
            small.color().has_alpha() && small.pixels().any(|(_, _, pixel)| pixel.0[3] < 255);
        let mut out = Vec::new();
        if alpha {
            small
                .to_rgba8()
                .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
                .ok()?;
            Some((out, "image/png"))
        } else {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82)
                .encode_image(&small.to_rgb8())
                .ok()?;
            Some((out, "image/jpeg"))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_width_is_asked_in_steps() {
            assert_eq!(width(Some("w=100")), Some(160));
            assert_eq!(width(Some("x=1&w=300")), Some(360));
            assert_eq!(width(Some("w=1600")), Some(1600));
            assert_eq!(width(Some("w=2000")), Some(2560));
            assert_eq!(width(Some("w=2560")), Some(2560));
            assert_eq!(width(Some("w=2561")), None);
            assert_eq!(width(Some("w=abc")), None);
            assert_eq!(width(None), None);
        }

        #[test]
        fn a_wide_picture_is_scaled_and_a_narrow_one_left_alone() {
            let png = |width: u32, height: u32, alpha: u8| {
                let mut out = Vec::new();
                image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, alpha]))
                    .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                    .unwrap();
                out
            };
            let (small, mime) = scaled(&png(1600, 900, 255), 360).unwrap();
            let decoded = image::load_from_memory(&small).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (360, 203));
            assert_eq!(mime, "image/jpeg");
            let (clear, mime) = scaled(&png(1600, 900, 128), 360).unwrap();
            assert_eq!(image::load_from_memory(&clear).unwrap().width(), 360);
            assert_eq!(mime, "image/png");
            assert!(scaled(&png(300, 200, 255), 360).is_none());
            assert!(scaled(b"not a picture", 360).is_none());
        }

        #[test]
        fn thumbnail_alpha_is_examined_only_at_display_size() {
            let mut pixels =
                image::RgbaImage::from_pixel(1600, 900, image::Rgba([10, 20, 30, 255]));
            pixels.put_pixel(0, 0, image::Rgba([10, 20, 30, 254]));
            let mut bytes = Vec::new();
            pixels
                .write_to(
                    &mut std::io::Cursor::new(&mut bytes),
                    image::ImageFormat::Png,
                )
                .unwrap();
            let (_, mime) = scaled(&bytes, 160).unwrap();
            assert_eq!(
                mime, "image/jpeg",
                "an opaque thumbnail needs no alpha copy or PNG encoding"
            );
        }
    }
}

#[allow(dead_code)]
fn kind_is_image(asset: &MediaAssetV1) -> bool {
    asset.kind == MediaKind::Image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_read_stops_when_a_file_outgrows_its_admitted_size() {
        assert_eq!(read_import_bytes(&b"data"[..], 4).unwrap(), b"data");
        assert!(matches!(
            read_import_bytes(std::io::repeat(b'x'), 4),
            Err(ResourceError::Capacity)
        ));
        assert!(read_import_bytes(std::io::empty(), 4).unwrap().is_empty());
    }

    #[test]
    fn only_the_interface_may_ask_for_its_pictures() {
        use tauri::http::{HeaderMap, HeaderName, HeaderValue, Method};
        let asked = |method: Method, from: &[(&'static str, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in from {
                let value = HeaderValue::from_str(value).unwrap();
                headers.append(HeaderName::from_static(name), value);
            }
            asked_by_interface(&method, &headers)
        };
        #[cfg(target_os = "windows")]
        let own = "http://tauri.localhost/";
        #[cfg(not(target_os = "windows"))]
        let own = "tauri://localhost/";
        // An image names no origin, and a page may be told to name nothing.
        assert!(asked(Method::GET, &[]));
        assert!(asked(Method::GET, &[("referer", own)]));
        assert!(asked(Method::GET, &[("origin", own), ("referer", own)]));
        for method in [Method::POST, Method::HEAD, Method::PUT, Method::OPTIONS] {
            assert!(!asked(method, &[("referer", own)]));
        }
        for from in [
            "https://evil.example",
            "http://tauri.localhost.evil.example/",
            "http://evil.localhost/",
            "http://tauri.localhost:8080/",
            "https://tauri.localhost@evil.example/",
            "http://kaze-media.localhost/",
            "http://zephium-media.localhost/",
            "null",
            "",
        ] {
            assert!(!asked(Method::GET, &[("origin", from)]), "{from:?}");
            assert!(!asked(Method::GET, &[("referer", from)]), "{from:?}");
            // One honest header does not speak for another.
            assert!(!asked(Method::GET, &[("referer", own), ("origin", from)]));
            assert!(!asked(Method::GET, &[("origin", own), ("origin", from)]));
        }
    }

    #[test]
    fn a_request_path_is_only_names_the_interface_makes() {
        let digest = "a".repeat(64);
        for path in [
            format!("/01J8ZQ5V2N0000000000000000/{digest}"),
            format!("/clipboard/{digest}.thumb.png"),
            "/account-avatar/staged/a1-B2_c3".into(),
        ] {
            assert_eq!(plain_path(&path), Some(&path[1..]), "{path}");
        }
        for path in [
            "",
            "/",
            "clipboard/a.png",
            "//server/share/a.png",
            "/clipboard/",
            "/clipboard//a.png",
            "/clipboard/../state.sqlite",
            "/clipboard/./a.png",
            "/clipboard/..%2f..%2fstate.sqlite",
            "/clipboard/%2e%2e/state.sqlite",
            "/clipboard/..\\state.sqlite",
            "/clipboard/C:/Windows/win.ini",
            "/C:/Windows/win.ini",
            "/clipboard/a.png:hidden",
            "/clipboard/a.png::$DATA",
            "/clipboard/a png",
            "/clipboard/a\0.png",
            "/clipboard/картинка.png",
        ] {
            assert_eq!(plain_path(path), None, "{path:?}");
        }
        assert_eq!(plain_path(&format!("/{}", "a".repeat(5000))), None);
    }

    #[test]
    fn a_pages_view_has_no_scheme_of_ours_to_load() {
        // Tauri registers it for windows it builds; the engine builds a page's
        // view itself and gives it no custom protocol at all.
        let source = include_str!("../../crates/zephium-engine/src/host/construction.rs");
        assert!(!source.contains("custom_protocol"));
        assert!(!source.contains(SCHEME));
    }

    #[test]
    fn image_sniffing_recognizes_only_admitted_raster_formats() {
        assert_eq!(sniff_image(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(sniff_image(b"GIF89a...."), Some("image/gif"));
        assert_eq!(
            sniff_image(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some("image/webp")
        );
        assert_eq!(
            sniff_image(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            None
        );
        assert_eq!(sniff_image(b"%PDF-1.7"), None);
        assert_eq!(sniff_image(b""), None);
    }
}
