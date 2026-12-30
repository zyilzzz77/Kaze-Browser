//! Personal GitHub Releases auto-updater IPC and Windows silent installer handoff.
//!
//! Strictly on-demand: no background timers, no persistent HTTP clients, and
//! mandatory SHA-256 verification before any staged installer can be launched.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Manager as _, WebviewWindow};
use zephium_updater::{
    CheckOutcome, DownloadProgress, GithubUpdater, ReleaseInfo, StagedInstaller, UpdateError,
    DEFAULT_UPDATE_REPO,
};

use crate::{authorize, emit_to_privileged, CallerPolicy, Handle, ShutdownCoordinator, MAIN_LABEL};

pub(crate) const EVENT_UPDATER_PROGRESS: &str = "zephium:updater-progress";

static STATE: OnceLock<Mutex<UpdaterState>> = OnceLock::new();

#[derive(Default)]
struct UpdaterState {
    etag: Option<String>,
    last_checked_ms: Option<f64>,
    phase: UpdaterPhase,
    available: Option<ReleaseInfo>,
    staged: Option<StagedInstaller>,
    last_error: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) enum UpdaterPhase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Verified,
    Installing,
    Error,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GithubReleaseView {
    pub tag: String,
    pub version: String,
    pub release_url: String,
    pub published_at: String,
    pub notes: String,
    pub installer_name: String,
    pub installer_size: f64,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedInstallerView {
    pub version: String,
    pub tag: String,
    pub sha256: String,
    pub bytes: f64,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GithubUpdaterInfo {
    pub current_version: String,
    pub repository: String,
    pub supported: bool,
    pub phase: UpdaterPhase,
    pub last_checked_ms: Option<f64>,
    pub release: Option<GithubReleaseView>,
    pub staged: Option<StagedInstallerView>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdaterProgressEvent {
    pub downloaded: f64,
    pub total: f64,
    pub percent: u8,
}

fn state_lock() -> std::sync::MutexGuard<'static, UpdaterState> {
    STATE
        .get_or_init(|| Mutex::new(UpdaterState::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

fn snapshot(app: &AppHandle, state: &UpdaterState) -> GithubUpdaterInfo {
    let current_version = app.package_info().version.to_string();
    let release = state.available.as_ref().map(|r| GithubReleaseView {
        tag: r.tag.clone(),
        version: r.version.clone(),
        release_url: r.release_url.clone(),
        published_at: r.published_at.clone(),
        notes: r.notes.clone(),
        installer_name: r.installer.name.clone(),
        installer_size: r.installer.size as f64,
    });
    let staged = state.staged.as_ref().map(|s| StagedInstallerView {
        version: s.version.clone(),
        tag: s.tag.clone(),
        sha256: s.sha256.clone(),
        bytes: s.bytes as f64,
    });
    GithubUpdaterInfo {
        current_version,
        repository: DEFAULT_UPDATE_REPO.to_owned(),
        supported: cfg!(target_os = "windows") && !crate::updates::is_msix_packaged(),
        phase: state.phase,
        last_checked_ms: state.last_checked_ms,
        release,
        staged,
        error: state.last_error.clone(),
    }
}

fn staging_directory() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Ok(PathBuf::from(local).join("Kaze Browser").join("updates"));
        }
    }
    Ok(std::env::temp_dir().join("kaze-updates"))
}

#[tauri::command]
#[specta::specta]
pub(crate) fn updater_get_info(caller: WebviewWindow) -> Option<GithubUpdaterInfo> {
    if !authorize(&caller, CallerPolicy::Main, "updater_get_info") {
        return None;
    }
    let state = state_lock();
    Some(snapshot(caller.app_handle(), &state))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn updater_check(caller: WebviewWindow) -> Option<GithubUpdaterInfo> {
    if !authorize(&caller, CallerPolicy::Main, "updater_check") {
        return None;
    }
    let app = caller.app_handle().clone();
    if crate::updates::is_msix_packaged() {
        let state = state_lock();
        return Some(snapshot(&app, &state));
    }
    let current_version = app.package_info().version.to_string();

    let etag = {
        let mut state = state_lock();
        if matches!(
            state.phase,
            UpdaterPhase::Checking | UpdaterPhase::Downloading | UpdaterPhase::Installing
        ) {
            return Some(snapshot(&app, &state));
        }
        state.phase = UpdaterPhase::Checking;
        state.last_error = None;
        state.etag.clone()
    };

    let updater = match GithubUpdater::default_personal() {
        Ok(u) => u,
        Err(err) => {
            let mut state = state_lock();
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err.to_string());
            state.last_checked_ms = Some(now_ms());
            return Some(snapshot(&app, &state));
        }
    };

    let result = updater
        .check_latest(&current_version, etag.as_deref())
        .await;
    let mut state = state_lock();
    state.last_checked_ms = Some(now_ms());

    match result {
        Ok((Some(CheckOutcome::UpToDate { .. }), next_etag)) => {
            state.etag = next_etag;
            state.available = None;
            state.staged = None;
            state.phase = UpdaterPhase::UpToDate;
            state.last_error = None;
        }
        Ok((Some(CheckOutcome::UpdateAvailable(release)), next_etag)) => {
            state.etag = next_etag;
            let same_staged = state
                .staged
                .as_ref()
                .is_some_and(|s| s.tag == release.tag && s.path.exists());
            if !same_staged {
                state.staged = None;
            }
            state.available = Some(release);
            state.phase = if same_staged {
                UpdaterPhase::Verified
            } else {
                UpdaterPhase::Available
            };
            state.last_error = None;
        }
        Ok((None, next_etag)) => {
            state.etag = next_etag;
            state.phase = if state.staged.as_ref().is_some_and(|s| s.path.exists()) {
                UpdaterPhase::Verified
            } else if state.available.is_some() {
                UpdaterPhase::Available
            } else {
                UpdaterPhase::UpToDate
            };
            state.last_error = None;
        }
        Err(err) => {
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err.to_string());
        }
    }

    Some(snapshot(&app, &state))
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn updater_download(caller: WebviewWindow) -> Option<GithubUpdaterInfo> {
    if !authorize(&caller, CallerPolicy::Main, "updater_download") {
        return None;
    }
    let app = caller.app_handle().clone();
    if crate::updates::is_msix_packaged() {
        let state = state_lock();
        return Some(snapshot(&app, &state));
    }

    let (release, cancel) = {
        let mut state = state_lock();
        if matches!(
            state.phase,
            UpdaterPhase::Downloading | UpdaterPhase::Installing
        ) {
            return Some(snapshot(&app, &state));
        }
        let Some(release) = state.available.clone() else {
            state.phase = UpdaterPhase::Error;
            state.last_error = Some("No available update to download.".to_owned());
            return Some(snapshot(&app, &state));
        };
        let cancel = Arc::new(AtomicBool::new(false));
        state.phase = UpdaterPhase::Downloading;
        state.last_error = None;
        state.staged = None;
        state.cancel_flag = Some(cancel.clone());
        (release, cancel)
    };

    let updater = match GithubUpdater::default_personal() {
        Ok(u) => u,
        Err(err) => {
            let mut state = state_lock();
            state.cancel_flag = None;
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err.to_string());
            return Some(snapshot(&app, &state));
        }
    };

    let staging_dir = match staging_directory() {
        Ok(dir) => dir,
        Err(err) => {
            let mut state = state_lock();
            state.cancel_flag = None;
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err);
            return Some(snapshot(&app, &state));
        }
    };

    let progress_app = app.clone();
    let result = updater
        .download_and_verify(
            &release,
            &staging_dir,
            cancel,
            move |p: DownloadProgress| {
                emit_to_privileged(
                    &progress_app,
                    MAIN_LABEL,
                    EVENT_UPDATER_PROGRESS,
                    &UpdaterProgressEvent {
                        downloaded: p.downloaded as f64,
                        total: p.total as f64,
                        percent: p.percent,
                    },
                );
            },
        )
        .await;

    let mut state = state_lock();
    state.cancel_flag = None;
    match result {
        Ok(staged) => {
            state.staged = Some(staged);
            state.phase = UpdaterPhase::Verified;
            state.last_error = None;
        }
        Err(UpdateError::Cancelled) => {
            state.staged = None;
            state.phase = UpdaterPhase::Available;
            state.last_error = None;
        }
        Err(err) => {
            state.staged = None;
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err.to_string());
        }
    }

    Some(snapshot(&app, &state))
}

#[tauri::command]
#[specta::specta]
pub(crate) fn updater_cancel_download(caller: WebviewWindow) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "updater_cancel_download") {
        return false;
    }
    let state = state_lock();
    if let Some(flag) = &state.cancel_flag {
        flag.store(true, Ordering::Release);
        return true;
    }
    false
}

#[tauri::command]
#[specta::specta]
pub(crate) fn updater_install_and_restart(caller: WebviewWindow) -> Result<(), String> {
    if !authorize(&caller, CallerPolicy::Main, "updater_install_and_restart") {
        return Err("Unauthorized caller.".to_owned());
    }
    if crate::updates::is_msix_packaged() {
        return Err(
            "Automatic self-updates are managed by Microsoft Store for MSIX installations."
                .to_owned(),
        );
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = caller;
        return Err("Automatic silent installer is supported on Windows only.".to_owned());
    }
    #[cfg(target_os = "windows")]
    {
        let app = caller.app_handle().clone();
        let staged_path = {
            let mut state = state_lock();
            if state.phase != UpdaterPhase::Verified {
                return Err("No SHA-256 verified installer is staged.".to_owned());
            }
            let Some(path) = state.staged.as_ref().map(|s| s.path.clone()) else {
                return Err("No SHA-256 verified installer is staged.".to_owned());
            };
            if !path.is_file() {
                state.staged = None;
                state.phase = UpdaterPhase::Error;
                state.last_error = Some("Staged installer is no longer on disk.".to_owned());
                return Err("Staged installer is no longer on disk.".to_owned());
            }
            state.phase = UpdaterPhase::Installing;
            path
        };

        let current_exe = std::env::current_exe()
            .map_err(|e| format!("failed to resolve current executable: {e}"))?;
        let pid = std::process::id();

        if let Err(err) = spawn_windows_silent_installer(&staged_path, &current_exe, pid) {
            let mut state = state_lock();
            state.phase = UpdaterPhase::Error;
            state.last_error = Some(err.clone());
            return Err(err);
        }

        if let (Some(coordinator), Some(shell)) = (
            app.try_state::<ShutdownCoordinator>(),
            app.try_state::<Handle>(),
        ) {
            let owner = coordinator.inner().clone();
            let exit_app = app.clone();
            let handle = shell.inner().clone();
            crate::resource_close::request(app, move || owner.request(exit_app, handle));
        } else {
            app.exit(0);
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn spawn_windows_silent_installer(
    installer_path: &std::path::Path,
    relaunch_exe: &std::path::Path,
    pid: u32,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;

    let installer = installer_path
        .to_str()
        .ok_or_else(|| "installer path is not valid UTF-8".to_owned())?;
    let relaunch = relaunch_exe
        .to_str()
        .ok_or_else(|| "relaunch path is not valid UTF-8".to_owned())?;

    // Escape single quotes for PowerShell literal strings.
    let ps_installer = installer.replace('\'', "''");
    let ps_relaunch = relaunch.replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; \
         $deadline=(Get-Date).AddSeconds(15); \
         while ((Get-Process -Id {pid} -ErrorAction SilentlyContinue) -and (Get-Date) -lt $deadline) {{ Start-Sleep -Milliseconds 250 }}; \
         $p = Start-Process -FilePath '{ps_installer}' -ArgumentList '/S' -Wait -PassThru; \
         Remove-Item -LiteralPath '{ps_installer}' -Force -ErrorAction SilentlyContinue; \
         if ($p -and $p.ExitCode -eq 0 -and (Test-Path -LiteralPath '{ps_relaunch}')) {{ Start-Process -FilePath '{ps_relaunch}' }}"
    );

    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|e| format!("failed to launch silent installer helper: {e}"))?;

    Ok(())
}
