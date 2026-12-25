//! Claude Code played by a script, since the real one would change the
//! person's settings.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::claude::{install, program, remove, settings, LIMIT};
use super::{app, look, Places, Refused, State};

const PROGRAM: &str = "C:\\J\u{f6}rg O'Neil\\zephium-desktop.exe";
const BEFORE: &str = r#"{"numStartups": 7, "mcpServers": {"other": {"command": "x"}}}"#;

/// Writes down each argument on a line and then does `rest`.
const RECORD: &str = "@echo off\r\nchcp 65001 >nul\r\nset verb=%2\r\n:next\r\nif \"%~1\"==\"\" goto done\r\necho [%~1]>>\"%~dp0calls.txt\"\r\nshift /1\r\ngoto next\r\n:done\r\necho end in %CD% %CLAUDE_CONFIG_DIR%>>\"%~dp0calls.txt\"\r\n";
const WRITE: &str = "copy /y \"%~dp0%verb%.json\" \"%USERPROFILE%\\.claude.json\" >nul\r\n";
/// What it starts keeps the file open for as long as it runs.
const HANG: &str = "cmd /d /c \"echo in& ping -n 60 127.0.0.1\" >\"%~dp0held.txt\"\r\n";

struct Stub {
    _folder: tempfile::TempDir,
    bin: PathBuf,
    places: Places,
}

impl Stub {
    fn new(rest: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        // A profile with a space, as many have.
        let home = folder.path().join("Some One");
        let bin = home.join("npm bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude.cmd"), format!("{RECORD}{rest}")).unwrap();
        let after = |args: &str| {
            let command = PROGRAM.replace('\\', "\\\\");
            BEFORE.replace(
                "}}}",
                &format!("}}, \"zephium\": {{\"type\": \"stdio\", \"command\": \"{command}\", \"args\": [{args}], \"env\": {{}}}}}}}}"),
            )
        };
        std::fs::write(
            bin.join("add.json"),
            after(r#""--mcp-stdio", "claude-code""#),
        )
        .unwrap();
        std::fs::write(bin.join("remove.json"), BEFORE).unwrap();
        let places = Places {
            roaming: home.join("Roaming"),
            local: home.join("Local"),
            path: vec![bin.clone()],
            home,
            ..Places::default()
        };
        Self {
            _folder: folder,
            bin,
            places,
        }
    }

    fn settings(&self) -> PathBuf {
        settings(&self.places)
    }

    fn calls(&self) -> String {
        let text = std::fs::read_to_string(self.bin.join("calls.txt")).unwrap_or_default();
        let _ = std::fs::remove_file(self.bin.join("calls.txt"));
        text
    }

    async fn install(&self, limit: Duration) -> Result<Option<String>, Refused> {
        install(&self.places, app("claude-code").unwrap(), PROGRAM, limit).await
    }

    async fn remove(&self) -> Result<(), Refused> {
        remove(&self.places, app("claude-code").unwrap(), LIMIT).await
    }

    fn state(&self) -> State {
        look(&self.places, Path::new(PROGRAM))[0].state
    }

    fn added(&self) -> String {
        format!(
            "[mcp]\r\n[add]\r\n[--scope]\r\n[user]\r\n[zephium]\r\n[--]\r\n[{PROGRAM}]\r\n[--mcp-stdio]\r\n[claude-code]\r\nend in {} \r\n",
            self.places.home.display()
        )
    }

    fn removed(&self) -> String {
        format!(
            "[mcp]\r\n[remove]\r\n[--scope]\r\n[user]\r\n[zephium]\r\nend in {} \r\n",
            self.places.home.display()
        )
    }

    /// Everything it started is gone once nothing holds this file.
    fn all_ended(&self) -> bool {
        let held = self.bin.join("held.txt");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            match std::fs::remove_file(&held) {
                Ok(()) => return true,
                // Ended before it came to that.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
                Err(_) => {}
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

#[tokio::test]
async fn it_is_added_by_its_own_command_and_nothing_more_is_run() {
    let stub = Stub::new(WRITE);
    std::fs::write(stub.settings(), BEFORE).unwrap();
    assert_eq!(stub.state(), State::Ready);
    assert_eq!(stub.calls(), "");
    assert_eq!(stub.install(LIMIT).await, Ok(None));
    assert_eq!(stub.calls(), stub.added());
    assert_eq!(stub.state(), State::Connected);
    assert_eq!(stub.install(LIMIT).await, Ok(None));
    assert_eq!(stub.calls(), "");
    assert_eq!(stub.remove().await, Ok(()));
    assert_eq!(stub.calls(), stub.removed());
    assert_eq!(std::fs::read_to_string(stub.settings()).unwrap(), BEFORE);
    assert_eq!(stub.remove().await, Ok(()));
    assert_eq!(stub.calls(), "");
}

/// The script hands its arguments on as npm's own does, with `%*`.
#[tokio::test]
async fn no_path_to_zephium_is_read_as_a_command() {
    let stub = Stub::new("");
    std::fs::write(
        stub.bin.join("claude.cmd"),
        "@chcp 65001 >nul\r\n@>\"%~dp0calls.txt\" echo %*\r\n",
    )
    .unwrap();
    for program in [
        r"C:\a&echo x>calls.txt\z.exe",
        r"C:\100% & more^\z.exe",
        r"C:\%PATH%\z.exe",
        r"C:\%~d0%1!x!(1)\z.exe",
        r"C:\a;b,c=d\z.exe",
        "C:\\\u{65e5}\u{3000}\u{672c}'\\z.exe",
    ] {
        let app = app("claude-code").unwrap();
        let done = install(&stub.places, app, program, LIMIT).await;
        assert_eq!(done, Err(Refused::CommandFailed));
        assert_eq!(
            stub.calls().replace('"', "").trim(),
            format!("mcp add --scope user zephium -- {program} --mcp-stdio claude-code")
        );
    }
}

#[tokio::test]
async fn an_entry_that_is_there_is_kept_aside_and_removed_first() {
    let stub = Stub::new(WRITE);
    let by_hand = r#"{"mcpServers": {"zephium": {"type": "http", "url": "x"}}}"#;
    std::fs::write(stub.settings(), by_hand).unwrap();
    assert_eq!(stub.state(), State::Manual);
    // One made by hand is not ours to take out.
    assert_eq!(stub.remove().await, Ok(()));
    assert_eq!(stub.calls(), "");
    let backup = r"~\.claude.json.zephium-backup";
    assert_eq!(stub.install(LIMIT).await, Ok(Some(backup.into())));
    assert_eq!(stub.calls(), stub.removed() + &stub.added());
    let kept = stub.places.home.join(".claude.json.zephium-backup");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), by_hand);
}

#[tokio::test]
async fn the_file_counts_and_not_the_exit_code() {
    let failing = Stub::new("exit /b 1\r\n");
    assert_eq!(failing.install(LIMIT).await, Err(Refused::CommandFailed));
    let idle = Stub::new("exit /b 0\r\n");
    assert_eq!(idle.install(LIMIT).await, Err(Refused::CommandFailed));
    assert!(!idle.settings().exists());
    let gloomy = Stub::new(&format!("{WRITE}exit /b 1\r\n"));
    assert_eq!(gloomy.install(LIMIT).await, Ok(None));
    std::fs::write(gloomy.bin.join("claude.cmd"), "@exit /b 0\r\n").unwrap();
    assert_eq!(gloomy.remove().await, Err(Refused::CommandFailed));
}

#[tokio::test]
async fn one_that_hangs_is_ended_with_all_it_started() {
    let stub = Stub::new(HANG);
    let start = Instant::now();
    let done = stub.install(Duration::from_secs(2)).await;
    assert_eq!(done, Err(Refused::CommandFailed));
    assert!(start.elapsed() < Duration::from_secs(15));
    assert!(stub.all_ended());
}

#[tokio::test]
async fn giving_up_on_it_ends_it_as_well() {
    let stub = Stub::new(HANG);
    let held = stub.bin.join("held.txt");
    let started = async {
        while !std::fs::metadata(&held).is_ok_and(|held| held.len() > 0) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = stub.install(LIMIT) => panic!("it hangs"),
        () = started => {}
    }
    assert!(stub.all_ended());
}

#[tokio::test]
async fn its_settings_folder_is_passed_on() {
    let mut stub =
        Stub::new("copy /y \"%~dp0add.json\" \"%CLAUDE_CONFIG_DIR%\\.claude.json\" >nul\r\n");
    let folder = stub.places.home.join("work claude");
    std::fs::create_dir_all(&folder).unwrap();
    stub.places.claude_dir = Some(folder.clone());
    assert_eq!(stub.install(LIMIT).await, Ok(None));
    assert!(stub.calls().contains(&format!("{}\r\n", folder.display())));
    assert!(folder.join(".claude.json").is_file());
}

#[tokio::test]
async fn damaged_settings_are_not_worked_on() {
    let stub = Stub::new(WRITE);
    std::fs::write(stub.settings(), "{\"mcpServers\": ").unwrap();
    assert_eq!(stub.install(LIMIT).await, Err(Refused::Unreadable));
    assert_eq!(stub.remove().await, Err(Refused::Unreadable));
    assert_eq!(stub.calls(), "");
}

#[tokio::test]
async fn without_the_program_there_is_no_way_in_or_out() {
    let stub = Stub::new(WRITE);
    std::fs::copy(stub.bin.join("add.json"), stub.settings()).unwrap();
    std::fs::remove_file(stub.bin.join("claude.cmd")).unwrap();
    assert_eq!(stub.install(LIMIT).await, Err(Refused::NotInstalled));
    assert_eq!(stub.remove().await, Err(Refused::NotInstalled));
}

#[test]
fn the_program_itself_is_taken_before_its_script() {
    let stub = Stub::new(WRITE);
    let mut places = stub.places.clone();
    // The desktop app's alias is no command line.
    let store = places.home.join("WindowsApps");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("claude.exe"), "").unwrap();
    places.path.insert(0, store);
    assert_eq!(program(&places), Some(stub.bin.join("claude.cmd")));
    let packaged = stub
        .bin
        .join(r"node_modules\@anthropic-ai\claude-code\bin\claude.exe");
    std::fs::create_dir_all(packaged.parent().unwrap()).unwrap();
    std::fs::write(&packaged, "").unwrap();
    assert_eq!(program(&places), Some(packaged));
    let native = places.home.join("native");
    std::fs::create_dir_all(&native).unwrap();
    std::fs::write(native.join("claude.exe"), "").unwrap();
    places.path.push(native.clone());
    assert_eq!(program(&places), Some(native.join("claude.exe")));
}
