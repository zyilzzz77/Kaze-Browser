#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]
#![deny(clippy::dbg_macro, clippy::print_stderr, clippy::print_stdout)]
#![cfg_attr(
    not(test),
    deny(clippy::panic, clippy::unreachable, clippy::unwrap_used)
)]

//! Carries out an outside agent's request in one page. The page is looked at
//! by a script in a world of its own, and a page on screen is acted in with
//! the browser's own input events, which move neither the person's pointer nor
//! the keyboard focus of Windows. Every step first asks whether the page is
//! still the one the request was made of.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{json, Value};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2CallDevToolsProtocolMethodCompletedHandler,
    ICoreWebView2CallDevToolsProtocolMethodCompletedHandler_Impl, ICoreWebView2Controller,
    ICoreWebView2_8,
};
use windows::core::{Interface as _, BOOL, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, IsIconic, IsWindowVisible, GA_ROOT};
use wry::WebViewExtWindows;
use zephium_core::ids::ItemId;

pub(crate) use super::page_script::call;
use super::page_script::{evaluate_isolated, IsolatedScript};
use super::{schedule_browser_timeout, ContentPolicyTimeout};
use crate::page_agent::{
    self, reading::Reading, AgentButton, AgentMedia, AgentScroll, AgentTarget, Answer, ConsoleRead,
    PageAgentFailure, PageAgentOp, PageAgentReply, Part, CONSOLE_EVENTS, MAX_REFS,
};
use crate::page_shot::MAX_SHOT_BYTES;

mod dialogs;
mod drag;
mod frames;
mod paper;
mod record;
mod session;

use session::Session;

const WORLD: &str = "zephium-browser-mcp";
/// Every request ends by then, answered or not.
const PATIENCE: Duration = Duration::from_secs(12);
const SCRIPT_PATIENCE: Duration = Duration::from_secs(20);
/// How often a request is looked in on.
const LOOK: Duration = Duration::from_millis(500);
/// How long a script of the agent's may hold the page without a pause.
const HELD_MS: u64 = 8_000;
/// How long after an act a navigation it caused shows.
const AFTERMATH: Duration = Duration::from_millis(80);
/// Printing a long page takes its time.
const PAPER_PATIENCE: Duration = Duration::from_secs(25);
/// How long the sound or video has to do as told.
const HEEDED: Duration = Duration::from_millis(400);
/// A page is looked at again once nothing has stirred in it for `CALM`, after
/// `STIRS` when nothing did at all, and after `RESTLESS` in any case.
const CALM: u64 = 250;
const STIRS: Duration = Duration::from_millis(700);
const RESTLESS: Duration = Duration::from_millis(1_800);
/// Off screen a page's own timers come once a second at most.
const HELD_BACK: Duration = Duration::from_millis(800);
const GLANCE: Duration = Duration::from_millis(100);
const MAX_CHARS: usize = 120_000;

thread_local! {
    /// The number after the highest ref any page has given out. The tabs share
    /// it, so a ref never means something in another tab or on a newer page.
    static NEXT_REF: Cell<u32> = const { Cell::new(1) };
}

/// Sets aside the numbers one snapshot may need, for another tab can be asked
/// before it answers, and says the first of them.
fn reserve_refs() -> u32 {
    let first = NEXT_REF.get();
    NEXT_REF.set(first.saturating_add(MAX_REFS));
    first
}

/// Gives back what a snapshot numbered from `first` left over, unless others
/// were numbered after it.
fn return_refs(first: u32, next: u32) {
    let end = first.saturating_add(MAX_REFS);
    if NEXT_REF.get() == end && (first..=end).contains(&next) {
        NEXT_REF.set(next);
    }
}

/// The page's address while it is still the one asked, or why it is not.
pub(crate) type Standing = Rc<dyn Fn() -> Result<String, PageAgentFailure>>;

/// One request under way, owned by the callbacks of its steps. Once WebView2
/// lets go of the last, the answer is given.
struct Run {
    tab: ItemId,
    core: ICoreWebView2,
    controller: ICoreWebView2Controller,
    container: HWND,
    standing: Standing,
    answer: RefCell<Option<Answer>>,
    watch: RefCell<Option<ContentPolicyTimeout>>,
}

impl Run {
    /// Takes the answer out: whoever holds it is the one to give it.
    fn close(&self) -> Option<Answer> {
        drop(self.watch.try_borrow_mut().ok()?.take());
        self.answer.try_borrow_mut().ok()?.take()
    }

    fn finish(&self, result: Result<PageAgentReply, PageAgentFailure>) {
        if let Some(answer) = self.close() {
            answer.give(result);
        }
    }

    fn value(&self, value: Value) {
        self.finish(Ok(PageAgentReply::Value(value)));
    }

    fn fail(&self, failure: PageAgentFailure) {
        self.finish(Err(failure));
    }

    fn open(&self) -> bool {
        self.answer
            .try_borrow()
            .is_ok_and(|answer| answer.is_some())
    }

    /// Whether the next step may be taken; ends the request when not.
    fn still(&self) -> bool {
        if !self.open() {
            return false;
        }
        match (self.standing)() {
            Ok(_) => true,
            Err(failure) => {
                self.fail(failure);
                false
            }
        }
    }

    /// Looks in on the request until it is over. WebView2 says nothing of a
    /// command whose view was closed, and a script may never answer.
    fn watch(self: &Rc<Self>, until: Instant) -> bool {
        let left = until.saturating_duration_since(Instant::now());
        let later = Rc::downgrade(self);
        let timer = schedule_browser_timeout(left.min(LOOK), move || {
            let Some(run) = later.upgrade().filter(|run| run.open()) else {
                return;
            };
            match (run.standing)() {
                Err(gone @ (PageAgentFailure::NoPage | PageAgentFailure::Unavailable)) => {
                    run.fail(gone);
                }
                _ if Instant::now() >= until || !run.watch(until) => {
                    run.fail(PageAgentFailure::TimedOut);
                }
                _ => {}
            }
        });
        match (timer, self.watch.try_borrow_mut()) {
            (Some(timer), Ok(mut watch)) => {
                *watch = Some(timer);
                true
            }
            _ => false,
        }
    }

    /// The page has started for somewhere else.
    fn moved_on(&self) -> bool {
        (self.standing)().is_err()
    }

    /// Whether the person could be looking at the page.
    fn on_screen(&self) -> bool {
        let mut shown = BOOL::default();
        // SAFETY: the view's controller and windows, on their own thread; a
        // window that is gone is only reported as not visible.
        unsafe {
            self.controller.IsVisible(&mut shown).is_ok()
                && shown.as_bool()
                && IsWindowVisible(self.container).as_bool()
                && !IsIconic(GetAncestor(self.container, GA_ROOT)).as_bool()
        }
    }

    fn current(self: &Rc<Self>) -> Rc<dyn Fn() -> bool> {
        let run = self.clone();
        Rc::new(move || run.open() && !run.moved_on())
    }

    /// Asks one of the page script's tools, and goes on with what it says.
    fn ask(
        self: &Rc<Self>,
        tool: &str,
        arguments: Value,
        then: impl FnOnce(&Rc<Self>, Value) + 'static,
    ) {
        let run = self.clone();
        evaluate_isolated(
            &self.core,
            IsolatedScript {
                world: WORLD,
                source: page_agent::tool(NEXT_REF.get(), tool, &arguments),
                gesture: false,
            },
            self.current(),
            move |value| {
                if !run.still() {
                    return;
                }
                match page_agent::told(value) {
                    Ok(value) => then(&run, value),
                    Err(failure) => run.fail(failure),
                }
            },
        );
    }

    /// Sends one command of the DevTools protocol. `then` hears its answer
    /// only while the request is open, `None` when it was refused.
    fn send(
        self: &Rc<Self>,
        method: &str,
        parameters: Value,
        then: impl FnOnce(&Rc<Self>, Option<Value>) + 'static,
    ) {
        let run = self.clone();
        let sent = call(&self.core, method, parameters, move |response| {
            if run.open() {
                then(&run, response);
            }
        });
        if !sent {
            self.fail(PageAgentFailure::Unavailable);
        }
    }

    /// Sends events that belong together, all at once: nothing can come
    /// between the button going down and coming up. `then` hears whether the
    /// last was taken.
    fn input(
        self: &Rc<Self>,
        method: &str,
        events: Vec<Value>,
        then: impl FnOnce(&Rc<Self>, bool) + 'static,
    ) {
        let mut then = Some(then);
        let last = events.len().saturating_sub(1);
        for (at, event) in events.into_iter().enumerate() {
            if at < last {
                let _ = call(&self.core, method, event, |_| {});
            } else if let Some(then) = then.take() {
                self.send(method, event, move |run, taken| then(run, taken.is_some()));
            }
        }
    }

    /// Answers once what the act set off has had a moment to show.
    fn done(self: &Rc<Self>, mut value: Value) {
        let say = move |run: &Rc<Self>| {
            value["navigating"] = run.moved_on().into();
            run.value(value);
        };
        if self.moved_on() {
            return say(self);
        }
        self.later(AFTERMATH, say);
    }

    /// Goes on in a moment, or at once when there is no timer to be had.
    fn later(self: &Rc<Self>, after: Duration, then: impl FnOnce(&Rc<Self>) + 'static) {
        let slot = Rc::new(RefCell::new(Some((self.clone(), then))));
        let go = move || {
            let then = slot.try_borrow_mut().ok().and_then(|mut then| then.take());
            if let Some((run, then)) = then.filter(|(run, _)| run.open()) {
                then(&run);
            }
        };
        match schedule_browser_timeout(after, go.clone()) {
            // Only the guard that would cancel it is let go here.
            Some(timer) => std::mem::forget(timer),
            None => go(),
        }
    }
}

/// Lets go of all that is kept of `tab` between requests. It is closing.
pub(crate) fn forget(tab: ItemId) {
    record::forget(tab);
    dialogs::forget(tab);
}

/// Answers what has to be answered before the page is asked anything: a page
/// with a dialog open answers nothing itself. Hands the rest back.
pub(crate) fn first(tab: ItemId, op: PageAgentOp, answer: Answer) -> Option<(PageAgentOp, Answer)> {
    dialogs::first(tab, op, answer)
}

/// Carries out `op` in `view` of `tab` for as long as `standing` holds.
/// `answer` is given once, by the request's own deadline at the latest.
pub(crate) fn run(
    tab: ItemId,
    view: &wry::WebView,
    op: PageAgentOp,
    standing: Standing,
    answer: Answer,
) {
    let controller = view.controller();
    let mut container = HWND::default();
    // SAFETY: the live view's controller, on its UI thread.
    if unsafe { controller.ParentWindow(&mut container) }.is_err() {
        return answer.give(Err(PageAgentFailure::Unavailable));
    }
    let run = Rc::new(Run {
        tab,
        core: view.webview(),
        controller,
        container,
        standing,
        answer: RefCell::new(Some(answer)),
        watch: RefCell::default(),
    });
    let listens = dialogs::may_open(&op);
    let patience = match op {
        PageAgentOp::Evaluate { .. } => SCRIPT_PATIENCE,
        PageAgentOp::SavePdf { .. } => PAPER_PATIENCE,
        _ => PATIENCE,
    };
    if !run.watch(Instant::now() + patience) {
        return run.fail(PageAgentFailure::Unavailable);
    }
    let begin = move |run: &Rc<Run>| {
        if let Err(failure) = start(run, op) {
            run.fail(failure);
        }
    };
    if listens {
        dialogs::listen(&run, begin);
    } else {
        begin(&run);
    }
}

fn start(run: &Rc<Run>, op: PageAgentOp) -> Result<(), PageAgentFailure> {
    match op {
        PageAgentOp::Snapshot {
            interactive_only,
            max_chars,
            session,
            changes_only,
        } => {
            let first = reserve_refs();
            run.ask(
                "snapshot",
                json!({
                    "first": first, "interactiveOnly": interactive_only,
                    "maxChars": max_chars.min(MAX_CHARS),
                    // Told as text: a number of the script's own is not as exact.
                    "session": session.to_string(), "changesOnly": changes_only,
                }),
                move |run, mut value| {
                    numbered(first, &mut value);
                    with_url(run, value);
                },
            );
        }
        PageAgentOp::Mark => run.ask("mark", json!({}), |run, value| run.value(value)),
        PageAgentOp::Changes { max_chars } => {
            settle(run, Instant::now(), max_chars.min(MAX_CHARS));
        }
        PageAgentOp::Text {
            selector,
            max_chars,
            article,
            offset,
            find,
        } => {
            let selector = selector.as_deref().map(page_agent::checked).transpose()?;
            let reading = Reading::new(offset, max_chars, find.as_deref())?;
            let whole = selector.is_none();
            run.ask(
                "text",
                json!({ "selector": selector, "maxChars": reading.reach(), "article": article }),
                move |run, read| {
                    let unread = read.get("frames").and_then(Value::as_u64).unwrap_or(0) > 0;
                    if whole && unread {
                        frames::read(run, move |run, texts| {
                            with_url(run, reading.told(read, texts));
                        });
                    } else {
                        with_url(run, reading.told(read, Vec::new()));
                    }
                },
            );
        }
        PageAgentOp::Links { limit } => run.ask(
            "links",
            json!({ "limit": page_agent::link_limit(limit) }),
            |run, found| run.value(page_agent::told_links(&found)),
        ),
        PageAgentOp::State => run.ask("state", json!({}), |run, mut value| {
            value["navigating"] = false.into();
            with_url(run, value);
        }),
        PageAgentOp::Has { selector, text } => {
            let selector = selector.as_deref().map(page_agent::checked).transpose()?;
            let text = text.as_deref().map(page_agent::writable).transpose()?;
            run.ask(
                "present",
                json!({ "selector": selector, "text": text }),
                |run, value| run.value(value),
            );
        }
        PageAgentOp::Click {
            target,
            button,
            double,
        } => point(run, &target, Some(Press { button, double }))?,
        PageAgentOp::Hover { target } => point(run, &target, None)?,
        PageAgentOp::Type {
            target,
            text,
            clear,
            submit,
        } => write(run, &target, text, clear, submit)?,
        PageAgentOp::InputRich {
            target,
            text,
            clear_first,
            press_enter,
        } => write_rich(run, &target, text, clear_first, press_enter)?,
        PageAgentOp::MapsExtract { mode, max_results } => {
            let mode = match mode.as_str() {
                "directions" => "directions",
                _ => "places",
            };
            run.ask(
                "mapsExtract",
                json!({ "mode": mode, "maxResults": max_results.clamp(1, 25) }),
                |run, value| with_url(run, value),
            );
        }
        PageAgentOp::WebmailOtpScan => {
            run.ask("webmailOtpScan", json!({}), |run, value| {
                with_url(run, value)
            });
        }
        PageAgentOp::Press { key } => {
            let events = page_agent::key_press(&key)?.events().to_vec();
            run.input("Input.dispatchKeyEvent", events, |run, taken| {
                if taken || run.moved_on() {
                    run.done(json!({ "via": "keyboard" }));
                } else {
                    run.fail(untaken("The page did not take the key."));
                }
            });
        }
        PageAgentOp::Select {
            target,
            value,
            label,
        } => {
            if value.is_none() && label.is_none() {
                return Err(untaken("Say which choice, by its value or its label."));
            }
            let target = page_agent::target(&target)?;
            run.ask(
                "select",
                json!({ "target": target, "value": value, "label": label }),
                |run, value| run.done(value),
            );
        }
        PageAgentOp::Scroll {
            target,
            direction,
            amount,
        } => {
            let target = target.as_ref().map(page_agent::target).transpose()?;
            let direction = match direction {
                AgentScroll::Up => "up",
                AgentScroll::Down => "down",
                AgentScroll::Left => "left",
                AgentScroll::Right => "right",
            };
            run.ask(
                "scroll",
                json!({ "target": target, "direction": direction, "amount": amount.min(100_000) }),
                |run, value| run.value(value),
            );
        }
        PageAgentOp::Evaluate { expression } => evaluate(run, &expression),
        PageAgentOp::Console { limit } => console(run, limit),
        PageAgentOp::Screenshot { target } => screenshot(run, target.as_ref())?,
        PageAgentOp::Media { action } => media(run, action),
        PageAgentOp::SavePdf { folder } => paper::save(run, folder),
        PageAgentOp::Drag { from, to } => drag::drag(run, &from, &to)?,
        PageAgentOp::SetFiles {
            target,
            paths,
            site,
        } => set_files(run, &target, &paths, &site)?,
        // Answered before, by `first`.
        PageAgentOp::Dialog { .. } => return Err(PageAgentFailure::NoDialog),
        PageAgentOp::Network { action } => record::network(run, action)?,
    }
    Ok(())
}

/// Takes the next free number for a ref out of an answer to a script that was
/// given those from `first` on.
fn numbered(first: u32, value: &mut Value) {
    let next = value.as_object_mut().and_then(|value| value.remove("next"));
    if let Some(next) = next.and_then(|next| u32::try_from(next.as_u64()?).ok()) {
        return_refs(first, next);
    }
}

/// Waits here until the page rests, for the timers of a page off screen are
/// held back, and then says what changed in it.
fn settle(run: &Rc<Run>, since: Instant, max_chars: usize) {
    run.ask("rest", json!({}), move |run, told| {
        let held = if run.on_screen() {
            Duration::ZERO
        } else {
            HELD_BACK
        };
        let waited = since.elapsed().saturating_sub(held);
        let calm = match told.get("rested").and_then(Value::as_u64) {
            Some(rested) => rested >= CALM,
            None => waited >= STIRS,
        };
        if !calm && waited < RESTLESS {
            return run.later(GLANCE, move |run| settle(run, since, max_chars));
        }
        let first = reserve_refs();
        let wanted = json!({ "first": first, "maxChars": max_chars });
        run.ask("changes", wanted, move |run, mut value| {
            numbered(first, &mut value);
            run.value(value);
        });
    });
}

// ---- Sound and video ----

fn media(run: &Rc<Run>, action: AgentMedia) {
    let (name, volume) = match action {
        AgentMedia::Status => ("status", 0),
        AgentMedia::Play => ("play", 0),
        AgentMedia::Pause => ("pause", 0),
        AgentMedia::Mute => ("mute", 0),
        AgentMedia::Unmute => ("unmute", 0),
        AgentMedia::Volume(volume) => ("volume", volume.min(100)),
    };
    let wanted = json!({ "action": name, "volume": volume });
    run.ask("control", wanted, move |run, _| {
        let read = |run: &Rc<Run>| {
            run.ask("played", json!({}), |run, mut value| {
                let mut muted = BOOL::default();
                // SAFETY: the live view's core, on its own thread.
                let known = run
                    .core
                    .cast::<ICoreWebView2_8>()
                    .and_then(|core| unsafe { core.IsMuted(&mut muted) });
                value["tab_muted"] = (known.is_ok() && muted.as_bool()).into();
                run.value(value);
            });
        };
        if action == AgentMedia::Status {
            read(run);
        } else {
            run.later(HEEDED, read);
        }
    });
}

// ---- Files ----

/// Gives the field its files as the browser's own dialog would. The person
/// was asked about one site, and the page may have gone on since.
fn set_files(
    run: &Rc<Run>,
    target: &AgentTarget,
    paths: &[std::path::PathBuf],
    site: &str,
) -> Result<(), PageAgentFailure> {
    let files = json!(page_agent::given_files(paths)?);
    let here = (run.standing)()?;
    let here = url::Url::parse(&here).map_err(|_| PageAgentFailure::Blocked)?;
    if here.host_str() != Some(site) {
        return Err(PageAgentFailure::Navigated);
    }
    let field = json!({ "target": page_agent::target(target)?, "count": paths.len() });
    run.ask("fileField", field, move |run, _| {
        held_field(run, move |run, object| {
            let Some(object) = object else {
                return run.fail(untaken("That field cannot be given files."));
            };
            let give = json!({ "files": files, "objectId": object });
            run.send("DOM.setFileInputFiles", give, |run, given| {
                let _ = call(
                    &run.core,
                    "Runtime.releaseObjectGroup",
                    json!({ "objectGroup": SCRIPT_OBJECTS }),
                    |_| {},
                );
                if given.is_none() {
                    return run.fail(untaken("The page did not take the files."));
                }
                // The page may send them off, and itself elsewhere, at once.
                act(run, "filesNow", json!({}), |run, told| {
                    let count = told.as_ref().and_then(|told| told.get("files")).cloned();
                    run.done(json!({ "files": count }));
                });
            });
        });
    });
    Ok(())
}

/// The browser's own handle on the field the script found.
fn held_field(run: &Rc<Run>, then: impl FnOnce(&Rc<Run>, Option<String>) + 'static) {
    run.send("Page.getFrameTree", json!({}), move |run, tree| {
        let frame = tree
            .as_ref()
            .and_then(|tree| tree.pointer("/frameTree/frame/id"))
            .and_then(Value::as_str);
        let Some(frame) = frame.filter(|_| run.still()) else {
            return then(run, None);
        };
        let world = json!({ "frameId": frame, "worldName": WORLD });
        run.send("Page.createIsolatedWorld", world, move |run, world| {
            let context = world
                .as_ref()
                .and_then(|world| world.get("executionContextId"));
            let Some(context) = context.filter(|_| run.still()) else {
                return then(run, None);
            };
            let script = json!({
                "expression": page_agent::tool(NEXT_REF.get(), "fileHeld", &json!({})),
                "contextId": context, "returnByValue": false, "userGesture": false,
                "objectGroup": SCRIPT_OBJECTS,
            });
            run.send("Runtime.evaluate", script, move |run, held| {
                let object = held
                    .as_ref()
                    .and_then(|held| held.pointer("/result/objectId"))
                    .and_then(Value::as_str);
                if run.still() {
                    then(run, object.map(ToOwned::to_owned));
                }
            });
        });
    });
}

fn untaken(say: &str) -> PageAgentFailure {
    PageAgentFailure::Script(say.into())
}

fn with_url(run: &Rc<Run>, mut value: Value) {
    match (run.standing)() {
        Ok(url) => {
            value["url"] = url.into();
            run.value(value);
        }
        Err(failure) => run.fail(failure),
    }
}

// ---- The pointer ----

#[derive(Clone, Copy)]
struct Press {
    button: AgentButton,
    double: bool,
}

/// Moves to `target`, and presses it when there is a `press`.
fn point(
    run: &Rc<Run>,
    target: &AgentTarget,
    press: Option<Press>,
) -> Result<(), PageAgentFailure> {
    let target = page_agent::target(target)?;
    let aim = json!({ "target": target, "hover": press.is_none() });
    run.ask("aim", aim, move |run, aimed| {
        let number = |key: &str| aimed.get(key).and_then(Value::as_f64);
        let (Some(x), Some(y)) = (number("x"), number("y")) else {
            return run.fail(PageAgentFailure::Unavailable);
        };
        let is = |key: &str| aimed.get(key) == Some(&Value::Bool(true));
        // Out of sight a click can still be told to the element. Hovering
        // cannot, nor can a click in a list that is shut.
        if is("out") {
            return if press.is_none() || is("shut") {
                out_of_view(run)
            } else {
                point_by_script(run, press)
            };
        }
        // Where a page is drawn enlarged by a pinch, its points are not the
        // pointer's. A right click would open the browser's own menu, over
        // whatever the person is doing.
        let by_script =
            is("pinched") || press.is_some_and(|press| press.button == AgentButton::Right);
        if by_script || !run.on_screen() {
            return point_by_script(run, press);
        }
        let moved = json!({ "type": "mouseMoved", "x": x, "y": y, "button": "none" });
        run.send("Input.dispatchMouseEvent", moved, move |run, taken| {
            if !run.still() {
                return;
            }
            let Some(press) = press else {
                return match taken {
                    Some(_) => run.value(json!({ "via": "pointer" })),
                    None => run.fail(untaken("The page did not take the pointer.")),
                };
            };
            run.ask("still", json!({}), move |run, now| {
                let gone = now.get("out") == Some(&Value::Bool(true));
                if gone || !run.on_screen() {
                    return point_by_script(run, Some(press));
                }
                run.input(
                    "Input.dispatchMouseEvent",
                    press_events(press, x, y),
                    |run, taken| {
                        if taken || run.moved_on() {
                            run.done(json!({ "via": "pointer" }));
                        } else {
                            run.fail(untaken("The page did not take the click."));
                        }
                    },
                );
            });
        });
    });
    Ok(())
}

/// Refuses an act on the element last aimed at, naming what would bring it
/// into sight.
fn out_of_view(run: &Rc<Run>) {
    let first = reserve_refs();
    run.ask("beside", json!({ "first": first }), move |run, found| {
        let number = |key: &str| u32::try_from(found.get(key)?.as_u64()?).ok();
        if let Some(next) = number("next") {
            return_refs(first, next);
        }
        let link = found.get("link").and_then(Value::as_str);
        run.fail(PageAgentFailure::OutOfView {
            next: number("control").map(|control| format!("e{control}")),
            link: link.and_then(page_agent::told_url),
        });
    });
}

fn press_events(press: Press, x: f64, y: f64) -> Vec<Value> {
    let (button, held) = match press.button {
        AgentButton::Left => ("left", 1),
        AgentButton::Right => ("right", 2),
        AgentButton::Middle => ("middle", 4),
    };
    (1..=if press.double { 2 } else { 1 })
        .flat_map(|count| {
            [("mousePressed", held), ("mouseReleased", 0)].map(|(kind, buttons)| {
                json!({
                    "type": kind, "x": x, "y": y, "button": button, "buttons": buttons,
                    "clickCount": count,
                })
            })
        })
        .collect()
}

fn point_by_script(run: &Rc<Run>, press: Option<Press>) {
    let button = match press.map(|press| press.button) {
        None | Some(AgentButton::Left) => 0,
        Some(AgentButton::Middle) => 1,
        Some(AgentButton::Right) => 2,
    };
    let gesture = json!({
        "button": button, "hover": press.is_none(),
        "double": press.is_some_and(|press| press.double),
    });
    // A click may leave the page before it can say so.
    act(run, "gesture", gesture, |run, _| {
        run.done(json!({ "via": "script" }));
    });
}

/// Asks a tool that may send the page elsewhere: that it did is no failure,
/// and `then` hears no answer.
fn act(
    run: &Rc<Run>,
    tool: &str,
    arguments: Value,
    then: impl FnOnce(&Rc<Run>, Option<Value>) + 'static,
) {
    if !run.still() {
        return;
    }
    let after = run.clone();
    let started = Rc::new(Cell::new(false));
    let passed = started.clone();
    let current = run.current();
    evaluate_isolated(
        &run.core,
        IsolatedScript {
            world: WORLD,
            source: page_agent::tool(NEXT_REF.get(), tool, &arguments),
            gesture: false,
        },
        Rc::new(move || {
            let still = current();
            passed.set(still);
            still
        }),
        move |value| {
            if !after.open() {
                return;
            }
            if value.is_none() && started.get() && after.moved_on() {
                return then(&after, None);
            }
            match page_agent::told(value) {
                Ok(value) => then(&after, Some(value)),
                Err(failure) if after.still() => after.fail(failure),
                Err(_) => {}
            }
        },
    );
}

// ---- Writing ----

fn write(
    run: &Rc<Run>,
    target: &AgentTarget,
    text: String,
    clear: bool,
    submit: bool,
) -> Result<(), PageAgentFailure> {
    page_agent::writable(&text)?;
    let field = json!({ "target": page_agent::target(target)?, "clear": clear });
    run.ask("openField", field, move |run, opened| {
        let written = json!({ "text": text });
        let insert = opened.get("insert") == Some(&Value::Bool(true));
        if !insert || text.is_empty() || !run.on_screen() {
            return write_by_script(run, written, submit);
        }
        run.send("Input.insertText", written.clone(), move |run, _| {
            // A field can send its form by itself once it is full.
            if run.moved_on() {
                return wrote(run, "keyboard", None, false);
            }
            run.ask("took", written.clone(), move |run, taken| {
                // What the page was once given is not written again: an editor
                // can empty the field it is typed into.
                let told = |key: &str| taken.get(key) == Some(&Value::Bool(true));
                if told("took") || told("heard") {
                    wrote(run, "keyboard", Some(taken), submit);
                } else {
                    write_by_script(run, written, submit);
                }
            });
        });
    });
    Ok(())
}

fn write_rich(
    run: &Rc<Run>,
    target: &AgentTarget,
    text: String,
    clear_first: bool,
    press_enter: bool,
) -> Result<(), PageAgentFailure> {
    page_agent::writable(&text)?;
    let field = json!({ "target": page_agent::target(target)?, "clear": clear_first });
    run.ask("openField", field, move |run, opened| {
        let written = json!({ "text": text });
        let insert = opened.get("insert") == Some(&Value::Bool(true));
        let editable = opened.get("rich") == Some(&Value::Bool(true));
        if !insert || !run.on_screen() {
            return write_by_script(run, written, press_enter);
        }
        let finish_insert = move |run: &Rc<Run>| {
            if text.is_empty() {
                return run.ask("took", written.clone(), move |run, taken| {
                    wrote(run, "keyboard", Some(taken), press_enter);
                });
            }
            run.send("Input.insertText", written.clone(), move |run, _| {
                if run.moved_on() {
                    return wrote(run, "keyboard", None, false);
                }
                run.ask("took", written.clone(), move |run, taken| {
                    let told = |key: &str| taken.get(key) == Some(&Value::Bool(true));
                    if told("took") || told("heard") {
                        wrote(run, "keyboard", Some(taken), press_enter);
                    } else {
                        write_by_script(run, written, press_enter);
                    }
                });
            });
        };
        if clear_first && editable {
            match page_agent::key_press("Backspace") {
                Ok(bs) => {
                    run.input(
                        "Input.dispatchKeyEvent",
                        bs.events().to_vec(),
                        move |run, _| {
                            if run.still() {
                                finish_insert(run);
                            }
                        },
                    );
                }
                Err(_) => finish_insert(run),
            }
        } else {
            finish_insert(run);
        }
    });
    Ok(())
}

fn write_by_script(run: &Rc<Run>, written: Value, submit: bool) {
    act(run, "put", written, move |run, taken| {
        wrote(run, "script", taken, submit);
    });
}

fn wrote(run: &Rc<Run>, via: &'static str, taken: Option<Value>, submit: bool) {
    let fact = |key: &str, unknown: bool| {
        taken
            .as_ref()
            .and_then(|taken| taken.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(unknown)
    };
    let took = fact("took", true);
    let told = json!({ "via": via, "took": took, "exact": fact("exact", false) });
    let say = move |run: &Rc<Run>, submitted: bool| {
        let mut told = told;
        told["submitted"] = submitted.into();
        run.done(told);
    };
    // What did not go in, or did not stay, is not sent off.
    if !submit || !fact("stayed", took) || run.moved_on() {
        return say(run, false);
    }
    act(run, "submit", json!({}), move |run, asked| {
        let by_key = asked.is_some_and(|asked| asked.get("key") == Some(&Value::Bool(true)));
        if !by_key {
            return say(run, true);
        }
        match page_agent::key_press("Enter") {
            Ok(enter) => run.input(
                "Input.dispatchKeyEvent",
                enter.events().to_vec(),
                move |run, taken| {
                    let submitted = taken || run.moved_on();
                    say(run, submitted);
                },
            ),
            Err(failure) => run.fail(failure),
        }
    });
}

// ---- The agent's own script ----

const SCRIPT_OBJECTS: &str = "zephium-browser-mcp";
/// The longest answer to a script that is looked at, in UTF-16 units. A value
/// that may be given is at most six times as long once written as JSON.
const MAX_SCRIPT_ANSWER: usize = page_agent::MAX_VALUE_BYTES * 6 + 64 * 1024;

/// What the page answered to a script of the agent's.
enum ScriptAnswer {
    Told(Value),
    Refused,
    TooLarge,
}

type ScriptDone = Box<dyn FnOnce(ScriptAnswer)>;

/// Looks at an answer where WebView2 keeps it. A script can answer with
/// hundreds of megabytes, and copying and reading those would hold up the
/// whole interface.
#[windows_core::implement(ICoreWebView2CallDevToolsProtocolMethodCompletedHandler)]
struct ScriptHandler(RefCell<Option<ScriptDone>>);

impl ICoreWebView2CallDevToolsProtocolMethodCompletedHandler_Impl for ScriptHandler_Impl {
    fn Invoke(&self, status: HRESULT, response: &PCWSTR) -> windows::core::Result<()> {
        let _scope = super::CompletionScope::enter();
        let done = self
            .0
            .try_borrow_mut()
            .ok()
            .and_then(|mut done| done.take());
        if let Some(done) = done {
            done(if status.is_ok() {
                script_answer(response)
            } else {
                ScriptAnswer::Refused
            });
        }
        Ok(())
    }
}

fn script_answer(response: &PCWSTR) -> ScriptAnswer {
    if response.is_null() {
        return ScriptAnswer::Refused;
    }
    let start = response.as_ptr();
    // SAFETY: WebView2 owns a NUL-terminated string for the length of the
    // callback; the scan stops at its end or at the limit.
    let length = (0..=MAX_SCRIPT_ANSWER).find(|at| unsafe { start.add(*at).read() } == 0);
    let Some(length) = length else {
        return ScriptAnswer::TooLarge;
    };
    // SAFETY: the scan has read these units.
    let units = unsafe { std::slice::from_raw_parts(start, length) };
    serde_json::from_str(&String::from_utf16_lossy(units))
        .map_or(ScriptAnswer::Refused, ScriptAnswer::Told)
}

/// Asks `method` of the page for the agent's script. `then` hears the answer
/// only while the page is still the one asked.
fn ask_script(
    run: &Rc<Run>,
    method: &str,
    parameters: Value,
    then: impl FnOnce(&Rc<Run>, Option<Value>) + 'static,
) {
    let asked = run.clone();
    let done: ScriptDone = Box::new(move |answer| {
        // What a script answered on a page left since is not told.
        if !asked.still() {
            return;
        }
        match answer {
            ScriptAnswer::Told(response) => then(&asked, Some(response)),
            ScriptAnswer::Refused => then(&asked, None),
            ScriptAnswer::TooLarge => asked.fail(page_agent::too_large()),
        }
    });
    let handler: ICoreWebView2CallDevToolsProtocolMethodCompletedHandler =
        ScriptHandler(RefCell::new(Some(done))).into();
    // SAFETY: a live view's core on its own thread; the strings outlive the
    // call. A refused request drops the handler, and with it `done`.
    let sent = unsafe {
        run.core.CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(parameters.to_string()),
            &handler,
        )
    };
    if sent.is_err() {
        run.fail(PageAgentFailure::Unavailable);
    }
}

fn evaluate(run: &Rc<Run>, expression: &str) {
    let started = Instant::now();
    // Written as at the console: `await` on its own, and names used again.
    let parameters = json!({
        "expression": expression, "returnByValue": false, "awaitPromise": true,
        "userGesture": false, "includeCommandLineAPI": false, "replMode": true,
        "timeout": HELD_MS, "objectGroup": SCRIPT_OBJECTS,
    });
    ask_script(run, "Runtime.evaluate", parameters, move |run, response| {
        let Some(response) = response else {
            return run.fail(if started.elapsed() >= Duration::from_millis(HELD_MS) {
                PageAgentFailure::TimedOut
            } else {
                untaken("The script did not run.")
            });
        };
        let object = response
            .pointer("/result/objectId")
            .filter(|_| response.get("exceptionDetails").is_none());
        let Some(object) = object else {
            return told_value(run, &response);
        };
        // The console's way leaves a promise as it is. Handed on once more,
        // it is waited for, and an object comes as its value.
        let whole = json!({
            "functionDeclaration": "function(){return this}", "objectId": object,
            "returnByValue": true, "awaitPromise": true, "userGesture": false,
        });
        ask_script(
            run,
            "Runtime.callFunctionOn",
            whole,
            |run, response| match response {
                Some(response) => told_value(run, &response),
                None => run.fail(untaken(
                    "The script's answer cannot be given as JSON. Return plain values.",
                )),
            },
        );
        let _ = call(
            &run.core,
            "Runtime.releaseObjectGroup",
            json!({ "objectGroup": SCRIPT_OBJECTS }),
            |_| {},
        );
    });
}

fn told_value(run: &Rc<Run>, response: &Value) {
    match page_agent::evaluated(response) {
        Ok(value) => run.value(value),
        Err(failure) => run.fail(failure),
    }
}

// ---- The console ----

/// Reads what the page's console kept. Turning the domains on replays it, so
/// nothing has to listen while no one asks.
fn console(run: &Rc<Run>, limit: usize) {
    let run = run.clone();
    let core = run.core.clone();
    Session::open(&core, move |session| {
        if !run.still() {
            return;
        }
        let read = Rc::new(RefCell::new(ConsoleRead::new(limit)));
        let session = session.filter(|session| {
            CONSOLE_EVENTS.into_iter().all(|event| {
                let read = read.clone();
                session.hear(event, move |body| {
                    if let Ok(mut read) = read.try_borrow_mut() {
                        read.note(event, body);
                    }
                })
            })
        });
        let Some(session) = session else {
            return run.fail(PageAgentFailure::Unavailable);
        };
        let last = session.clone();
        session.call("Runtime.enable", json!({}), move |enabled| {
            if !run.still() {
                return;
            }
            if enabled.is_none() {
                return run.fail(PageAgentFailure::Unavailable);
            }
            let held = last.clone();
            last.call("Log.enable", json!({}), move |_| {
                if run.still() {
                    run.value(read.replace(ConsoleRead::new(limit)).into_value());
                }
                drop(held);
            });
        });
    });
}

// ---- The picture ----

fn screenshot(run: &Rc<Run>, target: Option<&AgentTarget>) -> Result<(), PageAgentFailure> {
    let target = target.map(page_agent::target).transpose()?;
    if !run.on_screen() {
        return Err(PageAgentFailure::NotShown);
    }
    let Some(target) = target else {
        photograph(run, None);
        return Ok(());
    };
    run.ask(
        "frame",
        json!({ "target": target }),
        |run, framed| match Part::told(&framed) {
            Some(part) => photograph(run, Some(part)),
            None => run.fail(PageAgentFailure::Unavailable),
        },
    );
    Ok(())
}

/// Pictures what is on screen and keeps `part` of it. The picture is cut
/// afterwards: having the renderer cut it would move the page the person is
/// looking at for a moment.
fn photograph(run: &Rc<Run>, part: Option<Part>) {
    if !run.on_screen() {
        return run.fail(PageAgentFailure::NotShown);
    }
    // The picture never holds the fade of a tab being switched to, but the
    // page stands still for it.
    super::tab_fade::settle(run.container);
    let whole = json!({ "format": "png", "fromSurface": true, "captureBeyondViewport": false });
    run.send("Page.captureScreenshot", whole, move |run, shot| {
        if !run.still() {
            return;
        }
        let data = match shot.and_then(|mut shot| shot.get_mut("data").map(Value::take)) {
            Some(Value::String(data)) if data.len() as f64 <= MAX_SHOT_BYTES * 1.5 => data,
            _ => return run.fail(PageAgentFailure::NotShown),
        };
        let Some(answer) = run.close() else {
            return;
        };
        // Scaling a large page takes longer than the interface can wait. A
        // thread that cannot start, or stops, drops the answer, which is then
        // given as unavailable.
        let _ = std::thread::Builder::new()
            .name("page-agent-picture".into())
            .spawn(move || {
                let png = base64::engine::general_purpose::STANDARD.decode(data);
                let picture = png.ok().and_then(|png| page_agent::picture(png, part));
                answer.give(picture.ok_or(PageAgentFailure::Unavailable));
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_is_two_whole_presses_counted_up() {
        let press = Press {
            button: AgentButton::Left,
            double: true,
        };
        let told: Vec<_> = press_events(press, 3.0, 4.0)
            .iter()
            .map(|event| {
                (
                    event["type"].as_str().unwrap().to_owned(),
                    event["clickCount"].as_u64().unwrap(),
                    event["buttons"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                ("mousePressed".to_owned(), 1, 1),
                ("mouseReleased".to_owned(), 1, 0),
                ("mousePressed".to_owned(), 2, 1),
                ("mouseReleased".to_owned(), 2, 0),
            ]
        );
    }

    #[test]
    fn an_answer_too_long_to_give_is_never_read_whole() {
        let told = json!({ "result": { "value": "satu \u{1f33f}" } });
        let text = HSTRING::from(told.to_string());
        assert!(
            matches!(script_answer(&PCWSTR(text.as_ptr())), ScriptAnswer::Told(value) if value == told)
        );
        let long = HSTRING::from(format!("\"{}\"", "x".repeat(MAX_SCRIPT_ANSWER)));
        assert!(matches!(
            script_answer(&PCWSTR(long.as_ptr())),
            ScriptAnswer::TooLarge
        ));
        let broken = HSTRING::from("{");
        for none in [PCWSTR::null(), PCWSTR(broken.as_ptr())] {
            assert!(matches!(script_answer(&none), ScriptAnswer::Refused));
        }
        // The longest value that may be given, at its longest as JSON.
        let most = "\u{1}".repeat(page_agent::MAX_VALUE_BYTES / 6 - 1);
        let most = HSTRING::from(json!({ "result": { "value": most } }).to_string());
        assert!(matches!(
            script_answer(&PCWSTR(most.as_ptr())),
            ScriptAnswer::Told(_)
        ));
    }

    #[test]
    fn no_two_pages_ever_give_out_the_same_ref() {
        NEXT_REF.set(1);
        // One after the other, the numbers go on where they stopped.
        let one = reserve_refs();
        return_refs(one, 14);
        let other = reserve_refs();
        assert_eq!((one, other), (1, 14));
        // Asked at once, each has numbers of its own, whoever answers first.
        let third = reserve_refs();
        assert_eq!(third, 14 + MAX_REFS);
        return_refs(other, 20);
        assert!(reserve_refs() >= third + MAX_REFS);
        // An answer that makes no sense gives nothing back.
        let last = reserve_refs();
        for next in [0, last - 1, last + MAX_REFS + 1] {
            return_refs(last, next);
            assert_eq!(NEXT_REF.get(), last + MAX_REFS);
        }
        NEXT_REF.set(u32::MAX);
        assert_eq!(reserve_refs(), u32::MAX);
        NEXT_REF.set(1);
    }
}
