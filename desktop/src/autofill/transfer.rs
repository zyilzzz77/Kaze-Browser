//! Saved passwords in from another browser's CSV file, and out as one.
//!
//! The passwords never reach the interface: it is told only how many a file
//! holds, and answers whether to save them. Until it does they wait here, in
//! memory wiped when dropped, for a few minutes at most.

use std::io::Read as _;
use std::path::PathBuf;

use zephium_core::password_csv::{self, ImportPlan, ImportedLogin, PasswordCsvError};

use super::*;

/// How long a read file waits to be confirmed.
const PENDING_FOR: Duration = Duration::from_secs(300);
/// Logins written in one step, so the vault answers others in between.
const BATCH: usize = 200;

/// One file dialog, and one read of the vault, at a time.
static ADMISSION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static NEXT_TICKET: AtomicU32 = AtomicU32::new(1);

struct PendingImport {
    ticket: u32,
    storage_profile: ProfileId,
    writes: Vec<ImportedLogin>,
}

fn pending() -> &'static Mutex<Option<PendingImport>> {
    static PENDING: Mutex<Option<PendingImport>> = Mutex::new(None);
    &PENDING
}

/// Takes the import `ticket` stands for, leaving a newer one alone.
fn take_pending(ticket: u32) -> Option<PendingImport> {
    let mut slot = pending().lock().unwrap_or_else(|p| p.into_inner());
    slot.take_if(|import| import.ticket == ticket)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PasswordTransferProblem {
    /// A private window keeps no passwords.
    Private,
    /// The vault needs Windows' own encryption.
    Unsupported,
    TooLarge,
    /// Not a password export this browser can read.
    UnknownFormat,
    /// The vault, the file or the dialog could not be used.
    Failed,
}

impl From<PasswordCsvError> for PasswordTransferProblem {
    fn from(error: PasswordCsvError) -> Self {
        match error {
            PasswordCsvError::TooLarge => Self::TooLarge,
            PasswordCsvError::NotText | PasswordCsvError::UnknownFormat => Self::UnknownFormat,
        }
    }
}

/// What a file would change, for the person to confirm. Counts only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub(crate) struct PasswordImportPreview {
    pub ticket: u32,
    pub found: u32,
    pub new: u32,
    pub updated: u32,
    pub duplicates: u32,
    pub insecure: u32,
    pub invalid: u32,
    pub other_kinds: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum PasswordImportRead {
    Ready { preview: PasswordImportPreview },
    Cancelled,
    Problem { problem: PasswordTransferProblem },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum PasswordImportOutcome {
    /// `left_out` found the vault full or could not be encrypted.
    Saved {
        saved: u32,
        left_out: u32,
    },
    /// Waited too long, or another file was chosen since.
    Expired,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum PasswordExportOutcome {
    /// `left_out` could not be decrypted.
    Saved {
        saved: u32,
        left_out: u32,
    },
    Cancelled,
    Problem {
        problem: PasswordTransferProblem,
    },
}

/// The Space whose vault is meant, unless it keeps none.
fn vault_of(shell: &Handle, space: Option<&str>) -> Result<ProfileId, PasswordTransferProblem> {
    if !cfg!(windows) {
        return Err(PasswordTransferProblem::Unsupported);
    }
    let info = resolve_space(shell, space).ok_or(PasswordTransferProblem::Failed)?;
    if info.is_private {
        return Err(PasswordTransferProblem::Private);
    }
    Ok(info.storage_profile)
}

fn read_file(path: &std::path::Path) -> Result<Zeroizing<Vec<u8>>, PasswordTransferProblem> {
    let failed = |_| PasswordTransferProblem::Failed;
    let file = std::fs::File::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    if size > password_csv::MAX_PASSWORD_CSV_BYTES {
        return Err(PasswordTransferProblem::TooLarge);
    }
    // Room for all of it from the start: a buffer that grows leaves copies.
    let room = usize::try_from(size).map_err(|_| PasswordTransferProblem::TooLarge)? + 1;
    let mut bytes = Zeroizing::new(Vec::with_capacity(room));
    file.take(size + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > size {
        return Err(PasswordTransferProblem::Failed);
    }
    Ok(bytes)
}

fn logins_of(
    store: &SqliteStore,
    vault: ProfileId,
) -> Result<Vec<zephium_store::StoredLoginRecord>, PasswordTransferProblem> {
    match store.autofill_call(vault, AutofillStoreCall::ListLogins { origin: None }) {
        AutofillStoreReply::Logins(logins) => Ok(logins),
        _ => Err(PasswordTransferProblem::Failed),
    }
}

/// Reads a file and settles it against the vault. Only the passwords of
/// logins the file also names are decrypted.
fn plan_import(
    store: &SqliteStore,
    vault: ProfileId,
    bytes: &[u8],
) -> Result<(ImportPlan, PasswordImportPreview), PasswordTransferProblem> {
    let read = password_csv::parse(bytes)?;
    let saved: std::collections::HashMap<_, _> = logins_of(store, vault)?
        .into_iter()
        .map(|login| ((login.origin, login.username), login.password_enc))
        .collect();
    let skipped = read.skipped;
    let found = u32::try_from(read.logins.len()).unwrap_or(u32::MAX);
    let plan = password_csv::plan(read.logins, |origin, username| {
        let sealed = saved.get(&(origin.as_str().to_owned(), username.to_owned()))?;
        // One that no longer opens is replaced by the file's.
        Some(unseal_secret(sealed, PURPOSE_LOGIN).unwrap_or_default())
    });
    let preview = PasswordImportPreview {
        ticket: 0,
        found: found + skipped.insecure + skipped.invalid,
        new: plan.new,
        updated: plan.updated,
        duplicates: plan.duplicates,
        insecure: skipped.insecure,
        invalid: skipped.invalid,
        other_kinds: skipped.other_kinds,
    };
    Ok((plan, preview))
}

/// Encrypts and writes logins in batches; answers how many the vault took.
fn write_logins(store: &SqliteStore, vault: ProfileId, writes: &[ImportedLogin]) -> Option<u32> {
    let mut saved = 0;
    for batch in writes.chunks(BATCH) {
        let inputs = batch
            .iter()
            .filter_map(|login| {
                Some(UpsertLoginInput {
                    id: None,
                    origin: login.origin.as_str().to_owned(),
                    username: login.username.clone(),
                    password_enc: seal_secret(login.password.as_bytes(), PURPOSE_LOGIN).ok()?,
                })
            })
            .collect();
        match store.autofill_call(vault, AutofillStoreCall::ImportLogins(inputs)) {
            AutofillStoreReply::Count(count) => saved += count,
            _ if saved == 0 => return None,
            _ => break,
        }
    }
    Some(saved)
}

/// The whole vault as a file's text, how many logins it holds and how many
/// would not open.
fn export_text(
    store: &SqliteStore,
    vault: ProfileId,
) -> Result<(Zeroizing<String>, u32, u32), PasswordTransferProblem> {
    let logins = logins_of(store, vault)?;
    let total = logins.len();
    let open: Vec<_> = logins
        .into_iter()
        .filter_map(|login| {
            let origin = NormalizedOrigin::from_url(&login.origin).ok()?;
            let password = unseal_secret(&login.password_enc, PURPOSE_LOGIN).ok()?;
            Some((origin, login.username, password))
        })
        .collect();
    let room = open
        .iter()
        .map(|(origin, username, password)| password_csv::login_bytes(origin, username, password))
        .sum::<usize>();
    let mut text = Zeroizing::new(String::with_capacity(
        password_csv::EXPORT_HEADER.len() + room,
    ));
    text.push_str(password_csv::EXPORT_HEADER);
    for (origin, username, password) in &open {
        password_csv::write_login(origin, username, password, &mut text);
    }
    let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    Ok((text, count(open.len()), count(total - open.len())))
}

fn picked(path: Option<tauri_plugin_dialog::FilePath>) -> Option<PathBuf> {
    path.and_then(|path| path.into_path().ok())
}

/// Asks for a file and reads it. Nothing is saved until
/// [`autofill_import_confirm`] is given the ticket it answers with.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_import_read(
    caller: WebviewWindow,
    space_id: Option<String>,
) -> PasswordImportRead {
    use tauri_plugin_dialog::DialogExt as _;
    let problem = |problem| PasswordImportRead::Problem { problem };
    let app = caller.app_handle().clone();
    if !authorize(&caller, CallerPolicy::Main, "autofill_import_read") || shutdown_started(&app) {
        return problem(PasswordTransferProblem::Failed);
    }
    let (Ok(_permit), Some(store), Some(shell)) = (
        ADMISSION.try_acquire(),
        APP_STORE.get().cloned(),
        app.try_state::<Handle>().map(|shell| shell.inner().clone()),
    ) else {
        return problem(PasswordTransferProblem::Failed);
    };
    let read = tauri::async_runtime::spawn_blocking(move || {
        let vault = vault_of(&shell, space_id.as_deref())?;
        let file = app.dialog().file().add_filter("CSV", &["csv"]);
        let Some(path) = picked(file.blocking_pick_file()) else {
            return Ok(None);
        };
        let bytes = read_file(&path)?;
        let (plan, mut preview) = plan_import(&store, vault, &bytes)?;
        preview.ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        *pending().lock().unwrap_or_else(|p| p.into_inner()) = Some(PendingImport {
            ticket: preview.ticket,
            storage_profile: vault,
            writes: plan.writes,
        });
        Ok(Some(preview))
    })
    .await
    .unwrap_or(Err(PasswordTransferProblem::Failed));
    match read {
        Ok(Some(preview)) => {
            let ticket = preview.ticket;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(PENDING_FOR).await;
                drop(take_pending(ticket));
            });
            PasswordImportRead::Ready { preview }
        }
        Ok(None) => PasswordImportRead::Cancelled,
        Err(reason) => problem(reason),
    }
}

/// Saves the logins of the file `ticket` stands for.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_import_confirm(
    caller: WebviewWindow,
    ticket: u32,
) -> PasswordImportOutcome {
    if !authorize(&caller, CallerPolicy::Main, "autofill_import_confirm")
        || shutdown_started(caller.app_handle())
    {
        return PasswordImportOutcome::Failed;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return PasswordImportOutcome::Failed;
    };
    let Some(import) = take_pending(ticket) else {
        return PasswordImportOutcome::Expired;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let wanted = u32::try_from(import.writes.len()).unwrap_or(u32::MAX);
        match write_logins(&store, import.storage_profile, &import.writes) {
            Some(saved) => PasswordImportOutcome::Saved {
                saved,
                left_out: wanted.saturating_sub(saved),
            },
            None => PasswordImportOutcome::Failed,
        }
    })
    .await
    .unwrap_or(PasswordImportOutcome::Failed)
}

/// Forgets a file that was read and not confirmed.
#[tauri::command]
#[specta::specta]
pub(crate) fn autofill_import_discard(caller: WebviewWindow, ticket: u32) -> bool {
    authorize(&caller, CallerPolicy::Main, "autofill_import_discard")
        && take_pending(ticket).is_some()
}

/// Writes the vault's logins, unencrypted, where the person says.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_export(
    caller: WebviewWindow,
    space_id: Option<String>,
) -> PasswordExportOutcome {
    use tauri_plugin_dialog::DialogExt as _;
    let problem = |problem| PasswordExportOutcome::Problem { problem };
    let app = caller.app_handle().clone();
    if !authorize(&caller, CallerPolicy::Main, "autofill_export") || shutdown_started(&app) {
        return problem(PasswordTransferProblem::Failed);
    }
    let (Ok(_permit), Some(store), Some(shell)) = (
        ADMISSION.try_acquire(),
        APP_STORE.get().cloned(),
        app.try_state::<Handle>().map(|shell| shell.inner().clone()),
    ) else {
        return problem(PasswordTransferProblem::Failed);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let vault = vault_of(&shell, space_id.as_deref())?;
        let file = app
            .dialog()
            .file()
            .set_file_name("Zephium passwords.csv")
            .add_filter("CSV", &["csv"]);
        // Asked before anything is decrypted, so nothing waits on the dialog.
        let Some(path) = picked(file.blocking_save_file()) else {
            return Ok(PasswordExportOutcome::Cancelled);
        };
        let (text, saved, left_out) = export_text(&store, vault)?;
        crate::data_export::write_export(&path, text.as_bytes())
            .map_err(|_| PasswordTransferProblem::Failed)?;
        Ok(PasswordExportOutcome::Saved { saved, left_out })
    })
    .await
    .unwrap_or(Err(PasswordTransferProblem::Failed))
    .unwrap_or_else(problem)
}

#[cfg(all(test, windows))]
mod tests {
    use super::super::tests::vault;
    use super::*;

    #[test]
    fn a_file_is_saved_encrypted_and_exports_back_the_same() {
        let (dir, store, profile) = vault();
        let first = "name,url,username,password,note\nA,https://a.example/x,ann,ImportSecret!1,\nB,https://b.example,bob,\"comma, \"\"quote\"\"\",\n";
        let (plan, preview) = plan_import(&store, profile, first.as_bytes()).unwrap();
        assert_eq!((preview.found, preview.new, preview.updated), (2, 2, 0));
        assert_eq!(write_logins(&store, profile, &plan.writes), Some(2));

        // The same file again changes nothing; one new password is an update.
        let (plan, preview) = plan_import(&store, profile, first.as_bytes()).unwrap();
        assert!(plan.writes.is_empty());
        assert_eq!(preview.duplicates, 2);
        let second =
            "url,username,password\nhttps://a.example,ann,ImportSecret!2\nhttp://a.example,ann,x\n";
        let (plan, preview) = plan_import(&store, profile, second.as_bytes()).unwrap();
        assert_eq!((preview.updated, preview.insecure), (1, 1));
        assert_eq!(write_logins(&store, profile, &plan.writes), Some(1));

        let (text, saved, left_out) = export_text(&store, profile).unwrap();
        assert_eq!((saved, left_out), (2, 0));
        assert_eq!(
            text.as_str(),
            "name,url,username,password,note\r\na.example,https://a.example,ann,ImportSecret!2,\r\nb.example,https://b.example,bob,\"comma, \"\"quote\"\"\",\r\n"
        );

        assert!(store.flush());
        drop(store);
        for name in ["meta.sqlite", "meta.sqlite-wal", "meta.sqlite-shm"] {
            let Ok(raw) = std::fs::read(dir.path().join(name)) else {
                continue;
            };
            assert!(!raw.windows(13).any(|part| part == b"ImportSecret!"));
        }
    }

    #[test]
    fn a_ticket_takes_only_its_own_import_and_once() {
        let import = |ticket| PendingImport {
            ticket,
            storage_profile: ProfileId::generate(),
            writes: Vec::new(),
        };
        *pending().lock().unwrap() = Some(import(u32::MAX));
        assert!(take_pending(1).is_none());
        assert!(take_pending(u32::MAX).is_some());
        assert!(take_pending(u32::MAX).is_none());
    }

    #[test]
    fn a_file_too_large_or_of_another_kind_is_refused() {
        let (dir, store, profile) = vault();
        let path = dir.path().join("large.csv");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(password_csv::MAX_PASSWORD_CSV_BYTES + 1)
            .unwrap();
        assert_eq!(
            read_file(&path).err(),
            Some(PasswordTransferProblem::TooLarge)
        );
        assert_eq!(
            plan_import(&store, profile, b"date,title,url\n").err(),
            Some(PasswordTransferProblem::UnknownFormat)
        );
    }
}
