//! What an outside agent, such as a coding tool on this computer, may ask of a
//! page: to describe it, read it, and act in it as the person would. The page
//! stays the page's own: what it says is data, a field that holds a secret is
//! never read out, and nothing here reaches a private page.
//!
//! Only Windows drives pages this way. Elsewhere every request is answered
//! with [`PageAgentFailure::Unavailable`].

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};

/// The most requests under way at once; one more is refused.
const MAX_RUNNING: usize = 16;
const MAX_SELECTOR_CHARS: usize = 2_000;
const MAX_TEXT_CHARS: usize = 20_000;
const MAX_CONSOLE: usize = 200;
const MAX_LINKS: usize = 500;
const MAX_FILES: usize = 20;
/// The most a script's own answer may weigh, as JSON.
pub(crate) const MAX_VALUE_BYTES: usize = 200_000;
/// A refused address or a thrown error, as told to the agent.
const MAX_SAID_CHARS: usize = 2_000;
const MAX_ENTRY_CHARS: usize = 600;
/// The most refs a page keeps, as the page script has it.
#[cfg(any(target_os = "windows", test))]
pub(crate) const MAX_REFS: u32 = 5_000;

const SCRIPT: &str = include_str!("page_agent.js");

pub(crate) mod network;
pub(crate) mod reading;
pub(crate) mod veil;

/// The element an act is meant for.
#[derive(Clone, PartialEq, Eq)]
pub enum AgentTarget {
    /// A ref from a snapshot, such as `e12`.
    Ref(String),
    /// A CSS selector; the first match that is shown counts.
    Selector(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentButton {
    Left,
    Middle,
    /// Tells the page of a right click without opening the browser's own menu.
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentScroll {
    Up,
    Down,
    Left,
    Right,
}

/// What to do with the sound or video of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentMedia {
    Status,
    Play,
    Pause,
    Mute,
    Unmute,
    /// In percent; more than 100 counts as 100.
    Volume(u8),
}

/// What to do with the record of a page's requests. Nothing is recorded before
/// `Start`, and the record ends by itself after ten minutes, when the page
/// leaves the site it was started on, and when the tab is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentNetwork {
    /// `{recording, site}`. A record under way starts anew.
    Start,
    /// `{recording, site, entries: [{id, method, url, type, status, mime, size,
    /// ms, cached, failure}], dropped}`, oldest first, the newest `limit`.
    List { limit: usize, only_failed: bool },
    /// One entry, with `request_headers`, `response_headers`, `request_body`
    /// and `response_body`, or `body_note` saying why there is no body.
    Detail { id: u32 },
    /// `{recording: false}`; forgets the record.
    Stop,
}

/// One request, and beside each what its [`PageAgentReply::Value`] holds.
#[derive(Clone, PartialEq, Eq)]
pub enum PageAgentOp {
    /// `{url, title, text, truncated, viewport}`; `text` has a line for each
    /// thing on the page, those that can be acted on with a ref. It begins
    /// with a line for each sound or video shown or playing, three at most.
    ///
    /// The page remembers the last whole look of each `session`. With
    /// `changes_only` only what is new (`+`), changed (`~`) or gone (`-`) since
    /// is told. The answer's `changes_only` is false when there was nothing to
    /// compare with and `text` is the whole snapshot.
    Snapshot {
        interactive_only: bool,
        max_chars: usize,
        session: u64,
        changes_only: bool,
    },
    /// `{}`. Notes how the page is now, for [`PageAgentOp::Changes`] after the
    /// act that follows. It leaves every session's last snapshot as it is.
    Mark,
    /// `{text, changed, truncated, compared}`: once the page has rested for a
    /// moment, what became of it since [`PageAgentOp::Mark`], a line for each
    /// thing as in a snapshot of changes. `compared` is false for a page too
    /// large to compare. Refused as `Stale` when the page is a new one.
    Changes { max_chars: usize },
    /// `{url, title, text, truncated, article}`; `text` is light Markdown.
    /// With `article` only the main text is read, without menus, adverts and
    /// lists of other pages; the answer's `article` is false when none was
    /// found and the whole page was read. Without a selector `text` begins
    /// with the same lines on sound and video as a snapshot.
    ///
    /// Only a part is told: from the character `offset` on, and with `find`
    /// from a little before the first match after it. Of a text that goes on
    /// the answer has a `next_offset`; of a search it has `matches`, how many
    /// there are, and `found_at`, where the first of them begin. `matches` 0
    /// comes with an empty `text`. The text of frames of other sites stands at
    /// the end, unless there is a selector or `article`.
    Text {
        selector: Option<String>,
        max_chars: usize,
        article: bool,
        offset: usize,
        find: Option<String>,
    },
    /// `{links: [{text, url}], truncated}`: where the shown links lead, in the
    /// page's order and each address once. Links within the page are left out.
    Links { limit: usize },
    /// `{url, title, ready_state, navigating, idle_ms, media}`. `media` has a
    /// line for each sound or video shown or playing, such as `video "Trailer"
    /// playing 0:12 / 3:45 muted volume 80%`. `idle_ms` counts from
    /// the last file the page finished loading, and is 0 while it loads; a
    /// request that has not been answered yet cannot be seen.
    State,
    /// `{found, attached}`. `found` means shown on the page with the text on
    /// it, `attached` that the selector matches at all.
    Has {
        selector: Option<String>,
        text: Option<String>,
    },
    /// `{via, navigating}`; `via` is `pointer`, or `script` for a page that is
    /// not on screen and for an element that its list keeps out of sight.
    Click {
        target: AgentTarget,
        button: AgentButton,
        double: bool,
    },
    /// `{via, took, exact, submitted, navigating}`: whether the field changed,
    /// and whether it holds just what was written.
    Type {
        target: AgentTarget,
        text: String,
        clear: bool,
        submit: bool,
    },
    /// Rich-editor input (`contenteditable`, Lexical, Draft.js, Slate, React
    /// controlled inputs) using CDP `Input.insertText` and verified DOM events.
    InputRich {
        target: AgentTarget,
        text: String,
        clear_first: bool,
        press_enter: bool,
    },
    /// Structured extraction from a Google Maps tab (`places` or `directions`).
    MapsExtract { mode: String, max_results: usize },
    /// Read-only scan of visible inbox rows and currently open email snippet
    /// for OTP extraction (never clicks links or mutates the page).
    WebmailOtpScan,
    /// `{via, navigating}`.
    Press { key: String },
    /// `{took, changed}`.
    Select {
        target: AgentTarget,
        value: Option<String>,
        label: Option<String>,
    },
    /// `{via}`. Refused as [`PageAgentFailure::OutOfView`] when a list keeps
    /// the element out of sight.
    Hover { target: AgentTarget },
    /// `{moved, at_end, position, most}`, in CSS pixels like `amount`. When
    /// the page undid the scroll, `moved` is false and `put_back` true.
    Scroll {
        target: Option<AgentTarget>,
        direction: AgentScroll,
        amount: u32,
    },
    /// The value itself. Runs in the page's own world, as nobody's click.
    Evaluate { expression: String },
    /// `{entries: [{level, text, source, at_ms}], dropped}`, oldest first.
    Console { limit: usize },
    /// A [`PageAgentReply::Image`] of what is on screen, or of one element,
    /// which is scrolled into view for it. Of an element larger than the view
    /// it holds the part that fits.
    Screenshot { target: Option<AgentTarget> },
    /// `{media, took, refused, tab_muted}` for the sound or video that plays,
    /// or the largest: `media` is its line as in `State`, read a moment later,
    /// `took` whether it does as told, and `refused` is `autoplay` when the
    /// page may not play aloud before the person has clicked in it.
    Media { action: AgentMedia },
    /// `{name, bytes}`: the page as a PDF in `folder`, under a new name.
    SavePdf { folder: PathBuf },
    /// `{via, navigating}`. Both ends have to be in sight at once for a
    /// pointer; otherwise, and off screen, `via` is `script`.
    Drag { from: AgentTarget, to: AgentTarget },
    /// `{files, navigating}`. Gives a file field these files. The person has
    /// been asked about `site`, a host as in an address: on any other the
    /// request is refused as `Navigated`.
    SetFiles {
        target: AgentTarget,
        paths: Vec<PathBuf>,
        site: String,
    },
    /// `{answered: true}`. Answers the dialog that an act of an agent opened;
    /// see [`PageAgentFailure::DialogOpen`]. An act that opens one is answered
    /// with `dialog: {kind, message, site}` instead of its own facts.
    Dialog { accept: bool, text: Option<String> },
    /// See [`AgentNetwork`].
    Network { action: AgentNetwork },
}

/// Names the request and nothing of what it carries, so that a log can hold it.
impl fmt::Debug for PageAgentOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Snapshot { .. } => "Snapshot",
            Self::Text { .. } => "Text",
            Self::Links { .. } => "Links",
            Self::State => "State",
            Self::Has { .. } => "Has",
            Self::Click { .. } => "Click",
            Self::Type { .. } => "Type",
            Self::InputRich { .. } => "InputRich",
            Self::MapsExtract { .. } => "MapsExtract",
            Self::WebmailOtpScan => "WebmailOtpScan",
            Self::Press { .. } => "Press",
            Self::Select { .. } => "Select",
            Self::Hover { .. } => "Hover",
            Self::Scroll { .. } => "Scroll",
            Self::Evaluate { .. } => "Evaluate",
            Self::Console { .. } => "Console",
            Self::Screenshot { .. } => "Screenshot",
            Self::Mark => "Mark",
            Self::Changes { .. } => "Changes",
            Self::Media { .. } => "Media",
            Self::SavePdf { .. } => "SavePdf",
            Self::Drag { .. } => "Drag",
            Self::SetFiles { .. } => "SetFiles",
            Self::Dialog { .. } => "Dialog",
            Self::Network { .. } => "Network",
        })
    }
}

#[derive(Clone, PartialEq)]
pub enum PageAgentReply {
    Value(Value),
    Image {
        mime: &'static str,
        bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
}

impl fmt::Debug for PageAgentReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Value(_) => "Value",
            Self::Image { .. } => "Image",
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum PageAgentFailure {
    /// No such page, or one of another Space.
    NoPage,
    Private,
    /// Not an ordinary web page.
    Blocked,
    /// A picture was asked of a page that is not on screen.
    NotShown,
    /// The ref is from an older page, or its element is gone.
    Stale,
    NotFound,
    /// Something lies over the element: its tag, id and class.
    Covered(String),
    /// The element is in a list that shows only some of its items, and this
    /// one could not be brought into sight. `next` is the ref of the control
    /// that moves the list towards it, and `link` where the element itself
    /// leads, each when there is one.
    OutOfView {
        next: Option<String>,
        link: Option<String>,
    },
    Disabled,
    BadSelector,
    /// No such key, or one that would use the person's clipboard.
    BadKey,
    /// The page moved on before the request was done.
    Navigated,
    TimedOut,
    /// A dialog of the page's (`alert`, `confirm`, `prompt`, `beforeunload`)
    /// holds it up. Only one that an agent's own act opened is `yours` to
    /// answer; any other is the person's.
    DialogOpen {
        kind: String,
        message: String,
        yours: bool,
    },
    NoDialog,
    /// A sentence of the browser's own, or what an evaluated script threw.
    Script(String),
    Unavailable,
}

impl fmt::Debug for PageAgentFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoPage => "NoPage",
            Self::Private => "Private",
            Self::Blocked => "Blocked",
            Self::NotShown => "NotShown",
            Self::Stale => "Stale",
            Self::NotFound => "NotFound",
            Self::Covered(_) => "Covered",
            Self::OutOfView { .. } => "OutOfView",
            Self::Disabled => "Disabled",
            Self::BadSelector => "BadSelector",
            Self::BadKey => "BadKey",
            Self::Navigated => "Navigated",
            Self::TimedOut => "TimedOut",
            Self::DialogOpen { .. } => "DialogOpen",
            Self::NoDialog => "NoDialog",
            Self::Script(_) => "Script",
            Self::Unavailable => "Unavailable",
        })
    }
}

/// Whether an outside agent may see a page at all: a web page, a developer's
/// own `localhost` included, and never one the browser serves itself.
pub fn agent_may_see(url: &url::Url) -> bool {
    zephium_core::navigation::outside_agent_may_see(url)
}

/// `url` as an agent is told it, without a user name or password.
pub(crate) fn told_url(url: &str) -> Option<String> {
    let mut url = url::Url::parse(url).ok().filter(agent_may_see)?;
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.into())
}

/// Keeps a request going; dropped, no further step of it is taken.
#[must_use = "dropping the ticket cancels the request"]
pub struct PageAgentTicket(Arc<AtomicBool>);

impl PageAgentTicket {
    pub(crate) fn new() -> (Self, PageAgentWatch) {
        let gone = Arc::new(AtomicBool::new(false));
        (Self(gone.clone()), PageAgentWatch(gone))
    }
}

impl Drop for PageAgentTicket {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
pub(crate) struct PageAgentWatch(Arc<AtomicBool>);

impl PageAgentWatch {
    pub(crate) fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

type Done = Box<dyn FnOnce(Result<PageAgentReply, PageAgentFailure>) + Send>;

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Hears exactly once, whatever becomes of the request that holds it.
pub(crate) struct Answer {
    done: Option<Done>,
    counted: bool,
}

impl Answer {
    pub(crate) fn new(
        done: impl FnOnce(Result<PageAgentReply, PageAgentFailure>) + Send + 'static,
    ) -> Self {
        Self {
            done: Some(Box::new(done)),
            counted: false,
        }
    }

    /// Takes one of the few places; false when all are taken.
    pub(crate) fn admit(&mut self) -> bool {
        self.counted = self.counted
            || RUNNING
                .fetch_update(Ordering::AcqRel, Ordering::Acquire, |running| {
                    (running < MAX_RUNNING).then_some(running + 1)
                })
                .is_ok();
        self.counted
    }

    pub(crate) fn give(mut self, result: Result<PageAgentReply, PageAgentFailure>) {
        self.settle(result);
    }

    fn settle(&mut self, result: Result<PageAgentReply, PageAgentFailure>) {
        if std::mem::take(&mut self.counted) {
            RUNNING.fetch_sub(1, Ordering::AcqRel);
        }
        if let Some(done) = self.done.take() {
            done(result);
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.settle(Err(PageAgentFailure::Unavailable));
    }
}

/// The call of one of the page script's tools. `first` is above every ref given
/// out so far, by which a document that has none yet tells an old ref from one
/// that never was. An element or frame the page names like the script shows up
/// on the world's global object as well, but never as a property of its own.
pub(crate) fn tool(first: u32, name: &str, arguments: &Value) -> String {
    format!(
        "((world,key)=>{{if(!Object.hasOwn(world,key))\
         Object.defineProperty(world,key,{{value:({SCRIPT}\n)({first})}});return world[key]}})\
         (globalThis,\"zephiumPageAgent\").{name}({arguments})"
    )
}

/// A target as the page script takes it.
pub(crate) fn target(target: &AgentTarget) -> Result<Value, PageAgentFailure> {
    match target {
        AgentTarget::Ref(name) => {
            let name = name.trim().trim_start_matches('[').trim_end_matches(']');
            name.strip_prefix('e')
                .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
                .and_then(|digits| digits.parse::<u32>().ok())
                .map(|number| json!({ "ref": number }))
                .ok_or(PageAgentFailure::NotFound)
        }
        AgentTarget::Selector(selector) => Ok(json!({ "selector": checked(selector)? })),
    }
}

pub(crate) fn checked(selector: &str) -> Result<&str, PageAgentFailure> {
    let fits = !selector.trim().is_empty() && selector.chars().count() <= MAX_SELECTOR_CHARS;
    fits.then_some(selector)
        .ok_or(PageAgentFailure::BadSelector)
}

/// Text short enough to write.
pub(crate) fn writable(text: &str) -> Result<&str, PageAgentFailure> {
    (text.chars().count() <= MAX_TEXT_CHARS)
        .then_some(text)
        .ok_or_else(|| PageAgentFailure::Script("That text is too long to write.".into()))
}

/// The files for a field, each a whole path. That they exist and may be given
/// is for whoever asked the person.
pub(crate) fn given_files(paths: &[PathBuf]) -> Result<Vec<&str>, PageAgentFailure> {
    let refused = || PageAgentFailure::Script("Those files cannot be given to a page.".into());
    if paths.is_empty() || paths.len() > MAX_FILES || !paths.iter().all(|path| path.is_absolute()) {
        return Err(refused());
    }
    let paths = paths.iter().map(|path| path.to_str().ok_or_else(refused));
    paths.collect()
}

/// The `attempt`th name to try for a page called `title`, from 1.
pub(crate) fn pdf_name(title: &str, attempt: u32) -> String {
    let title = title.replace(['/', '\\'], "-");
    let title = title.trim().trim_end_matches('.');
    let title = if title.is_empty() { "page" } else { title };
    let end = match attempt {
        1 => ".pdf".to_owned(),
        more => format!(" ({more}).pdf"),
    };
    // Short enough that the ending is never what a name has no room for.
    let mut room = 150;
    let short: String = title
        .chars()
        .take_while(|letter| {
            room -= letter.len_utf8() as i32;
            room >= 0
        })
        .collect();
    zephium_core::downloads::safe_filename(&format!("{short}{end}"))
}

/// A new file in `folder`: what is there already is never written over.
pub(crate) fn new_pdf(folder: &Path, title: &str) -> Option<(std::fs::File, PathBuf, String)> {
    if !folder.is_absolute() || !folder.is_dir() {
        return None;
    }
    for attempt in 1..=200 {
        let name = pdf_name(title, attempt);
        let path = folder.join(&name);
        match std::fs::File::create_new(&path) {
            Ok(file) => return Some((file, path, name)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

/// What a tool of the page script answered, or why it did not.
pub(crate) fn told(value: Option<Value>) -> Result<Value, PageAgentFailure> {
    let Some(value) = value.filter(Value::is_object) else {
        return Err(PageAgentFailure::Script(
            "The page could not be read just now.".into(),
        ));
    };
    let Some(fail) = value.get("fail").and_then(Value::as_str) else {
        return Ok(value);
    };
    let more = |key: &str, most: usize| {
        let text = value.get(key).and_then(Value::as_str).unwrap_or_default();
        shortened(text, most)
    };
    Err(match fail {
        "stale" => PageAgentFailure::Stale,
        "not-found" => PageAgentFailure::NotFound,
        "covered" => PageAgentFailure::Covered(more("by", 160)),
        "disabled" => PageAgentFailure::Disabled,
        "bad-selector" => PageAgentFailure::BadSelector,
        "navigated" => PageAgentFailure::Navigated,
        _ => PageAgentFailure::Script(more("say", 200)),
    })
}

/// At most `most` characters of `text`, marked when some were left out.
pub(crate) fn shortened(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The answer to `Runtime.evaluate` of the agent's own script.
pub(crate) fn evaluated(response: &Value) -> Result<Value, PageAgentFailure> {
    if let Some(thrown) = response.get("exceptionDetails") {
        let said = thrown
            .pointer("/exception/description")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| thrown.pointer("/exception/value").map(ToString::to_string))
            .or_else(|| {
                let text = thrown.get("text").and_then(Value::as_str);
                text.map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "The script threw.".into());
        return Err(PageAgentFailure::Script(shortened(&said, MAX_SAID_CHARS)));
    }
    let result = response.get("result");
    let value = result
        .and_then(|result| result.get("value").or(result.get("unserializableValue")))
        .cloned()
        .unwrap_or(Value::Null);
    if value.to_string().len() > MAX_VALUE_BYTES {
        return Err(too_large());
    }
    Ok(value)
}

pub(crate) fn too_large() -> PageAgentFailure {
    PageAgentFailure::Script("The script's answer is too large. Return less of it.".into())
}

// ---- Links ----

pub(crate) fn link_limit(limit: usize) -> usize {
    limit.clamp(1, MAX_LINKS)
}

/// The links the page script found, without those an agent may not follow and
/// without a user name or password in the others.
pub(crate) fn told_links(found: &Value) -> Value {
    let links: Vec<Value> = found
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|link| {
            let url = told_url(link.get("url")?.as_str()?)?;
            Some(json!({ "text": link.get("text")?.as_str()?, "url": url }))
        })
        .collect();
    let truncated = found.get("truncated") == Some(&Value::Bool(true));
    json!({ "links": links, "truncated": truncated })
}

// ---- The console ----

/// The events a page's console is read from.
pub(crate) const CONSOLE_EVENTS: [&str; 3] = [
    "Runtime.consoleAPICalled",
    "Runtime.exceptionThrown",
    "Log.entryAdded",
];

/// What a page's console holds, the newest `limit` of it.
pub(crate) struct ConsoleRead {
    limit: usize,
    entries: std::collections::VecDeque<(f64, Value)>,
    dropped: usize,
}

impl ConsoleRead {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit: limit.clamp(1, MAX_CONSOLE),
            entries: std::collections::VecDeque::new(),
            dropped: 0,
        }
    }

    /// Notes one event. They come by kind and not by time, so each kind keeps
    /// its newest until all are in.
    pub(crate) fn note(&mut self, event: &str, body: &Value) {
        let Some((at, entry)) = console_entry(event, body) else {
            return;
        };
        self.entries.push_back((at, entry));
        if self.entries.len() > self.limit * CONSOLE_EVENTS.len() {
            self.sort();
            self.entries.pop_front();
            self.dropped += 1;
        }
    }

    fn sort(&mut self) {
        self.entries
            .make_contiguous()
            .sort_by(|one, other| one.0.total_cmp(&other.0));
    }

    pub(crate) fn into_value(mut self) -> Value {
        self.sort();
        let over = self.entries.len().saturating_sub(self.limit);
        let entries: Vec<Value> = self.entries.drain(..).skip(over).map(|one| one.1).collect();
        json!({ "entries": entries, "dropped": self.dropped + over })
    }
}

fn console_entry(event: &str, body: &Value) -> Option<(f64, Value)> {
    let text = |value: &Value, key: &str| value.get(key)?.as_str().map(ToOwned::to_owned);
    let place = |frame: Option<&Value>| {
        let frame = frame?;
        let line = frame.get("lineNumber").and_then(Value::as_u64)? + 1;
        source(frame.get("url")?.as_str()?).map(|url| format!("{url}:{line}"))
    };
    let first = |value: &Value| place(value.pointer("/stackTrace/callFrames/0"));
    let (at, level, said, source) = match event {
        "Runtime.consoleAPICalled" => {
            let args = body.get("args").and_then(Value::as_array)?;
            let said: Vec<String> = args.iter().take(20).map(printed).collect();
            let level = text(body, "type").unwrap_or_default();
            let level = if level == "warning" {
                "warn".into()
            } else {
                level
            };
            (body.get("timestamp"), level, said.join(" "), first(body))
        }
        "Runtime.exceptionThrown" => {
            let thrown = body.get("exceptionDetails")?;
            let said = thrown
                .pointer("/exception/description")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| thrown.get("exception").map(printed))
                .or_else(|| text(thrown, "text"))?;
            let source = first(thrown).or_else(|| place(Some(thrown)));
            (body.get("timestamp"), "error".into(), said, source)
        }
        "Log.entryAdded" => {
            let entry = body.get("entry")?;
            let address = entry.get("url").and_then(Value::as_str);
            (
                entry.get("timestamp"),
                text(entry, "level").unwrap_or_default(),
                text(entry, "text")?,
                address.and_then(self::source),
            )
        }
        _ => return None,
    };
    let at = at.and_then(Value::as_f64).filter(|at| at.is_finite())?;
    let mut entry = json!({
        "level": shortened(&level, 20),
        "text": shortened(&said, MAX_ENTRY_CHARS),
        "at_ms": at.max(0.0) as u64,
    });
    if let Some(source) = source {
        entry["source"] = shortened(&source, 200).into();
    }
    Some((at, entry))
}

/// One value a page printed, as the console shows it closed.
fn printed(value: &Value) -> String {
    match value.get("value") {
        Some(Value::String(text)) => shortened(text, MAX_ENTRY_CHARS),
        Some(plain) => shortened(&plain.to_string(), MAX_ENTRY_CHARS),
        None => ["unserializableValue", "description", "type"]
            .iter()
            .find_map(|key| value.get(key)?.as_str())
            .map(|text| shortened(text, MAX_ENTRY_CHARS))
            .unwrap_or_default(),
    }
}

/// Where a script or file is from, without what an address may carry along.
fn source(address: &str) -> Option<String> {
    let mut url = url::Url::parse(address).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.into())
}

// ---- Keys ----

/// One press as the DevTools protocol takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyPress {
    key: String,
    code: String,
    virtual_key: u16,
    modifiers: u8,
    /// What the key writes, when it writes.
    text: Option<String>,
}

const ALT: u8 = 1;
const CONTROL: u8 = 2;
const META: u8 = 4;
const SHIFT: u8 = 8;

/// Keys by name, each with its code and Windows number.
const NAMED: [(&str, &str, u16); 32] = [
    ("Enter", "Enter", 13),
    ("Tab", "Tab", 9),
    ("Escape", "Escape", 27),
    ("Backspace", "Backspace", 8),
    ("Delete", "Delete", 46),
    ("Insert", "Insert", 45),
    ("Home", "Home", 36),
    ("End", "End", 35),
    ("PageUp", "PageUp", 33),
    ("PageDown", "PageDown", 34),
    ("ArrowUp", "ArrowUp", 38),
    ("ArrowDown", "ArrowDown", 40),
    ("ArrowLeft", "ArrowLeft", 37),
    ("ArrowRight", "ArrowRight", 39),
    (" ", "Space", 32),
    ("F1", "F1", 112),
    ("F2", "F2", 113),
    ("F3", "F3", 114),
    ("F4", "F4", 115),
    ("F5", "F5", 116),
    ("F6", "F6", 117),
    ("F7", "F7", 118),
    ("F8", "F8", 119),
    ("F9", "F9", 120),
    ("F10", "F10", 121),
    ("F11", "F11", 122),
    ("F12", "F12", 123),
    ("ContextMenu", "ContextMenu", 93),
    ("Shift", "ShiftLeft", 16),
    ("Control", "ControlLeft", 17),
    ("Alt", "AltLeft", 18),
    ("Meta", "MetaLeft", 91),
];

/// The keys that write a sign: plain, with Shift, code, Windows number.
const SIGNS: [(char, char, &str, u16); 21] = [
    ('1', '!', "Digit1", 49),
    ('2', '@', "Digit2", 50),
    ('3', '#', "Digit3", 51),
    ('4', '$', "Digit4", 52),
    ('5', '%', "Digit5", 53),
    ('6', '^', "Digit6", 54),
    ('7', '&', "Digit7", 55),
    ('8', '*', "Digit8", 56),
    ('9', '(', "Digit9", 57),
    ('0', ')', "Digit0", 48),
    ('-', '_', "Minus", 189),
    ('=', '+', "Equal", 187),
    ('[', '{', "BracketLeft", 219),
    (']', '}', "BracketRight", 221),
    ('\\', '|', "Backslash", 220),
    (';', ':', "Semicolon", 186),
    ('\'', '"', "Quote", 222),
    ('`', '~', "Backquote", 192),
    (',', '<', "Comma", 188),
    ('.', '>', "Period", 190),
    ('/', '?', "Slash", 191),
];

/// Reads a press such as `Enter`, `a` or `Control+Shift+K`.
pub(crate) fn key_press(pressed: &str) -> Result<KeyPress, PageAgentFailure> {
    let pressed = if pressed == " " {
        "Space"
    } else {
        pressed.trim()
    };
    if pressed.len() > 64 {
        return Err(PageAgentFailure::BadKey);
    }
    // The plus sign is a key of its own as well.
    let (held, key) = match pressed.strip_suffix('+') {
        Some("") => ("", "+"),
        Some(rest) => (rest.strip_suffix('+').ok_or(PageAgentFailure::BadKey)?, "+"),
        None => match pressed.rsplit_once('+') {
            Some(("", _)) => return Err(PageAgentFailure::BadKey),
            Some(parts) => parts,
            None => ("", pressed),
        },
    };
    let mut modifiers = 0;
    for name in held.split('+').filter(|_| !held.is_empty()) {
        modifiers |= match name.trim().to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "controlormeta" => CONTROL,
            "shift" => SHIFT,
            "alt" | "option" => ALT,
            "meta" | "win" | "cmd" | "command" => META,
            _ => return Err(PageAgentFailure::BadKey),
        };
    }
    let chord = modifiers & (CONTROL | ALT | META) != 0;
    let mut letters = key.trim().chars();
    let press = match (letters.next(), letters.next()) {
        (Some(letter), None) => {
            // A capital alone is written with Shift; in `Control+K` it only
            // names the key.
            if letter.is_ascii_uppercase() && !chord {
                modifiers |= SHIFT;
            }
            if SIGNS.iter().any(|sign| sign.1 == letter) {
                modifiers |= SHIFT;
            }
            let shifted = modifiers & SHIFT != 0;
            let (written, code, virtual_key) = if letter.is_ascii_alphabetic() {
                let upper = letter.to_ascii_uppercase();
                let written = if shifted {
                    upper
                } else {
                    letter.to_ascii_lowercase()
                };
                (written, format!("Key{upper}"), u16::from(upper as u8))
            } else {
                let (plain, with_shift, code, virtual_key) = SIGNS
                    .iter()
                    .find(|sign| sign.0 == letter || sign.1 == letter)
                    .ok_or(PageAgentFailure::BadKey)?;
                let written = if shifted { with_shift } else { plain };
                (*written, (*code).to_owned(), *virtual_key)
            };
            KeyPress {
                key: written.to_string(),
                code,
                virtual_key,
                modifiers,
                text: (!chord).then(|| written.to_string()),
            }
        }
        _ => {
            let name = match key.trim().to_ascii_lowercase().as_str() {
                "return" => "enter".to_owned(),
                "esc" => "escape".to_owned(),
                "space" | "spacebar" => " ".to_owned(),
                "del" => "delete".to_owned(),
                "up" | "down" | "left" | "right" => {
                    format!("arrow{}", key.trim().to_ascii_lowercase())
                }
                "ctrl" => "control".to_owned(),
                other => other.to_owned(),
            };
            let (key, code, virtual_key) = NAMED
                .iter()
                .find(|named| named.0.eq_ignore_ascii_case(&name))
                .ok_or(PageAgentFailure::BadKey)?;
            let text = match *key {
                _ if chord => None,
                "Enter" => Some("\r".to_owned()),
                " " => Some(" ".to_owned()),
                _ => None,
            };
            KeyPress {
                key: (*key).to_owned(),
                code: (*code).to_owned(),
                virtual_key: *virtual_key,
                modifiers,
                text,
            }
        }
    };
    if press.uses_clipboard() {
        return Err(PageAgentFailure::BadKey);
    }
    Ok(press)
}

impl KeyPress {
    /// The clipboard is the person's: a paste would let the page, and through
    /// it the agent, read what they copied, and a copy would replace it.
    fn uses_clipboard(&self) -> bool {
        let command = self.modifiers & (CONTROL | META) != 0;
        match self.code.as_str() {
            "KeyC" | "KeyV" | "KeyX" => command,
            "Insert" => command || self.modifiers & SHIFT != 0,
            "Delete" => self.modifiers & SHIFT != 0,
            _ => false,
        }
    }

    /// The two events of the press.
    pub(crate) fn events(&self) -> [Value; 2] {
        let event = |kind: &str| {
            json!({
                "type": kind, "key": self.key, "code": self.code, "modifiers": self.modifiers,
                "windowsVirtualKeyCode": self.virtual_key,
            })
        };
        let mut down = event(if self.text.is_some() {
            "keyDown"
        } else {
            "rawKeyDown"
        });
        if let Some(text) = &self.text {
            down["text"] = text.as_str().into();
        }
        [down, event("keyUp")]
    }
}

// ---- Pictures ----

/// The longest side of a picture an agent is given.
const MAX_IMAGE_SIDE: u32 = 1_568;
/// Its most bytes: past this it is packed harder.
const MAX_IMAGE_BYTES: usize = 1_500_000;
const MAX_IMAGE_PIXELS: u64 = 16_384 * 1_024;

/// A part of what is on screen, each edge as a share of the whole width or
/// height: so it holds for a picture of any scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Part {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Part {
    /// Reads what the page script measured.
    pub(crate) fn told(value: &Value) -> Option<Self> {
        let share = |key: &str| {
            let share = value.get(key)?.as_f64()?;
            (0.0..=1.0).contains(&share).then_some(share)
        };
        let part = Self {
            left: share("left")?,
            top: share("top")?,
            right: share("right")?,
            bottom: share("bottom")?,
        };
        (part.left < part.right && part.top < part.bottom).then_some(part)
    }

    /// Its corner and size in a picture of `width` by `height`: at least one
    /// pixel, and never past the edge.
    fn pixels(self, width: u32, height: u32) -> (u32, u32, u32, u32) {
        let along = |from: f64, to: f64, whole: u32| {
            let at = |share: f64| (share * f64::from(whole)).round() as u32;
            let start = at(from).min(whole.saturating_sub(1));
            (start, at(to).min(whole).saturating_sub(start).max(1))
        };
        let (x, wide) = along(self.left, self.right, width);
        let (y, tall) = along(self.top, self.bottom, height);
        (x, y, wide, tall)
    }
}

/// A PNG of a page, or only `part` of it, brought down to what an agent can
/// use.
pub(crate) fn picture(png: Vec<u8>, part: Option<Part>) -> Option<PageAgentReply> {
    let (width, height) = crate::page_shot::png_size(&png)?;
    if part.is_some() || png.len() > MAX_IMAGE_BYTES || width.max(height) > MAX_IMAGE_SIDE {
        return redrawn(&png, (width, height), part);
    }
    Some(PageAgentReply::Image {
        mime: "image/png",
        bytes: png,
        width,
        height,
    })
}

fn redrawn(png: &[u8], size: (u32, u32), part: Option<Part>) -> Option<PageAgentReply> {
    use image::codecs::jpeg::JpegEncoder;
    use std::io::Cursor;

    let (width, height) = size;
    if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
        return None;
    }
    let reader = image::ImageReader::with_format(Cursor::new(png), image::ImageFormat::Png);
    let mut shown = reader.decode().ok()?;
    if let Some(part) = part {
        let (x, y, wide, tall) = part.pixels(width, height);
        shown = shown.crop_imm(x, y, wide, tall);
    }
    if shown.width().max(shown.height()) > MAX_IMAGE_SIDE {
        shown = shown.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE,
            image::imageops::FilterType::Triangle,
        );
    }
    let shown = shown.into_rgb8();
    let (width, height) = shown.dimensions();
    let mut bytes = Vec::new();
    shown
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .ok()?;
    let mut mime = "image/png";
    // Photographs are what a PNG cannot pack.
    for quality in [85, 70, 50, 30] {
        if bytes.len() <= MAX_IMAGE_BYTES {
            break;
        }
        bytes.clear();
        JpegEncoder::new_with_quality(&mut bytes, quality)
            .encode_image(&shown)
            .ok()?;
        mime = "image/jpeg";
    }
    (bytes.len() <= MAX_IMAGE_BYTES).then_some(PageAgentReply::Image {
        mime,
        bytes,
        width,
        height,
    })
}

#[cfg(test)]
mod tests;
