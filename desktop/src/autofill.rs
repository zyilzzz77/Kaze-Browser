//! Desktop Autofill & Save Manager controller:
//! - DPAPI encryption at rest (`zephium_credentials::dpapi`) for passwords,
//!   payment card numbers, the security codes their owner asked to keep, and
//!   general form answers
//! - Space-isolated (`storage_profile`) SQLite vault queries via `SqliteStore`
//! - Non-blocking Save/Update/Never prompt state + inline suggestion dropdown
//! - Privileged chrome-only Tauri IPC commands & events

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, WebviewWindow};
use tauri_specta::Event;
use zephium_app::Handle;
use zephium_core::autofill::{
    classify_card_candidate, classify_login_candidate, normalize_form_field_key,
    validate_card_nickname, validate_cardholder_name, validate_country, validate_form_entry,
    validate_password, validate_postal_code, validate_security_code, validate_username,
    AutofillNeverCategory, CardBrand, CardExpiry, CardKind, NormalizedOrigin, SavePromptDecision,
    ValidatedCardNumber, Zeroizing,
};
use zephium_core::ids::{ItemId, ProfileId, SpaceId};
use zephium_core::ports::store::Store as _;
use zephium_engine::{
    AutofillFieldRect, AutofillFillOutcome, AutofillFillPayload, AutofillFillRequest,
    AutofillObservedEvent, AutofillPageSignal, CardDetails,
};
use zephium_store::{
    form_entry_dedup_hash, AutofillStoreCall, AutofillStoreReply, SqliteStore, UpsertCardInput,
    UpsertFormEntryInput, UpsertLoginInput,
};

use crate::{authorize, emit_to_privileged, shutdown_started, CallerPolicy, APP_STORE, MAIN_LABEL};

pub(crate) mod cloud;
mod steps;
pub(crate) mod transfer;

const PURPOSE_LOGIN: &[u8] = b"autofill-login";
const PURPOSE_CARD: &[u8] = b"autofill-card";
const PURPOSE_CODE: &[u8] = b"autofill-card-code";
const PURPOSE_FORM: &[u8] = b"autofill-form";

const RESOLVE_SPACE_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a suggestion list survives its field losing page focus. Clicking
/// the list moves OS focus to the chrome WebView, so the page reports a blur
/// before the click lands; the list must stay pickable for that moment only.
/// A list in use is not timed; see [`AutofillListHold`].
const BLUR_GRACE: Duration = Duration::from_secs(3);
/// How long the field that gets the keyboard back may not ask for a list: the
/// page tells of that as of any focus, and the list just closed would return.
const QUIET_FOR: Duration = Duration::from_millis(700);
/// How long a list must have been in sight before it can be chosen from. A page
/// can move the focus, and with it put a list under a click or a key that was
/// meant for something else.
const SEEN_FOR: Duration = Duration::from_millis(500);
/// The most logins or cards one list offers; it scrolls.
const MAX_LISTED: usize = 100;
/// How long an offer to save outlives the page it came from. A login that
/// works leaves its page at once, often for another site.
const PROMPT_AFTER_LEAVING: Duration = Duration::from_secs(120);
/// How long an offer to save a card waits for an answer, with the security
/// code in memory all the while.
const CARD_PROMPT_FOR: Duration = Duration::from_secs(300);
/// Upper bound on waiting for the page to settle one fill.
const FILL_TIMEOUT: Duration = Duration::from_secs(4);
const EVENT_PROMPT: &str = "zephium:autofill-prompt";
const EVENT_SUGGESTIONS: &str = "zephium:autofill-suggestions";

// ── Specta DTOs & Events ────────────────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillPromptView {
    /// `"save_password"` | `"update_password"` | `"save_card"` | `"update_card"`
    pub kind: String,
    pub origin: String,
    pub host: String,
    pub visible: bool,
    pub username: String,
    pub password_length: u32,
    pub card_brand: String,
    pub card_last4: String,
    pub cardholder_name: String,
    pub exp_month: u8,
    pub exp_year: u16,
    pub nickname: String,
    pub card_kind: CardKindView,
    /// Whether a security code was sent too, which the person may ask to
    /// keep. What it is stays here.
    pub has_code: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CardKindView {
    Virtual,
    #[default]
    Credit,
    Debit,
}

impl From<CardKind> for CardKindView {
    fn from(kind: CardKind) -> Self {
        match kind {
            CardKind::Virtual => Self::Virtual,
            CardKind::Credit => Self::Credit,
            CardKind::Debit => Self::Debit,
        }
    }
}

impl From<CardKindView> for CardKind {
    fn from(kind: CardKindView) -> Self {
        match kind {
            CardKindView::Virtual => Self::Virtual,
            CardKindView::Credit => Self::Credit,
            CardKindView::Debit => Self::Debit,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, Event)]
pub(crate) struct AutofillPromptChanged {
    pub prompt: Option<AutofillPromptView>,
    /// True while a candidate is pending on the active tab so the address bar
    /// can show a subtle key/card indicator to reopen before navigating away.
    pub indicator: Option<String>,
    /// The site a login was just saved for without asking.
    pub saved_for: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillRectView {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillSuggestionItemView {
    pub id: String,
    /// `"password"` | `"payment"` | `"form"`
    pub kind: String,
    pub primary: String,
    pub secondary: String,
    /// Saved for another host of the page's site, which `secondary` names.
    pub elsewhere: bool,
    /// A card's network and, for a virtual one, that it is.
    pub badges: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillSuggestionsView {
    /// Monotonic token of the focus this list belongs to; echoed on pick.
    pub generation: u32,
    pub rect: AutofillRectView,
    pub items: Vec<AutofillSuggestionItemView>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, Event)]
pub(crate) struct AutofillSuggestionsChanged {
    pub suggestions: Option<AutofillSuggestionsView>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillPromptAcceptInput {
    pub username: Option<String>,
    pub nickname: Option<String>,
    pub card_kind: Option<CardKindView>,
    /// Keeps the card's security code as well. Off unless asked for.
    #[serde(default)]
    pub save_code: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct SavedLoginView {
    pub id: String,
    pub origin: String,
    pub host: String,
    pub username: String,
    pub updated_at: f64,
    pub last_used_at: Option<f64>,
    pub use_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct SavedCardView {
    pub id: String,
    pub nickname: String,
    pub cardholder_name: String,
    pub last4: String,
    pub brand: String,
    pub exp_month: u8,
    pub exp_year: u16,
    pub updated_at: f64,
    pub kind: CardKindView,
    pub has_code: bool,
    pub billing_postal: String,
    pub billing_country: String,
}

/// What a card's owner asked to see. Never logged, and shown but briefly.
#[derive(Clone, Serialize, Deserialize, specta::Type)]
pub(crate) struct CardSecretsView {
    pub number: String,
    pub code: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct SavedFormEntryView {
    pub id: String,
    pub field_key: String,
    pub value: String,
    pub origin_scope: Option<String>,
    pub last_used_at: f64,
    pub use_count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct NeverSaveSiteView {
    pub origin: String,
    pub category: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillVaultView {
    pub space_id: Option<String>,
    pub space_name: Option<String>,
    pub is_private: bool,
    pub logins: Vec<SavedLoginView>,
    pub cards: Vec<SavedCardView>,
    pub form_entries: Vec<SavedFormEntryView>,
    pub never_save: Vec<NeverSaveSiteView>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillLoginSaveInput {
    pub id: Option<String>,
    pub space_id: Option<String>,
    pub origin: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillCardSaveInput {
    pub id: Option<String>,
    pub space_id: Option<String>,
    pub nickname: String,
    pub cardholder_name: String,
    /// Full PAN when adding or replacing; `None` when editing metadata only.
    pub pan: Option<String>,
    pub exp_month: u8,
    pub exp_year: u16,
    pub kind: CardKindView,
    /// Whether the card's security code is kept at all.
    pub keep_code: bool,
    /// The code to keep; `None` leaves the one kept already.
    pub code: Option<String>,
    pub billing_postal: String,
    pub billing_country: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct AutofillMutationResult {
    pub ok: bool,
    pub id: Option<String>,
    pub error: Option<String>,
}

// ── Internal Pending Runtime State ──────────────────────────────────────────

enum PendingCandidate {
    Login {
        existing_id: Option<String>,
        username: String,
        password: Zeroizing<String>,
    },
    Card {
        existing_id: Option<String>,
        cardholder_name: String,
        pan: Zeroizing<String>,
        last4: String,
        brand: CardBrand,
        expiry: CardExpiry,
        nickname: String,
        kind: CardKind,
        /// As it was sent, only until the person has answered.
        code: Option<Zeroizing<String>>,
        /// The code kept with the card already, sealed.
        kept_code: Option<Vec<u8>>,
        postal: String,
        country: String,
    },
}

struct PendingPromptState {
    tab_id: ItemId,
    storage_profile: ProfileId,
    origin: NormalizedOrigin,
    visible: bool,
    since: Instant,
    candidate: PendingCandidate,
}

impl PendingPromptState {
    fn to_view(&self) -> AutofillPromptView {
        match &self.candidate {
            PendingCandidate::Login {
                existing_id,
                username,
                password,
            } => AutofillPromptView {
                kind: if existing_id.is_some() {
                    "update_password"
                } else {
                    "save_password"
                }
                .to_owned(),
                origin: self.origin.as_str().to_owned(),
                host: self.origin.host(),
                visible: self.visible,
                username: username.clone(),
                password_length: u32::try_from(password.chars().count()).unwrap_or(12),
                card_brand: String::new(),
                card_last4: String::new(),
                cardholder_name: String::new(),
                exp_month: 0,
                exp_year: 0,
                nickname: String::new(),
                card_kind: CardKindView::default(),
                has_code: false,
            },
            PendingCandidate::Card {
                existing_id,
                cardholder_name,
                last4,
                brand,
                expiry,
                nickname,
                kind,
                code,
                ..
            } => AutofillPromptView {
                kind: if existing_id.is_some() {
                    "update_card"
                } else {
                    "save_card"
                }
                .to_owned(),
                origin: self.origin.as_str().to_owned(),
                host: self.origin.host(),
                visible: self.visible,
                username: String::new(),
                password_length: 0,
                card_brand: brand.display_name().to_owned(),
                card_last4: last4.clone(),
                cardholder_name: cardholder_name.clone(),
                exp_month: expiry.month,
                exp_year: expiry.year,
                nickname: nickname.clone(),
                card_kind: (*kind).into(),
                has_code: code.is_some(),
            },
        }
    }

    fn indicator_kind(&self) -> &'static str {
        match self.candidate {
            PendingCandidate::Login { .. } => "password",
            PendingCandidate::Card { .. } => "payment",
        }
    }

    fn never_category(&self) -> AutofillNeverCategory {
        match self.candidate {
            PendingCandidate::Login { .. } => AutofillNeverCategory::Password,
            PendingCandidate::Card { .. } => AutofillNeverCategory::Payment,
        }
    }
}

/// What the person is doing with an open list of suggestions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutofillListHold {
    /// Nothing: a page without the focus may take it away.
    Released,
    /// The pointer is over it, to scroll it or to choose.
    Pointer,
    /// The arrow keys walk it, so it has the keyboard.
    Keyboard,
}

struct ActiveFocusState {
    generation: u32,
    /// Since when this field has a list, where it is. Typing on in it does not
    /// start over.
    shown_at: Instant,
    at: [f64; 4],
    hold: AutofillListHold,
    /// Set when the page reported a blur; the list stays pickable until
    /// [`BLUR_GRACE`] elapses or a terminal event clears it.
    blurred_at: Option<Instant>,
    tab_id: ItemId,
    storage_profile: ProfileId,
    origin: String,
    epoch: u64,
    field_id: String,
    field_key: String,
    category: String,
}

#[derive(Default)]
struct RuntimeState {
    prompt: Option<PendingPromptState>,
    focus: Option<ActiveFocusState>,
    /// The field the keyboard was just given back to, and when.
    quiet: Option<(ItemId, String, Instant)>,
    steps: steps::LoginSteps,
}

impl RuntimeState {
    /// Whether a field that reports the focus gets a list. Not while the person
    /// walks one by key: the page could put another in its place, of a card for
    /// a login, just before Enter. Nor when the keyboard only comes back.
    fn may_list(&mut self, tab: ItemId, field: &str, now: Instant) -> bool {
        let walked = self
            .focus
            .as_ref()
            .is_some_and(|focus| focus.hold == AutofillListHold::Keyboard);
        !walked && !self.returns(tab, field, now)
    }

    /// Whether this focus is only the keyboard coming back to its field.
    fn returns(&mut self, tab: ItemId, field: &str, now: Instant) -> bool {
        self.quiet.take().is_some_and(|(quiet, id, since)| {
            quiet == tab && id == field && now.saturating_duration_since(since) < QUIET_FOR
        })
    }
}

static FOCUS_GENERATION: AtomicU32 = AtomicU32::new(1);

fn next_focus_generation() -> u32 {
    FOCUS_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// Result of one suggestion pick, reported to the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AutofillPickOutcome {
    /// A field was written; the list can close.
    Filled,
    /// The page moved on (navigation, tab, newer focus); the list is stale.
    Stale,
    /// The page refused the field; nothing was written.
    Rejected,
    /// A transient failure; the list stays so the user can retry.
    Failed,
    /// The list had only just come up. It stays, and nothing is said.
    TooSoon,
}

/// The engine that fills pages. Weak so this module never extends the
/// engine's life past the shell's ordered shutdown.
static FILL_ENGINE: OnceLock<std::sync::Weak<zephium_engine::WebviewEngine>> = OnceLock::new();

/// Connects fills to the running engine. The engine owns the dispatcher that
/// carries a fill onto its UI thread, where the page host lives.
pub(crate) fn attach_engine(engine: &Arc<zephium_engine::WebviewEngine>) {
    let _ = FILL_ENGINE.set(Arc::downgrade(engine));
}

/// Hands one fill to `schedule` and waits, bounded, for its answer.
///
/// Runs on a blocking worker, never the UI thread: the UI thread must stay
/// free to run the page script and its completion. `schedule` must not hold
/// a lock the answer needs; nothing here is locked while waiting.
fn await_fill(
    schedule: impl FnOnce(zephium_engine::AutofillFillDone),
    timeout: Duration,
) -> AutofillFillOutcome {
    let (tx, rx) = std::sync::mpsc::channel();
    schedule(Box::new(move |outcome| {
        let _ = tx.send(outcome);
    }));
    rx.recv_timeout(timeout)
        .unwrap_or(AutofillFillOutcome::Timeout)
}

/// Records why a fill did not complete. Reason codes only: never the page,
/// its origin, the field or any value.
fn log_unfilled(reason: &str) {
    eprintln!("autofill: fill not completed: {reason}");
}

fn pick_outcome(outcome: AutofillFillOutcome) -> AutofillPickOutcome {
    match outcome {
        AutofillFillOutcome::Filled => AutofillPickOutcome::Filled,
        AutofillFillOutcome::StaleTarget
        | AutofillFillOutcome::PartitionMismatch
        | AutofillFillOutcome::EpochMismatch
        | AutofillFillOutcome::OriginMismatch => AutofillPickOutcome::Stale,
        AutofillFillOutcome::RejectedField => AutofillPickOutcome::Rejected,
        AutofillFillOutcome::ScriptError
        | AutofillFillOutcome::Timeout
        | AutofillFillOutcome::Unavailable => AutofillPickOutcome::Failed,
    }
}

/// Marks the active focus blurred (keeping it pickable) and returns its
/// generation so a grace timer can expire exactly that focus.
fn mark_blurred(state: &mut RuntimeState, now: Instant) -> Option<u32> {
    let focus = state.focus.as_mut()?;
    focus.blurred_at.get_or_insert(now);
    Some(focus.generation)
}

/// Clears `generation`'s focus if it is still blurred. True when cleared.
fn expire_blurred(state: &mut RuntimeState, generation: u32) -> bool {
    let expired = state.focus.as_ref().is_some_and(|f| {
        f.generation == generation && f.blurred_at.is_some() && f.hold == AutofillListHold::Released
    });
    if expired {
        state.focus = None;
    }
    expired
}

/// Since when the list about to be shown counts as seen: one for the same
/// field takes the time of the list it follows. A field that lost the focus,
/// or that the page moved, perhaps under the pointer, starts over.
fn shown_since(
    state: &RuntimeState,
    tab: ItemId,
    field: &str,
    kind: &str,
    at: [f64; 4],
    now: Instant,
) -> (Instant, [f64; 4]) {
    state
        .focus
        .as_ref()
        .filter(|was| {
            was.tab_id == tab
                && was.field_id == field
                && was.category == kind
                && was.blurred_at.is_none()
                && was
                    .at
                    .iter()
                    .zip(at)
                    .all(|(was, is)| (was - is).abs() <= 2.0)
        })
        // The place it was first seen in stays the measure, or a field moved
        // little by little would never have moved.
        .map_or((now, at), |was| (was.shown_at, was.at))
}

/// Whether the list has been in sight long enough to be meant.
fn was_seen(focus: &ActiveFocusState, now: Instant) -> bool {
    now.saturating_duration_since(focus.shown_at) >= SEEN_FOR
}

/// Notes what the person does with the list of `generation`. `Some(true)`
/// when its page lost the focus meanwhile and the time it has starts now.
fn hold_list(state: &mut RuntimeState, generation: u32, hold: AutofillListHold) -> Option<bool> {
    let focus = state
        .focus
        .as_mut()
        .filter(|focus| focus.generation == generation)?;
    focus.hold = hold;
    Some(hold == AutofillListHold::Released && focus.blurred_at.is_some())
}

/// Forgets the field a form was just sent from: its suggestions are over, and
/// would stand beside the offer to save. Another tab's stay. True when there
/// was one.
fn sent_from(state: &mut RuntimeState, tab: ItemId) -> bool {
    state.focus.take_if(|focus| focus.tab_id == tab).is_some()
}

/// The pick target for `generation`, or `None` when that focus is gone or
/// superseded. Does not consume the focus: only a settled fill does.
fn pick_target(state: &RuntimeState, generation: u32) -> Option<PickTarget> {
    let focus = state.focus.as_ref()?;
    (focus.generation == generation).then(|| PickTarget {
        tab_id: focus.tab_id,
        storage_profile: focus.storage_profile,
        origin: focus.origin.clone(),
        epoch: focus.epoch,
        field_id: focus.field_id.clone(),
        field_key: focus.field_key.clone(),
        category: focus.category.clone(),
    })
}

struct PickTarget {
    tab_id: ItemId,
    storage_profile: ProfileId,
    origin: String,
    epoch: u64,
    field_id: String,
    field_key: String,
    category: String,
}

fn runtime_state() -> &'static Mutex<RuntimeState> {
    static STATE: OnceLock<Mutex<RuntimeState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(RuntimeState::default()))
}

// ── DPAPI Seal / Unseal Helpers ─────────────────────────────────────────────

fn seal_secret(plaintext: &[u8], purpose: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        let sealed = zephium_credentials::dpapi::protect_current_user(plaintext, purpose)
            .map_err(|e| e.to_string())?;
        Ok(sealed.into_bytes())
    }
    #[cfg(not(windows))]
    {
        let _ = (plaintext, purpose);
        Err("Encrypted vault storage requires Windows DPAPI on this host.".to_owned())
    }
}

fn unseal_secret(ciphertext: &[u8], purpose: &[u8]) -> Result<Zeroizing<String>, String> {
    #[cfg(windows)]
    {
        let sealed = zephium_credentials::dpapi::EncryptedSecret::from_bytes(ciphertext.to_vec())
            .map_err(|e| e.to_string())?;
        let plain = zephium_credentials::dpapi::unprotect_current_user(&sealed, purpose)
            .map_err(|e| e.to_string())?;
        let text = String::from_utf8(plain.to_vec())
            .map_err(|_| "Decrypted secret is not valid UTF-8".to_owned())?;
        Ok(Zeroizing::new(text))
    }
    #[cfg(not(windows))]
    {
        let _ = (ciphertext, purpose);
        Err("Encrypted vault storage requires Windows DPAPI on this host.".to_owned())
    }
}

fn pref_enabled(store: &SqliteStore, key: &str) -> bool {
    store.app_setting(key).as_deref() != Some("false")
}

fn emit_prompt_state(app: &AppHandle, state: &RuntimeState) {
    let payload = AutofillPromptChanged {
        prompt: state
            .prompt
            .as_ref()
            .filter(|p| p.visible)
            .map(|p| p.to_view()),
        indicator: state.prompt.as_ref().map(|p| p.indicator_kind().to_owned()),
        saved_for: None,
    };
    emit_to_privileged(app, MAIN_LABEL, EVENT_PROMPT, &payload);
}

fn emit_suggestions(app: &AppHandle, suggestions: Option<AutofillSuggestionsView>) {
    let listed = suggestions.as_ref().and_then(|_| {
        let state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state.focus.as_ref().map(|focus| focus.tab_id)
    });
    zephium_engine::set_autofill_list(listed);
    let payload = AutofillSuggestionsChanged { suggestions };
    emit_to_privileged(app, MAIN_LABEL, EVENT_SUGGESTIONS, &payload);
}

/// Takes the list away once its page has been without the focus for a while,
/// unless the person is using the list by then.
fn expire_after_grace(app: &AppHandle, generation: u32) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(BLUR_GRACE).await;
        let expired = {
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            expire_blurred(&mut state, generation)
        };
        if expired {
            emit_suggestions(&app, None);
        }
    });
}

/// Gives the keyboard back to the field a list stood by.
fn return_keyboard(tab: ItemId, field: String) {
    use zephium_core::ports::engine::Engine as _;
    let Some(engine) = FILL_ENGINE.get().and_then(std::sync::Weak::upgrade) else {
        return;
    };
    {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state.quiet = Some((tab, field, Instant::now()));
    }
    let _ = engine.focus_page(tab);
}

/// A key pressed in a page while a list of suggestions was over it. False when
/// `command` is no such key.
pub(crate) fn page_key(app: &AppHandle, tab: ItemId, command: &str) -> bool {
    if !zephium_engine::AUTOFILL_KEY_COMMANDS.contains(&command) {
        return false;
    }
    let listed = {
        let state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state
            .focus
            .as_ref()
            .is_some_and(|focus| focus.tab_id == tab && was_seen(focus, Instant::now()))
    };
    if listed {
        emit_to_privileged(app, MAIN_LABEL, crate::EVENT_UI, &command);
    }
    true
}

/// Takes down the suggestions of a tab whose form was sent.
fn end_suggestions(app: &AppHandle, tab: ItemId) {
    let ended = {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        sent_from(&mut state, tab)
    };
    if ended {
        emit_suggestions(app, None);
    }
}

/// Registers the engine observer so host-verified page focus/submit signals
/// drive the non-blocking Save/Update popover and inline suggestion dropdown.
pub(crate) fn init(app: AppHandle) {
    zephium_engine::set_autofill_observer(Arc::new(move |event| {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || handle_observed_event(&app, event));
    }));
}

fn handle_observed_event(app: &AppHandle, event: AutofillObservedEvent) {
    let Some(store) = APP_STORE.get().cloned() else {
        return;
    };
    match event.signal {
        AutofillPageSignal::Blur => {
            let generation = {
                let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
                mark_blurred(&mut state, Instant::now())
            };
            if let Some(generation) = generation {
                expire_after_grace(app, generation);
            }
        }
        AutofillPageSignal::NavigatedAway => {
            let now = Instant::now();
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            state.steps.expire(now);
            let origin = NormalizedOrigin::from_url(&event.committed_url).ok();
            state.steps.moved(event.tab_id, origin.as_ref());
            let mut changed_prompt = false;
            if state
                .prompt
                .as_ref()
                .is_some_and(|p| p.tab_id == event.tab_id && prompt_outdated(p, now))
            {
                state.prompt = None;
                changed_prompt = true;
            }
            let had_focus = state.focus.take().is_some();
            if changed_prompt {
                emit_prompt_state(app, &state);
            }
            drop(state);
            if had_focus {
                emit_suggestions(app, None);
            }
        }
        AutofillPageSignal::Closed => {
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            state.steps.closed(event.tab_id);
            let prompted = state
                .prompt
                .take_if(|prompt| prompt.tab_id == event.tab_id)
                .is_some();
            if prompted {
                emit_prompt_state(app, &state);
            }
            let focused = state
                .focus
                .take_if(|focus| focus.tab_id == event.tab_id)
                .is_some();
            drop(state);
            if focused {
                emit_suggestions(app, None);
            }
        }
        AutofillPageSignal::LoginIdentifier { username } => {
            let (Ok(origin), Ok(username)) = (
                NormalizedOrigin::from_url(&event.committed_url),
                validate_username(&username),
            ) else {
                return;
            };
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            state.steps.remember(
                event.tab_id,
                event.storage_profile,
                origin,
                username,
                None,
                Instant::now(),
            );
        }
        AutofillPageSignal::Focus {
            field_id,
            category,
            field_key,
            form_key,
            rect,
            query,
        } => {
            let listed = {
                let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
                state.may_list(event.tab_id, &field_id, Instant::now())
            };
            if !listed {
                return;
            }
            handle_focus(
                app,
                &store,
                event.tab_id,
                event.storage_profile,
                &event.committed_url,
                event.epoch,
                field_id,
                category,
                field_key,
                form_key,
                rect,
                query,
            );
        }
        AutofillPageSignal::LoginSubmit { username, password } => {
            end_suggestions(app, event.tab_id);
            handle_login_submit(
                app,
                &store,
                event.tab_id,
                event.storage_profile,
                &event.committed_url,
                username,
                password,
            );
        }
        AutofillPageSignal::CardSubmit(card) => {
            end_suggestions(app, event.tab_id);
            handle_card_submit(
                app,
                &store,
                event.tab_id,
                event.storage_profile,
                &event.committed_url,
                card,
            );
        }
        AutofillPageSignal::FormSubmit { entries } => {
            if !pref_enabled(&store, "autofill.save-forms") {
                return;
            }
            let origin_scope = NormalizedOrigin::from_url(&event.committed_url)
                .ok()
                .map(|o| o.as_str().to_owned());
            if let Some(ref origin) = origin_scope {
                if matches!(
                    store.autofill_call(
                        event.storage_profile,
                        AutofillStoreCall::IsNeverSave {
                            origin: origin.clone(),
                            category: AutofillNeverCategory::Form,
                        },
                    ),
                    AutofillStoreReply::Bool(true)
                ) {
                    return;
                }
            }
            for entry in entries {
                let Ok((key, value)) = validate_form_entry(
                    &entry.field_key,
                    &entry.value,
                    &entry.input_type,
                    &entry.autocomplete,
                ) else {
                    continue;
                };
                #[cfg(windows)]
                let Ok(value_enc) = seal_secret(value.as_bytes(), PURPOSE_FORM) else {
                    continue;
                };
                #[cfg(not(windows))]
                let value_enc = {
                    let _ = (key, value);
                    continue;
                };
                let value_hash = form_entry_dedup_hash(event.storage_profile, &key, &value);
                let _ = store.autofill_call(
                    event.storage_profile,
                    AutofillStoreCall::UpsertFormEntry(UpsertFormEntryInput {
                        field_key: key,
                        value_enc,
                        value_hash,
                        origin_scope: origin_scope.clone(),
                    }),
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_focus(
    app: &AppHandle,
    store: &SqliteStore,
    tab_id: ItemId,
    storage_profile: ProfileId,
    committed_url: &str,
    epoch: u64,
    field_id: String,
    category: String,
    field_key: String,
    form_key: String,
    rect: AutofillFieldRect,
    query: String,
) {
    let Ok(origin) = NormalizedOrigin::from_url(committed_url) else {
        emit_suggestions(app, None);
        return;
    };
    let q_lower = query.trim().to_ascii_lowercase();
    let mut items = Vec::new();
    let (mut category, mut field_key) = (category, field_key);
    if category == "password"
        && !form_key.is_empty()
        && site_logins(store, storage_profile, &origin).is_empty()
    {
        category = "form".to_owned();
        field_key = form_key;
    }
    match category.as_str() {
        "password" => {
            let logins = {
                let now = Instant::now();
                let mut logins = site_logins(store, storage_profile, &origin);
                let state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
                // The account this tab is already signing in with comes first,
                // then those of this very host. Both sorts keep the order.
                logins.sort_by_key(|login| login.origin != origin.as_str());
                logins.sort_by_key(|login| {
                    !state
                        .steps
                        .chose(tab_id, storage_profile, &origin, login, now)
                });
                logins
            };
            items = login_items(&logins, &origin, &q_lower);
        }
        "payment" => {
            if let AutofillStoreReply::Cards(cards) =
                store.autofill_call(storage_profile, AutofillStoreCall::ListCards)
            {
                items = card_items(&cards, this_month());
            }
        }
        "form" => {
            if !pref_enabled(store, "autofill.save-forms") {
                emit_suggestions(app, None);
                return;
            }
            let Ok(norm_key) = normalize_form_field_key(&field_key) else {
                emit_suggestions(app, None);
                return;
            };
            if let AutofillStoreReply::FormEntries(entries) = store.autofill_call(
                storage_profile,
                AutofillStoreCall::ListFormEntries {
                    field_key: Some(norm_key.clone()),
                },
            ) {
                for entry in entries {
                    #[cfg(windows)]
                    let Ok(val) = unseal_secret(&entry.value_enc, PURPOSE_FORM) else {
                        continue;
                    };
                    #[cfg(not(windows))]
                    let val: Zeroizing<String> = {
                        let _ = entry;
                        continue;
                    };
                    if !q_lower.is_empty() && !val.to_ascii_lowercase().starts_with(&q_lower) {
                        continue;
                    }
                    items.push(AutofillSuggestionItemView {
                        id: entry.id,
                        kind: "form".to_owned(),
                        primary: val.as_str().to_owned(),
                        secondary: norm_key.clone(),
                        elsewhere: false,
                        badges: Vec::new(),
                    });
                    if items.len() >= 6 {
                        break;
                    }
                }
            }
        }
        _ => {}
    }

    if items.is_empty() {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state.focus = None;
        drop(state);
        emit_suggestions(app, None);
        return;
    }

    let generation = next_focus_generation();
    {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        let at = [rect.x, rect.y, rect.width, rect.height];
        let (shown_at, at) = shown_since(&state, tab_id, &field_id, &category, at, Instant::now());
        state.focus = Some(ActiveFocusState {
            generation,
            shown_at,
            at,
            hold: AutofillListHold::Released,
            blurred_at: None,
            tab_id,
            storage_profile,
            origin: origin.as_str().to_owned(),
            epoch,
            field_id,
            field_key,
            category,
        });
    }
    emit_suggestions(
        app,
        Some(AutofillSuggestionsView {
            generation,
            rect: AutofillRectView {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
            items,
        }),
    );
}

/// The logins that may be offered on a page: its own origin's, and those of
/// the other hosts of its site.
fn site_logins(
    store: &SqliteStore,
    vault: ProfileId,
    origin: &NormalizedOrigin,
) -> Vec<zephium_store::StoredLoginRecord> {
    let AutofillStoreReply::Logins(logins) = store.autofill_call(
        vault,
        AutofillStoreCall::ListSiteLogins {
            origin: origin.as_str().to_owned(),
            domain: origin.registrable_domain(),
        },
    ) else {
        return Vec::new();
    };
    logins
        .into_iter()
        .filter(|login| may_offer(&login.origin, origin))
        .collect()
}

/// Whether a login saved for `saved` may be offered on, and filled into, a
/// page of `page`.
fn may_offer(saved: &str, page: &NormalizedOrigin) -> bool {
    NormalizedOrigin::from_url(saved).is_ok_and(|saved| saved.same_site(page))
}

/// The rows of the account picker, in the order given. A name being typed
/// keeps the accounts it could be.
fn login_items(
    logins: &[zephium_store::StoredLoginRecord],
    page: &NormalizedOrigin,
    typed: &str,
) -> Vec<AutofillSuggestionItemView> {
    logins
        .iter()
        .filter(|login| typed.is_empty() || login.username.to_ascii_lowercase().contains(typed))
        .take(MAX_LISTED)
        .map(|login| {
            let host = NormalizedOrigin::from_url(&login.origin)
                .map_or_else(|_| page.host(), |origin| origin.host());
            AutofillSuggestionItemView {
                id: login.id.clone(),
                kind: "password".to_owned(),
                primary: if login.username.is_empty() {
                    host.clone()
                } else {
                    login.username.clone()
                },
                secondary: host,
                elsewhere: login.origin != page.as_str(),
                badges: Vec::new(),
            }
        })
        .collect()
}

fn this_month() -> CardExpiry {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    CardExpiry::month_of(now)
}

/// The rows of the card picker: those that can still be paid with.
fn card_items(
    cards: &[zephium_store::StoredCardRecord],
    now: CardExpiry,
) -> Vec<AutofillSuggestionItemView> {
    cards
        .iter()
        .filter(|card| {
            CardExpiry::new(card.exp_month, card.exp_year).is_ok_and(|expiry| !expiry.is_over(now))
        })
        .take(MAX_LISTED)
        .map(|card| {
            let brand = brand_name(&card.brand);
            let mut badges = vec![brand.to_owned()];
            if card.kind == CardKind::Virtual {
                badges.push("VCC".to_owned());
            }
            AutofillSuggestionItemView {
                id: card.id.clone(),
                kind: "payment".to_owned(),
                primary: if !card.nickname.is_empty() {
                    card.nickname.clone()
                } else if !card.cardholder_name.is_empty() {
                    card.cardholder_name.clone()
                } else {
                    brand.to_owned()
                },
                secondary: format!(
                    "•••• {} · {:02}/{:02}",
                    card.last4,
                    card.exp_month,
                    card.exp_year % 100
                ),
                elsewhere: false,
                badges,
            }
        })
        .collect()
}

fn brand_name(brand: &str) -> &'static str {
    match brand {
        "visa" => "Visa",
        "mastercard" => "Mastercard",
        "amex" => "Amex",
        "discover" => "Discover",
        "jcb" => "JCB",
        "diners_club" => "Diners",
        "unionpay" => "UnionPay",
        _ => "Card",
    }
}

/// Seals a security code, if there is one to keep. `Err` when it could not be
/// sealed: the card is then not saved as if it had been.
fn seal_code(code: Option<&str>) -> Result<Option<Vec<u8>>, String> {
    code.map(|code| seal_secret(code.as_bytes(), PURPOSE_CODE))
        .transpose()
}

/// Encrypts and writes one login. False when it could not be saved.
fn save_login(
    store: &SqliteStore,
    vault: ProfileId,
    id: Option<String>,
    origin: &NormalizedOrigin,
    username: String,
    password: &str,
) -> bool {
    let Ok(password_enc) = seal_secret(password.as_bytes(), PURPOSE_LOGIN) else {
        return false;
    };
    matches!(
        store.autofill_call(
            vault,
            AutofillStoreCall::UpsertLogin(UpsertLoginInput {
                id,
                origin: origin.as_str().to_owned(),
                username,
                password_enc,
            }),
        ),
        AutofillStoreReply::Id(Some(_))
    )
}

/// Whether a prompt has had its time once its page is left.
fn prompt_outdated(prompt: &PendingPromptState, now: Instant) -> bool {
    now.saturating_duration_since(prompt.since) >= PROMPT_AFTER_LEAVING
}

fn handle_login_submit(
    app: &AppHandle,
    store: &SqliteStore,
    tab_id: ItemId,
    storage_profile: ProfileId,
    committed_url: &str,
    raw_username: String,
    raw_password: Zeroizing<String>,
) {
    let Ok(origin) = NormalizedOrigin::from_url(committed_url) else {
        return;
    };
    let Ok(mut username) = validate_username(&raw_username) else {
        return;
    };
    let Ok(password) = validate_password(raw_password.as_str()) else {
        return;
    };
    if username.is_empty() {
        // The step before this one asked for the name.
        let state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        username = state
            .steps
            .username(tab_id, storage_profile, &origin, Instant::now())
            .unwrap_or_default();
    }
    let save_enabled = pref_enabled(store, "autofill.save-passwords");
    let never_saved = matches!(
        store.autofill_call(
            storage_profile,
            AutofillStoreCall::IsNeverSave {
                origin: origin.as_str().to_owned(),
                category: AutofillNeverCategory::Password,
            },
        ),
        AutofillStoreReply::Bool(true)
    );

    let mut existing_match: Option<(String, Zeroizing<String>)> = None;
    for login in site_logins(store, storage_profile, &origin) {
        if login.username != username {
            continue;
        }
        let Ok(plain) = unseal_secret(&login.password_enc, PURPOSE_LOGIN) else {
            continue;
        };
        let here = login.origin == origin.as_str();
        // Saved just so for another host of the site: nothing to ask.
        if here || plain.as_str() == password.as_str() {
            existing_match = Some((login.id, plain));
        }
        if here {
            break;
        }
    }

    let decision = classify_login_candidate(
        save_enabled,
        never_saved,
        existing_match
            .as_ref()
            .map(|(id, pw)| (id.as_str(), pw.as_str())),
        password.as_str(),
    );
    let existing_id = match decision {
        SavePromptDecision::OfferSave => None,
        SavePromptDecision::OfferUpdate { existing_id } => Some(existing_id),
        SavePromptDecision::Ignore | SavePromptDecision::Unchanged => return,
    };

    // Only where the person asked for it. One without a name is still asked
    // about, so it can be given one.
    let unasked = store.app_setting("autofill.auto-save-passwords").as_deref() == Some("true");
    if unasked
        && !username.is_empty()
        && save_login(
            store,
            storage_profile,
            existing_id.clone(),
            &origin,
            username.clone(),
            &password,
        )
    {
        let payload = AutofillPromptChanged {
            prompt: None,
            indicator: None,
            saved_for: Some(origin.host()),
        };
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state.prompt = None;
        emit_to_privileged(app, MAIN_LABEL, EVENT_PROMPT, &payload);
        return;
    }

    let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
    state.prompt = Some(PendingPromptState {
        tab_id,
        storage_profile,
        origin,
        visible: true,
        since: Instant::now(),
        candidate: PendingCandidate::Login {
            existing_id,
            username,
            password,
        },
    });
    emit_prompt_state(app, &state);
}

fn handle_card_submit(
    app: &AppHandle,
    store: &SqliteStore,
    tab_id: ItemId,
    storage_profile: ProfileId,
    committed_url: &str,
    sent: CardDetails,
) {
    let Ok(origin) = NormalizedOrigin::from_url(committed_url) else {
        return;
    };
    let never_saved = matches!(
        store.autofill_call(
            storage_profile,
            AutofillStoreCall::IsNeverSave {
                origin: origin.as_str().to_owned(),
                category: AutofillNeverCategory::Payment,
            },
        ),
        AutofillStoreReply::Bool(true)
    );
    if never_saved || !pref_enabled(store, "autofill.save-cards") {
        return;
    }
    let Some(candidate) = card_candidate(store, storage_profile, sent, this_month()) else {
        return;
    };
    let since = Instant::now();
    {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        // Pressed twice, the same card is one offer, even one put aside.
        if state
            .prompt
            .as_ref()
            .is_some_and(|prompt| prompt.tab_id == tab_id && same_card(prompt, &candidate))
        {
            return;
        }
        state.prompt = Some(PendingPromptState {
            tab_id,
            storage_profile,
            origin,
            visible: true,
            since,
            candidate,
        });
        emit_prompt_state(app, &state);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(CARD_PROMPT_FOR).await;
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        if state
            .prompt
            .take_if(|prompt| prompt.since == since)
            .is_some()
        {
            emit_prompt_state(&app, &state);
        }
    });
}

/// Encrypts and writes a card that was sent. Its code goes with it only where
/// the person asked for that; one kept before stays as it was.
fn save_card(
    store: &SqliteStore,
    vault: ProfileId,
    candidate: PendingCandidate,
    new_nickname: Option<String>,
    new_kind: Option<CardKind>,
    save_code: bool,
) -> bool {
    let PendingCandidate::Card {
        existing_id,
        cardholder_name,
        pan,
        last4,
        brand,
        expiry,
        nickname,
        kind,
        code,
        kept_code,
        postal,
        country,
    } = candidate
    else {
        return false;
    };
    let Ok(pan_enc) = seal_secret(pan.as_bytes(), PURPOSE_CARD) else {
        return false;
    };
    let Ok(new_code) = seal_code(
        code.as_ref()
            .filter(|_| save_code)
            .map(|code| code.as_str()),
    ) else {
        return false;
    };
    matches!(
        store.autofill_call(
            vault,
            AutofillStoreCall::UpsertCard(UpsertCardInput {
                id: existing_id,
                nickname: new_nickname.unwrap_or(nickname),
                cardholder_name,
                pan_enc,
                last4,
                brand: brand.as_str().to_owned(),
                exp_month: expiry.month,
                exp_year: expiry.year,
                kind: new_kind.unwrap_or(kind),
                code_enc: new_code.or(kept_code),
                billing_postal: postal,
                billing_country: country,
            }),
        ),
        AutofillStoreReply::Id(Some(_))
    )
}

fn same_card(prompt: &PendingPromptState, candidate: &PendingCandidate) -> bool {
    match (&prompt.candidate, candidate) {
        (
            PendingCandidate::Card { pan, expiry, .. },
            PendingCandidate::Card {
                pan: other,
                expiry: when,
                ..
            },
        ) => pan.as_str() == other.as_str() && expiry == when,
        _ => false,
    }
}

/// What to offer to save of a card that was sent: a new one, or what changed
/// of one the vault has. None for one that is no card, is over, or is kept
/// just so.
fn card_candidate(
    store: &SqliteStore,
    vault: ProfileId,
    sent: CardDetails,
    now: CardExpiry,
) -> Option<PendingCandidate> {
    let card = ValidatedCardNumber::parse(&sent.pan).ok()?;
    let expiry = CardExpiry::current(sent.exp_month, sent.exp_year, now).ok()?;
    let cardholder_name = validate_cardholder_name(&sent.cardholder_name).unwrap_or_default();
    let code = validate_security_code(&sent.code, card.brand()).ok();
    let AutofillStoreReply::Cards(cards) = store.autofill_call(vault, AutofillStoreCall::ListCards)
    else {
        return None;
    };
    let stored = cards.into_iter().find(|stored| {
        stored.last4 == card.last4()
            && unseal_secret(&stored.pan_enc, PURPOSE_CARD)
                .is_ok_and(|number| number.as_str() == card.digits())
    });
    let known = stored.as_ref().and_then(|stored| {
        let expiry = CardExpiry::new(stored.exp_month, stored.exp_year).ok()?;
        Some((stored.id.as_str(), stored.cardholder_name.as_str(), expiry))
    });
    let existing_id = match classify_card_candidate(true, false, known, &cardholder_name, expiry) {
        SavePromptDecision::OfferSave => None,
        SavePromptDecision::OfferUpdate { existing_id } => Some(existing_id),
        SavePromptDecision::Ignore | SavePromptDecision::Unchanged => return None,
    };
    let sent_postal = validate_postal_code(&sent.postal).unwrap_or_default();
    let sent_country = validate_country(&sent.country).unwrap_or_default();
    let or = |new: String, old: Option<&String>| {
        if new.is_empty() {
            old.cloned().unwrap_or_default()
        } else {
            new
        }
    };
    let stored = stored.as_ref();
    Some(PendingCandidate::Card {
        existing_id,
        cardholder_name: or(cardholder_name, stored.map(|card| &card.cardholder_name)),
        pan: Zeroizing::new(card.digits().to_owned()),
        last4: card.last4().to_owned(),
        brand: card.brand(),
        expiry,
        nickname: stored.map(|card| card.nickname.clone()).unwrap_or_default(),
        kind: stored.map(|card| card.kind).unwrap_or_default(),
        code,
        kept_code: stored.and_then(|card| card.code_enc.clone()),
        postal: or(sent_postal, stored.map(|card| &card.billing_postal)),
        country: or(sent_country, stored.map(|card| &card.billing_country)),
    })
}

fn resolve_space(shell: &Handle, requested: Option<&str>) -> Option<zephium_app::SpaceStorageInfo> {
    let parsed = match requested {
        Some(raw) if !raw.is_empty() => Some(SpaceId::parse(raw)?),
        _ => None,
    };
    shell
        .resolve_space_storage(parsed)
        .recv_timeout(RESOLVE_SPACE_TIMEOUT)
        .ok()
        .flatten()
}

// ── Tauri IPC Commands (Privileged Chrome Only) ─────────────────────────────

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_prompt_accept(
    caller: WebviewWindow,
    input: AutofillPromptAcceptInput,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_prompt_accept")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let app = caller.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let taken = {
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            let prompt = state.prompt.take();
            emit_prompt_state(&app, &state);
            prompt
        };
        let Some(pending) = taken else {
            return false;
        };
        match pending.candidate {
            PendingCandidate::Login {
                existing_id,
                username,
                password,
            } => {
                let username_seen = username.clone();
                let final_user = match input.username.as_deref() {
                    Some(u) => match validate_username(u) {
                        Ok(valid) => valid,
                        Err(_) => username,
                    },
                    None => username,
                };
                // A name changed in the prompt is another account, not a new
                // name for the one whose password is being updated.
                let id = existing_id.filter(|_| final_user == username_seen);
                save_login(
                    &store,
                    pending.storage_profile,
                    id,
                    &pending.origin,
                    final_user,
                    &password,
                )
            }
            card @ PendingCandidate::Card { .. } => {
                let nickname = input
                    .nickname
                    .as_deref()
                    .and_then(|name| validate_card_nickname(name).ok());
                let kind = input.card_kind.map(CardKind::from);
                save_card(
                    &store,
                    pending.storage_profile,
                    card,
                    nickname,
                    kind,
                    input.save_code,
                )
            }
        }
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub(crate) fn autofill_prompt_dismiss(caller: WebviewWindow) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_prompt_dismiss") {
        return false;
    }
    let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(prompt) = state.prompt.as_mut() {
        prompt.visible = false;
        emit_prompt_state(caller.app_handle(), &state);
        return true;
    }
    false
}

#[tauri::command]
#[specta::specta]
pub(crate) fn autofill_prompt_reopen(caller: WebviewWindow) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_prompt_reopen") {
        return false;
    }
    let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(prompt) = state.prompt.as_mut() {
        prompt.visible = true;
        emit_prompt_state(caller.app_handle(), &state);
        return true;
    }
    false
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_prompt_never(caller: WebviewWindow) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_prompt_never")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let app = caller.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let taken = {
            let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            let prompt = state.prompt.take();
            emit_prompt_state(&app, &state);
            prompt
        };
        let Some(pending) = taken else {
            return false;
        };
        matches!(
            store.autofill_call(
                pending.storage_profile,
                AutofillStoreCall::AddNeverSave {
                    origin: pending.origin.as_str().to_owned(),
                    category: pending.never_category(),
                },
            ),
            AutofillStoreReply::Bool(true)
        )
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub(crate) fn autofill_suggestions_dismiss(caller: WebviewWindow, back_to_page: bool) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_suggestions_dismiss") {
        return false;
    }
    let ended = {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        state.focus.take()
    };
    emit_suggestions(caller.app_handle(), None);
    if let Some(focus) = ended.filter(|_| back_to_page) {
        return_keyboard(focus.tab_id, focus.field_id);
    }
    true
}

/// Says what the person does with the open list, so that it stays while they
/// scroll or walk it. False when that list is gone.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_suggestions_hold(
    caller: WebviewWindow,
    generation: u32,
    hold: AutofillListHold,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_suggestions_hold") {
        return false;
    }
    let held = {
        let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
        hold_list(&mut state, generation, hold)
    };
    let Some(timed) = held else {
        return false;
    };
    if timed {
        expire_after_grace(caller.app_handle(), generation);
    }
    if hold == AutofillListHold::Keyboard {
        let chrome: &tauri::Webview = caller.as_ref();
        return chrome.set_focus().is_ok();
    }
    true
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_suggestion_pick(
    caller: WebviewWindow,
    item_id: String,
    generation: u32,
) -> AutofillPickOutcome {
    if !authorize(&caller, CallerPolicy::Main, "autofill_suggestion_pick")
        || shutdown_started(caller.app_handle())
    {
        return AutofillPickOutcome::Failed;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return AutofillPickOutcome::Failed;
    };
    let app = caller.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let target = {
            let state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
            if state
                .focus
                .as_ref()
                .is_some_and(|focus| !was_seen(focus, Instant::now()))
            {
                return AutofillPickOutcome::TooSoon;
            }
            pick_target(&state, generation)
        };
        let Some(focus) = target else {
            emit_suggestions(&app, None);
            return AutofillPickOutcome::Stale;
        };
        let outcome = pick_and_fill(&store, focus, item_id);
        let settled = matches!(
            outcome,
            AutofillPickOutcome::Filled | AutofillPickOutcome::Stale
        );
        if settled {
            let ended = {
                let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
                state.focus.take_if(|focus| focus.generation == generation)
            };
            emit_suggestions(&app, None);
            // Chosen by key, the caret goes on in the page.
            if let Some(focus) = ended.filter(|focus| focus.hold == AutofillListHold::Keyboard) {
                return_keyboard(focus.tab_id, focus.field_id);
            }
        }
        outcome
    })
    .await
    .unwrap_or(AutofillPickOutcome::Failed)
}

fn pick_and_fill(store: &SqliteStore, focus: PickTarget, item_id: String) -> AutofillPickOutcome {
    {
        let payload = match focus.category.as_str() {
            "password" => {
                let AutofillStoreReply::Login(Some(record)) = store.autofill_call(
                    focus.storage_profile,
                    AutofillStoreCall::GetLogin {
                        id: item_id.clone(),
                    },
                ) else {
                    log_unfilled("RecordUnavailable");
                    return AutofillPickOutcome::Failed;
                };
                // The rule the row was offered by holds for the fill as well.
                let page = NormalizedOrigin::from_url(&focus.origin);
                let Some(page) = page.ok().filter(|page| may_offer(&record.origin, page)) else {
                    return AutofillPickOutcome::Stale;
                };
                #[cfg(windows)]
                let Ok(password) = unseal_secret(&record.password_enc, PURPOSE_LOGIN) else {
                    log_unfilled("UnsealFailed");
                    return AutofillPickOutcome::Failed;
                };
                #[cfg(not(windows))]
                let password: Zeroizing<String> = {
                    let _ = record;
                    return AutofillPickOutcome::Failed;
                };
                let _ = store.autofill_call(
                    focus.storage_profile,
                    AutofillStoreCall::TouchLogin { id: item_id },
                );
                {
                    let mut state = runtime_state().lock().unwrap_or_else(|p| p.into_inner());
                    state.steps.remember(
                        focus.tab_id,
                        focus.storage_profile,
                        page,
                        record.username.clone(),
                        Some(record.id.clone()),
                        Instant::now(),
                    );
                }
                AutofillFillPayload::Password {
                    field_id: Some(focus.field_id),
                    username: record.username,
                    password,
                }
            }
            "payment" => {
                let AutofillStoreReply::Card(Some(record)) = store.autofill_call(
                    focus.storage_profile,
                    AutofillStoreCall::GetCard {
                        id: item_id.clone(),
                    },
                ) else {
                    log_unfilled("RecordUnavailable");
                    return AutofillPickOutcome::Failed;
                };
                let Ok(pan) = unseal_secret(&record.pan_enc, PURPOSE_CARD) else {
                    log_unfilled("UnsealFailed");
                    return AutofillPickOutcome::Failed;
                };
                // A code that no longer opens is left for the person to type.
                let code = record
                    .code_enc
                    .as_deref()
                    .and_then(|code| unseal_secret(code, PURPOSE_CODE).ok())
                    .unwrap_or_default();
                let _ = store.autofill_call(
                    focus.storage_profile,
                    AutofillStoreCall::TouchCard { id: item_id },
                );
                AutofillFillPayload::Payment {
                    field_id: Some(focus.field_id),
                    in_page: matches!(focus.field_key.as_str(), "cc-number" | "cc-csc"),
                    card: CardDetails {
                        cardholder_name: record.cardholder_name,
                        pan,
                        exp_month: record.exp_month,
                        exp_year: record.exp_year,
                        code,
                        postal: record.billing_postal,
                        country: record.billing_country,
                    },
                }
            }
            "form" => {
                let AutofillStoreReply::FormEntries(entries) = store.autofill_call(
                    focus.storage_profile,
                    AutofillStoreCall::ListFormEntries { field_key: None },
                ) else {
                    log_unfilled("RecordUnavailable");
                    return AutofillPickOutcome::Failed;
                };
                let Some(record) = entries.into_iter().find(|e| e.id == item_id) else {
                    log_unfilled("RecordUnavailable");
                    return AutofillPickOutcome::Failed;
                };
                #[cfg(windows)]
                let Ok(value) = unseal_secret(&record.value_enc, PURPOSE_FORM) else {
                    log_unfilled("UnsealFailed");
                    return AutofillPickOutcome::Failed;
                };
                #[cfg(not(windows))]
                let value: Zeroizing<String> = {
                    let _ = record;
                    return AutofillPickOutcome::Failed;
                };
                AutofillFillPayload::Form {
                    field_id: Some(focus.field_id),
                    value: value.as_str().to_owned(),
                }
            }
            _ => return AutofillPickOutcome::Failed,
        };

        let request = AutofillFillRequest {
            tab_id: focus.tab_id,
            expected_storage_profile: focus.storage_profile,
            expected_origin: focus.origin,
            expected_epoch: focus.epoch,
            payload,
        };
        let Some(engine) = FILL_ENGINE.get().and_then(std::sync::Weak::upgrade) else {
            log_unfilled("EngineDetached");
            return AutofillPickOutcome::Failed;
        };
        let outcome = await_fill(
            // The strong handle lives only for the scheduling call; it is
            // released before the wait, so shutdown is never held up here.
            move |done| engine.autofill_fill(request, done),
            FILL_TIMEOUT,
        );
        if outcome != AutofillFillOutcome::Filled {
            log_unfilled(fill_reason(outcome));
        }
        pick_outcome(outcome)
    }
}

/// Sanitized, non-secret metadata for a saved payment card (safe to expose to
/// Browser MCP). Never carries PAN, CVV, or full expiry month.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SafeCardMeta {
    pub id: String,
    pub label: String,
    pub cardholder_masked: String,
    pub brand: String,
    pub last4: String,
    pub exp_year: u16,
    pub kind: &'static str,
    pub has_cvv: bool,
}

fn mask_cardholder(name: &str) -> String {
    name.split_whitespace()
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let stars = chars.count().min(6);
                    format!("{first}{}", "*".repeat(stars))
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lists ONLY non-secret metadata of saved payment cards in `storage_profile`.
/// Performs ZERO DPAPI decryption.
pub(crate) fn list_cards_metadata(storage_profile: ProfileId) -> Vec<SafeCardMeta> {
    let Some(store) = APP_STORE.get().cloned() else {
        return Vec::new();
    };
    let AutofillStoreReply::Cards(rows) =
        store.autofill_call(storage_profile, AutofillStoreCall::ListCards)
    else {
        return Vec::new();
    };
    rows.into_iter()
        .map(|r| {
            let brand = brand_name(&r.brand).to_owned();
            let label = if !r.nickname.is_empty() {
                r.nickname
            } else {
                format!("{brand} •••• {}", r.last4)
            };
            let kind = match r.kind {
                CardKind::Virtual => "virtual",
                CardKind::Credit => "credit",
                CardKind::Debit => "debit",
            };
            SafeCardMeta {
                id: r.id,
                label,
                cardholder_masked: mask_cardholder(&r.cardholder_name),
                brand,
                last4: r.last4,
                exp_year: r.exp_year,
                kind,
                has_cvv: r.code_enc.is_some(),
            }
        })
        .collect()
}

/// Decrypts a saved card via Windows DPAPI into `Zeroizing` buffers and
/// dispatches a blind fill directly onto the main UI thread (`WebviewEngine`).
/// Returns ONLY the list of filled field roles; ZERO secret digits ever leave.
pub(crate) fn blind_fill_card(
    tab_id: ItemId,
    storage_profile: ProfileId,
    expected_origin: String,
    card_id: &str,
    fill_cvv: bool,
) -> Result<Vec<&'static str>, String> {
    let Some(store) = APP_STORE.get().cloned() else {
        return Err("Payment vault is unavailable.".to_owned());
    };
    let AutofillStoreReply::Card(Some(record)) = store.autofill_call(
        storage_profile,
        AutofillStoreCall::GetCard {
            id: card_id.to_owned(),
        },
    ) else {
        return Err("Saved payment card not found in this Space.".to_owned());
    };
    let pan = unseal_secret(&record.pan_enc, PURPOSE_CARD)
        .map_err(|_| "Could not decrypt payment card from Windows DPAPI vault.".to_owned())?;
    let code = if fill_cvv {
        record
            .code_enc
            .as_deref()
            .and_then(|enc| unseal_secret(enc, PURPOSE_CODE).ok())
            .unwrap_or_default()
    } else {
        Zeroizing::new(String::new())
    };
    let has_name = !record.cardholder_name.is_empty();
    let has_code = fill_cvv && !code.is_empty();
    let card = CardDetails {
        cardholder_name: record.cardholder_name,
        pan,
        exp_month: record.exp_month,
        exp_year: record.exp_year,
        code,
        postal: record.billing_postal,
        country: record.billing_country,
    };
    let Some(engine) = FILL_ENGINE.get().and_then(std::sync::Weak::upgrade) else {
        return Err("Browser engine is unavailable.".to_owned());
    };
    let outcome = await_fill(
        move |done| {
            engine.blind_fill_payment_card(tab_id, storage_profile, expected_origin, card, done);
        },
        FILL_TIMEOUT,
    );
    match outcome {
        AutofillFillOutcome::Filled => {
            let _ = store.autofill_call(
                storage_profile,
                AutofillStoreCall::TouchCard {
                    id: card_id.to_owned(),
                },
            );
            let mut fields = vec!["card_number", "expiry"];
            if has_name {
                fields.push("name");
            }
            if has_code {
                fields.push("cvv");
            }
            Ok(fields)
        }
        AutofillFillOutcome::OriginMismatch => {
            Err("The page navigated or is not HTTPS; card fill aborted.".to_owned())
        }
        AutofillFillOutcome::PartitionMismatch => {
            Err("The tab does not belong to the active Space vault.".to_owned())
        }
        AutofillFillOutcome::StaleTarget | AutofillFillOutcome::RejectedField => {
            Err("No visible payment card form was found on this HTTPS page.".to_owned())
        }
        other => {
            log_unfilled(fill_reason(other));
            Err("Payment card blind-fill could not complete.".to_owned())
        }
    }
}

/// Stable, non-identifying reason code for a fill outcome.
fn fill_reason(outcome: AutofillFillOutcome) -> &'static str {
    match outcome {
        AutofillFillOutcome::Filled => "Filled",
        AutofillFillOutcome::StaleTarget => "StaleTarget",
        AutofillFillOutcome::PartitionMismatch => "PartitionMismatch",
        AutofillFillOutcome::EpochMismatch => "EpochMismatch",
        AutofillFillOutcome::OriginMismatch => "OriginMismatch",
        AutofillFillOutcome::RejectedField => "RejectedField",
        AutofillFillOutcome::ScriptError => "ScriptError",
        AutofillFillOutcome::Timeout => "Timeout",
        AutofillFillOutcome::Unavailable => "Unavailable",
    }
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_vault_list(
    caller: WebviewWindow,
    space_id: Option<String>,
) -> Option<AutofillVaultView> {
    if !authorize(&caller, CallerPolicy::Main, "autofill_vault_list") {
        return None;
    }
    let store = APP_STORE.get()?.clone();
    let shell_handle = caller.app_handle().try_state::<Handle>()?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let info = resolve_space(&shell_handle, space_id.as_deref())?;
        if info.is_private {
            return Some(AutofillVaultView {
                space_id: Some(info.space_id.to_string()),
                space_name: Some(info.space_name),
                is_private: true,
                logins: Vec::new(),
                cards: Vec::new(),
                form_entries: Vec::new(),
                never_save: Vec::new(),
            });
        }
        let logins = match store.autofill_call(
            info.storage_profile,
            AutofillStoreCall::ListLogins { origin: None },
        ) {
            AutofillStoreReply::Logins(rows) => rows
                .into_iter()
                .map(|r| {
                    let host = NormalizedOrigin::from_url(&r.origin)
                        .map(|o| o.host())
                        .unwrap_or_else(|_| r.origin.clone());
                    SavedLoginView {
                        id: r.id,
                        origin: r.origin,
                        host,
                        username: r.username,
                        updated_at: r.updated_at as f64,
                        last_used_at: r.last_used_at.map(|v| v as f64),
                        use_count: r.use_count,
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        let cards = match store.autofill_call(info.storage_profile, AutofillStoreCall::ListCards) {
            AutofillStoreReply::Cards(rows) => rows
                .into_iter()
                .map(|r| SavedCardView {
                    id: r.id,
                    nickname: r.nickname,
                    cardholder_name: r.cardholder_name,
                    last4: r.last4,
                    brand: r.brand,
                    exp_month: r.exp_month,
                    exp_year: r.exp_year,
                    updated_at: r.updated_at as f64,
                    kind: r.kind.into(),
                    has_code: r.code_enc.is_some(),
                    billing_postal: r.billing_postal,
                    billing_country: r.billing_country,
                })
                .collect(),
            _ => Vec::new(),
        };
        let form_entries = match store.autofill_call(
            info.storage_profile,
            AutofillStoreCall::ListFormEntries { field_key: None },
        ) {
            AutofillStoreReply::FormEntries(rows) => rows
                .into_iter()
                .filter_map(|r| {
                    #[cfg(windows)]
                    let val = unseal_secret(&r.value_enc, PURPOSE_FORM).ok()?;
                    #[cfg(not(windows))]
                    let val: Zeroizing<String> = {
                        let _ = r;
                        return None;
                    };
                    Some(SavedFormEntryView {
                        id: r.id,
                        field_key: r.field_key,
                        value: val.as_str().to_owned(),
                        origin_scope: r.origin_scope,
                        last_used_at: r.last_used_at as f64,
                        use_count: r.use_count,
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        let never_save =
            match store.autofill_call(info.storage_profile, AutofillStoreCall::ListNeverSave) {
                AutofillStoreReply::NeverSaveList(rows) => rows
                    .into_iter()
                    .map(|r| NeverSaveSiteView {
                        origin: r.origin,
                        category: r.category.as_str().to_owned(),
                    })
                    .collect(),
                _ => Vec::new(),
            };
        Some(AutofillVaultView {
            space_id: Some(info.space_id.to_string()),
            space_name: Some(info.space_name),
            is_private: false,
            logins,
            cards,
            form_entries,
            never_save,
        })
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_login_reveal(
    caller: WebviewWindow,
    id: String,
    space_id: Option<String>,
) -> Option<String> {
    if !authorize(&caller, CallerPolicy::Main, "autofill_login_reveal") {
        return None;
    }
    let store = APP_STORE.get()?.clone();
    let shell_handle = caller.app_handle().try_state::<Handle>()?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let info = resolve_space(&shell_handle, space_id.as_deref())?;
        if info.is_private {
            return None;
        }
        let AutofillStoreReply::Login(Some(record)) =
            store.autofill_call(info.storage_profile, AutofillStoreCall::GetLogin { id })
        else {
            return None;
        };
        #[cfg(windows)]
        let plain = unseal_secret(&record.password_enc, PURPOSE_LOGIN).ok()?;
        #[cfg(not(windows))]
        let plain: Zeroizing<String> = {
            let _ = record;
            return None;
        };
        Some(plain.as_str().to_owned())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_login_save(
    caller: WebviewWindow,
    input: AutofillLoginSaveInput,
) -> AutofillMutationResult {
    if !authorize(&caller, CallerPolicy::Main, "autofill_login_save")
        || shutdown_started(caller.app_handle())
    {
        return AutofillMutationResult {
            ok: false,
            id: None,
            error: Some("Unauthorized.".to_owned()),
        };
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return AutofillMutationResult {
            ok: false,
            id: None,
            error: Some("Vault store unavailable.".to_owned()),
        };
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return AutofillMutationResult {
            ok: false,
            id: None,
            error: Some("Shell unavailable.".to_owned()),
        };
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, input.space_id.as_deref()) else {
            return AutofillMutationResult {
                ok: false,
                id: None,
                error: Some("Active Space could not be resolved.".to_owned()),
            };
        };
        if info.is_private {
            return AutofillMutationResult {
                ok: false,
                id: None,
                error: Some("Cannot save passwords in a private window.".to_owned()),
            };
        }
        let origin = match NormalizedOrigin::from_url(&input.origin) {
            Ok(o) => o,
            Err(err) => {
                return AutofillMutationResult {
                    ok: false,
                    id: None,
                    error: Some(err.to_string()),
                };
            }
        };
        let username = match validate_username(&input.username) {
            Ok(u) => u,
            Err(err) => {
                return AutofillMutationResult {
                    ok: false,
                    id: None,
                    error: Some(err.to_string()),
                };
            }
        };
        let password = match validate_password(&input.password) {
            Ok(p) => p,
            Err(err) => {
                return AutofillMutationResult {
                    ok: false,
                    id: None,
                    error: Some(err.to_string()),
                };
            }
        };
        #[cfg(windows)]
        let password_enc = match seal_secret(password.as_bytes(), PURPOSE_LOGIN) {
            Ok(b) => b,
            Err(err) => {
                return AutofillMutationResult {
                    ok: false,
                    id: None,
                    error: Some(err),
                };
            }
        };
        #[cfg(not(windows))]
        let password_enc: Vec<u8> = {
            let _ = (origin, username, password);
            return AutofillMutationResult {
                ok: false,
                id: None,
                error: Some("Windows DPAPI is required.".to_owned()),
            };
        };
        match store.autofill_call(
            info.storage_profile,
            AutofillStoreCall::UpsertLogin(UpsertLoginInput {
                id: input.id,
                origin: origin.as_str().to_owned(),
                username,
                password_enc,
            }),
        ) {
            AutofillStoreReply::Id(Some(id)) => AutofillMutationResult {
                ok: true,
                id: Some(id),
                error: None,
            },
            _ => AutofillMutationResult {
                ok: false,
                id: None,
                error: Some("Failed to save login.".to_owned()),
            },
        }
    })
    .await
    .unwrap_or_else(|_| AutofillMutationResult {
        ok: false,
        id: None,
        error: Some("Save task cancelled.".to_owned()),
    })
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_login_delete(
    caller: WebviewWindow,
    id: String,
    space_id: Option<String>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_login_delete")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, space_id.as_deref()) else {
            return false;
        };
        matches!(
            store.autofill_call(info.storage_profile, AutofillStoreCall::DeleteLogin { id }),
            AutofillStoreReply::Bool(true)
        )
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_card_save(
    caller: WebviewWindow,
    input: AutofillCardSaveInput,
) -> AutofillMutationResult {
    let refused = |error: &str| AutofillMutationResult {
        ok: false,
        id: None,
        error: Some(error.to_owned()),
    };
    if !authorize(&caller, CallerPolicy::Main, "autofill_card_save")
        || shutdown_started(caller.app_handle())
    {
        return refused("Unauthorized.");
    }
    let (Some(store), Some(shell)) = (
        APP_STORE.get().cloned(),
        caller
            .app_handle()
            .try_state::<Handle>()
            .map(|shell| shell.inner().clone()),
    ) else {
        return refused("Vault store unavailable.");
    };
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let space = resolve_space(&shell, input.space_id.as_deref())
            .ok_or("Active Space could not be resolved.")?;
        if space.is_private {
            return Err("Cannot save payment cards in a private window.".to_owned());
        }
        write_card(&store, space.storage_profile, input, this_month())
    })
    .await;
    match saved {
        Ok(Ok(id)) => AutofillMutationResult {
            ok: true,
            id: Some(id),
            error: None,
        },
        Ok(Err(error)) => refused(&error),
        Err(_) => refused("Save task cancelled."),
    }
}

/// Judges and writes a card from its form; answers its id, or why not. No
/// reason says anything of the number or the code.
fn write_card(
    store: &SqliteStore,
    vault: ProfileId,
    input: AutofillCardSaveInput,
    now: CardExpiry,
) -> Result<String, String> {
    let said = |error: zephium_core::autofill::AutofillError| error.to_string();
    let number = Zeroizing::new(input.pan.unwrap_or_default());
    let code = Zeroizing::new(input.code.unwrap_or_default());
    let existing = match &input.id {
        Some(id) => match store.autofill_call(vault, AutofillStoreCall::GetCard { id: id.clone() })
        {
            AutofillStoreReply::Card(Some(card)) => Some(card),
            _ => return Err("Card not found.".to_owned()),
        },
        None => None,
    };
    let (pan_enc, last4, brand, kept_code) = if number.trim().is_empty() {
        let card = existing.ok_or("Card number is required.")?;
        let brand = [
            CardBrand::Visa,
            CardBrand::Mastercard,
            CardBrand::Amex,
            CardBrand::Discover,
            CardBrand::Jcb,
            CardBrand::DinersClub,
            CardBrand::UnionPay,
        ]
        .into_iter()
        .find(|brand| brand.as_str() == card.brand)
        .unwrap_or(CardBrand::Unknown);
        (card.pan_enc, card.last4, brand, card.code_enc)
    } else {
        let card = ValidatedCardNumber::parse(number.trim()).map_err(said)?;
        let sealed = seal_secret(card.digits().as_bytes(), PURPOSE_CARD)?;
        // A code belongs to the number it was printed with.
        (sealed, card.last4().to_owned(), card.brand(), None)
    };
    let expiry = CardExpiry::current(input.exp_month, input.exp_year, now).map_err(said)?;
    let code_enc = if !input.keep_code {
        None
    } else if code.trim().is_empty() {
        kept_code
    } else {
        let code = validate_security_code(&code, brand).map_err(said)?;
        seal_code(Some(&code))?
    };
    let reply = store.autofill_call(
        vault,
        AutofillStoreCall::UpsertCard(UpsertCardInput {
            id: input.id,
            nickname: validate_card_nickname(&input.nickname).map_err(said)?,
            cardholder_name: validate_cardholder_name(&input.cardholder_name).map_err(said)?,
            pan_enc,
            last4,
            brand: brand.as_str().to_owned(),
            exp_month: expiry.month,
            exp_year: expiry.year,
            kind: input.kind.into(),
            code_enc,
            billing_postal: validate_postal_code(&input.billing_postal).map_err(said)?,
            billing_country: validate_country(&input.billing_country).map_err(said)?,
        }),
    );
    match reply {
        AutofillStoreReply::Id(Some(id)) => Ok(id),
        _ => Err("Failed to save card.".to_owned()),
    }
}

/// Shows a card's number, and its code where one is kept, to its owner.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_card_reveal(
    caller: WebviewWindow,
    id: String,
    space_id: Option<String>,
) -> Option<CardSecretsView> {
    if !authorize(&caller, CallerPolicy::Main, "autofill_card_reveal") {
        return None;
    }
    let store = APP_STORE.get()?.clone();
    let shell = caller.app_handle().try_state::<Handle>()?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let space = resolve_space(&shell, space_id.as_deref()).filter(|space| !space.is_private)?;
        let AutofillStoreReply::Card(Some(card)) =
            store.autofill_call(space.storage_profile, AutofillStoreCall::GetCard { id })
        else {
            return None;
        };
        let number = unseal_secret(&card.pan_enc, PURPOSE_CARD).ok()?;
        let code = card
            .code_enc
            .as_deref()
            .and_then(|code| unseal_secret(code, PURPOSE_CODE).ok());
        Some(CardSecretsView {
            number: number.as_str().to_owned(),
            code: code.map(|code| code.as_str().to_owned()),
        })
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_card_delete(
    caller: WebviewWindow,
    id: String,
    space_id: Option<String>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_card_delete")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, space_id.as_deref()) else {
            return false;
        };
        matches!(
            store.autofill_call(info.storage_profile, AutofillStoreCall::DeleteCard { id }),
            AutofillStoreReply::Bool(true)
        )
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_form_entry_delete(
    caller: WebviewWindow,
    id: String,
    space_id: Option<String>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_form_entry_delete")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, space_id.as_deref()) else {
            return false;
        };
        matches!(
            store.autofill_call(
                info.storage_profile,
                AutofillStoreCall::DeleteFormEntry { id }
            ),
            AutofillStoreReply::Bool(true)
        )
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_form_entries_clear(
    caller: WebviewWindow,
    space_id: Option<String>,
) -> u32 {
    if !authorize(&caller, CallerPolicy::Main, "autofill_form_entries_clear")
        || shutdown_started(caller.app_handle())
    {
        return 0;
    }
    let Some(store) = APP_STORE.get().cloned() else {
        return 0;
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return 0;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, space_id.as_deref()) else {
            return 0;
        };
        match store.autofill_call(info.storage_profile, AutofillStoreCall::ClearFormEntries) {
            AutofillStoreReply::Count(n) => n,
            _ => 0,
        }
    })
    .await
    .unwrap_or(0)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_never_save_remove(
    caller: WebviewWindow,
    origin: String,
    category: String,
    space_id: Option<String>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_never_save_remove")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let Some(cat) = AutofillNeverCategory::parse(&category) else {
        return false;
    };
    let Some(store) = APP_STORE.get().cloned() else {
        return false;
    };
    let Some(shell_handle) = caller
        .app_handle()
        .try_state::<Handle>()
        .map(|s| s.inner().clone())
    else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        let Some(info) = resolve_space(&shell_handle, space_id.as_deref()) else {
            return false;
        };
        matches!(
            store.autofill_call(
                info.storage_profile,
                AutofillStoreCall::RemoveNeverSave {
                    origin,
                    category: cat,
                }
            ),
            AutofillStoreReply::Bool(true)
        )
    })
    .await
    .unwrap_or(false)
}

/// Adds a site no login is ever offered to be saved for.
#[tauri::command]
#[specta::specta]
pub(crate) async fn autofill_never_save_add(
    caller: WebviewWindow,
    site: String,
    space_id: Option<String>,
) -> bool {
    if !authorize(&caller, CallerPolicy::Main, "autofill_never_save_add")
        || shutdown_started(caller.app_handle())
    {
        return false;
    }
    let (Some(store), Some(shell)) = (
        APP_STORE.get().cloned(),
        caller
            .app_handle()
            .try_state::<Handle>()
            .map(|shell| shell.inner().clone()),
    ) else {
        return false;
    };
    let site = site.trim();
    let address = if site.contains("://") {
        site.to_owned()
    } else {
        format!("https://{site}")
    };
    let Ok(origin) = NormalizedOrigin::from_url(&address) else {
        return false;
    };
    tauri::async_runtime::spawn_blocking(move || {
        resolve_space(&shell, space_id.as_deref())
            .filter(|space| !space.is_private)
            .is_some_and(|space| {
                matches!(
                    store.autofill_call(
                        space.storage_profile,
                        AutofillStoreCall::AddNeverSave {
                            origin: origin.as_str().to_owned(),
                            category: AutofillNeverCategory::Password,
                        },
                    ),
                    AutofillStoreReply::Bool(true)
                )
            })
    })
    .await
    .unwrap_or(false)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use zephium_core::profiles::ProfileKind;
    use zephium_core::session::{PersistedProfile, PersistedSpace, SessionState};

    /// A store with one Space, and where it keeps its files.
    pub(super) fn vault() -> (tempfile::TempDir, SqliteStore, ProfileId) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(dir.path()).unwrap();
        let profile = ProfileId::generate();
        let space = SpaceId::generate();
        let session = SessionState {
            profiles: vec![PersistedProfile {
                id: profile,
                name: "Default".into(),
                kind: ProfileKind::Default,
            }],
            spaces: vec![PersistedSpace {
                id: space,
                profile,
                storage_profile: Some(profile),
                name: "Main".into(),
                look: Default::default(),
            }],
            items: Vec::new(),
            active_item: None,
            active_space: Some(space),
            splits: None,
            recently_closed: Vec::new(),
        };
        store.save_session(session);
        assert!(store.flush());
        (dir, store, profile)
    }

    fn focus_state(generation: u32) -> ActiveFocusState {
        ActiveFocusState {
            generation,
            shown_at: Instant::now(),
            at: [10.0, 20.0, 200.0, 32.0],
            hold: AutofillListHold::Released,
            blurred_at: None,
            tab_id: ItemId::generate(),
            storage_profile: ProfileId::generate(),
            origin: "https://site.example".to_owned(),
            epoch: 3,
            field_id: "f1".to_owned(),
            field_key: "email".to_owned(),
            category: "form".to_owned(),
        }
    }

    #[test]
    fn pick_after_blur_with_matching_generation_still_resolves() {
        let mut state = RuntimeState {
            focus: Some(focus_state(7)),
            ..RuntimeState::default()
        };
        assert_eq!(mark_blurred(&mut state, Instant::now()), Some(7));
        let target = pick_target(&state, 7).expect("blurred focus stays pickable");
        assert_eq!(target.origin, "https://site.example");
        assert_eq!(target.epoch, 3);
        // Picking does not consume the focus; only a settled fill does.
        assert!(state.focus.is_some());
    }

    #[test]
    fn pick_with_stale_generation_is_rejected() {
        let mut state = RuntimeState {
            focus: Some(focus_state(8)),
            ..RuntimeState::default()
        };
        assert!(pick_target(&state, 7).is_none());
        state.focus = None;
        assert!(pick_target(&state, 8).is_none());
    }

    #[test]
    fn blur_grace_expires_only_the_blurred_focus_it_was_started_for() {
        let mut state = RuntimeState::default();
        assert_eq!(mark_blurred(&mut state, Instant::now()), None);
        state.focus = Some(focus_state(5));
        let generation = mark_blurred(&mut state, Instant::now()).unwrap();
        // A newer focus replaced it: the old timer must not clear the new one.
        state.focus = Some(focus_state(6));
        assert!(!expire_blurred(&mut state, generation));
        assert!(state.focus.is_some());
        // A focus that never blurred is not expired either.
        assert!(!expire_blurred(&mut state, 6));
        mark_blurred(&mut state, Instant::now());
        assert!(expire_blurred(&mut state, 6));
        assert!(state.focus.is_none());
    }

    #[test]
    fn a_list_in_use_outlives_the_focus_of_its_page() {
        let mut state = RuntimeState {
            focus: Some(focus_state(5)),
            ..RuntimeState::default()
        };
        for hold in [AutofillListHold::Pointer, AutofillListHold::Keyboard] {
            assert_eq!(hold_list(&mut state, 5, hold), Some(false));
            mark_blurred(&mut state, Instant::now());
            // Pressing the scrollbar took the focus: three seconds later the
            // list used to go, however busy the person was with it.
            assert!(!expire_blurred(&mut state, 5), "{hold:?}");
            // Let go, it has the usual moment from then on.
            assert_eq!(
                hold_list(&mut state, 5, AutofillListHold::Released),
                Some(true)
            );
        }
        assert!(expire_blurred(&mut state, 5));
        assert_eq!(hold_list(&mut state, 5, AutofillListHold::Pointer), None);
        state.focus = Some(focus_state(6));
        assert_eq!(hold_list(&mut state, 5, AutofillListHold::Pointer), None);
    }

    #[test]
    fn a_page_cannot_swap_the_list_under_the_persons_keys() {
        let now = Instant::now();
        let mut state = RuntimeState {
            focus: Some(focus_state(5)),
            ..RuntimeState::default()
        };
        let tab = state.focus.as_ref().map(|focus| focus.tab_id).unwrap();
        assert!(state.may_list(tab, "card", now));
        hold_list(&mut state, 5, AutofillListHold::Keyboard);
        for other in [tab, ItemId::generate()] {
            assert!(!state.may_list(other, "card", now));
        }
        // The list that is walked is the one that Enter chooses from.
        assert!(pick_target(&state, 5).is_some());
        hold_list(&mut state, 5, AutofillListHold::Released);
        assert!(state.may_list(tab, "card", now));
    }

    #[test]
    fn a_list_must_have_been_seen_before_it_is_chosen_from() {
        let mut state = RuntimeState {
            focus: Some(focus_state(5)),
            ..RuntimeState::default()
        };
        let focus = state.focus.as_ref().unwrap();
        let (tab, start, at) = (focus.tab_id, focus.shown_at, focus.at);
        assert!(!was_seen(focus, start + Duration::from_millis(499)));
        assert!(was_seen(focus, start + SEEN_FOR));
        // Typing on in the field narrows the same list. Another field, kind,
        // place or tab, to which a page may move the focus, starts a new one.
        let later = start + Duration::from_secs(2);
        let since = |state: &RuntimeState, tab, field, kind, at| {
            shown_since(state, tab, field, kind, at, later).0
        };
        assert_eq!(since(&state, tab, "f1", "form", at), start);
        assert_eq!(since(&state, tab, "f2", "form", at), later);
        assert_eq!(since(&state, tab, "f1", "payment", at), later);
        assert_eq!(since(&state, ItemId::generate(), "f1", "form", at), later);
        let moved = [at[0], at[1] + 40.0, at[2], at[3]];
        assert_eq!(since(&state, tab, "f1", "form", moved), later);
        // Nor does a page get there in steps too small to count.
        let mut crept = at;
        for step in 1..=4 {
            crept[1] += 1.5;
            let (shown_at, kept) = shown_since(&state, tab, "f1", "form", crept, later);
            assert_eq!(
                shown_at,
                if step == 1 { start } else { later },
                "step {step}"
            );
            if step == 1 {
                state.focus.as_mut().unwrap().at = kept;
            }
        }
        mark_blurred(&mut state, start);
        assert_eq!(since(&state, tab, "f1", "form", at), later);
    }

    #[test]
    fn the_keyboard_coming_back_opens_no_second_list() {
        let (tab, now) = (ItemId::generate(), Instant::now());
        let mut state = RuntimeState::default();
        assert!(!state.returns(tab, "f1", now));
        state.quiet = Some((tab, "f1".into(), now));
        assert!(state.returns(tab, "f1", now + Duration::from_millis(50)));
        // Once only, and neither for another field nor much later.
        assert!(!state.returns(tab, "f1", now));
        state.quiet = Some((tab, "f1".into(), now));
        assert!(!state.returns(tab, "f2", now));
        state.quiet = Some((tab, "f1".into(), now));
        assert!(!state.returns(tab, "f1", now + QUIET_FOR));
    }

    #[test]
    fn a_sent_form_ends_the_suggestions_of_its_own_tab_only() {
        let mut state = RuntimeState {
            focus: Some(focus_state(4)),
            ..RuntimeState::default()
        };
        let tab = state.focus.as_ref().map(|focus| focus.tab_id).unwrap();
        assert!(!sent_from(&mut state, ItemId::generate()));
        assert!(pick_target(&state, 4).is_some());
        assert!(sent_from(&mut state, tab));
        assert!(pick_target(&state, 4).is_none());
        assert!(!sent_from(&mut state, tab));
    }

    #[test]
    fn fill_outcomes_never_report_success_for_failures() {
        use AutofillFillOutcome as O;
        use AutofillPickOutcome as P;
        assert_eq!(pick_outcome(O::Filled), P::Filled);
        for stale in [
            O::StaleTarget,
            O::PartitionMismatch,
            O::EpochMismatch,
            O::OriginMismatch,
        ] {
            assert_eq!(pick_outcome(stale), P::Stale);
        }
        assert_eq!(pick_outcome(O::RejectedField), P::Rejected);
        for failed in [O::ScriptError, O::Timeout, O::Unavailable] {
            assert_eq!(pick_outcome(failed), P::Failed);
        }
    }

    #[test]
    fn the_picker_lists_every_account_of_a_site() {
        let (_dir, store, profile) = vault();
        let page = NormalizedOrigin::from_url("https://accounts.example.com").unwrap();
        for at in 0..60 {
            assert!(save_login(
                &store,
                profile,
                None,
                &page,
                format!("account{at}@example.com"),
                "pw"
            ));
        }
        let logins = site_logins(&store, profile, &page);
        assert_eq!(login_items(&logins, &page, "").len(), 60);
    }

    #[test]
    fn the_picker_names_the_host_of_a_login_saved_elsewhere_on_the_site() {
        let (_dir, store, profile) = vault();
        for (origin, username) in [
            ("https://accounts.example.com", "ann@example.com"),
            ("https://www.example.com", "kim@example.com"),
            ("https://ann.github.io", "ann"),
        ] {
            let origin = NormalizedOrigin::from_url(origin).unwrap();
            assert!(save_login(
                &store,
                profile,
                None,
                &origin,
                username.into(),
                "pw"
            ));
        }
        let page = NormalizedOrigin::from_url("https://accounts.example.com/login").unwrap();
        let logins = site_logins(&store, profile, &page);
        let rows = login_items(&logins, &page, "");
        let told: Vec<_> = rows
            .iter()
            .map(|row| (row.primary.as_str(), row.secondary.as_str(), row.elsewhere))
            .collect();
        assert_eq!(
            told,
            [
                ("ann@example.com", "accounts.example.com", false),
                ("kim@example.com", "www.example.com", true),
            ]
        );
        assert_eq!(login_items(&logins, &page, "kim").len(), 1);
        for other in [
            "https://bob.github.io",
            "https://example.org",
            "https://github.io",
        ] {
            let other = NormalizedOrigin::from_url(other).unwrap();
            assert!(site_logins(&store, profile, &other).is_empty());
            assert!(!may_offer("https://ann.github.io", &other));
        }
        assert!(!may_offer("http://example.com", &page));
    }

    fn sent(pan: &str, code: &str) -> CardDetails {
        CardDetails {
            pan: Zeroizing::new(pan.into()),
            exp_month: 8,
            exp_year: 2029,
            code: Zeroizing::new(code.into()),
            ..CardDetails::default()
        }
    }

    const NOW: CardExpiry = CardExpiry {
        month: 12,
        year: 2026,
    };

    fn cards(store: &SqliteStore, vault: ProfileId) -> Vec<zephium_store::StoredCardRecord> {
        match store.autofill_call(vault, AutofillStoreCall::ListCards) {
            AutofillStoreReply::Cards(cards) => cards,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_sent_card_s_code_is_kept_only_when_asked_for_and_only_sealed() {
        let (dir, store, vault) = vault();
        // No name is needed, as virtual cards and Stripe's forms have none.
        let offer = card_candidate(&store, vault, sent("4242424242424242", "907"), NOW).unwrap();
        assert!(save_card(&store, vault, offer, None, None, false));
        assert_eq!(cards(&store, vault)[0].code_enc, None);

        let offer = card_candidate(&store, vault, sent("378282246310005", "9071"), NOW).unwrap();
        assert!(save_card(
            &store,
            vault,
            offer,
            Some("Jago SaaS".into()),
            Some(CardKind::Virtual),
            true
        ));
        let saved = cards(&store, vault);
        let amex = saved.iter().find(|card| card.brand == "amex").unwrap();
        let code = amex.code_enc.as_deref().unwrap();
        assert!(!code.windows(4).any(|part| part == b"9071"));
        assert_eq!(unseal_secret(code, PURPOSE_CODE).unwrap().as_str(), "9071");
        // Sealed for its own purpose: it does not open as a number would.
        assert!(unseal_secret(code, PURPOSE_CARD).is_err());

        // The same card again is nothing new; a renewed one keeps what it had.
        assert!(card_candidate(&store, vault, sent("378282246310005", ""), NOW).is_none());
        let mut renewed = sent("378282246310005", "");
        renewed.exp_year = 2031;
        let offer = card_candidate(&store, vault, renewed, NOW).unwrap();
        assert!(save_card(&store, vault, offer, None, None, false));
        let saved = cards(&store, vault);
        assert_eq!(saved.len(), 2);
        let amex = saved.iter().find(|card| card.brand == "amex").unwrap();
        assert_eq!(
            (amex.nickname.as_str(), amex.kind, amex.exp_year),
            ("Jago SaaS", CardKind::Virtual, 2031)
        );
        assert!(amex.code_enc.is_some());

        assert!(store.flush());
        drop(store);
        for name in ["meta.sqlite", "meta.sqlite-wal"] {
            let raw = std::fs::read(dir.path().join(name)).unwrap_or_default();
            for secret in [&b"378282246310005"[..], b"4242424242424242"] {
                assert!(!raw.windows(secret.len()).any(|part| part == secret));
            }
        }
    }

    #[test]
    fn what_is_no_card_or_over_is_never_offered() {
        let (_dir, store, vault) = vault();
        for pan in [
            "4242424242424241",
            "081234567890",
            "5105105105105100000",
            "",
        ] {
            assert!(card_candidate(&store, vault, sent(pan, "123"), NOW).is_none());
        }
        let mut over = sent("4242424242424242", "123");
        (over.exp_month, over.exp_year) = (11, 2026);
        assert!(card_candidate(&store, vault, over, NOW).is_none());
        // A code that cannot be this card's is dropped, the card still offered.
        let offer = card_candidate(&store, vault, sent("4242424242424242", "9071"), NOW);
        assert!(matches!(
            offer,
            Some(PendingCandidate::Card { code: None, .. })
        ));
    }

    #[test]
    fn a_card_s_form_keeps_changes_and_forgets_its_code() {
        let (_dir, store, vault) = vault();
        let form = |id: Option<String>, pan: &str, keep_code, code: &str| AutofillCardSaveInput {
            id,
            space_id: None,
            nickname: "Wise".into(),
            cardholder_name: String::new(),
            pan: Some(pan.into()),
            exp_month: 8,
            exp_year: 29,
            kind: CardKindView::Virtual,
            keep_code,
            code: Some(code.into()),
            billing_postal: "10110".into(),
            billing_country: "id".into(),
        };
        let save = |input| write_card(&store, vault, input, NOW);
        let id = save(form(None, "4242 4242 4242 4242", true, "123")).unwrap();
        let code = || cards(&store, vault)[0].code_enc.clone();
        assert!(code().is_some());
        assert_eq!(cards(&store, vault)[0].billing_country, "ID");
        // Edited with neither given again, both stay.
        save(form(Some(id.clone()), "", true, "")).unwrap();
        assert!(code().is_some());
        // Another number leaves the old one's code behind.
        save(form(Some(id.clone()), "5555555555554444", true, "")).unwrap();
        assert!(code().is_none());
        save(form(Some(id.clone()), "", true, "321")).unwrap();
        assert!(code().is_some());
        save(form(Some(id.clone()), "", false, "321")).unwrap();
        assert!(code().is_none());
        for (input, secret) in [
            (form(None, "4242424242424242", true, "98765"), "98765"),
            (
                form(None, "4242424242424241", false, ""),
                "4242424242424241",
            ),
        ] {
            assert!(!save(input).unwrap_err().contains(secret));
        }
        let mut over = form(Some(id), "", false, "");
        over.exp_year = 2025;
        assert!(save(over).unwrap_err().contains("expired"));
    }

    #[test]
    fn the_card_picker_tells_a_virtual_card_and_leaves_out_one_that_is_over() {
        let card = |nickname: &str, kind, exp_year| zephium_store::StoredCardRecord {
            id: nickname.into(),
            storage_profile: ProfileId::generate(),
            nickname: nickname.into(),
            cardholder_name: String::new(),
            pan_enc: vec![1],
            last4: "4242".into(),
            brand: "visa".into(),
            exp_month: 8,
            exp_year,
            kind,
            code_enc: Some(vec![1; 16]),
            billing_postal: String::new(),
            billing_country: String::new(),
            created_at: 0,
            updated_at: 0,
            last_used_at: None,
        };
        let rows = card_items(
            &[
                card("Jago SaaS", CardKind::Virtual, 2029),
                card("", CardKind::Debit, 2030),
                card("Old", CardKind::Credit, 2025),
            ],
            NOW,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].badges, ["Visa", "VCC"]);
        assert_eq!(rows[0].primary, "Jago SaaS");
        assert_eq!(rows[0].secondary, "•••• 4242 · 08/29");
        assert_eq!(
            (rows[1].primary.as_str(), rows[1].badges.len()),
            ("Visa", 1)
        );
    }

    #[test]
    fn a_prompt_outlives_the_page_the_login_left() {
        let since = Instant::now();
        let prompt = PendingPromptState {
            tab_id: ItemId::generate(),
            storage_profile: ProfileId::generate(),
            origin: NormalizedOrigin::from_url("https://example.com").unwrap(),
            visible: true,
            since,
            candidate: PendingCandidate::Login {
                existing_id: None,
                username: "ann".into(),
                password: Zeroizing::new("pw".into()),
            },
        };
        assert!(!prompt_outdated(&prompt, since + Duration::from_secs(30)));
        assert!(prompt_outdated(&prompt, since + PROMPT_AFTER_LEAVING));
    }

    #[test]
    fn focus_generations_are_monotonic() {
        let a = next_focus_generation();
        let b = next_focus_generation();
        assert!(b > a);
    }

    #[test]
    fn sqlite_file_on_disk_contains_zero_plaintext_passwords_or_card_pans() {
        let (dir, store, profile) = vault();

        let secret_pass = "ZephiumRawDiskScanPass!7799";
        let secret_pan = "4242424242424242";
        let pass_enc = seal_secret(secret_pass.as_bytes(), PURPOSE_LOGIN).unwrap();
        let pan_enc = seal_secret(secret_pan.as_bytes(), PURPOSE_CARD).unwrap();

        let login_id = match store.autofill_call(
            profile,
            AutofillStoreCall::UpsertLogin(UpsertLoginInput {
                id: None,
                origin: "https://vault.example".into(),
                username: "alice@example.com".into(),
                password_enc: pass_enc,
            }),
        ) {
            AutofillStoreReply::Id(Some(id)) => id,
            other => panic!("unexpected login reply: {other:?}"),
        };
        assert!(matches!(
            store.autofill_call(
                profile,
                AutofillStoreCall::UpsertCard(UpsertCardInput {
                    id: None,
                    nickname: "Personal".into(),
                    cardholder_name: "Alice".into(),
                    pan_enc,
                    last4: "4242".into(),
                    brand: "visa".into(),
                    exp_month: 11,
                    exp_year: 2029,
                    kind: CardKind::Credit,
                    code_enc: seal_code(Some("9071")).unwrap(),
                    billing_postal: String::new(),
                    billing_country: String::new(),
                }),
            ),
            AutofillStoreReply::Id(Some(_))
        ));

        // Round-trip decrypt via store.
        let AutofillStoreReply::Login(Some(rec)) =
            store.autofill_call(profile, AutofillStoreCall::GetLogin { id: login_id })
        else {
            panic!("missing stored login");
        };
        let opened = unseal_secret(&rec.password_enc, PURPOSE_LOGIN).unwrap();
        assert_eq!(opened.as_str(), secret_pass);

        assert!(store.flush());
        drop(store);

        // Scan raw SQLite database file + any WAL/SHM bytes on disk.
        for name in ["meta.sqlite", "meta.sqlite-wal", "meta.sqlite-shm"] {
            let path = dir.path().join(name);
            let Ok(raw) = std::fs::read(&path) else {
                continue;
            };
            assert!(
                !raw.windows(secret_pass.len())
                    .any(|w| w == secret_pass.as_bytes()),
                "{name} must NEVER contain plaintext password bytes"
            );
            assert!(
                !raw.windows(secret_pan.len())
                    .any(|w| w == secret_pan.as_bytes()),
                "{name} must NEVER contain plaintext PAN bytes"
            );
        }
    }
    #[test]
    fn a_fill_answered_on_another_thread_reaches_the_waiting_worker() {
        let outcome = await_fill(
            |done| {
                std::thread::spawn(move || done(AutofillFillOutcome::Filled));
            },
            Duration::from_secs(5),
        );
        assert_eq!(outcome, AutofillFillOutcome::Filled);
    }

    #[test]
    fn an_unanswered_fill_times_out_instead_of_hanging() {
        let kept = Arc::new(Mutex::new(None));
        let keep = kept.clone();
        let outcome = await_fill(
            move |done| {
                *keep.lock().unwrap() = Some(done);
            },
            Duration::from_millis(50),
        );
        assert_eq!(outcome, AutofillFillOutcome::Timeout);
        assert_eq!(pick_outcome(outcome), AutofillPickOutcome::Failed);
    }

    #[test]
    fn fill_reasons_are_fixed_codes_that_never_carry_page_data() {
        let all = [
            AutofillFillOutcome::Filled,
            AutofillFillOutcome::StaleTarget,
            AutofillFillOutcome::PartitionMismatch,
            AutofillFillOutcome::EpochMismatch,
            AutofillFillOutcome::OriginMismatch,
            AutofillFillOutcome::RejectedField,
            AutofillFillOutcome::ScriptError,
            AutofillFillOutcome::Timeout,
            AutofillFillOutcome::Unavailable,
        ];
        for outcome in all {
            let reason = fill_reason(outcome);
            assert!(!reason.is_empty());
            assert!(
                reason.chars().all(|c| c.is_ascii_alphabetic()),
                "{reason} must be a bare code"
            );
            assert_eq!(reason, format!("{outcome:?}"));
        }
    }
}
