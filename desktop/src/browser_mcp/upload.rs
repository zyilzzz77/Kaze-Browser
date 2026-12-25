//! Files an agent puts into a page. The person confirms every upload: the
//! notice names the files, where they lie and the site, in Zephium's words.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::json;
use tokio::time::{timeout, Instant};
use zephium_browser_mcp::{Answer, Caller, PageTarget, ToolOutput};
use zephium_engine::PageAgentOp;

use super::handoff::{Reply, Upload, Wanted};
use super::say::{self, failure, site};
use super::tools::{element, Result, Tools, TURN_LIMIT};

const MAX_BYTES: u64 = 100 * 1024 * 1024;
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

/// The file itself, with links in its path followed, so that what the person
/// reads is what the page gets.
fn look_up(path: &str) -> Result<ChosenFile> {
    if !is_on_a_drive(path) {
        return Err(failure(say::NOT_A_PATH));
    }
    let no_file = || failure(say::NO_FILE);
    let real = std::fs::canonicalize(path).map_err(|_| no_file())?;
    let real = real.to_str().ok_or_else(no_file)?;
    let real = real.strip_prefix(r"\\?\").unwrap_or(real);
    if !is_on_a_drive(real) {
        return Err(failure(say::NOT_A_PATH));
    }
    let facts = std::fs::metadata(real).map_err(|_| no_file())?;
    if !facts.is_file() {
        return Err(no_file());
    }
    if facts.len() > MAX_BYTES {
        return Err(failure(say::FILE_TOO_LARGE));
    }
    Ok(ChosenFile {
        path: real.into(),
        bytes: facts.len(),
        modified: facts.modified().ok(),
    })
}

async fn look_up_all(paths: Vec<String>) -> Result<Vec<ChosenFile>> {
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
            app: caller.app,
            session: caller.session,
            client: caller.client,
            tab: Some(id),
            site: Some(place.clone()),
            message: String::new(),
            upload: Some(Upload {
                files: files.clone(),
                target: target.clone(),
            }),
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
}
