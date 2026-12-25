//! Dragging with the browser's own pointer events. Where the page lets one of
//! its parts be dragged as such, Windows would take the person's real pointer
//! for it; the browser hands the drag over instead, and it is finished here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use serde_json::{json, Value};

use super::session::Session;
use super::{act, out_of_view, untaken, Run};
use crate::page_agent::{self, AgentTarget, PageAgentFailure};
use crate::platform::imp::schedule_browser_timeout;

/// How long after the first moves a drag of the browser's shows.
const SHOWS: Duration = Duration::from_millis(120);
const STEPS: u32 = 8;

type Point = (f64, f64);

/// The button while it is down: whatever becomes of the request, it comes up.
struct Held {
    session: Rc<Session>,
    at: Cell<Point>,
    down: Cell<bool>,
    parcel: RefCell<Option<Value>>,
}

impl Held {
    fn pointer(&self, kind: &str, at: Point, then: impl FnOnce(bool) + 'static) {
        self.at.set(at);
        let held = u8::from(kind != "mouseReleased");
        let event = json!({
            "type": kind, "x": at.0, "y": at.1, "button": "left", "buttons": held, "clickCount": 1,
        });
        self.session
            .call("Input.dispatchMouseEvent", event, move |done| {
                then(done.is_some());
            });
    }

    fn release(&self, then: impl FnOnce(bool) + 'static) {
        self.down.set(false);
        self.pointer("mouseReleased", self.at.get(), then);
    }

    fn parcel(&self, kind: &str, at: Point, data: &Value, then: impl FnOnce(bool) + 'static) {
        let event = json!({ "type": kind, "x": at.0, "y": at.1, "data": data });
        self.session
            .call("Input.dispatchDragEvent", event, move |done| {
                then(done.is_some());
            });
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if self.down.get() {
            self.release(|_| {});
        }
    }
}

pub(super) fn drag(
    run: &Rc<Run>,
    from: &AgentTarget,
    to: &AgentTarget,
) -> Result<(), PageAgentFailure> {
    let ends = json!({ "from": page_agent::target(from)?, "to": page_agent::target(to)? });
    run.ask("pair", ends, |run, found| {
        let is = |key: &str| found.get(key) == Some(&Value::Bool(true));
        if is("out") {
            return out_of_view(run);
        }
        let point = |key: &str| {
            let end = found.get(key)?;
            Some((end.get("x")?.as_f64()?, end.get("y")?.as_f64()?))
        };
        match (point("from"), point("to")) {
            (Some(from), Some(to)) if !is("script") && run.on_screen() => by_pointer(run, from, to),
            _ => by_script(run),
        }
    });
    Ok(())
}

fn by_script(run: &Rc<Run>) {
    act(run, "carry", json!({}), |run, told| {
        let dropped = told.as_ref().and_then(|told| told.get("dropped"));
        if dropped == Some(&Value::Bool(false)) {
            return run.fail(untaken("The page does not take a drop there."));
        }
        run.done(json!({ "via": "script" }));
    });
}

fn by_pointer(run: &Rc<Run>, from: Point, to: Point) {
    let run = run.clone();
    let core = run.core.clone();
    Session::open(&core, move |session| {
        if !run.still() {
            return;
        }
        let Some(session) = session else {
            return by_script(&run);
        };
        let held = Rc::new(Held {
            session: session.clone(),
            at: Cell::new(from),
            down: Cell::new(false),
            parcel: RefCell::default(),
        });
        let taken = Rc::downgrade(&held);
        let heard = session.hear("Input.dragIntercepted", move |event| {
            if let Some(held) = taken.upgrade() {
                held.parcel.replace(event.get("data").cloned());
            }
        });
        let ready = move |on: Option<Value>| {
            if !run.still() {
                return;
            }
            // Without this Windows' own drag could begin.
            if on.is_none() || !heard || !run.on_screen() {
                return by_script(&run);
            }
            press(&run, held, from, to);
        };
        session.call("Input.setInterceptDrags", json!({ "enabled": true }), ready);
    });
}

fn press(run: &Rc<Run>, held: Rc<Held>, from: Point, to: Point) {
    held.session.call(
        "Input.dispatchMouseEvent",
        json!({ "type": "mouseMoved", "x": from.0, "y": from.1, "button": "none" }),
        |_| {},
    );
    held.down.set(true);
    held.pointer("mousePressed", from, |_| {});
    // A few steps away a page or the browser takes it for a drag.
    let far = (to.0 - from.0).hypot(to.1 - from.1).max(1.0);
    let near = |step: f64| {
        let share = (step / far).min(1.0);
        (
            from.0 + (to.0 - from.0) * share,
            from.1 + (to.1 - from.1) * share,
        )
    };
    held.pointer("mouseMoved", near(4.0), |_| {});
    let run = run.clone();
    let next = held.clone();
    held.pointer("mouseMoved", near(12.0), move |_| {
        // The page starts the drag at its own pace, and says so afterwards.
        let slot = Rc::new(RefCell::new(Some((run, next))));
        let later = slot.clone();
        let go = move || {
            let own = later.try_borrow_mut().ok().and_then(|mut own| own.take());
            if let Some((run, held)) = own.filter(|(run, _)| run.still()) {
                carry(&run, held, from, to);
            }
        };
        match schedule_browser_timeout(SHOWS, go.clone()) {
            // Only the guard that would cancel it is let go here.
            Some(timer) => std::mem::forget(timer),
            None => go(),
        }
    });
}

fn carry(run: &Rc<Run>, held: Rc<Held>, from: Point, to: Point) {
    let run = run.clone();
    let said = |run: &Rc<Run>, done: bool| {
        if done || run.moved_on() {
            run.done(json!({ "via": "pointer" }));
        } else {
            run.fail(untaken("The page did not take the drag."));
        }
    };
    let parcel = held.parcel.borrow().clone();
    let Some(parcel) = parcel else {
        for step in 1..=STEPS {
            let share = f64::from(step) / f64::from(STEPS);
            let at = (
                from.0 + (to.0 - from.0) * share,
                from.1 + (to.1 - from.1) * share,
            );
            held.pointer("mouseMoved", at, |_| {});
        }
        let last = held.clone();
        return held.release(move |done| {
            drop(last);
            said(&run, done);
        });
    };
    held.at.set(to);
    held.parcel("dragEnter", to, &parcel, |_| {});
    held.parcel("dragOver", to, &parcel, |_| {});
    let last = held.clone();
    held.parcel("drop", to, &parcel, move |dropped| {
        let own = last.clone();
        last.release(move |_| {
            drop(own);
            said(&run, dropped);
        });
    });
}
