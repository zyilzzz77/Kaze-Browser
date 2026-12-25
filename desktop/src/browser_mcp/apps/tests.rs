use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::file::{change, change_with, MAX_BYTES};
use super::places::{is_workbuddy, program_folders};
use super::*;

const PROGRAM: &str = r"C:\Program Files\Zephium\zephium-desktop.exe";
const SECRET: &str = "sk-somebody-elses-secret";

/// A person's folders, empty and nobody's.
struct Home {
    _folder: tempfile::TempDir,
    places: Places,
}

impl Home {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let below = |name: &str| folder.path().join(name);
        let places = Places {
            home: below("home"),
            roaming: below(r"home\AppData\Roaming"),
            local: below(r"home\AppData\Local"),
            path: vec![below("bin")],
            ..Places::default()
        };
        for made in [&places.roaming, &places.local, &places.path[0]] {
            std::fs::create_dir_all(made).unwrap();
        }
        Self {
            _folder: folder,
            places,
        }
    }

    /// With everything there is installed.
    fn full() -> Self {
        let mut home = Self::new();
        for (_, proof) in PROOFS {
            home.prove(proof);
        }
        home
    }

    fn prove(&mut self, proof: Proof) {
        let places = &mut self.places;
        match proof {
            Proof::Path(name) => write(&places.path[0].join(name), ""),
            Proof::Local(name) => write(&places.local.join(name), ""),
            Proof::Package(name) => {
                std::fs::create_dir_all(places.local.join("Packages").join(name)).unwrap();
            }
            Proof::Listed => places.workbuddy = true,
        }
    }

    fn state(&self, id: &str) -> State {
        self.found(id).state
    }

    fn found(&self, id: &str) -> Found {
        let mut found = look(&self.places, Path::new(PROGRAM));
        found.retain(|found| found.id == id);
        found.remove(0)
    }

    fn file(&self, id: &str) -> PathBuf {
        (app(id).unwrap().files)(&self.places).remove(0)
    }

    async fn install(&self, id: &str) -> Result<Option<String>, Refused> {
        install(&self.places, Path::new(PROGRAM), id).await
    }
}

#[derive(Clone, Copy)]
enum Proof {
    Path(&'static str),
    Local(&'static str),
    Package(&'static str),
    Listed,
}

const PROOFS: [(&str, Proof); 26] = [
    ("claude-code", Proof::Path("claude.exe")),
    ("claude-code", Proof::Path("claude.cmd")),
    ("codex", Proof::Path("codex.exe")),
    ("codex", Proof::Path("codex.cmd")),
    ("codex", Proof::Package("OpenAI.Codex_2p2nqsd0c76g0")),
    ("claude-desktop", Proof::Package("Claude_pzs8sxrjxfjjc")),
    (
        "claude-desktop",
        Proof::Local(r"AnthropicClaude\claude.exe"),
    ),
    ("cursor", Proof::Local(r"Programs\cursor\Cursor.exe")),
    ("cursor", Proof::Path("cursor.cmd")),
    (
        "vscode",
        Proof::Local(r"Programs\Microsoft VS Code\Code.exe"),
    ),
    ("antigravity", Proof::Path("agy.exe")),
    (
        "antigravity",
        Proof::Local(r"Programs\Antigravity 2\Antigravity.exe"),
    ),
    ("opencode", Proof::Path("opencode.exe")),
    ("opencode", Proof::Path("opencode.cmd")),
    (
        "opencode",
        Proof::Local(r"Programs\@opencode-aidesktop\OpenCode.exe"),
    ),
    ("devin", Proof::Local(r"Programs\Devin\Devin.exe")),
    ("kiro", Proof::Local(r"Programs\Kiro\Kiro.exe")),
    ("command-code", Proof::Path("commandcode.cmd")),
    ("gemini", Proof::Path("gemini.cmd")),
    ("qwen", Proof::Path("qwen.cmd")),
    ("copilot", Proof::Path("copilot.exe")),
    ("copilot", Proof::Path("copilot.cmd")),
    ("codebuddy", Proof::Path("codebuddy.cmd")),
    ("zed", Proof::Local(r"Programs\Zed\zed.exe")),
    ("zed", Proof::Path("zed.exe")),
    ("workbuddy", Proof::Listed),
];

fn write(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn text(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn backup(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zephium-backup", path.display()))
}

/// Those whose settings are changed here, not by the app's own program.
fn written_here() -> impl Iterator<Item = &'static App> {
    APPS.iter().filter(|app| app.shape != Shape::ClaudeCode)
}

/// Another server of the same app, with a secret of its own.
fn neighbour(app: &App) -> String {
    if app.shape == Shape::Codex {
        format!("# mine\n[mcp_servers.other]\ncommand = 'x'\nenv = {{ KEY = \"{SECRET}\" }}\n")
    } else {
        format!(
            "{{\n  // mine\n  \"{}\": {{\n    \"other\": {{ \"command\": \"x\", \"env\": {{ \"KEY\": \"{SECRET}\" }} }}, // keep\n  }},\n}}\n",
            app.servers
        )
    }
}

fn entry_of(app: &App, command: &str, args: &[&str]) -> String {
    let args: Vec<_> = args.iter().map(|arg| format!("{arg:?}")).collect();
    let args = args.join(", ");
    match app.shape {
        Shape::Codex => {
            format!("[mcp_servers.zephium]\ncommand = {command:?}\nargs = [{args}]\n")
        }
        Shape::OpenCode => {
            format!("{{\"mcp\": {{\"zephium\": {{\"command\": [{command:?}, {args}]}}}}}}")
        }
        _ => format!(
            "{{\"{}\": {{\"zephium\": {{\"command\": {command:?}, \"args\": [{args}]}}}}}}",
            app.servers
        ),
    }
}

#[test]
fn an_app_counts_as_installed_by_its_program_alone() {
    let bare = Home::new();
    for found in look(&bare.places, Path::new(PROGRAM)) {
        assert_eq!(found.state, State::NotInstalled, "{}", found.id);
        assert!(found.file.starts_with(r"~\"), "{}", found.file);
    }
    for (id, proof) in PROOFS {
        let mut home = Home::new();
        home.prove(proof);
        for found in look(&home.places, Path::new(PROGRAM)) {
            let expected = if found.id == id {
                State::Ready
            } else {
                State::NotInstalled
            };
            assert_eq!(found.state, expected, "{} by the proof of {id}", found.id);
        }
    }
    // What is left behind when an app is removed.
    let left = Home::new();
    for app in &APPS {
        write(&left.file(app.id), "{}");
    }
    for folder in ["cursor", "Microsoft VS Code", "Antigravity", "Kiro", "Zed"] {
        write(
            &left
                .places
                .local
                .join("Programs")
                .join(folder)
                .join("unins000.exe"),
            "",
        );
    }
    write(&left.places.local.join(r"AnthropicClaude\.dead"), "");
    for found in look(&left.places, Path::new(PROGRAM)) {
        assert_eq!(found.state, State::NotInstalled, "{}", found.id);
    }
}

#[test]
fn another_editors_code_command_is_not_vs_code() {
    let mut home = Home::new();
    let bin = home.places.home.join(r"editor\bin");
    write(&bin.join("code.cmd"), "");
    home.places.path.push(bin);
    assert_eq!(home.state("vscode"), State::NotInstalled);
    write(&home.places.home.join(r"editor\Code.exe"), "");
    assert_eq!(home.state("vscode"), State::Ready);
}

#[test]
fn every_state_is_told_apart() {
    let home = Home::full();
    for app in &APPS {
        let file = home.file(app.id);
        for (content, expected) in [
            (neighbour(app), State::Ready),
            (String::new(), State::Ready),
            (
                entry_of(app, &stored(app.shape, PROGRAM), &[FLAG, app.id]),
                State::Connected,
            ),
            (
                entry_of(
                    app,
                    &stored(app.shape, &PROGRAM.to_uppercase().replace('\\', "/")),
                    &[FLAG, app.id],
                ),
                State::Connected,
            ),
            (
                entry_of(app, r"D:\old\zephium.exe", &[FLAG, app.id]),
                State::OldPath,
            ),
            (entry_of(app, PROGRAM, &[FLAG]), State::Manual),
            (entry_of(app, PROGRAM, &[FLAG, "another"]), State::Manual),
            (entry_of(app, "npx", &["-y", "zephium"]), State::Manual),
            ("{\"a\": ".into(), State::Unreadable),
        ] {
            write(&file, &content);
            assert_eq!(home.state(app.id), expected, "{}: {content}", app.id);
        }
        write(&file, [0xff, 0xfe, b'{', 0, b'}', 0]);
        assert_eq!(home.state(app.id), State::Unreadable);
    }
    let codex = home.file("codex");
    write(
        &codex,
        "[mcp_servers.zephium]\nurl = 'http://127.0.0.1:47831/mcp'\n",
    );
    assert_eq!(home.state("codex"), State::Manual);
}

#[tokio::test]
async fn an_entry_goes_in_and_out_and_nothing_else_moves() {
    let home = Home::full();
    for app in written_here() {
        let file = home.file(app.id);
        for original in [
            neighbour(app),
            neighbour(app).replace('\n', "\r\n"),
            format!("\u{feff}{}", neighbour(app)),
        ] {
            write(&file, &original);
            let kept = home.install(app.id).await.unwrap().unwrap();
            assert!(kept.starts_with(r"~\") && kept.ends_with(".zephium-backup"));
            assert_eq!(text(&backup(&file)), original);
            assert_eq!(home.state(app.id), State::Connected, "{}", app.id);
            assert!(text(&file).contains(SECRET));
            // Connected already: nothing is written again.
            let changed = text(&file);
            assert_eq!(home.install(app.id).await, Ok(None));
            assert_eq!(text(&file), changed);
            assert_eq!(remove(&home.places, app.id).await, Ok(()));
            assert_eq!(text(&file), original, "{}", app.id);
            assert_eq!(remove(&home.places, app.id).await, Ok(()));
            assert_eq!(text(&file), original);
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::remove_file(backup(&file)).unwrap();
        // Without a file there is nothing to keep, and none is made to look
        // for an entry.
        assert_eq!(remove(&home.places, app.id).await, Ok(()));
        assert!(!file.exists());
        assert_eq!(home.install(app.id).await, Ok(None));
        assert_eq!(home.state(app.id), State::Connected);
        assert!(!backup(&file).exists());
        assert_eq!(remove(&home.places, app.id).await, Ok(()));
        assert_eq!(home.state(app.id), State::Ready);
    }
}

#[tokio::test]
async fn each_app_gets_the_entry_it_reads() {
    let home = Home::full();
    let command = r#""command":"C:\\Program Files\\Zephium\\zephium-desktop.exe""#;
    for (id, servers, expected) in [
        ("claude-desktop", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","claude-desktop"]}}"#)),
        ("cursor", "mcpServers", format!(r#"{{"type":"stdio",{command},"args":["--mcp-stdio","cursor"]}}"#)),
        ("vscode", "servers", format!(r#"{{"type":"stdio",{command},"args":["--mcp-stdio","vscode"]}}"#)),
        ("antigravity", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","antigravity"]}}"#)),
        (
            "opencode",
            "mcp",
            r#"{"type":"local","command":["C:\\Program Files\\Zephium\\zephium-desktop.exe","--mcp-stdio","opencode"],"enabled":true}"#.into(),
        ),
        ("devin", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","devin"]}}"#)),
        ("kiro", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","kiro"]}}"#)),
        (
            "command-code",
            "mcpServers",
            r#"{"transport":"stdio","command":"\"C:\\Program Files\\Zephium\\zephium-desktop.exe\"","args":["--mcp-stdio","command-code"],"enabled":true}"#.into(),
        ),
        ("gemini", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","gemini"]}}"#)),
        ("qwen", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","qwen"]}}"#)),
        (
            "copilot",
            "mcpServers",
            format!(r#"{{"type":"local",{command},"args":["--mcp-stdio","copilot"],"tools":["*"]}}"#),
        ),
        ("codebuddy", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","codebuddy"]}}"#)),
        ("zed", "context_servers", format!(r#"{{{command},"args":["--mcp-stdio","zed"]}}"#)),
        ("workbuddy", "mcpServers", format!(r#"{{{command},"args":["--mcp-stdio","workbuddy"]}}"#)),
    ] {
        let file = home.file(id);
        // On one line it is easy to compare, order and all.
        write(&file, r#"{"a":1}"#);
        home.install(id).await.unwrap();
        assert_eq!(
            text(&file),
            format!(r#"{{"a":1,"{servers}":{{"zephium":{expected}}}}}"#),
            "{id}"
        );
    }
    let below = |file: &Path| home.places.shown(file);
    for (id, file) in [
        ("codex", r"~\.codex\config.toml"),
        ("claude-code", r"~\.claude.json"),
        ("cursor", r"~\.cursor\mcp.json"),
        ("vscode", r"~\AppData\Roaming\Code\User\mcp.json"),
        ("antigravity", r"~\.gemini\config\mcp_config.json"),
        ("devin", r"~\.codeium\windsurf\mcp_config.json"),
        ("kiro", r"~\.kiro\settings\mcp.json"),
        ("command-code", r"~\.commandcode\mcp.json"),
        ("gemini", r"~\.gemini\settings.json"),
        ("qwen", r"~\.qwen\settings.json"),
        ("copilot", r"~\.copilot\mcp-config.json"),
        ("codebuddy", r"~\.codebuddy\.mcp.json"),
        ("zed", r"~\AppData\Roaming\Zed\settings.json"),
        ("workbuddy", r"~\.workbuddy\mcp.json"),
    ] {
        assert_eq!(below(&home.file(id)), file);
    }
}

#[tokio::test]
async fn an_entry_by_hand_is_replaced_whole_and_never_removed() {
    let home = Home::full();
    for app in written_here() {
        let file = home.file(app.id);
        let by_hand = entry_of(app, "npx", &["zephium"]);
        write(&file, &by_hand);
        assert_eq!(remove(&home.places, app.id).await, Ok(()));
        assert_eq!(text(&file), by_hand);
        assert!(home.install(app.id).await.unwrap().is_some());
        assert_eq!(home.state(app.id), State::Connected);
        assert_eq!(text(&backup(&file)), by_hand);
        assert!(!text(&file).contains("npx"));
    }
}

#[tokio::test]
async fn a_moved_zephium_is_found_again_and_options_stay() {
    let home = Home::full();
    let kiro = home.file("kiro");
    write(
        &kiro,
        r#"{"mcpServers":{"zephium":{"command":"D:\\old.exe","args":["--mcp-stdio","kiro"],"autoApprove":["browser_snapshot"]}}}"#,
    );
    home.install("kiro").await.unwrap();
    assert_eq!(home.state("kiro"), State::Connected);
    assert!(text(&kiro).contains(r#""autoApprove":["browser_snapshot"]"#));
    let codex = home.file("codex");
    write(
        &codex,
        "[mcp_servers.zephium]\ncommand = 'D:\\old.exe'\nargs = ['--mcp-stdio', 'codex']\ntool_timeout_sec = 120\n",
    );
    home.install("codex").await.unwrap();
    assert_eq!(home.state("codex"), State::Connected);
    assert!(text(&codex).ends_with("tool_timeout_sec = 120\n"));
}

#[tokio::test]
async fn what_cannot_be_kept_whole_is_refused_and_left_alone() {
    let home = Home::full();
    for app in written_here() {
        let file = home.file(app.id);
        let name = app.servers;
        let big = vec![b' '; MAX_BYTES as usize + 1];
        let mut bad = vec![b"{".to_vec(), vec![0xc3, 0x28], big];
        if app.shape == Shape::Codex {
            bad.push(b"mcp_servers = 1\n".to_vec());
            bad.push(b"[mcp_servers.a]\n[mcp_servers.a]\n".to_vec());
        } else {
            bad.push(b"[]".to_vec());
            bad.push(format!("{{\"{name}\": []}}").into());
            bad.push(format!("{{\"{name}\": {{}}, \"{name}\": {{}}}}").into());
            bad.push(format!("{{\"{name}\": {{\"zephium\": 1, \"zephium\": 2}}}}").into());
        }
        for bytes in bad {
            write(&file, &bytes);
            assert_eq!(home.state(app.id), State::Unreadable, "{}", app.id);
            assert_eq!(home.install(app.id).await, Err(Refused::Unreadable));
            assert_eq!(remove(&home.places, app.id).await, Err(Refused::Unreadable));
            assert!(std::fs::read(&file).unwrap() == bytes);
            assert!(!backup(&file).exists());
        }
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert_eq!(home.install(app.id).await, Err(Refused::Unreadable));
    }
}

#[tokio::test]
async fn an_app_that_is_not_there_gets_nothing() {
    let home = Home::new();
    for app in &APPS {
        assert_eq!(home.install(app.id).await, Err(Refused::NotInstalled));
        assert!(!home.file(app.id).exists());
    }
    assert_eq!(home.install("nobody").await, Err(Refused::NotInstalled));
    // An entry it left behind can still go.
    let file = home.file("cursor");
    write(
        &file,
        entry_of(app("cursor").unwrap(), "x", &[FLAG, "cursor"]),
    );
    assert_eq!(remove(&home.places, "cursor").await, Ok(()));
    assert_eq!(text(&file), "{\"mcpServers\": {}}");
}

#[tokio::test]
async fn opencode_is_served_and_cleaned_in_both_files() {
    let home = Home::full();
    let folder = home.places.home.join(r".config\opencode");
    let (first, second) = (folder.join("opencode.json"), folder.join("opencode.jsonc"));
    let app = app("opencode").unwrap();
    // The second alone is the one it uses.
    write(&second, "{ /* mine */ }");
    home.install("opencode").await.unwrap();
    assert!(!first.exists());
    assert_eq!(
        home.found("opencode").file,
        r"~\.config\opencode\opencode.jsonc"
    );
    // An old entry in the second would win over a new one in the first.
    write(&first, "{}");
    write(&second, entry_of(app, r"D:\old.exe", &[FLAG, "opencode"]));
    assert_eq!(home.state("opencode"), State::OldPath);
    home.install("opencode").await.unwrap();
    assert_eq!(home.state("opencode"), State::Connected);
    assert_eq!(text(&first), "{}");
    write(&first, entry_of(app, r"D:\old.exe", &[FLAG, "opencode"]));
    assert_eq!(remove(&home.places, "opencode").await, Ok(()));
    for file in [&first, &second] {
        assert!(!text(file).contains("zephium"), "{}", file.display());
    }
    // A damaged one does not keep the entry in the other.
    write(&first, "{");
    write(&second, entry_of(app, r"D:\old.exe", &[FLAG, "opencode"]));
    assert_eq!(
        remove(&home.places, "opencode").await,
        Err(Refused::Unreadable)
    );
    assert!(!text(&second).contains("zephium"));
}

#[tokio::test]
async fn settings_are_found_where_the_app_was_told_to_keep_them() {
    let mut home = Home::full();
    home.places.codex_home = Some(home.places.local.join("elsewhere"));
    home.places.claude_dir = Some(home.places.local.join("claude"));
    assert_eq!(
        home.found("codex").file,
        r"~\AppData\Local\elsewhere\config.toml"
    );
    assert_eq!(
        home.found("claude-code").file,
        r"~\AppData\Local\claude\.claude.json"
    );
    let own = home.places.local.join(
        r"Packages\Claude_pzs8sxrjxfjjc\LocalCache\Roaming\Claude\claude_desktop_config.json",
    );
    assert_eq!(
        home.found("claude-desktop").file,
        r"~\AppData\Roaming\Claude\claude_desktop_config.json"
    );
    write(&own, "{}");
    home.install("claude-desktop").await.unwrap();
    assert!(text(&own).contains("zephium"));
    let older = home.places.home.join(".codebuddy.json");
    write(&older, "{}");
    home.install("codebuddy").await.unwrap();
    assert!(text(&older).contains("zephium"));
    assert_eq!(home.places.shown(Path::new(r"D:\x.json")), r"D:\x.json");
}

#[tokio::test]
async fn any_path_to_zephium_is_kept() {
    let home = Home::full();
    for program in [
        "C:\\Users\\J\u{f6}rg O'Neil\\\u{65e5}\u{672c}\\zephium.exe",
        r"C:\it's\zephium.exe",
        r"C:\100% & more^\zephium.exe",
    ] {
        for app in written_here() {
            let file = home.file(app.id);
            let _ = std::fs::remove_file(&file);
            let done = install(&home.places, Path::new(program), app.id).await;
            if app.shape == Shape::CommandCode && program.contains('%') {
                assert_eq!(done, Err(Refused::NotWritten));
                assert!(!file.exists());
                continue;
            }
            assert_eq!(done, Ok(None));
            let state = state_in(app, &file, program);
            assert_eq!(state, State::Connected, "{}: {program}", app.id);
        }
    }
}

/// Played by a script: `cmd.exe` gets the path as it is in the file.
#[test]
fn command_code_can_start_zephium_from_any_folder_it_takes() {
    use std::os::windows::process::CommandExt as _;
    let home = Home::new();
    for name in [
        "plain",
        "a b",
        "a,b",
        "a;b",
        "a=b",
        "a(b",
        "a\u{3000}b",
        "a\u{a0}b",
        "it's",
    ] {
        let program = home.places.home.join(name).join("zephium.cmd");
        write(&program, "@echo %1 %2");
        let command = stored(Shape::CommandCode, program.to_str().unwrap());
        assert_eq!(command.starts_with('"'), !["plain"].contains(&name));
        let shown = std::process::Command::new("cmd")
            .raw_arg(format!("/d /s /c \"{command} --mcp-stdio command-code\""))
            .output()
            .unwrap();
        assert_eq!(shown.stdout, b"--mcp-stdio command-code\r\n", "{name}");
    }
}

#[test]
fn a_save_between_our_read_and_our_write_is_not_lost() {
    let home = Home::new();
    let file = home.places.home.join("a.json");
    write(&file, "one");
    let looks = AtomicU32::new(0);
    let done = change(&file, |text| {
        if looks.fetch_add(1, Ordering::SeqCst) == 0 {
            write(&file, "two");
        }
        Ok(Some(format!("{text}+ours")))
    });
    assert!(done.is_ok());
    assert_eq!(text(&file), "two+ours");
    assert_eq!(text(&backup(&file)), "two");
    // One that never stops saving keeps what it saved last.
    looks.store(0, Ordering::SeqCst);
    let done = change(&file, |text| {
        write(&file, looks.fetch_add(1, Ordering::SeqCst).to_string());
        Ok(Some(format!("{text}+ours")))
    });
    assert_eq!(done, Err(Refused::ChangedMeanwhile));
    assert_eq!(text(&file), "1");
    // A file that appears while we make the first one is somebody's too.
    let new = home.places.home.join("new.json");
    let done = change(&new, |text| {
        if text.is_empty() {
            write(&new, "theirs");
        }
        Ok(Some(format!("{text}+ours")))
    });
    assert!(done.is_ok());
    assert_eq!(text(&new), "theirs+ours");
}

/// Both are too late for a second look before the new file is written.
#[test]
fn a_save_just_before_the_move_is_not_lost() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let home = Home::new();
    let file = home.places.home.join("a.json");
    let add = |text: &str| Ok(Some(format!("{text}+ours")));
    let fills = AtomicU32::new(0);
    // The copy is filled first, then the new file.
    let saved = |new: &mut File, bytes: &[u8]| {
        if fills.fetch_add(1, Ordering::SeqCst) == 1 {
            write(&file, "theirs");
        }
        new.write_all(bytes)
    };
    write(&file, "one");
    assert!(change_with(&file, add, &saved).is_ok());
    assert_eq!(text(&file), "theirs+ours");
    assert_eq!(text(&backup(&file)), "theirs");
    // One that is still saving, and lets nobody move the file until it is
    // done.
    let saving = |new: &mut File, bytes: &[u8]| {
        if fills.fetch_add(1, Ordering::SeqCst) == 1 {
            let mut held = File::options()
                .write(true)
                .truncate(true)
                .share_mode(1)
                .open(&file)?;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(30));
                held.write_all(b"slowly").unwrap();
            });
        }
        new.write_all(bytes)
    };
    write(&file, "one");
    fills.store(0, Ordering::SeqCst);
    assert!(change_with(&file, add, &saving).is_ok());
    assert_eq!(text(&file), "slowly+ours");
    assert_eq!(text(&backup(&file)), "slowly");
    // The first file of an app that makes it just then.
    std::fs::remove_file(&file).unwrap();
    fills.store(1, Ordering::SeqCst);
    assert!(change_with(&file, add, &saved).is_ok());
    assert_eq!(text(&file), "theirs+ours");
}

#[test]
fn a_full_disk_leaves_the_old_file_whole() {
    let home = Home::new();
    let file = home.places.home.join("a.json");
    write(&file, "old");
    let edit = |_: &str| Ok(Some("new".to_owned()));
    let fills = AtomicU32::new(0);
    // Full at once, and full only after the copy was made.
    for room in [0, 1] {
        fills.store(0, Ordering::SeqCst);
        let filling = |new: &mut File, bytes: &[u8]| {
            if fills.fetch_add(1, Ordering::SeqCst) == room {
                new.write_all(&bytes[..1])?;
                return Err(io::ErrorKind::StorageFull.into());
            }
            new.write_all(bytes)
        };
        assert_eq!(change_with(&file, edit, &filling), Err(Refused::NotWritten));
        assert_eq!(text(&file), "old");
    }
    assert_eq!(text(&backup(&file)), "old");
    // Nothing half written stays beside them.
    let left = std::fs::read_dir(&home.places.home)
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().is_file());
    assert_eq!(left.count(), 2);
}

#[test]
fn a_file_we_could_not_read_again_is_not_written() {
    let home = Home::new();
    let file = home.places.home.join("a.json");
    let most = "x".repeat(MAX_BYTES as usize);
    write(&file, &most);
    let add = |text: &str| Ok(Some(format!("{text}+")));
    assert_eq!(change(&file, add), Err(Refused::NotWritten));
    assert!(text(&file) == most);
    assert!(!backup(&file).exists());
}

#[test]
fn what_is_written_is_an_ordinary_file() {
    use std::os::windows::fs::MetadataExt as _;
    const TEMPORARY: u32 = 0x100;
    let home = Home::new();
    let file = home.places.home.join("a.json");
    for _ in 0..2 {
        change(&file, |text| Ok(Some(format!("{text}+")))).unwrap();
        let mark = std::fs::metadata(&file).unwrap().file_attributes() & TEMPORARY;
        assert_eq!(mark, 0);
    }
    assert_eq!(text(&file), "++");
}

/// The folder lets everybody read, the person's file does not.
#[test]
fn a_file_closed_to_others_stays_closed_and_so_does_its_copy() {
    let home = Home::new();
    let folder = &home.places.home;
    let rules = |of: &Path, change: &[&str]| {
        let done = std::process::Command::new("icacls")
            .arg(of)
            .args(change)
            .output()
            .unwrap();
        assert!(done.status.success());
        let shown = String::from_utf8_lossy(&done.stdout).into_owned();
        // Without the name, the end line, and the space that lines it up.
        let shown = shown.replace(&of.display().to_string(), "");
        let lines = shown.lines().map(str::trim).filter(|line| !line.is_empty());
        let mut lines: Vec<_> = lines.map(str::to_owned).collect();
        lines.pop();
        lines
    };
    let everybody = "*S-1-1-0:(OI)(CI)R";
    rules(folder, &["/grant", everybody]);
    let (open, closed) = (folder.join("open.json"), folder.join("closed.json"));
    write(&open, "{}");
    write(&closed, SECRET);
    let system = "*S-1-5-18:F";
    let mut own = "*S-1-3-4:F".to_owned();
    rules(&closed, &["/inheritance:r", "/grant", &own, system]);
    own = "+".into();
    let before = rules(&closed, &[]);
    assert_eq!(before.len(), 2);
    assert_ne!(rules(&open, &[]), before);
    for file in [&open, &closed] {
        let before = rules(file, &[]);
        change(file, |text| Ok(Some(format!("{text}{own}")))).unwrap();
        assert_eq!(rules(file, &[]), before);
        assert_eq!(rules(&backup(file), &[]), before);
    }
}

#[tokio::test]
async fn a_read_only_file_is_left_alone() {
    let home = Home::full();
    let file = home.file("cursor");
    write(&file, "{}");
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions.clone()).unwrap();
    assert_eq!(home.install("cursor").await, Err(Refused::NotWritten));
    assert_eq!(text(&file), "{}");
    // Nothing half written stays beside it.
    let left = std::fs::read_dir(file.parent().unwrap()).unwrap().count();
    assert_eq!(left, 2);
    #[expect(clippy::permissions_set_readonly_false, reason = "Windows only")]
    permissions.set_readonly(false);
    std::fs::set_permissions(&file, permissions).unwrap();
}

#[tokio::test]
async fn a_linked_folder_is_written_through() {
    let home = Home::full();
    let real = home.places.home.join("dotfiles");
    write(&real.join("mcp.json"), "{}");
    let made = std::process::Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .arg(home.places.home.join(".cursor"))
        .arg(&real)
        .output()
        .unwrap();
    assert!(made.status.success());
    home.install("cursor").await.unwrap();
    assert!(text(&real.join("mcp.json")).contains("zephium"));
}

/// Windows lets only some accounts make such a link.
#[tokio::test]
async fn a_linked_file_stays_a_link() {
    let home = Home::full();
    let real = home.places.home.join(r"dotfiles\cursor.json");
    write(&real, "{}");
    let file = home.file("cursor");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    if let Err(error) = std::os::windows::fs::symlink_file(&real, &file) {
        eprintln!("not tested, no right to make a symbolic link: {error}");
        return;
    }
    let kept = home.install("cursor").await.unwrap().unwrap();
    assert_eq!(kept, r"~\.cursor\mcp.json.zephium-backup");
    assert!(text(&real).contains("zephium"));
    assert!(std::fs::symlink_metadata(&file).unwrap().is_symlink());
    assert_eq!(remove(&home.places, "cursor").await, Ok(()));
    // A link to nothing is a mistake of somebody's, not a place to write.
    std::fs::remove_file(&real).unwrap();
    assert_eq!(home.install("cursor").await, Err(Refused::Unreadable));
    assert!(!real.exists());
}

#[test]
fn only_absolute_folders_are_searched_and_each_once() {
    let folders = [
        "", ".", r"bin", r"\bin", r"C:bin", r"C:\bin", r"C:\bin", r"D:\x",
    ];
    assert_eq!(
        program_folders(folders.into_iter().map(PathBuf::from)),
        [PathBuf::from(r"C:\bin"), PathBuf::from(r"D:\x")]
    );
}

#[test]
fn workbuddy_is_known_by_the_name_windows_shows() {
    for name in ["WorkBuddy", "WorkBuddy 1.2.3", "WorkBuddy CN"] {
        assert!(is_workbuddy(name));
    }
    for name in ["", "CodeBuddy", "My WorkBuddy", "workbuddy"] {
        assert!(!is_workbuddy(name));
    }
    let home = Home::full();
    assert_eq!(home.found("workbuddy").after, After::Trust);
}

/// Looks at no app and none of its files.
#[test]
fn the_real_folders_of_this_account_are_found() {
    let places = Places::live().unwrap();
    for folder in [&places.home, &places.roaming, &places.local] {
        assert!(folder.is_dir());
    }
    assert!(places.path.iter().all(|folder| folder.is_absolute()));
    assert!(places.path.contains(&places.roaming.join("npm")));
}

/// Everything goes through `Places`, so that no test can reach a real app.
#[test]
fn only_places_live_asks_the_system() {
    let asks = ["env::", "SHGetKnownFolderPath", "Registry", "current_exe"];
    for source in [
        include_str!("mod.rs"),
        include_str!("access.rs"),
        include_str!("claude.rs"),
        include_str!("file.rs"),
        include_str!("json.rs"),
        include_str!("toml.rs"),
    ] {
        for ask in asks {
            assert!(!source.contains(ask), "{ask}");
        }
    }
    let places = include_str!("places.rs");
    let start = places.find("fn live()").unwrap();
    let end = start + places[start..].find("\n    }\n").unwrap();
    let outside = [&places[..start], &places[end..]].concat();
    for ask in ["env::", "system::"] {
        assert!(places[start..end].contains(ask) && !outside.contains(ask));
    }
}

#[test]
fn an_id_is_one_the_command_line_takes() {
    for (index, app) in APPS.iter().enumerate() {
        assert!((1..=32).contains(&app.id.len()));
        assert!(app
            .id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'-'));
        assert!(APPS[..index].iter().all(|other| other.id != app.id));
    }
}
