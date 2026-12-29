//! The browser MCP server: lets the person's own coding agents work in the
//! tabs of one Space, while they have it switched on.
//!
//! The wire is `zephium-browser-mcp`'s, the authority over tabs is the
//! shell's and pages are the engine's; this composes the three, keeps who may
//! come in and carries an agent's requests to the person. Nothing an agent
//! sends and nothing a page says is ever logged. Windows alone can drive its
//! pages this way, so elsewhere the server never starts.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use tauri::AppHandle;
use tokio::sync::{Notify, Semaphore};
use zephium_app::{AgentSpace, Handle};
use zephium_browser_mcp::{
    ActionOutcome, ActionView, ClientView, Pairing, PairingEnd, PairingStep,
};
use zephium_core::ids::SpaceId;
use zephium_core::preferences::{mcp_port, MCP_PORT};
use zephium_engine::WebviewEngine;
use zephium_store::SqliteStore;

use crate::{emit_to_privileged, MAIN_LABEL};

mod apps;
#[cfg(all(test, windows))]
mod background_probe;
mod browser;
mod change;
pub(crate) mod commands;
mod connection;
mod devtools;
mod errand;
#[cfg(test)]
mod fake;
mod handoff;
mod leave;
mod maps;
mod otp;
mod pages;
mod payment;
mod results;
mod roster;
mod say;
mod search;
mod service;
mod skills_pack;
mod stdio;
mod tools;
mod upload;
#[cfg(windows)]
mod wake;
mod web_fetch;
mod yours;

pub(crate) use commands::BrowserMcpChanged;
pub(crate) use stdio::run as run_stdio;

use commands::{
    BrowserMcpAction, BrowserMcpApp, BrowserMcpAppDone, BrowserMcpAppProblem, BrowserMcpClient,
    BrowserMcpGrant, BrowserMcpOutcome, BrowserMcpPairing, BrowserMcpPairingStep, BrowserMcpSetup,
    BrowserMcpSkillActionResult, BrowserMcpSkillsStatus, BrowserMcpStatus,
};
use roster::{failed, seconds, Desk};
use service::{Supervisor, Wish};

const EVENT_CHANGED: &str = "zephium:browser-mcp-changed";
const ENABLED: &str = "mcp.enabled";
const PORT: &str = "mcp.port";
const SPACE: &str = "mcp.space";
const ALLOW_JS: &str = "mcp.allow-js";
const AUTO_START: &str = "mcp.auto-start";
const DEVTOOLS: &str = "mcp.devtools";
const DEVTOOLS_SITES: &str = "mcp.devtools-sites";
const CONFIRM_ACTIONS: &str = "mcp.confirm-actions";
const KEYS: [&str; 8] = [
    ENABLED,
    PORT,
    SPACE,
    ALLOW_JS,
    AUTO_START,
    DEVTOOLS,
    DEVTOOLS_SITES,
    CONFIRM_ACTIONS,
];
const SHOWN_ACTIONS: usize = 10;
/// At most five events a second, however busy the agents are.
const EVENT_PAUSE: Duration = Duration::from_millis(200);

static SERVICE: OnceLock<Service> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
struct Settings {
    enabled: bool,
    port: u16,
    space: AgentSpace,
    allow_js: bool,
    /// An agent that finds Zephium closed may start it.
    auto_start: bool,
    /// Agents may look at network requests, on this computer and on these
    /// sites, one a line.
    devtools: bool,
    devtools_sites: String,
    /// Require explicit native user confirmation for high-impact public actions.
    confirm_actions: bool,
}

impl Settings {
    fn read(read: impl Fn(&str) -> Option<String>) -> Self {
        let mut settings = Self {
            enabled: false,
            port: MCP_PORT,
            space: AgentSpace::Active,
            allow_js: false,
            auto_start: true,
            devtools: false,
            devtools_sites: String::new(),
            confirm_actions: true,
        };
        for key in KEYS {
            if let Some(value) = read(key) {
                settings.apply(key, &value);
            }
        }
        settings
    }

    /// True when `key` is one of these.
    fn apply(&mut self, key: &str, value: &str) -> bool {
        match key {
            ENABLED => self.enabled = value == "true",
            PORT => self.port = mcp_port(value).unwrap_or(MCP_PORT),
            SPACE => {
                self.space = SpaceId::parse(value).map_or(AgentSpace::Active, AgentSpace::Pinned);
            }
            ALLOW_JS => self.allow_js = value == "true",
            AUTO_START => self.auto_start = value != "false",
            DEVTOOLS => self.devtools = value == "true",
            DEVTOOLS_SITES => self.devtools_sites = value.to_owned(),
            CONFIRM_ACTIONS => self.confirm_actions = value != "false",
            _ => return false,
        }
        true
    }

    fn wish(&self) -> Wish {
        if self.enabled {
            Wish::On(self.port)
        } else {
            Wish::Off
        }
    }
}

/// The settings as every call finds them.
struct Choices(Mutex<Settings>);

impl Choices {
    fn new(settings: Settings) -> Self {
        Self(Mutex::new(settings))
    }

    fn read(&self) -> Settings {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    fn apply(&self, key: &str, value: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .apply(key, value)
    }
}

struct Service {
    browser: Arc<dyn browser::Browser>,
    choices: Arc<Choices>,
    asks: handoff::Asks,
    supervisor: Supervisor,
    changed: Arc<Notify>,
    /// Held by the one connect or disconnect that runs.
    turn: Semaphore,
}

/// Starts the service once the shell answers, and the server with it when the
/// person has it switched on.
pub(crate) fn init(
    app: &AppHandle,
    shell: &Handle,
    engine: &Arc<WebviewEngine>,
    store: &SqliteStore,
    data_dir: &std::path::Path,
) {
    if cfg!(not(target_os = "windows")) {
        return;
    }
    use zephium_core::ports::store::Store as _;
    let settings = Settings::read(|key| store.app_setting(key));
    let choices = Arc::new(Choices::new(settings.clone()));
    let changed = Arc::new(Notify::new());
    let asks = handoff::Asks::new(changed.clone());
    let (supervisor, task) = Supervisor::new(
        connection::ConnectionFile::of(data_dir),
        asks.clone(),
        changed.clone(),
        settings.auto_start,
        zephium_core::navigation::set_own_server_port,
    );
    let live_browser: Arc<dyn browser::Browser> = Arc::new(browser::LiveBrowser::new(
        app.clone(),
        shell.clone(),
        engine,
    ));
    let tools = Arc::new(tools::Tools {
        browser: live_browser.clone(),
        choices: choices.clone(),
        asks: asks.clone(),
        changed: changed.clone(),
        turns: tools::Turns::default(),
        opened: yours::Opened::default(),
        supervisor: supervisor.clone(),
        started: Arc::default(),
    });
    let service = Service {
        browser: live_browser,
        choices,
        asks,
        supervisor,
        changed: changed.clone(),
        turn: Semaphore::new(1),
    };
    if SERVICE.set(service).is_err() {
        return;
    }
    tauri::async_runtime::spawn(task.run(tools));
    let app = app.clone();
    tauri::async_runtime::spawn(tell(changed, EVENT_PAUSE, move || {
        emit_to_privileged(&app, MAIN_LABEL, EVENT_CHANGED, &BrowserMcpChanged {});
    }));
    if settings.enabled {
        follow(settings.wish());
    }
}

/// Calls `told` for every change, or once for all of those in a `pause`.
async fn tell(changed: Arc<Notify>, pause: Duration, told: impl Fn()) {
    loop {
        changed.notified().await;
        told();
        tokio::time::sleep(pause).await;
    }
}

fn follow(wish: Wish) {
    if let Some(service) = SERVICE.get() {
        service.supervisor.wish(wish);
    }
}

/// Follows a changed preference. The Space, the JavaScript switch and what
/// agents may see of the network are read by every call, so they end no session.
pub(crate) fn preference_changed(key: &str, value: &str) {
    let Some(service) = SERVICE.get() else {
        return;
    };
    if !service.choices.apply(key, value) {
        return;
    }
    if matches!(key, ENABLED | PORT) {
        service.supervisor.wish(service.choices.read().wish());
    }
    if key == AUTO_START {
        let auto_start = service.choices.read().auto_start;
        tauri::async_runtime::spawn(service.supervisor.set_auto_start(auto_start));
    }
    service.changed.notify_one();
}

/// Has the server stop on its own task, within its own limit of two seconds.
/// Returns at once: the caller may be the UI thread.
pub(crate) fn shutdown() {
    follow(Wish::Closing);
}

fn client(view: ClientView) -> BrowserMcpClient {
    BrowserMcpClient {
        name: view.client,
        version: view.version,
        busy: view.busy,
        last_seen: seconds(view.last_seen_ms / 1_000),
    }
}

fn action(view: ActionView) -> BrowserMcpAction {
    BrowserMcpAction {
        tool: view.tool.to_owned(),
        client: view.client,
        site: view.site,
        at: seconds(view.at_ms / 1_000),
        duration_ms: u32::try_from(view.duration_ms).unwrap_or(u32::MAX),
        outcome: match view.outcome {
            ActionOutcome::Running => BrowserMcpOutcome::Running,
            ActionOutcome::Done => BrowserMcpOutcome::Done,
            ActionOutcome::Refused => BrowserMcpOutcome::Refused,
            ActionOutcome::Cancelled => BrowserMcpOutcome::Cancelled,
        },
    }
}

fn pairing(view: Pairing) -> BrowserMcpPairing {
    use BrowserMcpPairingStep as Step;
    let mut shown = BrowserMcpPairing {
        step: Step::Waiting,
        until: seconds(view.until_ms / 1_000),
        name: None,
        returns_to: None,
        code: None,
        tries_left: None,
    };
    shown.step = match view.step {
        PairingStep::Waiting => Step::Waiting,
        PairingStep::Asking {
            name,
            returns_to,
            code,
            tries_left,
        } => {
            shown.name = Some(name);
            shown.returns_to = Some(returns_to);
            shown.code = Some(code);
            shown.tries_left = Some(tries_left);
            Step::Asking
        }
        PairingStep::Ended(PairingEnd::Connected) => Step::Connected,
        PairingStep::Ended(PairingEnd::TwoApps) => Step::TwoApps,
        PairingStep::Ended(PairingEnd::TooManyTries) => Step::TooManyTries,
        PairingStep::Ended(PairingEnd::TimedOut) => Step::TimedOut,
        PairingStep::Ended(PairingEnd::NotKept) => Step::NotKept,
    };
    shown
}

fn grant(app: connection::AppRecord) -> BrowserMcpGrant {
    BrowserMcpGrant {
        id: app.id,
        name: app.name,
        created: seconds(app.created),
        last_used: app.last_used.map(seconds),
    }
}

impl Service {
    async fn status(&self) -> BrowserMcpStatus {
        let mut apps = self.supervisor.apps().await;
        apps.retain(|app| app.by_address);
        let condition = self.supervisor.condition();
        let (clients, actions, open) = self
            .supervisor
            .with_server(|server| (server.clients(), server.actions(), server.pairing()))
            .unwrap_or_default();
        // One notice at a time, so that a code is never typed for an agent.
        let signing_in = open
            .as_ref()
            .is_some_and(|open| !matches!(open.step, PairingStep::Ended(_)));
        BrowserMcpStatus {
            available: true,
            state: condition.state,
            problem: condition.problem,
            port: self.choices.read().port,
            clients: clients.into_iter().map(client).collect(),
            actions: actions
                .into_iter()
                .take(SHOWN_ACTIONS)
                .map(action)
                .collect(),
            asks: if signing_in {
                Vec::new()
            } else {
                self.asks.views()
            },
            grants: apps.into_iter().map(grant).collect(),
            pairing: open.map(pairing),
        }
    }

    async fn apps(&self) -> Vec<BrowserMcpApp> {
        match Desk::live().await {
            Some(desk) => desk.list(&self.supervisor).await,
            None => Vec::new(),
        }
    }

    async fn connect(&self, id: &str) -> BrowserMcpAppDone {
        match (self.turn.acquire().await, Desk::live().await) {
            (Ok(_turn), Some(desk)) => {
                let done = desk.connect(&self.supervisor, id).await;
                self.changed.notify_one();
                done
            }
            _ => failed(BrowserMcpAppProblem::Unavailable),
        }
    }

    async fn revoke(&self, id: &str) -> BrowserMcpAppDone {
        match (self.turn.acquire().await, Desk::live().await) {
            (Ok(_turn), Some(desk)) => {
                let done = desk.revoke(&self.supervisor, id).await;
                self.changed.notify_one();
                done
            }
            _ => failed(BrowserMcpAppProblem::Unavailable),
        }
    }

    async fn pair(&self, open: bool) -> bool {
        self.supervisor.pair(open).await
    }

    fn setup(&self) -> Option<BrowserMcpSetup> {
        Some(BrowserMcpSetup {
            url: connection::address(self.choices.read().port),
            program: std::env::current_exe().ok()?.to_str()?.to_owned(),
        })
    }

    async fn token(&self) -> Option<String> {
        let token = self.supervisor.token().await?;
        Some(token.expose().to_owned())
    }

    async fn new_token(&self) -> bool {
        self.supervisor.renew().await
    }

    /// False when no server runs.
    fn disconnect(&self) -> bool {
        self.asks.clear();
        self.supervisor
            .with_server(zephium_browser_mcp::Server::disconnect)
            .is_some()
    }

    fn answer(&self, id: &str, done: bool) -> bool {
        self.asks.answer(id, done)
    }

    async fn focus_ask_tab(&self, id: &str) -> bool {
        let Some(tab) = self.asks.tab_of(id) else {
            return false;
        };
        let space = self.choices.read().space;
        self.browser
            .tabs(space, zephium_app::AgentTabAct::Focus(tab))
            .await
            .is_ok()
    }

    async fn skills_status(&self) -> BrowserMcpSkillsStatus {
        let Some(desk) = Desk::live().await else {
            return BrowserMcpSkillsStatus {
                prompt_count: zephium_browser_mcp::PROMPT_COUNT as u32,
                tool_count: 34,
                targets: Vec::new(),
            };
        };
        tokio::task::spawn_blocking(move || skills_pack::status(&desk.places))
            .await
            .unwrap_or(BrowserMcpSkillsStatus {
                prompt_count: zephium_browser_mcp::PROMPT_COUNT as u32,
                tool_count: 34,
                targets: Vec::new(),
            })
    }

    async fn install_skill(&self, target_id: &str) -> BrowserMcpSkillActionResult {
        let Some(desk) = Desk::live().await else {
            return BrowserMcpSkillActionResult {
                done: false,
                changed: false,
                backup: None,
                error: Some("Skill installation is unavailable on this platform.".into()),
            };
        };
        let id = target_id.to_owned();
        tokio::task::spawn_blocking(move || skills_pack::install(&desk.places, &id))
            .await
            .unwrap_or_else(|_| BrowserMcpSkillActionResult {
                done: false,
                changed: false,
                backup: None,
                error: Some("Skill installation failed.".into()),
            })
    }

    async fn uninstall_skill(&self, target_id: &str) -> BrowserMcpSkillActionResult {
        let Some(desk) = Desk::live().await else {
            return BrowserMcpSkillActionResult {
                done: false,
                changed: false,
                backup: None,
                error: Some("Skill removal is unavailable on this platform.".into()),
            };
        };
        let id = target_id.to_owned();
        tokio::task::spawn_blocking(move || skills_pack::uninstall(&desk.places, &id))
            .await
            .unwrap_or_else(|_| BrowserMcpSkillActionResult {
                done: false,
                changed: false,
                backup: None,
                error: Some("Skill removal failed.".into()),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn it_is_off_and_without_javascript_until_the_person_says_otherwise() {
        let settings = Settings::read(|_| None);
        assert_eq!(
            settings,
            Settings {
                enabled: false,
                port: 47831,
                space: AgentSpace::Active,
                allow_js: false,
                auto_start: true,
                devtools: false,
                devtools_sites: String::new(),
                confirm_actions: true,
            }
        );
        assert_eq!(settings.wish(), Wish::Off);
        let space = SpaceId::generate();
        let stored = Settings::read(|key| {
            Some(match key {
                SPACE => space.to_string(),
                PORT => "20000".into(),
                DEVTOOLS_SITES => "a.example".into(),
                _ => "true".into(),
            })
        });
        assert_eq!(
            stored,
            Settings {
                enabled: true,
                port: 20000,
                space: AgentSpace::Pinned(space),
                allow_js: true,
                auto_start: true,
                devtools: true,
                devtools_sites: "a.example".into(),
                confirm_actions: true,
            }
        );
        assert_eq!(stored.wish(), Wish::On(20000));
        let mut changed = stored;
        assert!(changed.apply(SPACE, "active"));
        assert_eq!(changed.space, AgentSpace::Active);
        assert!(changed.apply(AUTO_START, "false") && !changed.auto_start);
        assert!(!changed.apply("ui.material", "none"));
        for key in KEYS {
            assert!(zephium_core::preferences::KEYS.contains(&key), "{key}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn many_changes_are_told_five_times_a_second_at_most() {
        let changed = Arc::new(Notify::new());
        let told = Arc::new(AtomicUsize::new(0));
        let count = told.clone();
        let task = tokio::spawn(tell(changed.clone(), EVENT_PAUSE, move || {
            count.fetch_add(1, Ordering::Relaxed);
        }));
        for _ in 0..1_000 {
            changed.notify_one();
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // The last change is told too, once the pause is over.
        tokio::time::sleep(EVENT_PAUSE * 2).await;
        let told = told.load(Ordering::Relaxed);
        assert!((4..=7).contains(&told), "{told}");
        task.abort();
    }

    #[test]
    fn views_are_shortened_for_the_interface() {
        let seen = client(ClientView {
            app: "claude-code".into(),
            client: "claude-code".into(),
            version: None,
            busy: true,
            last_seen_ms: 1_700_000_000_999,
        });
        assert_eq!(seen.last_seen, 1_700_000_000);
        let done = action(ActionView {
            tool: "browser_click",
            client: "claude-code".into(),
            site: Some("example.com".into()),
            at_ms: 1_700_000_000_000,
            duration_ms: u64::MAX,
            outcome: ActionOutcome::Refused,
        });
        assert_eq!(done.duration_ms, u32::MAX);
        assert_eq!(done.outcome, BrowserMcpOutcome::Refused);
    }

    #[test]
    fn the_code_is_for_the_window_and_never_for_a_log() {
        let asking = pairing(Pairing {
            until_ms: 1_700_000_000_999,
            step: PairingStep::Asking {
                name: "Codex".into(),
                returns_to: "127.0.0.1:51004".into(),
                code: "402917".into(),
                tries_left: 5,
            },
        });
        assert_eq!(asking.step, BrowserMcpPairingStep::Asking);
        assert_eq!(asking.until, 1_700_000_000);
        assert_eq!(asking.code.as_deref(), Some("402917"));
        assert!(!format!("{asking:?}").contains("402917"));
        let ended = pairing(Pairing {
            until_ms: 0,
            step: PairingStep::Ended(PairingEnd::TwoApps),
        });
        assert_eq!(ended.step, BrowserMcpPairingStep::TwoApps);
        assert_eq!((ended.name, ended.code), (None, None));
    }
}
