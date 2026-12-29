//! What an agent can ask the browser for.
use std::fmt;
use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use crate::resources::LiveResource;
use crate::Grant;

mod args;
mod schema;

pub(crate) use args::parse;
#[cfg(test)]
pub(crate) use schema::all_names;
pub(crate) use schema::{find, listing, Allowed, Tool, EVALUATE, NETWORK, READ_PAGES};

/// An element, by the ref a snapshot gave it or by CSS selector.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PageTarget {
    Ref(String),
    Selector(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryAction {
    Back,
    Forward,
    Reload,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WaitFor {
    Selector(String),
    Text(String),
    UrlContains(String),
    Load,
    NetworkIdle { quiet_ms: u64 },
    Ms(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HttpMethod {
    Get,
    Post,
    Head,
    Put,
    Delete,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Head => "HEAD",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FetchMode {
    Markdown,
    Text,
    Links,
    Json,
    Raw,
    Metadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MapsAction {
    SearchPlaces,
    GetDirections,
    OsmLookup,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TravelMode {
    Transit,
    Driving,
    Walking,
    TwoWheeler,
}

impl TravelMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transit => "transit",
            Self::Driving => "driving",
            Self::Walking => "walking",
            Self::TwoWheeler => "two_wheeler",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OptionChoice {
    Value(String),
    Label(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

/// How old a search result may be at most.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Since {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaAction {
    Status,
    Play,
    Pause,
    Mute,
    Unmute,
    /// In percent.
    Volume(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkAction {
    Start,
    List { limit: usize, only_failed: bool },
    Detail { id: u32 },
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PauseReason {
    Captcha,
    TwoFactor,
    SmsVerification,
    AccountReview,
    ManualStep,
}

impl PauseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Captcha => "captcha",
            Self::TwoFactor => "two_factor",
            Self::SmsVerification => "sms_verification",
            Self::AccountReview => "account_review",
            Self::ManualStep => "manual_step",
        }
    }
}

/// Where to begin reading a page's text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadFrom {
    /// This many characters into it.
    Offset(usize),
    /// A little before the first match.
    Find(String),
}

/// A tool call whose arguments are already checked and within their limits.
/// `tab: None` means the tab the person is looking at.
#[derive(Clone, Eq, PartialEq)]
pub enum ToolCall {
    ListTabs,
    NewTab {
        url: String,
        active: bool,
    },
    SwitchTab {
        tab: String,
    },
    /// One or several, each once and in the order given.
    CloseTab {
        tabs: Vec<String>,
    },
    /// Every tab this agent's own connection opened, and no other.
    CloseYours,
    /// Asks the person's own search engine, in a tab of its own that is
    /// closed again unless `keep_open`.
    Search {
        query: String,
        /// How many results.
        limit: usize,
        since: Option<Since>,
        max_chars: usize,
        keep_open: bool,
    },
    /// Reads the main text of several pages, each in a tab of its own behind
    /// the others that is closed again. `max_chars` is for each page.
    ReadPages {
        urls: Vec<String>,
        max_chars: usize,
    },
    Navigate {
        tab: Option<String>,
        url: String,
    },
    History {
        tab: Option<String>,
        action: HistoryAction,
    },
    Wait {
        tab: Option<String>,
        until: WaitFor,
        timeout_ms: u64,
    },
    Snapshot {
        tab: Option<String>,
        interactive_only: bool,
        /// Only what differs from the snapshot this agent took before.
        changes_only: bool,
        max_chars: usize,
    },
    GetText {
        tab: Option<String>,
        selector: Option<String>,
        max_chars: usize,
        /// Only the main text, without menus, ads and related lists.
        article: bool,
        from: ReadFrom,
    },
    /// Of what is in view, or of one element.
    Screenshot {
        tab: Option<String>,
        target: Option<PageTarget>,
    },
    ConsoleLogs {
        tab: Option<String>,
        limit: usize,
    },
    Click {
        tab: Option<String>,
        target: PageTarget,
        button: MouseButton,
        double: bool,
        /// Whether to answer with the lines of the page that changed.
        changes: bool,
        confirm_action: bool,
    },
    Type {
        tab: Option<String>,
        target: PageTarget,
        text: String,
        clear: bool,
        submit: bool,
        changes: bool,
        confirm_action: bool,
    },
    PressKey {
        tab: Option<String>,
        key: String,
        changes: bool,
    },
    SelectOption {
        tab: Option<String>,
        target: PageTarget,
        choice: OptionChoice,
        changes: bool,
    },
    Hover {
        tab: Option<String>,
        target: PageTarget,
    },
    /// `amount` is in CSS pixels.
    Scroll {
        tab: Option<String>,
        target: Option<PageTarget>,
        direction: ScrollDirection,
        amount: u32,
    },
    Drag {
        tab: Option<String>,
        from: PageTarget,
        to: PageTarget,
    },
    /// The person confirms each one.
    UploadFile {
        tab: Option<String>,
        target: PageTarget,
        paths: Vec<String>,
    },
    HandleDialog {
        tab: Option<String>,
        accept: bool,
        text: Option<String>,
    },
    /// Sound and video of the page.
    Media {
        tab: Option<String>,
        action: MediaAction,
    },
    SavePdf {
        tab: Option<String>,
    },
    Network {
        tab: Option<String>,
        action: NetworkAction,
    },
    Evaluate {
        tab: Option<String>,
        expression: String,
    },
    RequestUserAction {
        tab: Option<String>,
        message: String,
        timeout_ms: u64,
    },
    /// Native Rust HTTP/HTTPS fetch with SSRF protection, per-hop redirect
    /// checks, bounded decompression, and HTML extraction.
    WebFetch {
        url: String,
        method: HttpMethod,
        headers: Vec<(String, String)>,
        body: Option<String>,
        mode: FetchMode,
        max_bytes: usize,
        timeout_ms: u64,
        follow_redirects: bool,
    },
    /// Rich-editor input supporting standard inputs and contenteditable editors
    /// (Lexical, Draft.js, Slate, React controlled inputs).
    InputRich {
        tab: Option<String>,
        target: PageTarget,
        text: String,
        clear_first: bool,
        press_enter: bool,
        confirm_action: bool,
    },
    /// Primary human handoff tool for CAPTCHA, 2FA, SMS verification, and
    /// manual checkpoints with Focus Tab / Resume / Cancel controls.
    PauseForHuman {
        tab: Option<String>,
        reason: PauseReason,
        instruction: String,
        timeout_secs: u64,
    },
    /// Lists ONLY safe non-secret payment card metadata (never PAN/CVV/full expiry).
    ListPaymentCards,
    /// Consent-gated DPAPI blind-fill of a saved payment card directly into an
    /// HTTPS checkout page on the UI thread (zero secret exposure to MCP).
    FillPaymentCard {
        tab: Option<String>,
        card_id: String,
        card_label: Option<String>,
        fill_cvv: bool,
    },
    /// Scoped, consent-gated, read-only webmail OTP extractor (returns only
    /// structured OTP candidates, never raw email bodies/HTML).
    CheckEmailOtp {
        tab: Option<String>,
        sender_filter: Option<String>,
        max_age_minutes: u64,
    },
    /// Structured Google Maps place & public-transit research, plus optional
    /// OpenStreetMap/Nominatim lookup.
    MapsResearch {
        tab: Option<String>,
        action: MapsAction,
        query: Option<String>,
        origin: Option<String>,
        destination: Option<String>,
        travel_mode: TravelMode,
        max_results: usize,
    },
}

impl ToolCall {
    /// The tool's name on the wire.
    pub fn name(&self) -> &'static str {
        match self {
            Self::ListTabs => "browser_list_tabs",
            Self::NewTab { .. } => "browser_new_tab",
            Self::SwitchTab { .. } => "browser_switch_tab",
            Self::CloseTab { .. } | Self::CloseYours => "browser_close_tab",
            Self::Search { .. } => "browser_search",
            Self::ReadPages { .. } => READ_PAGES,
            Self::Navigate { .. } => "browser_navigate",
            Self::History { .. } => "browser_history",
            Self::Wait { .. } => "browser_wait",
            Self::Snapshot { .. } => "browser_snapshot",
            Self::GetText { .. } => "browser_get_text",
            Self::Screenshot { .. } => "browser_screenshot",
            Self::ConsoleLogs { .. } => "browser_console_logs",
            Self::Click { .. } => "browser_click",
            Self::Type { .. } => "browser_type",
            Self::PressKey { .. } => "browser_press_key",
            Self::SelectOption { .. } => "browser_select_option",
            Self::Hover { .. } => "browser_hover",
            Self::Scroll { .. } => "browser_scroll",
            Self::Drag { .. } => "browser_drag",
            Self::UploadFile { .. } => "browser_upload_file",
            Self::HandleDialog { .. } => "browser_handle_dialog",
            Self::Media { .. } => "browser_media",
            Self::SavePdf { .. } => "browser_save_pdf",
            Self::Network { .. } => NETWORK,
            Self::Evaluate { .. } => EVALUATE,
            Self::RequestUserAction { .. } => "browser_request_user_action",
            Self::WebFetch { .. } => "web_fetch",
            Self::InputRich { .. } => "browser_input_rich",
            Self::PauseForHuman { .. } => "browser_pause_for_human",
            Self::ListPaymentCards => "browser_list_payment_cards",
            Self::FillPaymentCard { .. } => "browser_fill_payment_card",
            Self::CheckEmailOtp { .. } => "browser_check_email_otp",
            Self::MapsResearch { .. } => "browser_maps_research",
        }
    }

    /// The tab the agent named, if it named just one.
    pub fn tab(&self) -> Option<&str> {
        match self {
            Self::ListTabs
            | Self::NewTab { .. }
            | Self::CloseYours
            | Self::Search { .. }
            | Self::ReadPages { .. }
            | Self::WebFetch { .. }
            | Self::ListPaymentCards => None,
            Self::SwitchTab { tab } => Some(tab),
            Self::CloseTab { tabs } => match tabs.as_slice() {
                [tab] => Some(tab),
                _ => None,
            },
            Self::Navigate { tab, .. }
            | Self::History { tab, .. }
            | Self::Wait { tab, .. }
            | Self::Snapshot { tab, .. }
            | Self::GetText { tab, .. }
            | Self::Screenshot { tab, .. }
            | Self::ConsoleLogs { tab, .. }
            | Self::Click { tab, .. }
            | Self::Type { tab, .. }
            | Self::PressKey { tab, .. }
            | Self::SelectOption { tab, .. }
            | Self::Hover { tab, .. }
            | Self::Scroll { tab, .. }
            | Self::Drag { tab, .. }
            | Self::UploadFile { tab, .. }
            | Self::HandleDialog { tab, .. }
            | Self::Media { tab, .. }
            | Self::SavePdf { tab }
            | Self::Network { tab, .. }
            | Self::Evaluate { tab, .. }
            | Self::RequestUserAction { tab, .. }
            | Self::InputRich { tab, .. }
            | Self::PauseForHuman { tab, .. }
            | Self::FillPaymentCard { tab, .. }
            | Self::CheckEmailOtp { tab, .. }
            | Self::MapsResearch { tab, .. } => tab.as_deref(),
        }
    }
}

/// Only the tool and the tab: the rest is what the agent types and visits.
impl fmt::Debug for ToolCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(self.name())
            .field("tab", &self.tab())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq)]
pub enum ToolOutput {
    Text(String),
    Json(Value),
    Image {
        mime: &'static str,
        bytes: Vec<u8>,
        note: String,
    },
}

/// The kind only: the content comes from the person's pages.
impl fmt::Debug for ToolOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Text(_) => "Text(..)",
            Self::Json(_) => "Json(..)",
            Self::Image { .. } => "Image(..)",
        })
    }
}

/// Why a call did not work, as a sentence the agent can act on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolFailure(pub String);

/// The agent behind a call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Caller {
    /// Which connection it is; two windows of one agent differ here.
    pub session: String,
    /// The id of the grant that let it in.
    pub app: String,
    /// The name of the grant. Without one, the name the agent gave itself,
    /// cleaned for display. Not proof.
    pub client: String,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub output: ToolOutput,
    /// The host the call worked on, for the list of recent actions.
    pub site: Option<String>,
}

pub type ToolFuture = Pin<Box<dyn Future<Output = Result<Answer, ToolFailure>> + Send>>;
pub type ResourceFuture = Pin<Box<dyn Future<Output = Result<String, ToolFailure>> + Send>>;

/// The browser behind the tools.
pub trait BrowserTools: Send + Sync + 'static {
    /// Whether the person lets agents run JavaScript. Asked every time, so a
    /// change in the settings counts at once.
    fn js_allowed(&self) -> bool;
    /// Whether the person lets agents look at a page's network requests.
    /// Asked every time as well.
    fn devtools_allowed(&self) -> bool {
        false
    }
    /// Runs one call. Dropping the future cancels it.
    fn call(&self, caller: Caller, call: ToolCall) -> ToolFuture;
    /// Reads one of the live `zephium://` MCP resources (non-private tabs or
    /// recent completed downloads).
    fn read_resource(&self, caller: Caller, resource: LiveResource) -> ResourceFuture {
        let _ = (caller, resource);
        Box::pin(std::future::ready(Err(ToolFailure(
            "This resource is not available.".into(),
        ))))
    }
    /// The connected agents, the recent actions or the pairing changed.
    fn activity(&self);
    /// Keeps the grant of an app that signed in by address. `true` only when
    /// it is on disk and was passed to [`Server::allow`](crate::Server::allow);
    /// the app gets its token then. It is stopped after five seconds.
    fn keep(&self, grant: Grant) -> Pin<Box<dyn Future<Output = bool> + Send>> {
        drop(grant);
        Box::pin(std::future::ready(false))
    }
}
