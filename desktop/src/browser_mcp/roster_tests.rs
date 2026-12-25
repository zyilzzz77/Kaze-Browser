use super::*;
use crate::browser_mcp::commands::BrowserMcpState;
use crate::browser_mcp::connection::ConnectionFile;
use crate::browser_mcp::fake::Fake;
use crate::browser_mcp::service::Wish;
use zephium_browser_mcp::bridge::Problem as Unreachable;
use zephium_browser_mcp::Server;

const FILE: &str = r".gemini\settings.json";

/// A computer with nothing but Gemini CLI on it, and a server.
struct Computer {
    folder: tempfile::TempDir,
    desk: Desk,
    file: ConnectionFile,
    supervisor: Supervisor,
}

impl Computer {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let below = |name: &str| {
            let made = folder.path().join(name);
            std::fs::create_dir_all(&made).unwrap();
            made
        };
        let places = Places {
            home: below("home"),
            roaming: below(r"home\AppData\Roaming"),
            local: below(r"home\AppData\Local"),
            path: vec![below("bin")],
            ..Places::default()
        };
        std::fs::write(places.path[0].join("gemini.cmd"), "").unwrap();
        let file = ConnectionFile::of(&below("data"));
        let (tools, task) = Fake::new().tools_of(file.clone(), |_| {});
        let supervisor = tools.supervisor.clone();
        tokio::spawn(task.run(std::sync::Arc::new(tools)));
        Self {
            desk: Desk {
                places,
                program: folder.path().join(r"Zephium 1\zephium-desktop.exe"),
            },
            folder,
            file,
            supervisor,
        }
    }

    fn settings(&self) -> PathBuf {
        self.desk.places.home.join(FILE)
    }

    fn write(&self, text: &str) {
        std::fs::create_dir_all(self.settings().parent().unwrap()).unwrap();
        std::fs::write(self.settings(), text).unwrap();
    }

    /// Another program has the settings open and shares them for reading only.
    fn hold_settings(&self) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(self.settings())
            .unwrap()
    }

    async fn listed(&self) -> BrowserMcpApp {
        let mut listed = self.desk.list(&self.supervisor).await;
        listed.retain(|app| app.id == "gemini");
        listed.remove(0)
    }

    async fn state(&self) -> BrowserMcpAppState {
        self.listed().await.state
    }

    async fn connect(&self, id: &str) -> BrowserMcpAppDone {
        self.desk.connect(&self.supervisor, id).await
    }

    async fn revoke(&self, id: &str) -> BrowserMcpAppDone {
        self.desk.revoke(&self.supervisor, id).await
    }

    fn grants(&self) -> Vec<String> {
        let apps = self.file.read().map(|record| record.apps);
        let apps = apps.unwrap_or_default().into_iter();
        apps.map(|app| app.id).collect()
    }
}

fn done(backup: Option<&str>) -> BrowserMcpAppDone {
    BrowserMcpAppDone {
        done: true,
        problem: None,
        backup: backup.map(str::to_owned),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_click_connects_an_app_and_one_disconnects_it() {
    let it = Computer::new();
    assert_eq!(it.state().await, BrowserMcpAppState::Ready);
    assert_eq!(it.connect("gemini").await, done(None));
    assert_eq!(it.state().await, BrowserMcpAppState::Connected);
    assert_eq!(it.grants(), ["gemini"]);
    let text = std::fs::read_to_string(it.settings()).unwrap();
    assert!(text.contains(r#""--mcp-stdio", "gemini""#), "{text}");
    // The server is still off: connecting turns nothing on.
    let off = it.file.connection(Some("gemini")).err();
    assert_eq!(off, Some(Unreachable::Disabled));
    assert_eq!(it.supervisor.condition().state, BrowserMcpState::Off);
    let token = |it: &Computer| it.file.connection(Some("gemini")).unwrap().token;
    it.supervisor.wish(Wish::On(0));
    while it.supervisor.with_server(Server::port).is_none() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let first = token(&it);
    // Again is no new token, so what runs goes on.
    assert_eq!(it.connect("gemini").await, done(None));
    assert_eq!(token(&it).expose(), first.expose());
    assert_eq!(it.revoke("gemini").await, done(None));
    assert_eq!(it.state().await, BrowserMcpAppState::Ready);
    assert!(it.grants().is_empty());
    let text = std::fs::read_to_string(it.settings()).unwrap();
    assert!(!text.contains("zephium"), "{text}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_install_leaves_no_grant_and_no_trace() {
    let it = Computer::new();
    for text in ["{ not json", "[1]", r#"{"mcpServers": 3}"#] {
        it.write(text);
        let refused = it.connect("gemini").await;
        assert_eq!(refused, failed(Problem::Unreadable), "{text}");
        assert!(it.grants().is_empty());
        assert_eq!(std::fs::read_to_string(it.settings()).unwrap(), text);
    }
    // The settings read well, but cannot be written.
    it.write("{}");
    let held = it.hold_settings();
    assert_eq!(it.connect("gemini").await, failed(Problem::NotWritten));
    assert!(it.grants().is_empty());
    assert_eq!(it.state().await, BrowserMcpAppState::Ready);
    drop(held);
    for id in ["cursor", "web-abc", "", "nobody"] {
        let refused = it.connect(id).await;
        assert_eq!(refused, failed(Problem::NotInstalled), "{id}");
    }
    assert!(it.grants().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_that_fails_keeps_what_worked_before() {
    let mut it = Computer::new();
    assert_eq!(it.connect("gemini").await, done(None));
    it.desk.program = it.folder.path().join(r"Zephium 2\zephium-desktop.exe");
    assert_eq!(it.state().await, BrowserMcpAppState::OldPath);
    let held = it.hold_settings();
    assert_eq!(it.connect("gemini").await, failed(Problem::NotWritten));
    assert_eq!(it.grants(), ["gemini"]);
    drop(held);
    let again = it.connect("gemini").await;
    let backup = r"~\.gemini\settings.json.zephium-backup";
    assert_eq!(again, done(Some(backup)));
    assert_eq!(it.state().await, BrowserMcpAppState::Connected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnected_app_is_out_even_when_its_settings_refuse() {
    let it = Computer::new();
    it.connect("gemini").await;
    it.write("{ not json");
    let revoked = it.revoke("gemini").await;
    assert!(revoked.done);
    assert_eq!(revoked.problem, Some(Problem::Unreadable));
    assert!(it.grants().is_empty());
    assert_eq!(
        it.file.connection(Some("gemini")).err(),
        Some(Unreachable::Disconnected)
    );
    assert_eq!(it.revoke("nobody").await, failed(Problem::NotInstalled));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_entry_without_a_grant_only_looks_connected_to_the_app() {
    let it = Computer::new();
    it.connect("gemini").await;
    let entry = std::fs::read_to_string(it.settings()).unwrap();
    it.supervisor.remove("gemini").await.unwrap();
    assert_eq!(it.state().await, BrowserMcpAppState::Ready);
    assert_eq!(std::fs::read_to_string(it.settings()).unwrap(), entry);
    assert_eq!(it.connect("gemini").await, done(None));
    assert_eq!(it.state().await, BrowserMcpAppState::Connected);
}

/// What an app's own settings say does not decide whether it gets in, and an
/// app can change them.
#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_still_has_access_says_so_whatever_its_settings_say() {
    use BrowserMcpAppState as Is;
    let it = Computer::new();
    assert!(!it.listed().await.has_access);
    let program = it.desk.places.path[0].join("gemini.cmd");
    let mine = r#"{"mcpServers":{"zephium":{"command":"mine"}}}"#;
    for (settings, installed, state) in [
        ("{}", true, Is::Ready),
        (mine, true, Is::Manual),
        ("{ not json", true, Is::Unreadable),
        ("{}", false, Is::NotInstalled),
    ] {
        it.write("{}");
        std::fs::write(&program, "").unwrap();
        assert!(it.connect("gemini").await.done);
        let listed = it.listed().await;
        assert_eq!((listed.state, listed.has_access), (Is::Connected, true));
        it.write(settings);
        if !installed {
            std::fs::remove_file(&program).unwrap();
        }
        let listed = it.listed().await;
        assert_eq!((listed.state, listed.has_access), (state, true));
        // And it can be shut out as it is.
        assert!(it.revoke("gemini").await.done, "{state:?}");
        assert!(it.grants().is_empty());
        let listed = it.listed().await;
        assert_eq!((listed.state, listed.has_access), (state, false));
    }
}
