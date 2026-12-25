//! Claude Code is the one app told through its own command line: every open
//! session writes `.claude.json`, under a lock that only it knows.
//!
//! This runs that one program with a closed set of arguments and nothing
//! else. `mcp list` and `mcp get` are never asked: they start every server.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::{file, state_of, App, Places, Refused, State, NAME};

/// Above the wait of the program for its own lock.
pub(super) const LIMIT: Duration = Duration::from_secs(30);
/// The file holds the history of every project.
pub(super) const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// A session may be replacing the file just as we look.
const LOOKS: u32 = 10;
const LOOK_PAUSE: Duration = Duration::from_millis(50);

pub(super) fn settings(places: &Places) -> PathBuf {
    places
        .claude_dir
        .as_ref()
        .unwrap_or(&places.home)
        .join(".claude.json")
}

/// The real program before the script that starts it: a script goes through
/// `cmd.exe`.
pub(super) fn program(places: &Places) -> Option<PathBuf> {
    let store = |folder: &Path| {
        // The desktop app's alias would open its window.
        folder
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("WindowsApps"))
    };
    let folders = || places.path.iter().filter(|folder| !store(folder));
    let packaged = r"node_modules\@anthropic-ai\claude-code\bin\claude.exe";
    folders()
        .map(|folder| folder.join("claude.exe"))
        .chain(
            folders()
                .filter(|folder| folder.join("claude.cmd").is_file())
                .map(|folder| folder.join(packaged)),
        )
        .chain(folders().map(|folder| folder.join("claude.cmd")))
        .find(|file| file.is_file())
}

pub(super) async fn install(
    places: &Places,
    app: &'static App,
    ours: &str,
    limit: Duration,
) -> Result<Option<String>, Refused> {
    let claude = program(places).ok_or(Refused::NotInstalled)?;
    let state = settled(places, app, ours).await?;
    if state == State::Connected {
        return Ok(None);
    }
    let mut backup = None;
    // `mcp add` refuses a name that is taken.
    if state != State::Ready {
        let settings = settings(places);
        backup = blocking(move || file::back_up(&settings, MAX_BYTES)).await?;
        run(
            places,
            &claude,
            &["mcp", "remove", "--scope", "user", NAME],
            limit,
        )
        .await?;
    }
    let mut add = vec!["mcp", "add", "--scope", "user", NAME, "--", ours];
    add.extend(super::arguments(app.id));
    run(places, &claude, &add, limit).await?;
    // The file has the last word, not the exit code.
    match settled(places, app, ours).await? {
        State::Connected => Ok(backup.map(|backup| places.shown(&backup))),
        _ => Err(Refused::CommandFailed),
    }
}

pub(super) async fn remove(
    places: &Places,
    app: &'static App,
    limit: Duration,
) -> Result<(), Refused> {
    let ours = |state| matches!(state, State::Connected | State::OldPath);
    if !ours(settled(places, app, "").await?) {
        return Ok(());
    }
    let claude = program(places).ok_or(Refused::NotInstalled)?;
    run(
        places,
        &claude,
        &["mcp", "remove", "--scope", "user", NAME],
        limit,
    )
    .await?;
    if ours(settled(places, app, "").await?) {
        return Err(Refused::CommandFailed);
    }
    Ok(())
}

/// What the file says, once it can be read.
async fn settled(places: &Places, app: &'static App, ours: &str) -> Result<State, Refused> {
    let mut look = 1;
    loop {
        let (places, ours) = (places.clone(), ours.to_owned());
        let state = blocking(move || Ok(state_of(&places, app, &ours).0)).await?;
        if state != State::Unreadable {
            return Ok(state);
        }
        if look == LOOKS {
            return Err(Refused::Unreadable);
        }
        look += 1;
        tokio::time::sleep(LOOK_PAUSE).await;
    }
}

pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(Refused::NotWritten))
}

/// Runs it to its end, whatever that is. Only a program that does not start
/// or does not stop is a failure here.
async fn run(
    places: &Places,
    claude: &Path,
    arguments: &[&str],
    limit: Duration,
) -> Result<(), Refused> {
    let mut command = tokio::process::Command::new(claude);
    command
        .args(arguments)
        .current_dir(&places.home)
        // It finds its settings by these, and has to find the ones we read.
        .env("USERPROFILE", &places.home)
        // The npm script asks for `node` by name, and `cmd.exe` would look in
        // the person's folder first.
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match &places.claude_dir {
        Some(folder) => command.env("CLAUDE_CONFIG_DIR", folder),
        None => command.env_remove("CLAUDE_CONFIG_DIR"),
    };
    #[cfg(windows)]
    command.creation_flags(windows::Win32::System::Threading::CREATE_NO_WINDOW.0);
    let mut child = command.spawn().map_err(|_| Refused::CommandFailed)?;
    #[cfg(windows)]
    let family = family::Family::of(&child);
    let ended = tokio::time::timeout(limit, child.wait()).await;
    match ended {
        Ok(Ok(_)) => {
            #[cfg(windows)]
            family.let_go();
            Ok(())
        }
        _ => {
            #[cfg(windows)]
            drop(family);
            let _ = child.start_kill();
            Err(Refused::CommandFailed)
        }
    }
}

/// The program and all it starts. A script's own program outlives the script
/// when only that is ended, and would still write the file later.
#[cfg(windows)]
mod family {
    use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    /// Ends every process of it when dropped.
    pub(super) struct Family(Option<OwnedHandle>);

    impl Family {
        /// Empty when Windows refuses; the program itself is then still ended
        /// by its handle.
        pub(super) fn of(child: &tokio::process::Child) -> Self {
            let Some(process) = child.raw_handle() else {
                return Self(None);
            };
            // SAFETY: the new job's handle is owned at once, and the child
            // keeps its own handle open during the call.
            unsafe {
                let Ok(job) = CreateJobObjectW(None, None) else {
                    return Self(None);
                };
                let job = OwnedHandle::from_raw_handle(job.0);
                let assigned =
                    AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process));
                Self(assigned.is_ok().then_some(job))
            }
        }

        /// It ended by itself; what it left running is its own business.
        pub(super) fn let_go(mut self) {
            self.0 = None;
        }
    }

    impl Drop for Family {
        fn drop(&mut self) {
            if let Some(job) = &self.0 {
                // SAFETY: the handle is open until this is dropped.
                let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) };
            }
        }
    }
}
