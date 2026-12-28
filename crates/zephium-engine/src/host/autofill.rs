//! Host-side Autofill & Save Manager bridge for WebView2 content views.
//!
//! Preserves `SetIsWebMessageEnabled(false)` and `SetAreHostObjectsAllowed(false)`
//! on raw content views: a main-frame document-start script captures focus/submit
//! events in a closed IIFE behind an unpredictable per-view key, and the Rust host
//! drains bounded events only for visible, non-private foreground tabs while
//! binding every event and fill action to WebView2's committed URL, exact
//! `storage_profile`, and `NavigationEpoch`.

use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

use zeroize::Zeroizing;

use zephium_core::geometry::Rect;
use zephium_core::ids::{ItemId, ProfileId};
use zephium_core::ports::engine::Partition;

use super::EngineHost;

#[cfg(target_os = "windows")]
const AUTOFILL_SCRIPT_TEMPLATE: &str = include_str!("autofill_script.js");
/// What the page's script and a payment frame's have in common, set into each
/// at the mark.
#[cfg(target_os = "windows")]
pub(super) const FIELD_TOOLS: &str = include_str!("field_tools.js");
#[cfg(target_os = "windows")]
pub(super) const FIELD_TOOLS_MARK: &str = "/*__ZEPHIUM_FIELD_TOOLS__*/";
/// Stands before the origin of the payment frame a field is in, which has no
/// id of its own.
#[cfg(target_os = "windows")]
const IN_FRAME: &str = "frame:";

/// The addresses of the frames a page's script says can be seen.
#[cfg(target_os = "windows")]
fn frames_told(told: Option<&serde_json::Value>) -> Vec<String> {
    told.and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .take(32)
        .map(str::to_owned)
        .collect()
}

#[cfg(target_os = "windows")]
const FAST_POLL_INTERVAL: Duration = Duration::from_millis(120);
#[cfg(target_os = "windows")]
const BACKGROUND_POLL_INTERVAL: Duration = Duration::from_millis(1000);

/// Input element bounding box in logical chrome window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutofillFieldRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// One reusable general form entry emitted by the page script on submit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedFormEntry {
    pub field_key: String,
    pub value: String,
    pub input_type: String,
    pub autocomplete: String,
}

/// A payment card, as one is filled or was sent. The security code is empty
/// unless the owner keeps it, or while they are asked whether to.
#[derive(Clone, Default)]
pub struct CardDetails {
    pub cardholder_name: String,
    pub pan: Zeroizing<String>,
    pub exp_month: u8,
    pub exp_year: u16,
    pub code: Zeroizing<String>,
    pub postal: String,
    pub country: String,
}

/// Says nothing of the card, so that none of it can reach a log.
impl std::fmt::Debug for CardDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CardDetails(..)")
    }
}

#[cfg(target_os = "windows")]
impl CardDetails {
    /// What a page or a frame told of a card: any part of it, or none.
    pub(super) fn told(card: &serde_json::Value) -> Self {
        let text = |key: &str, most: usize| -> String {
            card.get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|text| text.len() <= most)
                .unwrap_or_default()
                .to_owned()
        };
        let number = |key: &str| card.get(key).and_then(serde_json::Value::as_u64);
        Self {
            cardholder_name: text("name", 256),
            pan: Zeroizing::new(text("pan", 19)),
            exp_month: number("month")
                .and_then(|month| u8::try_from(month).ok())
                .filter(|month| (1..=12).contains(month))
                .unwrap_or(0),
            exp_year: number("year")
                .and_then(|year| u16::try_from(year).ok())
                .filter(|year| (2000..=2100).contains(year))
                .unwrap_or(0),
            code: Zeroizing::new(text("code", 4)),
            postal: text("postal", 16),
            country: text("country", 2),
        }
    }

    /// Takes from `other` what is still missing here.
    pub(super) fn complete_with(&mut self, other: Self) {
        let text = |mine: &mut String, theirs: String| {
            if mine.is_empty() {
                *mine = theirs;
            }
        };
        text(&mut self.cardholder_name, other.cardholder_name);
        text(&mut self.postal, other.postal);
        text(&mut self.country, other.country);
        if self.pan.is_empty() {
            self.pan = other.pan;
        }
        if self.code.is_empty() {
            self.code = other.code;
        }
        if self.exp_month == 0 {
            self.exp_month = other.exp_month;
        }
        if self.exp_year == 0 {
            self.exp_year = other.exp_year;
        }
    }

    fn whole(&self) -> bool {
        !self.pan.is_empty() && self.exp_month > 0 && self.exp_year > 0
    }

    pub(super) fn payload(&self, field: Option<&str>, beside: bool) -> Zeroizing<String> {
        let (pan, code) = if beside {
            ("", "")
        } else {
            (self.pan.as_str(), self.code.as_str())
        };
        Zeroizing::new(
            serde_json::json!({
                "kind": "payment",
                "fieldId": field,
                "beside": beside,
                "cardholderName": self.cardholder_name,
                "pan": pan,
                "expMonth": self.exp_month,
                "expYear": self.exp_year,
                "code": code,
                "postal": self.postal,
                "country": self.country,
            })
            .to_string(),
        )
    }
}

/// What the page script told: for the controller, or first for the host.
#[cfg(target_os = "windows")]
enum Told {
    Page(AutofillPageSignal),
    /// The person went into a frame standing here.
    FrameFocus(AutofillFieldRect, Vec<String>),
    /// They sent a form on a page with frames; this much of a card is its own.
    FramesSent(CardDetails, Vec<String>),
}

/// Typed, host-verified signal emitted from a non-private content tab.
#[derive(Clone, Debug)]
pub enum AutofillPageSignal {
    Focus {
        field_id: String,
        category: String,
        field_key: String,
        /// What the field is among general answers, where a login field may
        /// be one too.
        form_key: String,
        rect: AutofillFieldRect,
        query: String,
    },
    Blur,
    /// The first step of a login that asks for the password on the next.
    LoginIdentifier {
        username: String,
    },
    LoginSubmit {
        username: String,
        password: Zeroizing<String>,
    },
    /// A payment card as it was sent.
    CardSubmit(CardDetails),
    FormSubmit {
        entries: Vec<ObservedFormEntry>,
    },
    NavigatedAway,
    /// The tab's view is gone.
    Closed,
}

/// Envelope delivered to the desktop autofill controller with authoritative
/// Rust-verified tab, Space `storage_profile`, committed URL, and epoch.
#[derive(Clone, Debug)]
pub struct AutofillObservedEvent {
    pub tab_id: ItemId,
    pub storage_profile: ProfileId,
    pub committed_url: String,
    pub epoch: u64,
    pub signal: AutofillPageSignal,
}

/// Decrypted fill command submitted by the desktop controller strictly after
/// explicit user selection from the privileged suggestion dropdown.
pub enum AutofillFillPayload {
    Password {
        field_id: Option<String>,
        username: String,
        password: Zeroizing<String>,
    },
    Payment {
        field_id: Option<String>,
        /// The field chosen from asks for the number or code itself, so the
        /// page is what takes the card.
        in_page: bool,
        card: CardDetails,
    },
    Form {
        field_id: Option<String>,
        value: String,
    },
}

/// Verified target + payload for one explicit user-triggered autofill action.
pub struct AutofillFillRequest {
    pub tab_id: ItemId,
    pub expected_storage_profile: ProfileId,
    pub expected_origin: String,
    pub expected_epoch: u64,
    pub payload: AutofillFillPayload,
}

pub type AutofillObserver = Arc<dyn Fn(AutofillObservedEvent) + Send + Sync>;

/// The key commands a page's own keys send to the list of suggestions over
/// it: the next row, the one before, and away with it.
pub const AUTOFILL_KEY_COMMANDS: [&str; 3] = [
    "autofill.list.next",
    "autofill.list.previous",
    "autofill.list.close",
];

/// The tab whose field has a list of suggestions open.
static LISTED: Mutex<Option<ItemId>> = Mutex::new(None);

/// Says which tab's field has a list of suggestions open, if any does. The
/// caret stays in the page, so its arrow keys and Escape are the list's.
pub fn set_autofill_list(tab: Option<ItemId>) {
    *LISTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = tab;
}

/// What a key means for the list over page `item`: a Windows virtual key,
/// pressed with no modifier. `None` leaves the key to the page. Native reads
/// it, so no page can press one.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn list_command(item: ItemId, key: u32) -> Option<&'static str> {
    const ESCAPE: u32 = 0x1B;
    const UP: u32 = 0x26;
    const DOWN: u32 = 0x28;
    let [next, previous, close] = AUTOFILL_KEY_COMMANDS;
    let command = match key {
        DOWN => next,
        UP => previous,
        ESCAPE => close,
        _ => return None,
    };
    let listed = *LISTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    (listed == Some(item)).then_some(command)
}

fn observer_slot() -> &'static RwLock<Option<AutofillObserver>> {
    static OBSERVER: OnceLock<RwLock<Option<AutofillObserver>>> = OnceLock::new();
    OBSERVER.get_or_init(|| RwLock::new(None))
}

pub(crate) fn set_observer(observer: AutofillObserver) {
    *observer_slot()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(observer);
}

fn emit_observed(event: AutofillObservedEvent) {
    let observer = observer_slot()
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(callback) = observer {
        callback(event);
    }
}

/// Typed settlement of one explicit autofill action. Never carries page data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutofillFillOutcome {
    /// The page script wrote at least one field.
    Filled,
    /// The tracked field is gone, hidden or no longer connected.
    StaleTarget,
    /// The tab's storage partition differs from the one the request names.
    PartitionMismatch,
    /// The tab navigated since the suggestion was shown.
    EpochMismatch,
    /// The committed origin differs from the one the request names.
    OriginMismatch,
    /// The page script refused the field (CVV, password-as-form, read-only…).
    RejectedField,
    /// The script could not run or returned something unrecognised.
    ScriptError,
    /// The native view never answered within the bounded wait.
    Timeout,
    /// No native host was available to run the request.
    Unavailable,
}

/// Maps the page script's JSON-encoded return value to an outcome.
pub(crate) fn parse_fill_result(raw: &str) -> AutofillFillOutcome {
    match serde_json::from_str::<String>(raw).as_deref() {
        Ok("filled") => AutofillFillOutcome::Filled,
        Ok("stale_target") => AutofillFillOutcome::StaleTarget,
        Ok("rejected_field") => AutofillFillOutcome::RejectedField,
        _ => AutofillFillOutcome::ScriptError,
    }
}

/// `script` for a document of `origin` alone: the page may have gone elsewhere
/// since the fill was allowed, with a script under the same name there too. No
/// page can say it is elsewhere than it is.
#[cfg(target_os = "windows")]
fn only_at(origin: &str, script: &str) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "location.origin==={}?({script}):\"stale_target\"",
        serde_json::Value::from(origin)
    ))
}

/// The exact `ExecuteScript` expression for one fill: the page script's
/// `fill()` called with the JSON payload. It evaluates to the JSON-encoded
/// string outcome that `parse_fill_result` reads. A page can put its own
/// object behind the name `globalThis`, and never behind `window`.
#[cfg(target_os = "windows")]
pub(super) fn fill_script(nonce: &str, payload: &AutofillFillPayload) -> Zeroizing<String> {
    let payload_json = match payload {
        AutofillFillPayload::Password {
            field_id,
            username,
            password,
        } => serde_json::json!({
            "kind": "password",
            "fieldId": field_id,
            "username": username,
            "password": password.as_str(),
        }),
        AutofillFillPayload::Payment { field_id, card, .. } => {
            return Zeroizing::new(format!(
                "window[{nonce:?}]?.fill({})",
                card.payload(field_id.as_deref(), false).as_str()
            ));
        }
        AutofillFillPayload::Form { field_id, value } => serde_json::json!({
            "kind": "form",
            "fieldId": field_id,
            "value": value,
        }),
    };
    let payload_text = Zeroizing::new(payload_json.to_string());
    Zeroizing::new(format!(
        "window[{nonce:?}]?.fill({})",
        payload_text.as_str()
    ))
}

/// Where the page's CSS pixels land in chrome coordinates.
#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
struct Viewport {
    origin: (f64, f64),
    zoom: f64,
}

/// One-shot completion handle for a fill request.
pub type AutofillFillDone = Box<dyn FnOnce(AutofillFillOutcome) + Send>;

/// Holds a fill's completion until it is answered. Answering is exactly once:
/// whoever takes it first wins, and if every holder is dropped unanswered
/// (a task discarded at shutdown, a callback WebView2 never runs) the caller
/// still hears `Unavailable` instead of waiting for its timeout.
#[cfg(any(target_os = "windows", test))]
pub(crate) struct FillCell(std::sync::Mutex<Option<AutofillFillDone>>);

#[cfg(any(target_os = "windows", test))]
pub(crate) type FillSlot = Arc<FillCell>;

#[cfg(any(target_os = "windows", test))]
impl FillCell {
    fn new(done: AutofillFillDone) -> FillSlot {
        Arc::new(Self(std::sync::Mutex::new(Some(done))))
    }

    fn take(&self) -> Option<AutofillFillDone> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

#[cfg(any(target_os = "windows", test))]
impl Drop for FillCell {
    fn drop(&mut self) {
        let done = self
            .0
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(done) = done {
            done(AutofillFillOutcome::Unavailable);
        }
    }
}

/// Carries a fill from any thread to the engine host thread.
///
/// The host lives in a thread-local on the native UI thread, so a fill must
/// be posted there through the main-thread dispatcher (`run`) and only then
/// admitted to the host (`admit`, which hands the slot to
/// `perform_autofill_fill`). Calling the host directly from a worker thread
/// finds no host and fails every fill. A refusal at either step answers
/// `Unavailable`; `done` runs exactly once on every path.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn route_fill<A>(
    run: impl FnOnce(Box<dyn FnOnce() + Send>) -> bool,
    admit: A,
    done: AutofillFillDone,
) where
    A: FnOnce(FillSlot) -> bool + Send + 'static,
{
    let slot = FillCell::new(done);
    let queued_slot = slot.clone();
    let queued = run(Box::new(move || {
        if !admit(queued_slot.clone()) {
            complete_fill(&queued_slot, AutofillFillOutcome::Unavailable);
        }
    }));
    if !queued {
        complete_fill(&slot, AutofillFillOutcome::Unavailable);
    }
}

#[cfg(any(target_os = "windows", test))]
fn complete_fill(slot: &FillSlot, outcome: AutofillFillOutcome) {
    if let Some(done) = slot.take() {
        done(outcome);
    }
}

#[derive(Default)]
pub(super) struct AutofillSlot {
    #[cfg(target_os = "windows")]
    nonce: Option<String>,
    #[cfg(target_os = "windows")]
    viewport_origin: (f64, f64),
    #[cfg(target_os = "windows")]
    poll: Option<crate::platform::imp::ContentPolicyTimeout>,
    #[cfg(target_os = "windows")]
    in_flight: bool,
    #[cfg(target_os = "windows")]
    last_epoch: Option<u64>,
    #[cfg(target_os = "windows")]
    frames: super::payment_frames::PaymentFrames,
}

#[cfg(target_os = "windows")]
impl AutofillSlot {
    pub(super) fn new_enabled() -> (Self, String) {
        let nonce = generate_nonce();
        let script = AUTOFILL_SCRIPT_TEMPLATE
            .replace(FIELD_TOOLS_MARK, FIELD_TOOLS)
            .replace("__ZEPHIUM_AF_KEY__", &nonce);
        (
            Self {
                nonce: Some(nonce),
                viewport_origin: (0.0, 0.0),
                poll: None,
                in_flight: false,
                last_epoch: None,
                frames: super::payment_frames::PaymentFrames::default(),
            },
            script,
        )
    }

    /// Follows the view's frames, in a view whose pages are observed at all.
    pub(super) fn following_frames(
        self,
        core: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    ) -> Self {
        if self.nonce.is_some() {
            self.frames.attach(core);
        }
        self
    }
}

#[cfg(all(test, target_os = "windows"))]
impl AutofillSlot {
    /// The page-script key, for native probes that drive the real script.
    pub(super) fn probe_nonce(&self) -> &str {
        self.nonce.as_deref().unwrap_or_default()
    }
}

#[cfg(target_os = "windows")]
fn generate_nonce() -> String {
    let raw = windows_core::GUID::new()
        .map(|g| g.to_u128())
        .unwrap_or_else(|_| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(1);
            now ^ (u128::from(std::process::id()) << 64)
        });
    format!("__zephium_af_{raw:032x}__")
}

#[cfg(target_os = "windows")]
fn view_window_foreground(view: &wry::WebView) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow, GA_ROOT};
    use wry::WebViewExtWindows;
    let mut parent = HWND::default();
    // SAFETY: reads the live controller's parent HWND and foreground root window.
    unsafe {
        view.controller().ParentWindow(&mut parent).is_ok()
            && GetAncestor(parent, GA_ROOT) == GetForegroundWindow()
    }
}

/// Where a box of the page stands in the window's chrome; none for one too
/// small to be a field.
#[cfg(target_os = "windows")]
fn rect_of(
    rect: Option<&serde_json::Value>,
    origin: (f64, f64),
    zoom: f64,
) -> Option<AutofillFieldRect> {
    let side = |key: &str| {
        rect?
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .filter(|side| side.is_finite())
    };
    let (x, y, width, height) = (side("x")?, side("y")?, side("width")?, side("height")?);
    (width >= 2.0 && height >= 2.0).then_some(AutofillFieldRect {
        x: origin.0 + x * zoom,
        y: origin.1 + y * zoom,
        width: width * zoom,
        height: height * zoom,
    })
}

/// Answers a fill once every document asked has: filled if any took part of
/// the card. Whoever holds it last, a frame that went away included, ends it.
#[cfg(target_os = "windows")]
struct SharedFill {
    done: FillSlot,
    tab: ItemId,
    filled: std::cell::Cell<bool>,
}

#[cfg(target_os = "windows")]
impl Drop for SharedFill {
    fn drop(&mut self) {
        if self.filled.get() {
            let tab = self.tab;
            // Hand the keyboard back to the page that was filled.
            let _ = super::try_with(move |host| {
                let _ = host.focus_page(tab);
            });
            complete_fill(&self.done, AutofillFillOutcome::Filled);
        } else {
            complete_fill(&self.done, AutofillFillOutcome::RejectedField);
        }
    }
}

/// Fills a card into the payment frames of a page: only those the person can
/// see, as the page's own document has it now, and only one company's, the one
/// whose field was chosen from. A page can hold another's frame out of sight to
/// be paid with the same choice. The page beside them gets who pays and where
/// they are billed; the number only where it has no such frame.
#[cfg(target_os = "windows")]
fn fill_payment_frames(
    core: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    (nonce, at): (&str, &str),
    mut frames: Vec<super::payment_frames::PaymentFrame>,
    origin: Option<String>,
    field: Option<String>,
    card: CardDetails,
    shared: std::rc::Rc<SharedFill>,
) {
    // A page gone elsewhere names no frame, and is given nothing below either.
    let script = only_at(at, &format!("window[{nonce:?}]?.frames() ?? \"[]\""));
    let (nonce, at) = (nonce.to_owned(), at.to_owned());
    let page = core.clone();
    let _ = crate::platform::imp::evaluate_passively(&core, &script, move |raw| {
        let shown = raw
            .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        let shown = frames_told(shown.as_ref());
        frames.retain(|frame| frame.is_among(&shown));
        match &origin {
            Some(origin) => frames.retain(|frame| frame.origin == *origin),
            // Chosen beside the frames: whose is meant is plain only when
            // there is one company.
            None => {
                let first = frames.first().map(|frame| frame.origin.clone());
                if frames
                    .iter()
                    .any(|frame| Some(&frame.origin) != first.as_ref())
                {
                    frames.clear();
                }
            }
        }
        let beside = origin.is_some() || !frames.is_empty();
        let payload = card.payload(field.as_deref(), beside);
        let own = shared.clone();
        let script = only_at(
            &at,
            &Zeroizing::new(format!("window[{nonce:?}]?.fill({})", payload.as_str())),
        );
        let _ = crate::platform::imp::evaluate_passively(&page, &script, move |raw| {
            let outcome = raw.as_deref().map(parse_fill_result);
            if !beside && outcome == Some(AutofillFillOutcome::Filled) {
                own.filled.set(true);
            }
        });
        let whole = card.payload(None, false);
        for frame in &frames {
            let shared = shared.clone();
            frame.run("fill", &whole, move |answer| {
                if answer.as_deref() == Some("\"filled\"") {
                    shared.filled.set(true);
                }
            });
        }
    });
}

/// Gathers a card from the page and its payment frames, and tells of it once
/// all have answered, if it is whole.
#[cfg(target_os = "windows")]
struct SharedCard {
    card: std::cell::RefCell<CardDetails>,
    event: std::cell::RefCell<Option<AutofillObservedEvent>>,
}

#[cfg(target_os = "windows")]
impl Drop for SharedCard {
    fn drop(&mut self) {
        let card = std::mem::take(self.card.get_mut());
        if let Some(mut event) = self.event.get_mut().take().filter(|_| card.whole()) {
            event.signal = AutofillPageSignal::CardSubmit(card);
            emit_observed(event);
        }
    }
}

#[cfg(target_os = "windows")]
fn parse_raw_signals(json_result: &str, viewport_origin: (f64, f64), zoom: f64) -> Vec<Told> {
    let zoom = if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    };
    // WebView2's evaluate_script_with_callback returns a JSON-encoded string
    // (because `drain()` returns a JS string). Unwrap once if string-encoded.
    let inner: String = match serde_json::from_str::<String>(json_result) {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&inner)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.into_iter().take(16) {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(kind) = obj.get("kind").and_then(serde_json::Value::as_str) else {
            continue;
        };
        match kind {
            "blur" => out.push(Told::Page(AutofillPageSignal::Blur)),
            "focus" => {
                let Some(field_id) = obj.get("fieldId").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Some(category) = obj.get("category").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let Some(field_key) = obj.get("fieldKey").and_then(serde_json::Value::as_str)
                else {
                    continue;
                };
                let Some(rect) = rect_of(obj.get("rect"), viewport_origin, zoom) else {
                    continue;
                };
                let query = obj
                    .get("query")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .chars()
                    .take(64)
                    .collect();
                out.push(Told::Page(AutofillPageSignal::Focus {
                    field_id: field_id.chars().take(32).collect(),
                    category: category.to_owned(),
                    field_key: field_key.chars().take(64).collect(),
                    form_key: obj
                        .get("formKey")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .chars()
                        .take(64)
                        .collect(),
                    rect,
                    query,
                }));
            }
            "login_identifier" => {
                if let Some(username) = obj
                    .get("username")
                    .and_then(serde_json::Value::as_str)
                    .filter(|name| {
                        !name.is_empty() && name.len() <= zephium_core::autofill::MAX_USERNAME_BYTES
                    })
                {
                    out.push(Told::Page(AutofillPageSignal::LoginIdentifier {
                        username: username.to_owned(),
                    }));
                }
            }
            "login_submit" => {
                let username = obj
                    .get("username")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let Some(password) = obj.get("password").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if !password.is_empty()
                    && password.len() <= zephium_core::autofill::MAX_PASSWORD_BYTES
                {
                    out.push(Told::Page(AutofillPageSignal::LoginSubmit {
                        username,
                        password: Zeroizing::new(password.to_owned()),
                    }));
                }
            }
            "card_submit" => {
                let card = CardDetails::told(&item);
                if card.whole() {
                    out.push(Told::Page(AutofillPageSignal::CardSubmit(card)));
                }
            }
            "frames_sent" => out.push(Told::FramesSent(
                CardDetails::told(&item),
                frames_told(obj.get("frames")),
            )),
            "frame_focus" => {
                if let Some(rect) = rect_of(obj.get("rect"), viewport_origin, zoom) {
                    out.push(Told::FrameFocus(rect, frames_told(obj.get("frames"))));
                }
            }
            "form_submit" => {
                let Some(entries_arr) = obj.get("entries").and_then(serde_json::Value::as_array)
                else {
                    continue;
                };
                let mut entries = Vec::new();
                for entry in entries_arr.iter().take(16) {
                    let Some(eo) = entry.as_object() else {
                        continue;
                    };
                    let Some(field_key) = eo.get("fieldKey").and_then(serde_json::Value::as_str)
                    else {
                        continue;
                    };
                    let Some(value) = eo.get("value").and_then(serde_json::Value::as_str) else {
                        continue;
                    };
                    let input_type = eo
                        .get("inputType")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("text");
                    let autocomplete = eo
                        .get("autocomplete")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("");
                    entries.push(ObservedFormEntry {
                        field_key: field_key.to_owned(),
                        value: value.to_owned(),
                        input_type: input_type.to_owned(),
                        autocomplete: autocomplete.to_owned(),
                    });
                }
                if !entries.is_empty() {
                    out.push(Told::Page(AutofillPageSignal::FormSubmit { entries }));
                }
            }
            _ => {}
        }
    }
    out
}

impl EngineHost {
    /// Updates the logical chrome-window origin of `id`'s pane and starts or
    /// pauses its autofill poll according to visibility and privacy partition.
    #[cfg(target_os = "windows")]
    pub(super) fn sync_autofill_for_visible_tab(&mut self, id: ItemId, region: Rect) {
        let is_private = self
            .partitions
            .get(&id)
            .is_none_or(|p| matches!(p, Partition::Ephemeral(_)));
        if is_private {
            return;
        }
        let Some(view) = self.views.get_mut(&id) else {
            return;
        };
        if view.autofill.nonce.is_none() {
            return;
        }
        view.autofill.viewport_origin = (region.x, region.y);
        if view.autofill.poll.is_none() && !self.hidden.contains(&id) {
            self.schedule_autofill_poll(id);
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn pause_autofill_poll(&mut self, id: ItemId) {
        if let Some(view) = self.views.get_mut(&id) {
            view.autofill.poll = None;
        }
    }

    /// A page about to be left is read at once: what its form just sent would
    /// be gone with it before the next poll.
    #[cfg(target_os = "windows")]
    pub(super) fn drain_autofill_before_leaving(&mut self, id: ItemId) {
        let waiting = self
            .views
            .get(&id)
            .is_some_and(|view| view.autofill.poll.is_some() && !view.autofill.in_flight);
        if waiting {
            self.poll_autofill(id);
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub(super) fn drain_autofill_before_leaving(&mut self, _id: ItemId) {}

    /// Tells that a tab's view is gone, with what was remembered for it.
    #[cfg(target_os = "windows")]
    pub(super) fn autofill_view_closed(&self, id: ItemId) {
        let Some(partition) = self
            .partitions
            .get(&id)
            .filter(|partition| !matches!(partition, Partition::Ephemeral(_)))
        else {
            return;
        };
        emit_observed(AutofillObservedEvent {
            tab_id: id,
            storage_profile: partition.profile(),
            committed_url: String::new(),
            epoch: 0,
            signal: AutofillPageSignal::Closed,
        });
    }

    #[cfg(target_os = "windows")]
    fn schedule_autofill_poll(&mut self, id: ItemId) {
        if self.hidden.contains(&id) {
            self.pause_autofill_poll(id);
            return;
        }
        let Some(view) = self.views.get_mut(&id) else {
            return;
        };
        if view.autofill.nonce.is_none() {
            return;
        }
        let interval = if view_window_foreground(&view.view) {
            FAST_POLL_INTERVAL
        } else {
            BACKGROUND_POLL_INTERVAL
        };
        view.autofill.poll = crate::platform::imp::schedule_browser_timeout(interval, move || {
            let _ = super::try_with(move |host| host.poll_autofill(id));
        });
    }

    #[cfg(target_os = "windows")]
    fn poll_autofill(&mut self, id: ItemId) {
        if self.hidden.contains(&id) {
            self.pause_autofill_poll(id);
            return;
        }
        let Some(partition) = self.partitions.get(&id).copied() else {
            return;
        };
        if matches!(partition, Partition::Ephemeral(_)) {
            return;
        }
        let storage_profile = partition.profile();
        let Some(view) = self.views.get_mut(&id) else {
            return;
        };
        view.autofill.poll = None;
        if view.autofill.in_flight {
            self.schedule_autofill_poll(id);
            return;
        }
        let Some(nonce) = view.autofill.nonce.clone() else {
            return;
        };
        let Some((committed_epoch, committed_url)) = view.navigation.committed_snapshot() else {
            self.schedule_autofill_poll(id);
            return;
        };
        let epoch_num = committed_epoch.raw();
        if view
            .autofill
            .last_epoch
            .is_some_and(|prev| prev != epoch_num)
        {
            emit_observed(AutofillObservedEvent {
                tab_id: id,
                storage_profile,
                committed_url: committed_url.clone(),
                epoch: epoch_num,
                signal: AutofillPageSignal::NavigatedAway,
            });
        }
        view.autofill.last_epoch = Some(epoch_num);
        view.autofill.in_flight = true;

        let script = format!("window[{nonce:?}]?.drain() ?? \"[]\"");
        let viewport = Viewport {
            origin: view.autofill.viewport_origin,
            zoom: view.applied_zoom.get(),
        };
        let asked = view.evaluate_passively(&script, move |raw| {
            let committed_url = committed_url.clone();
            let _ = super::try_with(move |host| {
                host.handle_autofill_drain(
                    id,
                    storage_profile,
                    committed_url,
                    epoch_num,
                    viewport,
                    &raw,
                );
            });
        });
        if !asked {
            if let Some(view) = self.views.get_mut(&id) {
                view.autofill.in_flight = false;
            }
            self.schedule_autofill_poll(id);
        }
    }

    #[cfg(target_os = "windows")]
    fn handle_autofill_drain(
        &mut self,
        id: ItemId,
        storage_profile: ProfileId,
        committed_url: String,
        epoch_num: u64,
        viewport: Viewport,
        raw_result: &str,
    ) {
        let still_matches = self.views.get_mut(&id).is_some_and(|view| {
            view.autofill.in_flight = false;
            view.navigation
                .committed_snapshot()
                .is_some_and(|(ep, url)| ep.raw() == epoch_num && url == committed_url)
        });
        if still_matches {
            let event = |signal| AutofillObservedEvent {
                tab_id: id,
                storage_profile,
                committed_url: committed_url.clone(),
                epoch: epoch_num,
                signal,
            };
            // Card fields are looked for only on a page they may be filled in.
            let secure = zephium_core::autofill::NormalizedOrigin::from_url(&committed_url).is_ok();
            for told in parse_raw_signals(raw_result, viewport.origin, viewport.zoom) {
                match told {
                    Told::Page(signal) => emit_observed(event(signal)),
                    Told::FrameFocus(rect, shown) if secure => {
                        self.look_into_payment_frames(id, rect, &shown, viewport.zoom, &event);
                    }
                    Told::FramesSent(card, shown) if secure => {
                        self.read_payment_frames(id, card, &shown, &event);
                    }
                    Told::FrameFocus(..) | Told::FramesSent(..) => {}
                }
            }
        }
        self.schedule_autofill_poll(id);
    }

    /// The person went into a frame at `rect`: if it is a payment company's and
    /// holds a card's field, the saved cards are offered there.
    #[cfg(target_os = "windows")]
    fn look_into_payment_frames(
        &self,
        id: ItemId,
        rect: AutofillFieldRect,
        shown: &[String],
        zoom: f64,
        event: &dyn Fn(AutofillPageSignal) -> AutofillObservedEvent,
    ) {
        let Some(view) = self.views.get(&id) else {
            return;
        };
        let frames = view.autofill.frames.known();
        for frame in frames.iter().filter(|frame| frame.is_among(shown)) {
            let in_page = frame.in_page;
            let field_id = format!("{IN_FRAME}{}", frame.origin);
            let mut found = event(AutofillPageSignal::Blur);
            frame.run("look", "null", move |answer| {
                let Some(answer) = answer
                    .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
                    .filter(|answer| answer.get("here") == Some(&serde_json::Value::Bool(true)))
                else {
                    return;
                };
                // The field itself, where the frame stands in the page and
                // tells one within its own bounds.
                let field = rect_of(answer.get("rect"), (rect.x, rect.y), zoom)
                    .filter(|field| {
                        in_page
                            && field.x >= rect.x
                            && field.y >= rect.y
                            && field.x + field.width <= rect.x + rect.width + 1.0
                            && field.y + field.height <= rect.y + rect.height + 1.0
                    })
                    .unwrap_or(rect);
                found.signal = AutofillPageSignal::Focus {
                    field_id,
                    category: "payment".to_owned(),
                    field_key: "cc-number".to_owned(),
                    form_key: String::new(),
                    rect: field,
                    query: String::new(),
                };
                emit_observed(found);
            });
        }
    }

    /// A form was sent on a page with frames: what the payment companies' hold
    /// of a card joins what the page told.
    #[cfg(target_os = "windows")]
    fn read_payment_frames(
        &self,
        id: ItemId,
        card: CardDetails,
        shown: &[String],
        event: &dyn Fn(AutofillPageSignal) -> AutofillObservedEvent,
    ) {
        let Some(view) = self.views.get(&id) else {
            return;
        };
        let shared = std::rc::Rc::new(SharedCard {
            card: std::cell::RefCell::new(card),
            event: std::cell::RefCell::new(Some(event(AutofillPageSignal::Blur))),
        });
        let frames = view.autofill.frames.known();
        for frame in frames.iter().filter(|frame| frame.is_among(shown)) {
            let shared = shared.clone();
            frame.run("read", "null", move |answer| {
                let answer = answer
                    .map(Zeroizing::new)
                    .and_then(|raw| serde_json::from_str::<String>(&raw).ok())
                    .map(Zeroizing::new)
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
                if let Some(answer) = answer {
                    shared
                        .card
                        .borrow_mut()
                        .complete_with(CardDetails::told(&answer));
                }
            });
        }
    }

    /// Consent-gated MCP blind-fill of a payment card onto an HTTPS page (and
    /// strictly HTTPS payment iframes only). Runs exclusively on the UI thread.
    #[cfg(target_os = "windows")]
    pub(crate) fn perform_blind_payment_fill(
        &mut self,
        tab_id: ItemId,
        expected_storage_profile: ProfileId,
        expected_origin: String,
        card: CardDetails,
        done: FillSlot,
    ) {
        let fail = |outcome| complete_fill(&done, outcome);
        let Some(partition) = self.partitions.get(&tab_id).copied() else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        if matches!(partition, Partition::Ephemeral(_))
            || partition.profile() != expected_storage_profile
        {
            return fail(AutofillFillOutcome::PartitionMismatch);
        }
        let Some(view) = self.views.get(&tab_id) else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        let Some(nonce) = view.autofill.nonce.as_deref() else {
            return fail(AutofillFillOutcome::Unavailable);
        };
        let Some((_, committed_url)) = view.navigation.committed_snapshot() else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        // Enforce strict HTTPS on top-level page matching user-approved origin.
        let Ok(parsed_url) = url::Url::parse(&committed_url) else {
            return fail(AutofillFillOutcome::OriginMismatch);
        };
        if parsed_url.scheme() != "https" {
            return fail(AutofillFillOutcome::OriginMismatch);
        }
        let Ok(actual_origin) = zephium_core::autofill::NormalizedOrigin::from_url(&committed_url)
        else {
            return fail(AutofillFillOutcome::OriginMismatch);
        };
        if actual_origin.as_str() != expected_origin {
            return fail(AutofillFillOutcome::OriginMismatch);
        }

        // Only fill strictly HTTPS payment iframes (reject any http:// iframe).
        let https_frames: Vec<_> = view
            .autofill
            .frames
            .known()
            .into_iter()
            .filter(|frame| frame.origin.starts_with("https://"))
            .collect();
        if !https_frames.is_empty() {
            let core = wry::WebViewExtWindows::webview(&view.view);
            let shared = std::rc::Rc::new(SharedFill {
                done,
                tab: tab_id,
                filled: std::cell::Cell::new(false),
            });
            fill_payment_frames(
                core,
                (nonce, actual_origin.as_str()),
                https_frames,
                None,
                None,
                card,
                shared,
            );
            return;
        }

        // Top-level HTTPS payment form with autoDiscover enabled.
        let payload = Zeroizing::new(
            serde_json::json!({
                "kind": "payment",
                "fieldId": serde_json::Value::Null,
                "beside": false,
                "autoDiscover": true,
                "cardholderName": card.cardholder_name,
                "pan": card.pan.as_str(),
                "expMonth": card.exp_month,
                "expYear": card.exp_year,
                "code": card.code.as_str(),
                "postal": card.postal,
                "country": card.country,
            })
            .to_string(),
        );
        let call_expr = Zeroizing::new(format!("window[{nonce:?}]?.fill({})", payload.as_str()));
        let script = only_at(actual_origin.as_str(), call_expr.as_str());
        let callback_done = done.clone();
        let started = view
            .view
            .evaluate_script_with_callback(script.as_str(), move |raw| {
                let outcome = parse_fill_result(&raw);
                let inner = callback_done.clone();
                let queued = super::try_with(move |host| {
                    if outcome == AutofillFillOutcome::Filled {
                        let _ = host.focus_page(tab_id);
                    }
                    complete_fill(&inner, outcome);
                });
                if !queued {
                    complete_fill(&callback_done, outcome);
                }
            });
        if started.is_err() {
            fail(AutofillFillOutcome::ScriptError);
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn perform_autofill_fill(&mut self, request: AutofillFillRequest, done: FillSlot) {
        let fail = |outcome| complete_fill(&done, outcome);
        let Some(partition) = self.partitions.get(&request.tab_id).copied() else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        if matches!(partition, Partition::Ephemeral(_))
            || partition.profile() != request.expected_storage_profile
        {
            return fail(AutofillFillOutcome::PartitionMismatch);
        }
        if self.hidden.contains(&request.tab_id) {
            return fail(AutofillFillOutcome::StaleTarget);
        }
        let Some(view) = self.views.get(&request.tab_id) else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        let Some(nonce) = view.autofill.nonce.as_deref() else {
            return fail(AutofillFillOutcome::Unavailable);
        };
        let Some((committed_epoch, committed_url)) = view.navigation.committed_snapshot() else {
            return fail(AutofillFillOutcome::StaleTarget);
        };
        if committed_epoch.raw() != request.expected_epoch {
            return fail(AutofillFillOutcome::EpochMismatch);
        }
        let Ok(actual_origin) = zephium_core::autofill::NormalizedOrigin::from_url(&committed_url)
        else {
            return fail(AutofillFillOutcome::OriginMismatch);
        };
        if actual_origin.as_str() != request.expected_origin {
            return fail(AutofillFillOutcome::OriginMismatch);
        }
        let tab_id = request.tab_id;
        if let AutofillFillPayload::Payment {
            field_id,
            in_page,
            card,
        } = &request.payload
        {
            let origin = field_id.as_deref().and_then(|id| id.strip_prefix(IN_FRAME));
            let frames = view.autofill.frames.known();
            if origin.is_some() || !(*in_page || frames.is_empty()) {
                let core = wry::WebViewExtWindows::webview(&view.view);
                let shared = std::rc::Rc::new(SharedFill {
                    done,
                    tab: tab_id,
                    filled: std::cell::Cell::new(false),
                });
                fill_payment_frames(
                    core,
                    (nonce, actual_origin.as_str()),
                    frames,
                    origin.map(str::to_owned),
                    field_id.clone().filter(|_| origin.is_none()),
                    card.clone(),
                    shared,
                );
                return;
            }
        }
        let script = only_at(
            actual_origin.as_str(),
            &fill_script(nonce, &request.payload),
        );
        let callback_done = done.clone();
        let started = view
            .view
            .evaluate_script_with_callback(script.as_str(), move |raw| {
                let outcome = parse_fill_result(&raw);
                let inner = callback_done.clone();
                let queued = super::try_with(move |host| {
                    if outcome == AutofillFillOutcome::Filled {
                        // Hand the keyboard back to the page that was filled.
                        let _ = host.focus_page(tab_id);
                    }
                    complete_fill(&inner, outcome);
                });
                if !queued {
                    complete_fill(&callback_done, outcome);
                }
            });
        if started.is_err() {
            fail(AutofillFillOutcome::ScriptError);
        }
    }
}

#[cfg(test)]
mod fill_outcome_tests {
    use super::*;

    #[test]
    fn only_the_page_with_a_list_gives_its_arrows_and_escape_away() {
        const KEYS: [(u32, Option<&str>); 6] = [
            (0x28, Some("autofill.list.next")),
            (0x26, Some("autofill.list.previous")),
            (0x1B, Some("autofill.list.close")),
            // Enter still sends the form: nothing is chosen in the page.
            (0x0D, None),
            (0x09, None),
            (0x25, None),
        ];
        let (listed, other) = (ItemId::generate(), ItemId::generate());
        for (key, command) in KEYS {
            assert_eq!(list_command(listed, key), None);
            set_autofill_list(Some(listed));
            assert_eq!(list_command(listed, key), command, "{key:#x}");
            assert_eq!(list_command(other, key), None);
            set_autofill_list(None);
        }
    }

    #[test]
    fn page_script_results_map_to_typed_outcomes() {
        assert_eq!(parse_fill_result("\"filled\""), AutofillFillOutcome::Filled);
        assert_eq!(
            parse_fill_result("\"stale_target\""),
            AutofillFillOutcome::StaleTarget
        );
        assert_eq!(
            parse_fill_result("\"rejected_field\""),
            AutofillFillOutcome::RejectedField
        );
        // A bare boolean (the old contract), null, or garbage is never success.
        for raw in ["true", "null", "", "\"ok\"", "{}"] {
            assert_eq!(
                parse_fill_result(raw),
                AutofillFillOutcome::ScriptError,
                "{raw}"
            );
        }
    }

    type Task = Box<dyn FnOnce() + Send>;

    fn recorder() -> (
        AutofillFillDone,
        std::sync::mpsc::Receiver<AutofillFillOutcome>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            Box::new(move |outcome| {
                let _ = tx.send(outcome);
            }),
            rx,
        )
    }

    fn answers(rx: &std::sync::mpsc::Receiver<AutofillFillOutcome>) -> Vec<AutofillFillOutcome> {
        rx.try_iter().collect()
    }

    #[test]
    fn a_dispatcher_that_refuses_the_task_answers_unavailable_exactly_once() {
        let (done, rx) = recorder();
        let admitted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = admitted.clone();
        route_fill(
            |_task: Task| false,
            move |_slot| {
                seen.store(true, std::sync::atomic::Ordering::SeqCst);
                true
            },
            done,
        );
        assert_eq!(answers(&rx), [AutofillFillOutcome::Unavailable]);
        assert!(!admitted.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn a_host_that_refuses_admission_answers_unavailable_exactly_once() {
        let (done, rx) = recorder();
        route_fill(
            |task: Task| {
                task();
                true
            },
            |_slot| false,
            done,
        );
        assert_eq!(answers(&rx), [AutofillFillOutcome::Unavailable]);
    }

    #[test]
    fn a_dispatched_task_reaches_the_host_step_and_its_outcome_wins() {
        let (done, rx) = recorder();
        route_fill(
            |task: Task| {
                task();
                true
            },
            // Stands in for `try_with(|host| host.perform_autofill_fill(..))`:
            // the host answers through the slot it was handed.
            |slot| {
                complete_fill(&slot, AutofillFillOutcome::Filled);
                true
            },
            done,
        );
        assert_eq!(answers(&rx), [AutofillFillOutcome::Filled]);
    }

    #[test]
    fn a_task_dropped_unrun_still_answers_instead_of_hanging() {
        let (done, rx) = recorder();
        // A dispatcher that accepts and then discards the task, as a closing
        // event loop does.
        route_fill(
            |task: Task| {
                drop(task);
                true
            },
            |_slot| true,
            done,
        );
        assert_eq!(answers(&rx), [AutofillFillOutcome::Unavailable]);
    }

    #[test]
    fn a_held_slot_that_is_never_answered_reports_unavailable_on_drop() {
        let (done, rx) = recorder();
        let kept = Arc::new(std::sync::Mutex::new(None::<FillSlot>));
        let keep = kept.clone();
        route_fill(
            |task: Task| {
                task();
                true
            },
            move |slot| {
                // An `ExecuteScript` callback that has not run yet.
                *keep.lock().unwrap() = Some(slot);
                true
            },
            done,
        );
        assert!(
            answers(&rx).is_empty(),
            "no answer while the page is working"
        );
        kept.lock().unwrap().take();
        assert_eq!(answers(&rx), [AutofillFillOutcome::Unavailable]);
    }

    #[test]
    fn a_fill_from_a_worker_thread_crosses_to_the_host_thread_and_back() {
        // A dedicated "UI" thread owns the host, like the native event loop.
        let (post, inbox) = std::sync::mpsc::channel::<Task>();
        let ui = std::thread::spawn(move || {
            let ui_thread = std::thread::current().id();
            for task in inbox {
                task();
            }
            ui_thread
        });
        let host_thread = Arc::new(std::sync::Mutex::new(None));
        let record = host_thread.clone();
        // The caller is a worker, like `spawn_blocking` in the desktop command.
        let worker = std::thread::spawn(move || {
            let (done, rx) = recorder();
            route_fill(
                move |task: Task| post.send(task).is_ok(),
                move |slot| {
                    *record.lock().unwrap() = Some(std::thread::current().id());
                    complete_fill(&slot, AutofillFillOutcome::Filled);
                    true
                },
                done,
            );
            let outcome = rx.recv_timeout(std::time::Duration::from_secs(5));
            (std::thread::current().id(), outcome)
        });
        let (worker_thread, outcome) = worker.join().unwrap();
        let ui_thread = ui.join().unwrap();
        assert_eq!(outcome, Ok(AutofillFillOutcome::Filled));
        let ran_on = host_thread.lock().unwrap().expect("host step ran");
        assert_eq!(ran_on, ui_thread);
        assert_ne!(ran_on, worker_thread);
    }
}
