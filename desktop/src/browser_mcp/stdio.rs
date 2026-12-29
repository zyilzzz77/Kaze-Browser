//! `--mcp-stdio`: this program as the bridge of an agent that starts its
//! servers itself. It opens no window, takes no lock, writes no file and
//! keeps no log; it passes messages on to the Zephium that is running, and
//! has Zephium started when a tool is called while it is closed.
//!
//! With the name of an app behind it, as in the entry Zephium writes into
//! that app's settings, it uses that app's own token.

use std::ffi::OsString;
use std::sync::Arc;

#[cfg(windows)]
use zephium_browser_mcp::bridge::Wake;
use zephium_browser_mcp::bridge::{from_environment, run as relay, Connection, Problem, Source};

use super::connection::is_app_id;
#[cfg(windows)]
use super::connection::ConnectionFile;
use super::leave;
#[cfg(windows)]
use super::service::now;
#[cfg(windows)]
use super::wake::{wake, Launcher};

const FLAG: &str = "--mcp-stdio";
const BRIDGE_ALIAS: &str = "--mcp-stdio-bridge";
const URL: &str = "ZEPHIUM_MCP_URL";
const TOKEN: &str = "ZEPHIUM_MCP_TOKEN";

#[derive(Debug, PartialEq, Eq)]
struct Asked {
    app: Option<String>,
}

/// Whether these arguments, without the program's own name, ask for the
/// bridge. Beside anything else the flag means nothing.
fn asked(arguments: impl IntoIterator<Item = OsString>) -> Option<Asked> {
    // One more than there may be, so that too many are noticed.
    let arguments: Vec<OsString> = arguments.into_iter().take(3).collect();
    let is_bridge_flag = |flag: &OsString| flag == FLAG || flag == BRIDGE_ALIAS;
    match arguments.as_slice() {
        [flag] if is_bridge_flag(flag) => Some(Asked { app: None }),
        [flag, app] if is_bridge_flag(flag) => {
            let app = app.to_str().filter(|app| is_app_id(app))?;
            Some(Asked {
                app: Some(app.to_owned()),
            })
        }
        _ => None,
    }
}

/// Runs the bridge if this process was started as one, until its agent hangs
/// up, and then is the process's exit code. Must come before anything of the
/// browser starts.
pub(crate) fn run(identifier: impl FnOnce() -> String) -> Option<i32> {
    let asked = asked(std::env::args_os().skip(1))?;
    let identifier = identifier();
    let source = from_environment(
        std::env::var(URL).ok(),
        std::env::var(TOKEN).ok(),
        kept(&identifier, asked.app),
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let ended = runtime.and_then(|runtime| {
        let ended = runtime.block_on(async {
            tokio::select! {
                ended = relay(source, tokio::io::stdin(), tokio::io::stdout()) => ended,
                () = leave::asked_to(&identifier) => Ok(()),
            }
        });
        // A read of the input that nothing will end must not hold it up.
        runtime.shutdown_background();
        ended
    });
    Some(i32::from(ended.is_err()))
}

/// What the browser of this identity keeps for `app`.
fn kept(identifier: &str, app: Option<String>) -> Arc<dyn Source> {
    #[cfg(windows)]
    if let Some(roaming) = crate::platform::imp::roaming_data() {
        return Arc::new(Kept {
            file: ConnectionFile::of(&roaming.join(identifier)),
            app,
            launcher: Box::new(super::wake::Explorer::new(identifier.to_owned())),
        });
    }
    #[cfg(not(windows))]
    let _ = (identifier, app);
    Arc::new(Nowhere)
}

#[cfg(windows)]
pub(super) struct Kept {
    pub(super) file: ConnectionFile,
    pub(super) app: Option<String>,
    pub(super) launcher: Box<dyn Launcher>,
}

#[cfg(windows)]
impl Source for Kept {
    fn connection(&self) -> Result<Connection, Problem> {
        let connection = self.file.connection(self.app.as_deref())?;
        // Zephium runs, but whoever answers at its port is somebody else.
        if self.file.is_down() && self.launcher.running() {
            return Err(Problem::NotRunning);
        }
        Ok(connection)
    }

    fn wake(&self) -> Wake {
        let may_start = self.file.may_start();
        if may_start && self.file.was_just_closed(now()) {
            return Wake::JustClosed;
        }
        wake(may_start, self.launcher.as_ref())
    }
}

/// There is no server on this system.
struct Nowhere;

impl Source for Nowhere {
    fn connection(&self) -> Result<Connection, Problem> {
        Err(Problem::Disabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_flag_and_one_app_start_the_bridge() {
        let asked =
            |arguments: &[&str]| asked(arguments.iter().map(OsString::from)).map(|asked| asked.app);
        assert_eq!(asked(&["--mcp-stdio"]), Some(None));
        assert_eq!(asked(&["--mcp-stdio-bridge"]), Some(None));
        for app in ["claude-code", "a", "vs2", &"x".repeat(32)] {
            assert_eq!(asked(&["--mcp-stdio", app]), Some(Some(app.to_owned())));
            assert_eq!(
                asked(&["--mcp-stdio-bridge", app]),
                Some(Some(app.to_owned()))
            );
        }
        for arguments in [
            &[][..],
            &["--MCP-STDIO"],
            &["--mcp-stdio="],
            &["mcp-stdio"],
            &["--mcp-stdio", ""],
            &["--mcp-stdio", "Codex"],
            &["--mcp-stdio", "a b"],
            &["--mcp-stdio", "a_b"],
            &["--mcp-stdio", &"x".repeat(33)],
            &["--mcp-stdio", "https://example.com"],
            &["https://example.com", "--mcp-stdio"],
            &["codex", "--mcp-stdio"],
            &["--mcp-stdio", "codex", "codex"],
            &["--mcp-stdio", "codex", "--background"],
        ] {
            assert_eq!(asked(arguments), None, "{arguments:?}");
        }
    }

    #[test]
    fn the_bridge_comes_before_anything_of_the_browser() {
        let main = include_str!("../main.rs");
        let bridge = main.find("zephium_desktop_lib::run_bridge()").unwrap();
        assert!(bridge < main.find("zephium_desktop_lib::run()").unwrap());
        let lib = include_str!("../lib.rs");
        let bridge = lib
            .split("pub fn run_bridge()")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .unwrap();
        for started in ["redirect_stderr", "open_startup_log", "Builder", "claim"] {
            assert!(!bridge.contains(started), "{started}");
        }
    }

    #[test]
    fn elsewhere_there_is_nothing_to_connect_to() {
        assert_eq!(Nowhere.connection().err(), Some(Problem::Disabled));
        let woken = Nowhere.wake();
        assert_eq!(woken, zephium_browser_mcp::bridge::Wake::No);
    }
}
