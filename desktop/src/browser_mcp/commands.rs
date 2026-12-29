//! What the main window asks of the server, and what it is told.

use serde::Serialize;
use tauri::{Manager as _, WebviewWindow};
use tauri_specta::Event;

use super::roster::failed;
use super::{Service, SERVICE};
use crate::{authorize, shutdown_started, CallerPolicy};

/// The most a copied setup command may hold.
const MAX_COPY_BYTES: usize = 8 * 1024;
const MAX_ASK_ID_BYTES: usize = 64;
const MAX_APP_ID_BYTES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpState {
    Off,
    Starting,
    Listening,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpProblem {
    /// Another program has the port.
    PortInUse,
    /// The token was sealed for another Windows account or is damaged; a new
    /// one repairs it.
    TokenUnreadable,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpClient {
    /// The name Zephium knows the app by, or, of one set up by hand, the name
    /// it gave itself.
    pub name: String,
    pub version: Option<String>,
    /// It has a call running now.
    pub busy: bool,
    /// Unix seconds.
    pub last_seen: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpOutcome {
    Running,
    Done,
    Refused,
    Cancelled,
}

/// One thing an agent did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpAction {
    /// The tool's name, such as `browser_click`.
    pub tool: String,
    pub client: String,
    /// The host it worked on, when it is known.
    pub site: Option<String>,
    /// Unix seconds.
    pub at: u32,
    pub duration_ms: u32,
    pub outcome: BrowserMcpOutcome,
}

/// A file an agent wants to put into a page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpFile {
    pub name: String,
    pub folder: String,
    pub size_bytes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpAskKind {
    UserAction,
    Upload,
    PauseForHuman,
    ActionConfirm,
    PaymentFill,
    EmailOtp,
}

/// Something an agent needs the person to do, or to allow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpAsk {
    pub id: String,
    pub kind: BrowserMcpAskKind,
    pub client: String,
    pub site: Option<String>,
    /// The agent's own words, as plain text. Empty when there are `files`.
    pub message: String,
    /// Structured checkpoint reason for `pause_for_human` (e.g. `captcha`, `two_factor`).
    pub reason: Option<String>,
    /// Whether this ask is linked to a live tab that can be focused.
    pub has_tab: bool,
    /// Files the site gets when the person agrees.
    pub files: Vec<BrowserMcpFile>,
    /// Payment card metadata (non-secret) for `payment_fill`.
    pub card_brand: Option<String>,
    pub card_last4: Option<String>,
    pub card_label: Option<String>,
    pub fill_cvv: bool,
    /// Optional sender/service filter for `email_otp`.
    pub sender_filter: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpStatus {
    /// False where outside agents are not supported.
    pub available: bool,
    pub state: BrowserMcpState,
    /// Why `state` is `failed`.
    pub problem: Option<BrowserMcpProblem>,
    pub port: u16,
    pub clients: Vec<BrowserMcpClient>,
    /// Newest first, at most ten.
    pub actions: Vec<BrowserMcpAction>,
    /// Empty while an app signs in, so that nobody mixes the two up.
    pub asks: Vec<BrowserMcpAsk>,
    /// The apps that signed in by address.
    pub grants: Vec<BrowserMcpGrant>,
    /// An app signing in by address, or how the last one ended.
    pub pairing: Option<BrowserMcpPairing>,
}

/// An app that signed in by address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpGrant {
    pub id: String,
    /// What the app calls itself.
    pub name: String,
    /// Unix seconds.
    pub created: u32,
    /// Unix seconds.
    pub last_used: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpPairingStep {
    /// For an app to open its page, or to fetch its token after the code.
    Waiting,
    /// The person has to type the code on the app's page.
    Asking,
    Connected,
    /// Two apps asked at once, and nobody can tell which is the right one.
    TwoApps,
    TooManyTries,
    TimedOut,
    /// The app did not finish, or could not be kept.
    NotKept,
}

#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpPairing {
    pub step: BrowserMcpPairingStep,
    /// When this step ends by itself, in Unix seconds.
    pub until: u32,
    /// What the app calls itself, while it asks.
    pub name: Option<String>,
    /// Where it waits for the answer, such as `127.0.0.1:51004`.
    pub returns_to: Option<String>,
    /// Six digits, for the person's eyes only.
    pub code: Option<String>,
    pub tries_left: Option<u8>,
}

/// Without the code.
impl std::fmt::Debug for BrowserMcpPairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserMcpPairing")
            .field("step", &self.step)
            .field("until", &self.until)
            .field("name", &self.name)
            .field("returns_to", &self.returns_to)
            .field("tries_left", &self.tries_left)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpAppState {
    NotInstalled,
    Ready,
    Connected,
    /// Connected, but it starts a Zephium that is somewhere else.
    OldPath,
    /// The person has an entry named `zephium` there that is not ours.
    Manual,
    /// Its settings cannot be read, or not changed safely.
    Unreadable,
}

/// What the person has to do before the app sees a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpAppAfter {
    Nothing,
    NewSession,
    Restart,
    /// Trust the server in the app's own list.
    Trust,
}

/// An app on this computer that can be connected with one click.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpApp {
    pub id: String,
    pub name: String,
    /// What its own settings say.
    pub state: BrowserMcpAppState,
    /// Zephium lets it in, whatever its settings say.
    pub has_access: bool,
    /// The settings file that is or would be changed, as the person reads it.
    pub file: String,
    pub after: BrowserMcpAppAfter,
    /// Unix seconds.
    pub last_used: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpAppProblem {
    NotInstalled,
    Unreadable,
    /// The app wrote its settings at the same moment.
    ChangedMeanwhile,
    NotWritten,
    /// The app's own command did not work.
    CommandFailed,
    /// Thirty-two apps are connected already.
    TooMany,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpAppDone {
    pub done: bool,
    /// Also beside `done`: the app is out, but its settings still name
    /// Zephium.
    pub problem: Option<BrowserMcpAppProblem>,
    /// Where the settings from before are.
    pub backup: Option<String>,
}

/// What a setup command is made of, apart from the token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpSetup {
    pub url: String,
    /// The full path of this program, which `--mcp-stdio` turns into a bridge.
    pub program: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BrowserMcpSkillState {
    NotInstalled,
    UpToDate,
    UpdateAvailable,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpSkillTarget {
    pub id: String,
    pub name: String,
    pub detected: bool,
    pub state: BrowserMcpSkillState,
    pub file: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpSkillsStatus {
    pub prompt_count: u32,
    pub tool_count: u32,
    pub targets: Vec<BrowserMcpSkillTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub(crate) struct BrowserMcpSkillActionResult {
    pub done: bool,
    pub changed: bool,
    pub backup: Option<String>,
    pub error: Option<String>,
}

/// The server, its agents or their requests changed; whoever shows them asks
/// again.
#[derive(Clone, Debug, Serialize, specta::Type, Event)]
pub(crate) struct BrowserMcpChanged {}

/// The service, for the main chrome while Zephium is not closing.
fn admitted(caller: &WebviewWindow, command: &str) -> Option<&'static Service> {
    if !authorize(caller, CallerPolicy::Main, command) || shutdown_started(caller.app_handle()) {
        return None;
    }
    SERVICE.get()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_status(caller: WebviewWindow) -> BrowserMcpStatus {
    match admitted(&caller, "browser_mcp_status") {
        Some(service) => service.status().await,
        None => BrowserMcpStatus {
            available: cfg!(target_os = "windows"),
            state: BrowserMcpState::Off,
            problem: None,
            port: zephium_core::preferences::MCP_PORT,
            clients: Vec::new(),
            actions: Vec::new(),
            asks: Vec::new(),
            grants: Vec::new(),
            pairing: None,
        },
    }
}

/// The address and the program an agent is set up with.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_setup(caller: WebviewWindow) -> Option<BrowserMcpSetup> {
    admitted(&caller, "browser_mcp_setup")?.setup()
}

/// The token itself, for the person to see or to put in a setup command.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_token(caller: WebviewWindow) -> Option<String> {
    admitted(&caller, "browser_mcp_token")?.token().await
}

/// Replaces the token, which signs out every app that was set up by hand.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_new_token(caller: WebviewWindow) -> bool {
    match admitted(&caller, "browser_mcp_new_token") {
        Some(service) => service.new_token().await,
        None => false,
    }
}

/// Copies a setup command, which may hold the token, and has every clipboard
/// history leave it out.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_copy(caller: WebviewWindow, text: String) -> bool {
    if !copyable(&text) || admitted(&caller, "browser_mcp_copy").is_none() {
        return false;
    }
    tauri::async_runtime::spawn_blocking(move || crate::clipboard::put_secret_text(&text))
        .await
        .unwrap_or(false)
}

fn copyable(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_COPY_BYTES && !text.contains('\0')
}

/// Ends every agent's session. One that still has its token can return.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_disconnect(caller: WebviewWindow) -> bool {
    admitted(&caller, "browser_mcp_disconnect").is_some_and(Service::disconnect)
}

/// The person did what an agent asked for, or will not.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_answer(caller: WebviewWindow, id: String, done: bool) -> bool {
    id.len() <= MAX_ASK_ID_BYTES
        && admitted(&caller, "browser_mcp_answer").is_some_and(|service| service.answer(&id, done))
}

/// Brings the target tab of an open ask/handoff card to the front.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_focus_ask_tab(caller: WebviewWindow, id: String) -> bool {
    if id.len() > MAX_ASK_ID_BYTES {
        return false;
    }
    match admitted(&caller, "browser_mcp_focus_ask_tab") {
        Some(service) => service.focus_ask_tab(&id).await,
        None => false,
    }
}

/// The apps this computer may have, whether they are here, and whether they
/// are connected. Reads their settings, starts none of them.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_apps(caller: WebviewWindow) -> Vec<BrowserMcpApp> {
    match admitted(&caller, "browser_mcp_apps") {
        Some(service) => service.apps().await,
        None => Vec::new(),
    }
}

/// Lets an app in and puts Zephium into its settings. Changes no preference:
/// the server stays off while it is off.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_connect(caller: WebviewWindow, app: String) -> BrowserMcpAppDone {
    match admitted(&caller, "browser_mcp_connect") {
        Some(service) if app.len() <= MAX_APP_ID_BYTES => service.connect(&app).await,
        _ => failed(BrowserMcpAppProblem::Unavailable),
    }
}

/// Shuts an app out at once and takes Zephium out of its settings. `id` is an
/// app's, or that of one that signed in by address.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_revoke(caller: WebviewWindow, id: String) -> BrowserMcpAppDone {
    match admitted(&caller, "browser_mcp_revoke") {
        Some(service) if id.len() <= MAX_APP_ID_BYTES => service.revoke(&id).await,
        _ => failed(BrowserMcpAppProblem::Unavailable),
    }
}

/// Lets one app sign in by address within five minutes, or ends that. False
/// when the server is not listening.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_pair(caller: WebviewWindow, open: bool) -> bool {
    match admitted(&caller, "browser_mcp_pair") {
        Some(service) => service.pair(open).await,
        None => false,
    }
}

/// Inspects locally installed AI skill harnesses and their `SKILL.md` status.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_skills_status(caller: WebviewWindow) -> BrowserMcpSkillsStatus {
    match admitted(&caller, "browser_mcp_skills_status") {
        Some(service) => service.skills_status().await,
        None => BrowserMcpSkillsStatus {
            prompt_count: zephium_browser_mcp::PROMPT_COUNT as u32,
            tool_count: 34,
            targets: Vec::new(),
        },
    }
}

/// Atomically installs or updates Zephium's `SKILL.md` into one local harness.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_install_skill(
    caller: WebviewWindow,
    target_id: String,
) -> BrowserMcpSkillActionResult {
    match admitted(&caller, "browser_mcp_install_skill") {
        Some(service) if target_id.len() <= MAX_APP_ID_BYTES => {
            service.install_skill(&target_id).await
        }
        _ => BrowserMcpSkillActionResult {
            done: false,
            changed: false,
            backup: None,
            error: Some("Skill installation is unavailable.".into()),
        },
    }
}

/// Safely removes Zephium's `SKILL.md` from one local harness.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_uninstall_skill(
    caller: WebviewWindow,
    target_id: String,
) -> BrowserMcpSkillActionResult {
    match admitted(&caller, "browser_mcp_uninstall_skill") {
        Some(service) if target_id.len() <= MAX_APP_ID_BYTES => {
            service.uninstall_skill(&target_id).await
        }
        _ => BrowserMcpSkillActionResult {
            done: false,
            changed: false,
            backup: None,
            error: Some("Skill removal is unavailable.".into()),
        },
    }
}

/// Returns the embedded master `SKILL.md` content for 1-click Copy in Settings.
#[tauri::command]
#[specta::specta]
pub(crate) async fn browser_mcp_skill_markdown(caller: WebviewWindow) -> Option<String> {
    admitted(&caller, "browser_mcp_skill_markdown")?;
    Some(zephium_browser_mcp::SKILL_MARKDOWN.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_bounded_text_is_copied() {
        assert!(copyable("claude mcp add"));
        assert!(copyable(&"a".repeat(MAX_COPY_BYTES)));
        assert!(!copyable(&"a".repeat(MAX_COPY_BYTES + 1)));
        assert!(!copyable(""));
        // Windows would end the text there.
        assert!(!copyable("one\0two"));
    }

    /// What the marks do on a real clipboard is the ignored native check in
    /// `clipboard/windows.rs`; this holds the path from the command to them.
    #[test]
    fn a_copy_goes_out_marked_private() {
        let command = include_str!("commands.rs")
            .split("async fn browser_mcp_copy(")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .unwrap();
        assert!(command.contains("crate::clipboard::put_secret_text(&text)"));
        let copy = include_str!("../clipboard/mod.rs")
            .split("fn put_secret_text(")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .unwrap();
        assert!(copy.contains("windows::Content::Text(text), true)"));
    }

    #[test]
    fn every_command_answers_the_main_window_alone() {
        let source = include_str!("commands.rs");
        let production = source.split("#[cfg(test)]").next().unwrap();
        let commands: Vec<&str> = production.split("#[tauri::command]").skip(1).collect();
        assert_eq!(commands.len(), 16);
        for command in commands {
            let name = command
                .split("async fn ")
                .nth(1)
                .and_then(|rest| rest.split('(').next())
                .unwrap();
            assert!(
                command.contains(&format!("admitted(&caller, \"{name}\")")),
                "{name}"
            );
        }
        let registered = include_str!("../lib.rs");
        for name in ["apps", "connect", "revoke", "pair"] {
            let line = format!("browser_mcp::commands::browser_mcp_{name},");
            assert_eq!(registered.matches(&line).count(), 1, "{name}");
        }
        let gate = production.split("fn admitted(").nth(1).unwrap();
        assert!(gate.contains("authorize(caller, CallerPolicy::Main, command)"));
        assert!(gate.contains("shutdown_started("));
    }
}
