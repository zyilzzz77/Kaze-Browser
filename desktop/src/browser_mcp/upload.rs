//! Files an agent puts into a page. The person confirms every upload: the
//! notice names the files, their sizes, where they lie and the site, in
//! Zephium's words. Sensitive paths are hard-denied after canonicalization,
//! and verbatim `\\?\` prefixes are stripped before passing paths to WebView2
//! CDP `DOM.setFileInputFiles`.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::json;
use tokio::time::{timeout, Instant};
use zephium_browser_mcp::{Answer, Caller, PageTarget, ToolOutput};
use zephium_engine::PageAgentOp;

use super::commands::BrowserMcpAskKind;
use super::handoff::{Reply, Upload, Wanted};
use super::say::{self, failure, site};
use super::tools::{element, Result, Tools, TURN_LIMIT};

const MAX_BYTES: u64 = 100 * 1024 * 1024;
const MAX_FILES: usize = 20;
/// How long one call waits for the person; the server ends it at 50 s.
const PERSON_LIMIT: Duration = Duration::from_secs(30);
/// A drive may be asleep, or gone.
const DISK_LIMIT: Duration = Duration::from_secs(4);

/// One file as it was when the person was asked. Another size or time means
/// that it is no longer what they saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChosenFile {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
}

impl ChosenFile {
    pub(super) fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    pub(super) fn folder(&self) -> String {
        let folder = self.path.parent().unwrap_or(Path::new(""));
        folder.to_string_lossy().into_owned()
    }

    pub(super) fn size_bytes(&self) -> u32 {
        u32::try_from(self.bytes).unwrap_or(u32::MAX)
    }

    #[cfg(test)]
    pub(super) fn test(path: &str) -> Self {
        Self {
            path: path.into(),
            bytes: 1,
            modified: None,
        }
    }
}

/// `C:\...` and nothing else: a network path would sign in to that computer
/// merely by being looked at, and a second colon names a hidden stream.
fn is_on_a_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', _, ..] if drive.is_ascii_alphabetic())
        && !path[2..].contains(':')
}

/// Strips Windows verbatim prefix `\\?\` (rejecting `\\?\UNC\...`) so WebView2
/// CDP `DOM.setFileInputFiles` always receives a standard `C:\...` path.
pub(super) fn normalize_canonical_path(raw: &str) -> Result<String> {
    if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(r"\\?\UNC\") {
        return Err(failure(say::NOT_A_PATH));
    }
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if !is_on_a_drive(stripped) {
        return Err(failure(say::NOT_A_PATH));
    }
    Ok(stripped.to_owned())
}

/// Hard denylist on canonicalized local paths: blocks Zephium profile/vault
/// directories, `.env*` secret files, SSH/cloud keystores, and Windows system
/// directories.
pub(super) fn is_sensitive_path(path: &Path) -> bool {
    let lower = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();

    // 1. Kaze & legacy Zephium profile / vault directories
    if let Ok(appdata) = std::env::var("APPDATA") {
        let base = appdata.trim_end_matches('\\');
        for dir in [
            "io.kazebrowser.app",
            "io.kazebrowser.app.dev",
            "app.zephium",
        ] {
            let roaming = format!("{base}\\{dir}")
                .replace('/', "\\")
                .to_ascii_lowercase();
            if lower == roaming || lower.starts_with(&format!("{roaming}\\")) {
                return true;
            }
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let base = local.trim_end_matches('\\');
        for dir in ["kaze browser", "kaze", "zephium"] {
            let local_dir = format!("{base}\\{dir}")
                .replace('/', "\\")
                .to_ascii_lowercase();
            if lower == local_dir || lower.starts_with(&format!("{local_dir}\\")) {
                return true;
            }
        }
    }
    for marker in [
        "\\appdata\\roaming\\io.kazebrowser.app",
        "\\appdata\\roaming\\io.kazebrowser.app.dev",
        "\\appdata\\roaming\\app.zephium",
        "\\appdata\\local\\kaze browser",
        "\\appdata\\local\\zephium",
    ] {
        if lower.contains(&format!("{marker}\\")) || lower.ends_with(marker) {
            return true;
        }
    }

    // 2. Windows system directories
    let sys_root = std::env::var("SystemRoot")
        .unwrap_or_else(|_| r"C:\Windows".into())
        .trim_end_matches('\\')
        .replace('/', "\\")
        .to_ascii_lowercase();
    if lower == sys_root
        || lower.starts_with(&format!("{sys_root}\\"))
        || lower.starts_with(r"c:\windows\")
        || lower == r"c:\windows"
    {
        return true;
    }

    // 3. Sensitive directory components & secret filenames
    let sensitive_dirs = [".ssh", ".aws", ".gnupg", ".kube", ".azure"];
    let sensitive_files = [
        ".env",
        ".npmrc",
        ".pypirc",
        ".netrc",
        "ntuser.dat",
        "id_rsa",
        "id_ed25519",
        "id_ecdsa",
    ];
    for comp in path.components() {
        if let Component::Normal(os) = comp {
            let seg = os.to_string_lossy().to_ascii_lowercase();
            if sensitive_dirs.contains(&seg.as_str()) {
                return true;
            }
        }
    }
    if let Some(name) = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    {
        if name == ".env" || name.starts_with(".env.") || sensitive_files.contains(&name.as_str()) {
            return true;
        }
    }
    false
}

/// The file itself, with links in its path followed, so that what the person
/// reads is what the page gets.
fn look_up(path: &str) -> Result<ChosenFile> {
    if !is_on_a_drive(path) {
        return Err(failure(say::NOT_A_PATH));
    }
    let no_file = || failure(say::NO_FILE);
    let real = std::fs::canonicalize(path).map_err(|_| no_file())?;
    let real_str = real.to_str().ok_or_else(no_file)?;
    let clean = normalize_canonical_path(real_str)?;
    let clean_path = PathBuf::from(&clean);
    if is_sensitive_path(&clean_path) {
        return Err(failure(say::SENSITIVE_PATH));
    }
    let facts = std::fs::metadata(&clean_path).map_err(|_| no_file())?;
    if !facts.is_file() {
        return Err(no_file());
    }
    if facts.len() > MAX_BYTES {
        return Err(failure(say::FILE_TOO_LARGE));
    }
    Ok(ChosenFile {
        path: clean_path,
        bytes: facts.len(),
        modified: facts.modified().ok(),
    })
}

async fn look_up_all(paths: Vec<String>) -> Result<Vec<ChosenFile>> {
    if paths.is_empty() || paths.len() > MAX_FILES {
        return Err(failure(
            "browser_upload_file accepts between 1 and 20 files.",
        ));
    }
    let looking = tokio::task::spawn_blocking(move || {
        let files: Result<Vec<ChosenFile>> = paths.iter().map(|path| look_up(path)).collect();
        files
    });
    match timeout(DISK_LIMIT, looking).await {
        Ok(Ok(files)) => files,
        _ => Err(failure(say::NO_FILE)),
    }
}

impl Tools {
    pub(super) async fn upload(
        &self,
        caller: Caller,
        tab: Option<String>,
        target: PageTarget,
        paths: Vec<String>,
        began: Instant,
    ) -> Result<Answer> {
        let files = look_up_all(paths.clone()).await?;
        let id = self.resolve(tab.as_deref()).await?;
        let state = self.ready(id).await?;
        let place = site(state.tab.url.as_deref()).ok_or_else(|| failure(say::BLANK))?;
        let wanted = Wanted {
            kind: BrowserMcpAskKind::Upload,
            app: caller.app,
            session: caller.session,
            client: caller.client,
            tab: Some(id),
            site: Some(place.clone()),
            message: String::new(),
            reason: None,
            upload: Some(Upload {
                files: files.clone(),
                target: target.clone(),
            }),
            card_brand: None,
            card_last4: None,
            card_label: None,
            fill_cvv: false,
            sender_filter: None,
            single_use: false,
        };
        let waiting = self
            .asks
            .ask(wanted, self.supervisor.is_pairing())
            .map_err(say::not_asked)?;
        match self.person(Some(id), waiting, began + PERSON_LIMIT).await {
            Reply::Done => {}
            Reply::Waiting => {
                return Ok(Answer {
                    output: ToolOutput::Text("Still waiting for the user to allow the upload. Call browser_upload_file again with the same arguments; the notice stays up meanwhile.".into()),
                    site: Some(place),
                })
            }
            Reply::Declined => return Err(failure(say::UPLOAD_DECLINED)),
            Reply::Withdrawn => return Err(failure(say::WITHDRAWN)),
        }
        let _turn = self.turns.take(id, Instant::now() + TURN_LIMIT / 2).await?;
        // What the person allowed is these files and this site, nothing newer.
        if look_up_all(paths).await? != files {
            return Err(failure(say::FILE_CHANGED));
        }
        let count = files.len();
        let op = PageAgentOp::SetFiles {
            target: element(target),
            paths: files.into_iter().map(|file| file.path).collect(),
            site: place,
        };
        self.change(id, op, true, |_| Ok(json!({ "files_chosen": count })))
            .await
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn only_ordinary_files_on_a_drive_are_taken() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("report.pdf");
        std::fs::write(&file, b"hello").unwrap();
        let own = file.to_str().unwrap();
        let found = look_up(own).unwrap();
        assert_eq!((found.name().as_str(), found.bytes), ("report.pdf", 5));
        assert!(is_on_a_drive(&found.folder()));
        assert!(!found.path.to_string_lossy().starts_with(r"\\?\"));
        // The way there does not matter, only the file.
        let name = folder.path().file_name().unwrap();
        let around = folder.path().join("..").join(name).join("report.pdf");
        assert_eq!(look_up(around.to_str().unwrap()).unwrap(), found);

        let refused = |path: &str| look_up(path).unwrap_err().0;
        for path in [
            "report.pdf",
            r"\\server\share\report.pdf",
            "//server/share/report.pdf",
            r"\\?\C:\report.pdf",
            r"\\.\PhysicalDrive0",
            "C:report.pdf",
            "C:\\",
            &format!("{own}:hidden"),
        ] {
            assert_eq!(refused(path), say::NOT_A_PATH, "{path}");
        }
        assert_eq!(refused(folder.path().to_str().unwrap()), say::NO_FILE);
        assert_eq!(refused(&format!("{own}.gone")), say::NO_FILE);
        let large = folder.path().join("large.bin");
        let made = std::fs::File::create(&large).unwrap();
        made.set_len(MAX_BYTES + 1).unwrap();
        assert_eq!(refused(large.to_str().unwrap()), say::FILE_TOO_LARGE);
        made.set_len(MAX_BYTES).unwrap();
        assert!(look_up(large.to_str().unwrap()).is_ok());
    }

    #[test]
    fn canonical_path_strips_verbatim_prefix_and_blocks_unc() {
        assert_eq!(
            normalize_canonical_path(r"\\?\C:\Users\demo\photo.png").unwrap(),
            r"C:\Users\demo\photo.png"
        );
        assert!(normalize_canonical_path(r"\\?\UNC\server\share\a.png").is_err());
        assert!(normalize_canonical_path(r"\\?\unc\server\share\a.png").is_err());
    }

    #[test]
    fn sensitive_denylist_blocks_vault_env_ssh_and_windows_system() {
        for blocked in [
            r"C:\Users\USER\AppData\Roaming\io.kazebrowser.app\profile.db",
            r"C:\Users\USER\AppData\Local\Kaze Browser\cache.bin",
            r"C:\Users\USER\AppData\Roaming\app.zephium\profile.db",
            r"C:\Users\USER\AppData\Local\Zephium\cache.bin",
            r"C:\Users\USER\Project\.env",
            r"C:\Users\USER\Project\.env.local",
            r"C:\Users\USER\.ssh\id_rsa",
            r"C:\Users\USER\.aws\credentials",
            r"C:\Users\USER\.gnupg\secring.gpg",
            r"C:\Windows\System32\drivers\etc\hosts",
        ] {
            assert!(
                is_sensitive_path(Path::new(blocked)),
                "expected sensitive path block for {blocked}"
            );
        }
        assert!(!is_sensitive_path(Path::new(
            r"C:\Users\USER\Pictures\photo.jpg"
        )));
    }
}
