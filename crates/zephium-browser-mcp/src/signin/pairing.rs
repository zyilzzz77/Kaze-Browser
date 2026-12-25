//! One app signing in by address. The person opens a window for it in
//! Zephium, Zephium shows a code, and the person types that code on the
//! app's sign-in page. So nothing gets in that the person did not start, and
//! no page can finish it alone.
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use subtle::ConstantTimeEq;
use tokio::sync::Notify;
use tokio::time::Instant;
use url::Url;

use super::client::host_and_port;
use crate::audit::{unix_ms, whole_ms};
use crate::{locked, token};

const OPEN_FOR: Duration = Duration::from_secs(5 * 60);
const ASKING_FOR: Duration = Duration::from_secs(2 * 60);
const CODE_FOR: Duration = Duration::from_secs(60);
/// Longer than the browser may take to keep the grant.
const KEEPING_FOR: Duration = Duration::from_secs(10);
/// How long the way it ended can be seen.
const END_FOR: Duration = Duration::from_secs(5 * 60);
const TRIES: u8 = 5;
const CODES: u32 = 1_000_000;

/// An app signing in by address, for the settings page and the notice.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Pairing {
    /// When this step ends by itself, in Unix milliseconds.
    pub until_ms: u64,
    pub step: PairingStep,
}

#[derive(Clone, Eq, PartialEq)]
pub enum PairingStep {
    /// For an app to open its page, or, after the right code, to fetch its
    /// token.
    Waiting,
    Asking {
        /// The app's own claim, cleaned for display.
        name: String,
        /// Where it waits for the answer, such as `127.0.0.1:51004`.
        returns_to: String,
        /// Six digits. For the person's eyes only.
        code: String,
        tries_left: u8,
    },
    Ended(PairingEnd),
}

/// Without the code.
impl fmt::Debug for PairingStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Waiting => f.write_str("Waiting"),
            Self::Asking {
                name,
                returns_to,
                tries_left,
                ..
            } => f
                .debug_struct("Asking")
                .field("name", name)
                .field("returns_to", returns_to)
                .field("tries_left", tries_left)
                .finish_non_exhaustive(),
            Self::Ended(end) => f.debug_tuple("Ended").field(end).finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairingEnd {
    Connected,
    /// Two apps asked at once, and nobody can tell which one is the right one.
    TwoApps,
    TooManyTries,
    TimedOut,
    /// The app did not finish, or its grant could not be kept.
    NotKept,
}

/// A sign-in that passed every check on its form.
#[derive(Clone)]
pub(super) struct Request {
    pub(super) name: String,
    pub(super) client_id: String,
    /// As the app wrote it, since it has to repeat it.
    pub(super) redirect_uri: String,
    pub(super) redirect: Url,
    pub(super) challenge: String,
    pub(super) state: Option<String>,
    pub(super) resource: Option<String>,
}

/// What the page shows.
pub(super) struct Shown {
    /// Known only to the page.
    pub(super) flow: String,
    pub(super) name: String,
    pub(super) returns_to: String,
    /// After a wrong code.
    pub(super) tries_left: Option<u8>,
}

pub(super) enum Begun {
    Page(Shown),
    /// The person did not ask for this.
    NotOpen,
    Ended(PairingEnd),
}

pub(super) enum Guessed {
    /// Go back to the app with this authorization code.
    Right {
        code: String,
        request: Request,
    },
    Wrong(Shown),
    Ended(PairingEnd),
    /// The page is out of date.
    NoFlow,
}

/// An app that came for its token with the right authorization code.
pub(super) struct Taken {
    pub(super) request: Request,
    serial: u64,
}

/// Made when the window opens, so that nothing can fail later.
struct Secrets {
    flow: String,
    code: String,
}

struct Flow {
    query: String,
    secrets: Secrets,
    request: Request,
    tries_left: u8,
}

impl Flow {
    fn shown(&self, tries_left: Option<u8>) -> Shown {
        Shown {
            flow: self.secrets.flow.clone(),
            name: self.request.name.clone(),
            returns_to: host_and_port(&self.request.redirect),
            tries_left,
        }
    }
}

#[derive(Default)]
enum Step {
    #[default]
    Closed,
    Waiting(Secrets),
    Asking(Flow),
    /// The right code was typed, and the app has an authorization code.
    Issued {
        code: String,
        request: Request,
    },
    /// The app came for its token, which is being kept.
    Keeping,
    Ended(PairingEnd),
}

#[derive(Default)]
struct Table {
    step: Step,
    /// Counts the windows, so that a late answer never ends a newer one.
    serial: u64,
    until: Option<Instant>,
    until_ms: u64,
}

impl Table {
    fn enter(&mut self, step: Step, lasts: Duration) {
        self.step = step;
        self.until = Some(Instant::now() + lasts);
        self.until_ms = unix_ms().saturating_add(whole_ms(lasts.as_millis()));
    }

    fn close(&mut self) {
        self.step = Step::Closed;
        self.until = None;
    }

    fn end(&mut self, end: PairingEnd) {
        self.enter(Step::Ended(end), END_FOR);
    }

    /// Leaves a step whose time is up.
    fn settle(&mut self) {
        if self.until.is_none_or(|until| Instant::now() < until) {
            return;
        }
        match self.step {
            Step::Waiting(_) | Step::Asking(_) | Step::Issued { .. } => {
                self.end(PairingEnd::TimedOut);
            }
            Step::Keeping => self.end(PairingEnd::NotKept),
            Step::Closed | Step::Ended(_) => self.close(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Pairings {
    table: Mutex<Table>,
    /// The time a step ends has changed.
    moved: Notify,
}

impl Pairings {
    /// Runs one change under the lock, on what is still valid.
    fn change<T>(&self, change: impl FnOnce(&mut Table) -> T) -> T {
        let result = {
            let mut table = locked(&self.table);
            table.settle();
            change(&mut table)
        };
        self.moved.notify_one();
        result
    }

    pub(crate) fn open(&self) -> bool {
        let secrets = token::random_text()
            .zip(new_code())
            .map(|(flow, code)| Secrets { flow, code });
        self.change(|table| {
            table.serial = table.serial.wrapping_add(1);
            table.close();
            let Some(secrets) = secrets else {
                return false;
            };
            table.enter(Step::Waiting(secrets), OPEN_FOR);
            true
        })
    }

    pub(crate) fn close(&self) {
        self.change(|table| {
            table.serial = table.serial.wrapping_add(1);
            table.close();
        });
    }

    pub(crate) fn view(&self) -> Option<Pairing> {
        let mut table = locked(&self.table);
        table.settle();
        let step = match &table.step {
            Step::Closed => return None,
            Step::Waiting(_) | Step::Issued { .. } | Step::Keeping => PairingStep::Waiting,
            Step::Asking(flow) => PairingStep::Asking {
                name: flow.request.name.clone(),
                returns_to: host_and_port(&flow.request.redirect),
                code: flow.secrets.code.clone(),
                tries_left: flow.tries_left,
            },
            Step::Ended(end) => PairingStep::Ended(*end),
        };
        Some(Pairing {
            until_ms: table.until_ms,
            step,
        })
    }

    /// An app opened its sign-in page. The same request again, as after a
    /// reload, finds its page as it was.
    pub(super) fn begin(&self, query: &str, request: Request) -> Begun {
        self.change(|table| match std::mem::take(&mut table.step) {
            Step::Waiting(secrets) => {
                let flow = Flow {
                    query: query.to_owned(),
                    secrets,
                    request,
                    tries_left: TRIES,
                };
                let shown = flow.shown(None);
                table.enter(Step::Asking(flow), ASKING_FOR);
                Begun::Page(shown)
            }
            Step::Asking(flow) if flow.query == query => {
                let shown = flow.shown(None);
                table.step = Step::Asking(flow);
                Begun::Page(shown)
            }
            Step::Asking(_) => {
                table.end(PairingEnd::TwoApps);
                Begun::Ended(PairingEnd::TwoApps)
            }
            other => {
                table.step = other;
                Begun::NotOpen
            }
        })
    }

    /// The person typed a code on the page. The try counts before anything
    /// is compared, so guesses sent side by side gain nothing.
    pub(super) fn guess(&self, flow_id: &str, typed: &str) -> Guessed {
        let issued = token::random_text();
        self.change(|table| match std::mem::take(&mut table.step) {
            Step::Asking(mut flow) if same(&flow.secrets.flow, flow_id) => {
                flow.tries_left = flow.tries_left.saturating_sub(1);
                if same(&flow.secrets.code, typed) {
                    let Some(code) = issued else {
                        table.end(PairingEnd::NotKept);
                        return Guessed::Ended(PairingEnd::NotKept);
                    };
                    let request = flow.request;
                    table.enter(
                        Step::Issued {
                            code: code.clone(),
                            request: request.clone(),
                        },
                        CODE_FOR,
                    );
                    return Guessed::Right { code, request };
                }
                if flow.tries_left == 0 {
                    table.end(PairingEnd::TooManyTries);
                    return Guessed::Ended(PairingEnd::TooManyTries);
                }
                let shown = flow.shown(Some(flow.tries_left));
                table.step = Step::Asking(flow);
                Guessed::Wrong(shown)
            }
            Step::Ended(end) => {
                table.step = Step::Ended(end);
                Guessed::Ended(end)
            }
            other => {
                table.step = other;
                Guessed::NoFlow
            }
        })
    }

    /// An app came with an authorization code. The right one is used up by
    /// this, whatever else is wrong with the request.
    pub(super) fn take(&self, code: &str) -> Option<Taken> {
        self.change(|table| match std::mem::take(&mut table.step) {
            Step::Issued {
                code: issued,
                request,
            } if same(&issued, code) => {
                table.enter(Step::Keeping, KEEPING_FOR);
                Some(Taken {
                    request,
                    serial: table.serial,
                })
            }
            other => {
                table.step = other;
                None
            }
        })
    }

    /// Whether the person still wants the app that was let in.
    pub(super) fn finish(&self, taken: &Taken, end: PairingEnd) -> bool {
        self.change(|table| {
            let current = table.serial == taken.serial && matches!(table.step, Step::Keeping);
            if current {
                table.end(end);
            }
            current
        })
    }

    /// Returns each time a step ran out of time.
    pub(super) async fn lapse(&self) {
        loop {
            let moved = self.moved.notified();
            let until = locked(&self.table).until;
            let Some(until) = until else {
                moved.await;
                continue;
            };
            tokio::select! {
                () = moved => {}
                () = tokio::time::sleep_until(until) => {
                    locked(&self.table).settle();
                    return;
                }
            }
        }
    }
}

/// In constant time.
fn same(ours: &str, theirs: &str) -> bool {
    ours.as_bytes().ct_eq(theirs.as_bytes()).into()
}

/// Six digits, each code as likely as the next.
fn new_code() -> Option<String> {
    // Numbers above the last whole million are drawn again. That is one draw in
    // four thousand, so eight in a row means the source is broken.
    let fair = u32::MAX - u32::MAX % CODES;
    (0..8)
        .map_while(|_| token::random().map(u32::from_ne_bytes))
        .find(|number| *number < fair)
        .map(|number| format!("{:06}", number % CODES))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str) -> Request {
        let home = "http://localhost:51004/callback";
        Request {
            name: name.into(),
            client_id: "id".into(),
            redirect_uri: home.into(),
            redirect: Url::parse(home).unwrap(),
            challenge: "c".into(),
            state: None,
            resource: None,
        }
    }

    fn step(pairings: &Pairings) -> Option<PairingStep> {
        pairings.view().map(|pairing| pairing.step)
    }

    fn shown(begun: Begun) -> Shown {
        match begun {
            Begun::Page(shown) => shown,
            _ => panic!("no page"),
        }
    }

    fn code(pairings: &Pairings) -> String {
        match step(pairings) {
            Some(PairingStep::Asking { code, .. }) => code,
            other => panic!("{other:?}"),
        }
    }

    fn issued(pairings: &Pairings) -> String {
        assert!(pairings.open());
        let page = shown(pairings.begin("q", request("a")));
        match pairings.guess(&page.flow, &code(pairings)) {
            Guessed::Right { code, .. } => code,
            _ => panic!("the code was right"),
        }
    }

    const fn ended(end: PairingEnd) -> Option<PairingStep> {
        Some(PairingStep::Ended(end))
    }

    #[test]
    fn a_code_has_six_digits() {
        for _ in 0..1_000 {
            let code = new_code().unwrap();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        }
    }

    #[test]
    fn debug_output_hides_the_code() {
        let pairings = Pairings::default();
        pairings.open();
        shown(pairings.begin("q", request("a")));
        let text = format!("{:?}", pairings.view());
        assert!(text.contains("tries_left: 5") && !text.contains(&code(&pairings)));
    }

    #[tokio::test(start_paused = true)]
    async fn every_step_runs_out_of_time() {
        let pairings = Pairings::default();
        assert_eq!(step(&pairings), None);
        let seconds = Duration::from_secs;
        pairings.open();
        tokio::time::advance(OPEN_FOR - seconds(1)).await;
        shown(pairings.begin("q", request("a")));
        // From here on the app has two minutes, not the second left over.
        tokio::time::advance(ASKING_FOR - seconds(1)).await;
        assert!(matches!(step(&pairings), Some(PairingStep::Asking { .. })));
        tokio::time::advance(seconds(1)).await;
        assert_eq!(step(&pairings), ended(PairingEnd::TimedOut));
        tokio::time::advance(END_FOR).await;
        assert_eq!(step(&pairings), None);

        let code = issued(&pairings);
        assert_eq!(step(&pairings), Some(PairingStep::Waiting));
        tokio::time::advance(CODE_FOR).await;
        assert!(pairings.take(&code).is_none());
        assert_eq!(step(&pairings), ended(PairingEnd::TimedOut));

        let code = issued(&pairings);
        assert!(pairings.take(&code).is_some());
        tokio::time::advance(KEEPING_FOR).await;
        assert_eq!(step(&pairings), ended(PairingEnd::NotKept));
    }

    #[tokio::test(start_paused = true)]
    async fn the_browser_hears_about_a_lapse() {
        let pairings = Pairings::default();
        let began = Instant::now();
        let opening = async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            pairings.open();
        };
        tokio::join!(pairings.lapse(), opening);
        assert_eq!(began.elapsed(), OPEN_FOR + Duration::from_secs(5));
        assert_eq!(step(&pairings), ended(PairingEnd::TimedOut));
    }

    #[test]
    fn a_late_answer_does_not_end_a_newer_window() {
        let pairings = Pairings::default();
        let code = issued(&pairings);
        let taken = pairings.take(&code).unwrap();
        // The person cancelled while the grant was being kept.
        pairings.close();
        assert!(!pairings.finish(&taken, PairingEnd::Connected));
        assert_eq!(step(&pairings), None);
        let code = issued(&pairings);
        let newer = pairings.take(&code).unwrap();
        assert!(!pairings.finish(&taken, PairingEnd::Connected));
        assert!(pairings.finish(&newer, PairingEnd::Connected));
        assert_eq!(step(&pairings), ended(PairingEnd::Connected));
    }

    #[test]
    fn a_page_without_the_flow_id_uses_up_no_try() {
        let pairings = Pairings::default();
        pairings.open();
        shown(pairings.begin("q", request("a")));
        let right = code(&pairings);
        assert!(matches!(pairings.guess("other", &right), Guessed::NoFlow));
        let Some(PairingStep::Asking { tries_left, .. }) = step(&pairings) else {
            panic!("still asking");
        };
        assert_eq!(tries_left, TRIES);
    }

    #[test]
    fn another_app_after_the_right_code_changes_nothing() {
        let pairings = Pairings::default();
        let code = issued(&pairings);
        assert!(matches!(
            pairings.begin("other", request("b")),
            Begun::NotOpen
        ));
        assert!(pairings.take("wrong").is_none());
        assert!(pairings.take(&code).is_some());
    }
}
