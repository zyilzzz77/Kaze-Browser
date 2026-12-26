//! Translating pages and selections in place. The engine tells of a page and
//! reads and writes its text; this decides whether to offer, asks the chosen
//! service and keeps what each tab is doing. Nothing leaves the device before
//! the person asks for a translation, and no text, key or address is logged.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _, WebviewWindow};
use tauri_specta::Event;
use zephium_core::ids::{ItemId, ProfileId};
use zephium_engine::{
    TranslateMenu, TranslateObserved, TranslateOp, TranslatePage, TranslateRect, TranslateRefusal,
    TranslateReply, TranslateSignal, WebviewEngine,
};
use zephium_translate::{detect, find, same, Lang, Limits, Segment, TranslateError};

use crate::{
    app_setting, authorize, emit_to_privileged, menu_text, shutdown_started, CallerPolicy,
    MAIN_LABEL,
};

mod run;
mod service;
mod session;

pub(crate) use service::{TranslateServiceInput, TranslateServiceRefusal, TranslateServiceView};

use run::{ask, begin, pass, End, Work, SWEEPS};
use service::Translator;
use session::{Reason, Session, Sessions, Start, State};

const EVENT_PAGE: &str = "zephium:translate";
const EVENT_SELECTION: &str = "zephium:translate-selection";
const OFFER: &str = "translate.offer";
const TARGET: &str = "translate.target";
const NEVER_LANGUAGES: &str = "translate.never-languages";
const NEVER_SITES: &str = "translate.never-sites";
const LANGUAGE: &str = "ui.language";
/// How long a page may take over one step.
const STEP: Duration = Duration::from_secs(5);

static APP: OnceLock<AppHandle> = OnceLock::new();
static ENGINE: OnceLock<Weak<WebviewEngine>> = OnceLock::new();
static SESSIONS: Mutex<Sessions> = Mutex::new(Sessions::new());
static SELECTION: Mutex<Option<Selection>> = Mutex::new(None);

fn sessions() -> MutexGuard<'static, Sessions> {
    SESSIONS.lock().unwrap_or_else(|p| p.into_inner())
}

fn selection() -> MutexGuard<'static, Option<Selection>> {
    SELECTION.lock().unwrap_or_else(|p| p.into_inner())
}

// ── What the interface sees ─────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TranslateStateView {
    /// The tab has nothing to translate, or is no longer there.
    Gone,
    Offered,
    Working,
    Translated,
    Partial,
    Original,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TranslateReasonView {
    Offline,
    TimedOut,
    Busy,
    Quota,
    BadKey,
    BadAddress,
    Unsupported,
    /// The service answered in a way that cannot be used.
    Service,
    Page,
    Nothing,
    Same,
    Long,
}

impl From<Reason> for TranslateReasonView {
    fn from(reason: Reason) -> Self {
        match reason {
            Reason::Page => Self::Page,
            Reason::Nothing => Self::Nothing,
            Reason::Same => Self::Same,
            Reason::Long => Self::Long,
            Reason::Service(error) => match error {
                TranslateError::Offline => Self::Offline,
                TranslateError::TimedOut => Self::TimedOut,
                TranslateError::Busy { .. } => Self::Busy,
                TranslateError::Quota => Self::Quota,
                TranslateError::BadKey => Self::BadKey,
                TranslateError::BadAddress => Self::BadAddress,
                TranslateError::Unsupported => Self::Unsupported,
                TranslateError::TooLong | TranslateError::BadReply | TranslateError::Failed(_) => {
                    Self::Service
                }
            },
        }
    }
}

/// What a tab's translation is doing now. Languages are tags.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, Event)]
pub(crate) struct TranslateChanged {
    pub tab: String,
    pub state: TranslateStateView,
    /// The site as "Never translate" would keep it, if it can.
    pub site: Option<String>,
    pub source: Option<String>,
    pub target: String,
    /// `"google"` | `"deepl"` | `"libre"` | `"ollama"`
    pub service: String,
    pub reason: Option<TranslateReasonView>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
pub(crate) struct TranslateRectView {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl From<TranslateRect> for TranslateRectView {
    fn from(rect: TranslateRect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, specta::Type)]
pub(crate) struct TranslateSelectionView {
    pub request: u32,
    pub tab: String,
    pub rect: TranslateRectView,
    pub text: String,
    /// `None` while it is on its way, or with a `reason` why it is not.
    pub translated: Option<String>,
    pub source: Option<String>,
    pub target: String,
    pub service: String,
    pub reason: Option<TranslateReasonView>,
}

#[derive(Clone, Serialize, Deserialize, specta::Type, Event)]
pub(crate) struct TranslateSelectionChanged(pub Option<TranslateSelectionView>);

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type)]
pub(crate) struct TranslateServiceReply {
    pub service: TranslateServiceView,
    pub refusal: Option<TranslateServiceRefusal>,
}

// ── Preferences ─────────────────────────────────────────────────────────

/// The language to translate into: the one chosen, else the interface's, else
/// the system's first that is known.
fn target_of(read: impl Fn(&str) -> Option<String>, system: &[String]) -> Option<&'static Lang> {
    [TARGET, LANGUAGE]
        .into_iter()
        .filter_map(read)
        .find(|tag| tag != "system" && !tag.is_empty())
        .and_then(|tag| find(&tag))
        .or_else(|| system.iter().find_map(|tag| find(tag)))
        .or_else(|| find("en"))
}

fn target() -> Option<&'static Lang> {
    target_of(app_setting, &zephium_voice::preferred_languages())
}

/// Whether the lists of the person allow an offer.
fn welcome(
    read: impl Fn(&str) -> Option<String>,
    source: Option<&Lang>,
    host: Option<&str>,
) -> bool {
    let list = |key| read(key).unwrap_or_default();
    let host = host.unwrap_or_default();
    read(OFFER).as_deref() != Some("false")
        && !list(NEVER_LANGUAGES)
            .lines()
            .filter_map(find)
            .any(|never| source.is_some_and(|source| same(source, never)))
        && !list(NEVER_SITES)
            .lines()
            .any(|site| zephium_core::time::site_covers(site, host))
}

/// Names the page menu's items, with `changed` in place of what is stored.
pub(crate) fn name_menu(changed: Option<(&str, &str)>) {
    let read = |key: &str| match changed {
        Some((name, value)) if name == key => Some(value.to_owned()),
        _ => app_setting(key),
    };
    let Some(target) = target_of(read, &zephium_voice::preferred_languages()) else {
        return;
    };
    let named =
        |key, english| menu_text::message(key, english).replace("{language}", target.native);
    zephium_engine::set_translate_menu(TranslateMenu {
        page: named(
            "native_translate_page_to",
            "Translate this page to {language}",
        ),
        original: menu_text::message("native_show_original_page", "Show original page"),
        selection: named(
            "native_translate_selection_to",
            "Translate “{text}” to {language}",
        ),
    });
}

pub(crate) fn preference_changed(key: &str, value: &str) {
    match key {
        OFFER => zephium_engine::set_translate_offer(value != "false"),
        TARGET | LANGUAGE => return name_menu(Some((key, value))),
        NEVER_LANGUAGES | NEVER_SITES => {}
        _ => return,
    }
    let read = |name: &str| {
        if name == key {
            Some(value.to_owned())
        } else {
            app_setting(name)
        }
    };
    let gone =
        sessions().withdraw(|session| welcome(read, session.source, session.host.as_deref()));
    for tab in gone {
        tell_gone(tab);
    }
}

// ── Wiring ──────────────────────────────────────────────────────────────

pub(crate) fn init(app: AppHandle) {
    let _ = APP.set(app);
    zephium_engine::set_translate_offer(app_setting(OFFER).as_deref() != Some("false"));
    zephium_engine::set_translate_observer(Arc::new(observed));
    name_menu(None);
}

pub(crate) fn attach_engine(engine: &Arc<WebviewEngine>) {
    let _ = ENGINE.set(Arc::downgrade(engine));
}

fn tell(tab: ItemId, session: &Session) {
    // A private page's menu is all that ever shows of its translation.
    if session.private {
        return;
    }
    let (state, reason) = match session.state {
        State::Offered => (TranslateStateView::Offered, None),
        State::Working => (TranslateStateView::Working, None),
        State::Translated => (TranslateStateView::Translated, None),
        State::Partial(reason) => (TranslateStateView::Partial, reason),
        State::Original => (TranslateStateView::Original, None),
        State::Failed(reason) => (TranslateStateView::Failed, Some(reason)),
    };
    emit_page(&TranslateChanged {
        tab: tab.to_string(),
        state,
        site: session
            .host
            .as_deref()
            .and_then(zephium_core::time::normalize_site),
        source: session.source.map(|lang| lang.tag.to_owned()),
        target: session.target.tag.to_owned(),
        service: service::config().service.id().to_owned(),
        reason: reason.map(Into::into),
    });
}

fn tell_gone(tab: ItemId) {
    emit_page(&TranslateChanged {
        tab: tab.to_string(),
        state: TranslateStateView::Gone,
        site: None,
        source: None,
        target: String::new(),
        service: String::new(),
        reason: None,
    });
}

fn emit_page(changed: &TranslateChanged) {
    if let Some(app) = APP.get() {
        emit_to_privileged(app, MAIN_LABEL, EVENT_PAGE, changed);
    }
}

/// Tells of what a tab's session is now.
fn announce(tab: ItemId) {
    let session = sessions().get(tab).cloned();
    if let Some(session) = session {
        tell(tab, &session);
    }
}

/// Runs on the UI thread, so everything that takes time is spawned.
fn observed(event: TranslateObserved) {
    let TranslateObserved {
        tab,
        storage_profile,
        private,
        document,
        host,
        signal,
    } = event;
    let page = TranslatePage {
        tab,
        storage_profile,
        document,
    };
    match signal {
        TranslateSignal::Loaded => {
            if !private {
                tauri::async_runtime::spawn(offer(page, host));
            }
        }
        TranslateSignal::Left => {
            if sessions().leave(tab, document) && !private {
                tell_gone(tab);
            }
        }
        TranslateSignal::Shown => {
            if sessions().shown(tab, document) {
                tauri::async_runtime::spawn(async move {
                    start(tab, None);
                });
            }
        }
        TranslateSignal::PageAsked => {
            tauri::async_runtime::spawn(async move {
                let Some(target) = target() else {
                    return;
                };
                open(page, private, host, None, target, State::Working);
                start(tab, None);
            });
        }
        TranslateSignal::OriginalAsked => {
            tauri::async_runtime::spawn(async move {
                show_original(tab);
            });
        }
        TranslateSignal::SelectionAsked { text, rect } => {
            tauri::async_runtime::spawn(async move {
                let Some(target) = target() else {
                    return;
                };
                static REQUESTS: AtomicU64 = AtomicU64::new(1);
                let request = REQUESTS.fetch_add(1, Ordering::Relaxed);
                *selection() = Some(Selection {
                    request: u32::try_from(request % u64::from(u32::MAX)).unwrap_or_default(),
                    attempt: 0,
                    tab,
                    storage_profile,
                    private,
                    rect,
                    source: detect(None, &text),
                    text: text.into(),
                });
                translate_selected(target).await;
            });
        }
    }
}

/// Gives a document a session, unless it has one or is gone already.
fn open(
    page: TranslatePage,
    private: bool,
    host: Option<String>,
    source: Option<&'static Lang>,
    target: &'static Lang,
    state: State,
) -> bool {
    let opened = sessions().insert(
        page.tab,
        Session {
            document: page.document,
            storage_profile: page.storage_profile,
            private,
            host,
            source,
            target,
            state,
            run: 0,
            shown: 0,
            waiting: false,
            touched: false,
        },
    );
    if let Some(Some(evicted)) = opened {
        tell_gone(evicted);
    }
    opened.is_some()
}

// ── A page ──────────────────────────────────────────────────────────────

type Answer = tokio::sync::oneshot::Receiver<Result<TranslateReply, TranslateRefusal>>;

/// Hands one step to the page's thread; the answer comes later.
fn post(page: TranslatePage, op: TranslateOp) -> Option<Answer> {
    let engine = ENGINE.get().and_then(Weak::upgrade)?;
    let (send, answer) = tokio::sync::oneshot::channel();
    engine.translate_page(
        page,
        op,
        Box::new(move |reply| {
            let _ = send.send(reply);
        }),
    );
    Some(answer)
}

async fn settle(answer: Option<Answer>) -> Result<TranslateReply, TranslateRefusal> {
    let Some(answer) = answer else {
        return Err(TranslateRefusal::Unavailable);
    };
    tokio::time::timeout(STEP, answer)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(Err(TranslateRefusal::Script))
}

/// Looks at a page without a service: before an offer, or as the first steps
/// of a run.
struct Look {
    page: TranslatePage,
    run: Option<u64>,
}

impl Work for Look {
    async fn page(&self, op: TranslateOp) -> Option<Result<TranslateReply, TranslateRefusal>> {
        match self.run {
            Some(run) => step(self.page, run, op).await,
            None => Some(settle(post(self.page, op)).await),
        }
    }

    async fn translate(
        &self,
        _segments: Vec<Segment>,
        _done: &mut Vec<Segment>,
    ) -> Result<(), TranslateError> {
        Err(TranslateError::Unsupported)
    }

    fn came_back(&self) -> bool {
        false
    }

    fn limits(&self) -> Limits {
        Limits {
            items: 0,
            chars: 0,
            bytes: 0,
        }
    }

    fn rtl(&self) -> bool {
        false
    }
}

async fn offer(page: TranslatePage, host: Option<String>) {
    if !welcome(app_setting, None, host.as_deref()) {
        return;
    }
    let Ok(TranslateReply::Probed(sample)) =
        ask(&Look { page, run: None }, TranslateOp::Probe).await
    else {
        return;
    };
    if sample.opted_out {
        return;
    }
    let (Some(source), Some(target)) = (detect(sample.lang.as_deref(), &sample.text), target())
    else {
        return;
    };
    if same(source, target) || !welcome(app_setting, Some(source), host.as_deref()) {
        return;
    }
    // Unless the person asked from the menu meanwhile, or left.
    if open(page, false, host, Some(source), target, State::Offered) {
        announce(page.tab);
    }
}

/// One run over a page, as long as the person has not chosen again.
struct Run {
    page: TranslatePage,
    run: u64,
    shown: AtomicU64,
    translator: Translator,
}

/// Hands a step to the page while `run` is what its session does. The step is
/// queued under the lock, so none can land after a newer choice's.
fn post_for(page: TranslatePage, run: u64, op: TranslateOp) -> Option<Option<Answer>> {
    let mut sessions = sessions();
    sessions.current(page.tab, run)?;
    Some(post(page, op))
}

async fn step(
    page: TranslatePage,
    run: u64,
    op: TranslateOp,
) -> Option<Result<TranslateReply, TranslateRefusal>> {
    let answer = post_for(page, run, op)?;
    let reply = settle(answer).await;
    sessions().current(page.tab, run)?;
    Some(reply)
}

impl Work for Run {
    async fn page(&self, op: TranslateOp) -> Option<Result<TranslateReply, TranslateRefusal>> {
        step(self.page, self.run, op).await
    }

    async fn translate(
        &self,
        segments: Vec<Segment>,
        done: &mut Vec<Segment>,
    ) -> Result<(), TranslateError> {
        self.translator.translate(segments, done).await
    }

    fn came_back(&self) -> bool {
        let shown = sessions()
            .current(self.page.tab, self.run)
            .map_or(0, |session| session.shown);
        self.shown.swap(shown, Ordering::Relaxed) != shown
    }

    fn limits(&self) -> Limits {
        self.translator.limits()
    }

    fn rtl(&self) -> bool {
        self.translator.target().rtl()
    }
}

/// Starts or goes on translating the page of `tab`, if it has a session.
fn start(tab: ItemId, target: Option<&'static Lang>) -> bool {
    let started = {
        let mut sessions = sessions();
        sessions
            .start(tab, target)
            .and_then(|(run, start)| Some((run, start, sessions.get(tab)?.clone())))
    };
    let Some((run, start, session)) = started else {
        return false;
    };
    tell(tab, &session);
    tauri::async_runtime::spawn(work(tab, run, start, session));
    true
}

/// Back to the page's own text.
fn show_original(tab: ItemId) -> bool {
    let shown = {
        let mut sessions = sessions();
        sessions.original(tab).and_then(|_| {
            let session = sessions.get(tab)?.clone();
            let page = TranslatePage {
                tab,
                storage_profile: session.storage_profile,
                document: session.document,
            };
            // Under the lock, as every step of a run.
            Some((post(page, TranslateOp::Show { translated: false }), session))
        })
    };
    let Some((_, session)) = shown else {
        return false;
    };
    tell(tab, &session);
    true
}

/// Ends `run` in `state`, unless something newer took over.
fn finish(tab: ItemId, run: u64, state: State, waiting: bool) {
    let session = sessions().current(tab, run).map(|session| {
        session.state = state;
        session.waiting = waiting;
        session.clone()
    });
    if let Some(session) = session {
        tell(tab, &session);
    }
}

async fn work(tab: ItemId, run: u64, start: Start, session: Session) {
    let page = TranslatePage {
        tab,
        storage_profile: session.storage_profile,
        document: session.document,
    };
    let mut wrote = false;
    let end = match translate(page, run, start, &session, &mut wrote).await {
        Ok(()) => return,
        Err(end) => end,
    };
    match end {
        End::Done | End::Over => {}
        End::Gone => {
            if sessions().leave(tab, page.document) && !session.private {
                tell_gone(tab);
            }
        }
        End::Hidden => {
            finish(tab, run, State::Partial(None), true);
            // It may have come back before this was written down.
            let back = sessions()
                .current(tab, run)
                .is_some_and(|now| now.waiting && now.shown != session.shown);
            if back {
                self::start(tab, None);
            }
        }
        End::Short(reason) if wrote => finish(tab, run, State::Partial(Some(reason)), false),
        End::Short(reason) => finish(tab, run, State::Failed(reason), false),
    }
}

async fn translate(
    page: TranslatePage,
    run: u64,
    start: Start,
    session: &Session,
    wrote: &mut bool,
) -> Result<(), End> {
    let mut source = session.source;
    if source.is_none() {
        let look = Look {
            page,
            run: Some(run),
        };
        if let TranslateReply::Probed(sample) = ask(&look, TranslateOp::Probe).await? {
            source = detect(sample.lang.as_deref(), &sample.text);
        }
        if let Some(session) = sessions().current(page.tab, run) {
            session.source = source;
        }
    }
    if source.is_some_and(|source| same(source, session.target)) {
        // What was translated before is of another language; it goes too.
        let look = Look {
            page,
            run: Some(run),
        };
        begin(&look, Start::Afresh).await?;
        return Err(End::Short(Reason::Same));
    }
    let failed = |error| End::Short(Reason::Service(error));
    let translator = Translator::new(
        &service::config(),
        page.storage_profile,
        source,
        session.target,
        session.private,
    );
    let work = match translator {
        Ok(translator) => Run {
            page,
            run,
            shown: AtomicU64::new(session.shown),
            translator,
        },
        Err(error) => return Err(failed(error)),
    };
    begin(&work, start).await?;
    let mut sent = 0;
    let end = pass(&work, &mut sent, wrote).await;
    if *wrote {
        if let Some(session) = sessions().current(page.tab, run) {
            session.touched = true;
        }
    }
    // What an earlier run translated is on show again.
    *wrote |= start == Start::Resume && session.touched;
    match end {
        End::Done => {}
        end => return Err(end),
    }
    if sent == 0 && !*wrote {
        return Err(End::Short(Reason::Nothing));
    }
    finish(page.tab, run, State::Translated, false);
    for wait in SWEEPS {
        tokio::time::sleep(wait).await;
        match pass(&work, &mut sent, wrote).await {
            End::Done => {}
            // The page as it was found is translated. What came later and
            // could not be is no failure of that.
            End::Gone => return Err(End::Gone),
            _ => return Ok(()),
        }
    }
    Ok(())
}

// ── A selection ─────────────────────────────────────────────────────────

/// What is asked about in the panel beside a selection. Only the last one.
#[derive(Clone)]
struct Selection {
    request: u32,
    /// Grows when another language is chosen for the same text.
    attempt: u32,
    tab: ItemId,
    storage_profile: ProfileId,
    private: bool,
    rect: TranslateRect,
    source: Option<&'static Lang>,
    text: Arc<str>,
}

impl Selection {
    fn view(
        &self,
        target: &Lang,
        result: Option<Result<String, Reason>>,
    ) -> TranslateSelectionView {
        let (translated, reason) = match result {
            None => (None, None),
            Some(Ok(text)) => (Some(text), None),
            Some(Err(reason)) => (None, Some(reason.into())),
        };
        TranslateSelectionView {
            request: self.request,
            tab: self.tab.to_string(),
            rect: self.rect.into(),
            text: self.text.to_string(),
            translated,
            source: self.source.map(|lang| lang.tag.to_owned()),
            target: target.tag.to_owned(),
            service: service::config().service.id().to_owned(),
            reason,
        }
    }
}

fn emit_selection(view: Option<TranslateSelectionView>) {
    if let Some(app) = APP.get() {
        emit_to_privileged(
            app,
            MAIN_LABEL,
            EVENT_SELECTION,
            &TranslateSelectionChanged(view),
        );
    }
}

/// Translates the last selection into `target`, and tells of it if it is
/// still the one asked about by then.
async fn translate_selected(target: &'static Lang) {
    let asked = selection().as_mut().map(|held| {
        held.attempt += 1;
        held.clone()
    });
    let Some(asked) = asked else {
        return;
    };
    emit_selection(Some(asked.view(target, None)));
    let result = selected(&asked, target).await;
    let current = selection()
        .as_ref()
        .is_some_and(|held| (held.request, held.attempt) == (asked.request, asked.attempt));
    if current {
        emit_selection(Some(asked.view(target, Some(result))));
    }
}

async fn selected(asked: &Selection, target: &'static Lang) -> Result<String, Reason> {
    if asked.source.is_some_and(|source| same(source, target)) {
        return Err(Reason::Same);
    }
    let translator = Translator::new(
        &service::config(),
        asked.storage_profile,
        asked.source,
        target,
        asked.private,
    )
    .map_err(Reason::Service)?;
    let mut done = Vec::new();
    let segment = Segment {
        id: 1,
        text: asked.text.to_string(),
    };
    translator
        .translate(vec![segment], &mut done)
        .await
        .map_err(Reason::Service)?;
    done.pop().map(|made| made.text).ok_or(Reason::Nothing)
}

// ── Commands ────────────────────────────────────────────────────────────

fn admitted(caller: &WebviewWindow, command: &str) -> bool {
    authorize(caller, CallerPolicy::Main, command) && !shutdown_started(caller.app_handle())
}

/// A language named by the interface. One it does not know refuses the call.
fn chosen(target: Option<&str>) -> Result<Option<&'static Lang>, ()> {
    match target {
        None => Ok(None),
        Some(tag) => find(tag).filter(|lang| lang.tag == tag).map(Some).ok_or(()),
    }
}

/// Translates the page of a tab that has an offer or a translation, into
/// `target` if one is named. True when the work began.
#[tauri::command]
#[specta::specta]
pub(crate) async fn translate_page(
    caller: WebviewWindow,
    tab: String,
    target: Option<String>,
) -> bool {
    if !admitted(&caller, "translate_page") {
        return false;
    }
    match (ItemId::parse(&tab), chosen(target.as_deref())) {
        (Some(tab), Ok(target)) => start(tab, target),
        _ => false,
    }
}

/// Shows a page's translation or its own text.
#[tauri::command]
#[specta::specta]
pub(crate) async fn translate_show(caller: WebviewWindow, tab: String, translated: bool) -> bool {
    if !admitted(&caller, "translate_show") {
        return false;
    }
    match ItemId::parse(&tab) {
        Some(tab) if translated => start(tab, None),
        Some(tab) => show_original(tab),
        None => false,
    }
}

/// Translates the selection asked about into another language, or forgets it
/// when none is named.
#[tauri::command]
#[specta::specta]
pub(crate) async fn translate_selection(
    caller: WebviewWindow,
    request: u32,
    target: Option<String>,
) -> bool {
    if !admitted(&caller, "translate_selection") {
        return false;
    }
    let Ok(target) = chosen(target.as_deref()) else {
        return false;
    };
    {
        let mut held = selection();
        if held.as_ref().is_none_or(|held| held.request != request) {
            return false;
        }
        if target.is_none() {
            *held = None;
        }
    }
    match target {
        Some(target) => {
            tauri::async_runtime::spawn(translate_selected(target));
        }
        None => emit_selection(None),
    }
    true
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn translate_service_get(caller: WebviewWindow) -> Option<TranslateServiceView> {
    admitted(&caller, "translate_service_get").then(|| (&service::config()).into())
}

/// Saves who translates, and answers with what is stored then.
#[tauri::command]
#[specta::specta]
pub(crate) async fn translate_service_set(
    caller: WebviewWindow,
    input: TranslateServiceInput,
) -> Option<TranslateServiceReply> {
    if !admitted(&caller, "translate_service_set") {
        return None;
    }
    // Sealing a key can wait on the system.
    tauri::async_runtime::spawn_blocking(move || {
        let refusal = service::save(&input).err();
        TranslateServiceReply {
            service: (&service::config()).into(),
            refusal,
        }
    })
    .await
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn the_target_is_the_chosen_the_interfaces_or_the_systems_language() {
        let system = ["xx-YY".to_owned(), "id-ID".to_owned()];
        let tag = |pairs: &[(&str, &str)], system: &[String]| {
            target_of(stored(pairs), system).map(|lang| lang.tag)
        };
        assert_eq!(
            tag(&[(TARGET, "de"), (LANGUAGE, "fr")], &system),
            Some("de")
        );
        assert_eq!(
            tag(&[(TARGET, "system"), (LANGUAGE, "fr")], &system),
            Some("fr")
        );
        assert_eq!(tag(&[(LANGUAGE, "system")], &system), Some("id"));
        assert_eq!(tag(&[], &[]), Some("en"));
    }

    #[test]
    fn an_offer_needs_the_switch_the_language_and_the_site() {
        let en = find("en");
        let ok = |pairs: &[(&str, &str)]| welcome(stored(pairs), en, Some("docs.example.com"));
        assert!(ok(&[]));
        assert!(!ok(&[(OFFER, "false")]));
        assert!(ok(&[(NEVER_LANGUAGES, "de\nfr")]));
        assert!(!ok(&[(NEVER_LANGUAGES, "de\nen")]));
        assert!(ok(&[(NEVER_SITES, "other.com")]));
        assert!(!ok(&[(NEVER_SITES, "other.com\nexample.com")]));
        assert!(welcome(stored(&[(NEVER_LANGUAGES, "en")]), None, None));
    }

    #[test]
    fn a_language_from_the_interface_is_a_known_tag_or_refused() {
        assert_eq!(chosen(None), Ok(None));
        assert_eq!(chosen(Some("id")), Ok(find("id")));
        for tag in ["", "ID", "en-GB", "system", "xx"] {
            assert_eq!(chosen(Some(tag)), Err(()), "{tag}");
        }
    }

    #[test]
    fn a_selection_shows_its_answer_or_a_reason() {
        let asked = Selection {
            request: 4,
            attempt: 1,
            tab: ItemId::generate(),
            storage_profile: ProfileId::from(1),
            private: false,
            rect: TranslateRect::default(),
            source: None,
            text: "Hi".into(),
        };
        let target = find("id").unwrap();
        let waiting = asked.view(target, None);
        assert!(waiting.translated.is_none() && waiting.reason.is_none());
        let done = asked.view(target, Some(Ok("Hai".into())));
        assert_eq!(done.translated.as_deref(), Some("Hai"));
        let failed = asked.view(
            target,
            Some(Err(Reason::Service(TranslateError::Failed(500)))),
        );
        assert_eq!(failed.reason, Some(TranslateReasonView::Service));
        assert_eq!(failed.translated, None);
    }
}
