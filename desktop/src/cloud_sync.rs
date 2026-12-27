//! Cloud & Sync: backups to the person's own Google Drive, and back.
//!
//! `zephium-cloud-sync` talks to Google and seals the vault; this reads and
//! writes the browser's own data and answers the Settings page. The keys to
//! Drive and the passphrase never reach the interface, and nothing here logs
//! an address, a name or any content. Windows alone has the vault this rests
//! on, so elsewhere the page says that it is not available.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, WebviewWindow};
use zephium_app::{Command, Handle};
use zephium_cloud_sync::{Backup, Category, CloudError, Credentials, Endpoints, Route};
use zephium_core::cloud::{CloudPlace, CloudRestored, CloudSpace};
use zephium_core::ids::ProfileId;
use zephium_core::network::ProxyMode;
use zephium_credentials::dpapi::Zeroizing;
use zephium_store::SqliteStore;

use crate::{authorize, emit_to_privileged, shutdown_started, CallerPolicy, EVENT_UI, MAIN_LABEL};

mod content;
mod keep;
mod restore;
mod service;
#[cfg(all(test, windows))]
mod tests;

use content::ListedExtension;
use keep::Hold;
use service::{Asked, Import, Phase, Service, Setup, Stop};

const EVENT: &str = "zephium:cloud-sync";
/// How long the store or the shell may take to answer.
const STORE_ANSWERS_IN: Duration = Duration::from_secs(5);

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

/// What backing up needs of the running browser. Apart so that all of it is
/// tested without one.
pub(crate) trait Host: Send + Sync + 'static {
    /// The Spaces that keep anything; never a private window's.
    fn places(&self) -> Option<Vec<CloudPlace>>;
    fn extensions(&self, storage: ProfileId) -> Vec<ListedExtension>;
    fn restore_spaces(&self, spaces: Vec<CloudSpace>, replace: bool) -> Option<CloudRestored>;
    fn set_setting(&self, key: &str, value: &str);
    fn reload_blocker_sites(&self, storage: ProfileId);
    fn bookmarks_changed(&self);
    /// How requests to Google leave the device.
    fn route(&self) -> Result<Route, CloudError>;
    /// Opens Google's page in a regular tab, in front.
    fn open_page(&self, address: &str) -> bool;
    fn open_sign_in(&self, address: &str, port: u16) -> bool {
        let _ = port;
        self.open_page(address)
    }
    fn close_sign_in(&self, port: u16) {
        let _ = port;
    }
    fn show_settings(&self);
    /// Something the page shows is not as it was.
    fn changed(&self);
}

struct Browser(AppHandle);

impl Browser {
    fn shell(&self) -> Option<Handle> {
        self.0
            .try_state::<Handle>()
            .map(|shell| shell.inner().clone())
    }
}

impl Host for Browser {
    fn places(&self) -> Option<Vec<CloudPlace>> {
        self.shell()?
            .cloud_places()
            .recv_timeout(STORE_ANSWERS_IN)
            .ok()
            // There is always one: none means that nobody answered.
            .filter(|places| !places.is_empty())
    }

    fn extensions(&self, storage: ProfileId) -> Vec<ListedExtension> {
        self.0
            .try_state::<crate::webext::WebExtensions>()
            .map(|extensions| crate::webext::installed(&extensions, storage))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, name, version, enabled)| ListedExtension {
                id,
                name,
                version,
                enabled,
            })
            .collect()
    }

    fn restore_spaces(&self, spaces: Vec<CloudSpace>, replace: bool) -> Option<CloudRestored> {
        self.shell()?
            .restore_cloud_spaces(spaces, replace)
            .recv_timeout(STORE_ANSWERS_IN)
            .ok()
            .flatten()
    }

    fn set_setting(&self, key: &str, value: &str) {
        if let Some(shell) = self.shell() {
            shell.dispatch(Command::SetAppSetting {
                key: key.to_owned(),
                value: value.to_owned(),
            });
        }
    }

    fn reload_blocker_sites(&self, storage: ProfileId) {
        if let Some(shell) = self.shell() {
            shell.dispatch(Command::ReloadBlockerSites(storage));
        }
    }

    fn bookmarks_changed(&self) {
        emit_to_privileged(&self.0, MAIN_LABEL, EVENT_UI, &"bookmarks.changed");
    }

    fn route(&self) -> Result<Route, CloudError> {
        let storage = self
            .shell()
            .and_then(|shell| {
                shell
                    .resolve_space_storage(None)
                    .recv_timeout(STORE_ANSWERS_IN)
                    .ok()
                    .flatten()
            })
            .filter(|space| !space.is_private)
            .map(|space| space.storage_profile)
            .or_else(|| self.places()?.first().map(|place| place.storage))
            .ok_or(CloudError::Local)?;
        let outbound = zephium_engine::outbound_proxy_for(storage);
        Ok(match outbound.mode {
            ProxyMode::System => Route::System,
            ProxyMode::Direct => Route::Direct,
            // Without its proxy a Space sends nothing.
            ProxyMode::Manual => Route::Proxy {
                url: outbound.url.clone().ok_or(CloudError::Offline)?,
                user: outbound.username.clone(),
                password: outbound.password.clone(),
            },
            // Nothing here reads a proxy script.
            ProxyMode::PacUrl => return Err(CloudError::Offline),
        })
    }

    fn open_page(&self, address: &str) -> bool {
        // As a link of another application: in a regular tab of its own, also
        // when a private window or Settings is in front.
        self.shell()
            .is_some_and(|shell| shell.dispatch(Command::OpenExternal(vec![address.to_owned()])))
    }

    fn open_sign_in(&self, address: &str, port: u16) -> bool {
        self.shell().is_some_and(|shell| {
            shell.dispatch(Command::OpenCloudSignIn {
                url: address.to_owned(),
                port,
            })
        })
    }

    fn close_sign_in(&self, port: u16) {
        if let Some(shell) = self.shell() {
            shell.dispatch(Command::CloseCloudSignIn(port));
        }
    }

    fn show_settings(&self) {
        let app = self.0.clone();
        let _ = self.0.run_on_main_thread(move || {
            let _ = crate::execute_command(&app, "settings.cloud");
            crate::external_links::bring_forward(&app);
        });
    }

    fn changed(&self) {
        if let Some(service) = SERVICE.get() {
            emit_to_privileged(
                &self.0,
                MAIN_LABEL,
                EVENT,
                &CloudSyncChanged {
                    status: view(service),
                },
            );
        }
    }
}

/// The client of this build, if it was given one.
fn credentials() -> Option<Credentials> {
    Some(Credentials {
        id: option_env!("ZEPHIUM_GDRIVE_CLIENT_ID")?.to_owned(),
        secret: Zeroizing::new(option_env!("ZEPHIUM_GDRIVE_CLIENT_SECRET")?.to_owned()),
    })
}

pub(crate) fn init(app: &AppHandle, folder: &Path, store: Arc<SqliteStore>) {
    let Ok(endpoints) = Endpoints::google() else {
        return;
    };
    let device: String = std::env::var("COMPUTERNAME")
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let _ = SERVICE.set(Arc::new(Service::new(Setup {
        store,
        host: Arc::new(Browser(app.clone())),
        folder: folder.to_owned(),
        version: app.package_info().version.to_string(),
        device,
        credentials: credentials(),
        endpoints,
    })));
}

/// A page of a regular window was opened. Most of the time this is two reads
/// of memory and nothing more: not connected, switched off, a backup running
/// or one that ran within the last minute. Only then is a store looked at, on
/// another thread, and only a difference is taken to Google.
pub(crate) fn page_visited() {
    let Some(service) = SERVICE.get() else {
        return;
    };
    if let Some(pass) = service.knock() {
        tauri::async_runtime::spawn(service.clone().opened(pass));
    }
}

// ── What the page is told ────────────────────────────────────────────────

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CloudCategory {
    Bookmarks,
    Passwords,
    Settings,
    Spaces,
    Adblock,
    Extensions,
}

impl From<Category> for CloudCategory {
    fn from(category: Category) -> Self {
        match category {
            Category::Bookmarks => Self::Bookmarks,
            Category::Passwords => Self::Passwords,
            Category::Settings => Self::Settings,
            Category::Spaces => Self::Spaces,
            Category::Adblock => Self::Adblock,
            Category::Extensions => Self::Extensions,
        }
    }
}

impl From<CloudCategory> for Category {
    fn from(category: CloudCategory) -> Self {
        match category {
            CloudCategory::Bookmarks => Self::Bookmarks,
            CloudCategory::Passwords => Self::Passwords,
            CloudCategory::Settings => Self::Settings,
            CloudCategory::Spaces => Self::Spaces,
            CloudCategory::Adblock => Self::Adblock,
            CloudCategory::Extensions => Self::Extensions,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudCategoryView {
    pub category: CloudCategory,
    /// Whether it is part of the backup.
    pub enabled: bool,
    pub items: u32,
    /// There is something the backup does not have yet.
    pub changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CloudPhase {
    Idle,
    SigningIn,
    Connecting,
    Looking,
    Sealing,
    Uploading,
    Finishing,
    Downloading,
    Restoring,
}

/// Why nothing is backed up by itself until the person has chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CloudHold {
    /// Drive holds a backup this computer did not make.
    Found {
        version: String,
        device: String,
        saved_at: String,
    },
    /// These are empty here, and not in the backup.
    Emptied { categories: Vec<CloudCategory> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CloudProblem {
    /// Another backup or restore is under way.
    Busy,
    /// The person has to choose first.
    Held,
    NeedsPassphrase,
    WrongPassphrase,
    WeakPassphrase,
    Cancelled,
    TimedOut,
    Denied,
    MissingPermission,
    SignedOut,
    Offline,
    GoogleBusy,
    DriveFull,
    Gone,
    Unreadable,
    TooLarge,
    Unavailable,
    Failed,
}

impl From<CloudError> for CloudProblem {
    fn from(error: CloudError) -> Self {
        match error {
            CloudError::NoClient => Self::Unavailable,
            CloudError::Cancelled => Self::Cancelled,
            CloudError::TimedOut => Self::TimedOut,
            CloudError::Denied => Self::Denied,
            CloudError::MissingPermission => Self::MissingPermission,
            CloudError::SignedOut => Self::SignedOut,
            CloudError::Offline => Self::Offline,
            CloudError::Busy => Self::GoogleBusy,
            CloudError::Full => Self::DriveFull,
            CloudError::Gone => Self::Gone,
            CloudError::Malformed => Self::Unreadable,
            CloudError::TooLarge => Self::TooLarge,
            CloudError::WrongPassphrase => Self::WrongPassphrase,
            CloudError::WeakPassphrase => Self::WeakPassphrase,
            CloudError::Refused | CloudError::Local => Self::Failed,
        }
    }
}

impl From<Stop> for CloudProblem {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Failed(error) => error.into(),
            Stop::Busy => Self::Busy,
            Stop::Held => Self::Held,
            Stop::NeedsPassphrase => Self::NeedsPassphrase,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudSyncStatus {
    /// Whether this build and system can do it at all.
    pub available: bool,
    pub connected: bool,
    /// A sign-in flow is currently active and can be cancelled.
    pub signing_in: bool,
    /// Google no longer takes the sign-in.
    pub expired: bool,
    pub name: String,
    pub email: String,
    pub folder: String,
    /// The folder is there, so it can be opened.
    pub has_folder: bool,
    /// Unix seconds, or none before the first backup.
    pub saved_at: Option<String>,
    pub auto_backup: bool,
    pub categories: Vec<CloudCategoryView>,
    /// Whether an enabled category has something new.
    pub changes: bool,
    pub phase: CloudPhase,
    /// The category under way while uploading.
    pub at: Option<CloudCategory>,
    pub hold: Option<CloudHold>,
    /// A passphrase is known now, so logins are backed up.
    pub has_passphrase: bool,
    /// It will still be known after a restart.
    pub remembers_passphrase: bool,
    pub problem: Option<CloudProblem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "zephium:cloud-sync")]
pub(crate) struct CloudSyncChanged {
    pub status: CloudSyncStatus,
}

fn view(service: &Service) -> CloudSyncStatus {
    let remembers = service.remembers();
    let live = service.live();
    let categories: Vec<CloudCategoryView> = Category::ALL
        .into_iter()
        .map(|category| CloudCategoryView {
            category: category.into(),
            enabled: !live.choices.off.contains(&category),
            items: live
                .look
                .prints
                .get(&category)
                .map_or(0, |print| u32::try_from(print.items).unwrap_or(u32::MAX)),
            changed: live.look.diff.changed.contains(&category),
        })
        .collect();
    let account = live.signed.as_ref().map(|signed| signed.account.clone());
    let (phase, at) = match live.phase {
        Phase::Idle => (CloudPhase::Idle, None),
        Phase::SigningIn => (CloudPhase::SigningIn, None),
        Phase::Connecting => (CloudPhase::Connecting, None),
        Phase::Looking => (CloudPhase::Looking, None),
        Phase::Sealing => (CloudPhase::Sealing, None),
        Phase::Uploading(category) => (CloudPhase::Uploading, Some(category.into())),
        Phase::Finishing => (CloudPhase::Finishing, None),
        Phase::Downloading => (CloudPhase::Downloading, None),
        Phase::Restoring => (CloudPhase::Restoring, None),
    };
    CloudSyncStatus {
        available: service.available(),
        connected: account.is_some(),
        signing_in: live.sign_in.is_some(),
        expired: live.expired,
        changes: categories.iter().any(|one| {
            one.enabled
                && one.changed
                && (one.category != CloudCategory::Passwords || live.phrase.is_some())
        }),
        categories,
        folder: service.folder(),
        has_folder: !live.state.layout.root.is_empty(),
        saved_at: (live.state.synced.saved_at > 0).then(|| live.state.synced.saved_at.to_string()),
        auto_backup: live.choices.auto,
        phase,
        at,
        hold: live.state.hold.as_ref().map(|hold| match hold {
            Hold::Found {
                version,
                device,
                saved_at,
            } => CloudHold::Found {
                version: version.clone(),
                device: device.clone(),
                saved_at: saved_at.to_string(),
            },
            Hold::Emptied(categories) => CloudHold::Emptied {
                categories: categories.iter().copied().map(Into::into).collect(),
            },
        }),
        has_passphrase: live.phrase.is_some(),
        remembers_passphrase: remembers,
        problem: live.problem.map(Into::into),
        name: account
            .as_ref()
            .map(|account| account.name.clone())
            .unwrap_or_default(),
        email: account.map(|account| account.email).unwrap_or_default(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudBackupEntry {
    pub category: CloudCategory,
    pub items: u32,
}

/// One backup in Drive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudBackup {
    pub folder_id: String,
    pub folder: String,
    pub version: String,
    pub device: String,
    /// Unix seconds.
    pub saved_at: String,
    pub categories: Vec<CloudBackupEntry>,
}

fn listed(backup: Backup) -> Option<CloudBackup> {
    // One that was never finished has nothing to restore.
    let manifest = backup.manifest?;
    Some(CloudBackup {
        folder: zephium_cloud_sync::folder_name(&backup.version),
        folder_id: backup.folder,
        version: backup.version,
        device: manifest
            .device
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect(),
        saved_at: manifest.saved_at.to_string(),
        categories: manifest
            .categories
            .into_iter()
            .map(|(category, entry)| CloudBackupEntry {
                category: category.into(),
                items: u32::try_from(entry.items).unwrap_or(u32::MAX),
            })
            .collect(),
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudImportInput {
    pub folder_id: String,
    pub categories: Vec<CloudCategory>,
    pub replace: bool,
    pub passphrase: Option<String>,
    pub remember: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct CloudImportReport {
    /// How many things each category gained or had changed.
    pub changed: Vec<CloudBackupEntry>,
    /// Names of extensions to install again by hand.
    pub extensions: Vec<String>,
}

// ── Commands ─────────────────────────────────────────────────────────────

fn service(caller: &WebviewWindow, command: &str) -> Result<Arc<Service>, CloudProblem> {
    if !authorize(caller, CallerPolicy::Main, command) || shutdown_started(caller.app_handle()) {
        return Err(CloudProblem::Unavailable);
    }
    SERVICE
        .get()
        .filter(|service| service.available())
        .cloned()
        .ok_or(CloudProblem::Unavailable)
}

/// What the page shows, with everything looked at afresh.
#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_status(caller: WebviewWindow) -> Option<CloudSyncStatus> {
    if !authorize(&caller, CallerPolicy::Main, "cloud_sync_status") {
        return None;
    }
    let service = SERVICE.get()?.clone();
    if service.available() {
        service.look_again().await;
    }
    Some(view(&service))
}

/// Compares what there is with the backup. Asks nothing of Google.
#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_check_changes(
    caller: WebviewWindow,
) -> Result<CloudSyncStatus, CloudProblem> {
    let service = service(&caller, "cloud_sync_check_changes")?;
    service.look_again().await;
    Ok(view(&service))
}

/// Opens Google's page in a tab and waits for the answer.
#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_connect(caller: WebviewWindow) -> Result<(), CloudProblem> {
    service(&caller, "cloud_sync_connect")?
        .sign_in()
        .await
        .map_err(Into::into)
}

#[tauri::command]
#[specta::specta]
pub(crate) fn cloud_sync_cancel(caller: WebviewWindow) -> bool {
    service(&caller, "cloud_sync_cancel")
        .map(|service| service.cancel())
        .is_ok()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_disconnect(caller: WebviewWindow) -> Result<(), CloudProblem> {
    service(&caller, "cloud_sync_disconnect")?.sign_out().await;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_set_preferences(
    caller: WebviewWindow,
    auto_backup: bool,
    categories: Vec<CloudCategory>,
) -> Result<(), CloudProblem> {
    let service = service(&caller, "cloud_sync_set_preferences")?;
    let on: BTreeSet<Category> = categories.into_iter().map(Into::into).collect();
    service
        .choose(keep::Choices {
            auto: auto_backup,
            off: Category::ALL
                .into_iter()
                .filter(|category| !on.contains(category))
                .collect(),
        })
        .map_err(Into::into)
}

/// Takes the passphrase logins and cards are sealed with, or forgets it.
#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_set_passphrase(
    caller: WebviewWindow,
    passphrase: Option<String>,
    remember: bool,
) -> Result<(), CloudProblem> {
    let phrase = passphrase.map(Zeroizing::new);
    service(&caller, "cloud_sync_set_passphrase")?
        .set_phrase(phrase, remember)
        .map_err(Into::into)
}

/// Backs up what changed. `overwrite` says that the person saw what is in
/// Drive and wants this computer's in its place.
#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_export(
    caller: WebviewWindow,
    categories: Vec<CloudCategory>,
    overwrite: bool,
) -> Result<(), CloudProblem> {
    service(&caller, "cloud_sync_export")?
        .ask(Asked {
            categories: categories.into_iter().map(Into::into).collect(),
            overwrite,
        })
        .await
        .map_err(Into::into)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_list_backups(
    caller: WebviewWindow,
) -> Result<Vec<CloudBackup>, CloudProblem> {
    let backups = service(&caller, "cloud_sync_list_backups")?
        .backups()
        .await?;
    Ok(backups.into_iter().filter_map(listed).collect())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn cloud_sync_import(
    caller: WebviewWindow,
    input: CloudImportInput,
) -> Result<CloudImportReport, CloudProblem> {
    let passphrase = input.passphrase.map(Zeroizing::new);
    let restored = service(&caller, "cloud_sync_import")?
        .restore(Import {
            folder: input.folder_id,
            categories: input.categories.into_iter().map(Into::into).collect(),
            replace: input.replace,
            passphrase,
            remember: input.remember,
        })
        .await?;
    Ok(CloudImportReport {
        changed: restored
            .changed
            .into_iter()
            .map(|(category, items)| CloudBackupEntry {
                category: category.into(),
                items,
            })
            .collect(),
        extensions: restored
            .extensions
            .into_iter()
            .map(|one| {
                one.name
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(120)
                    .collect()
            })
            .collect(),
    })
}

/// Opens this version's folder in Drive, in a tab.
#[tauri::command]
#[specta::specta]
pub(crate) fn cloud_sync_open_drive_folder(caller: WebviewWindow) -> bool {
    let Ok(service) = service(&caller, "cloud_sync_open_drive_folder") else {
        return false;
    };
    let folder = service.live().state.layout.root.clone();
    // Drive's own word, put in an address.
    !folder.is_empty()
        && folder
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        && service
            .host
            .open_page(&format!("https://drive.google.com/drive/folders/{folder}"))
}
