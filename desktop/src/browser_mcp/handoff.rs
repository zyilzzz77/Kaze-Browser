//! What agents ask the person to do themselves, such as signing in. The ask
//! waits in the main window; the call that made it may give up sooner, as
//! most agents do within a minute, and the same ask then joins it again.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{watch, Notify};
use tokio::time::{timeout_at, Instant};
use zephium_core::ids::ItemId;

use zephium_browser_mcp::PageTarget;

use super::commands::{BrowserMcpAsk, BrowserMcpAskKind, BrowserMcpFile};
use super::say::plain;
use super::upload::ChosenFile;

/// Asks shown at once.
const MAX_OPEN: usize = 2;
/// Asks remembered, answered ones that nobody came back for included.
const MAX_KEPT: usize = 8;
/// How long an ask outlives the call that made it.
pub(super) const LINGER: Duration = Duration::from_secs(5 * 60);
const MAX_MESSAGE_CHARS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Done,
    Declined,
    /// Nobody answered in time; the ask stays.
    Waiting,
    /// The server stopped or the person disconnected the agents.
    Withdrawn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refused {
    /// Another agent asks for something in this tab.
    TabTaken,
    TooMany,
    /// The person is letting an app sign in and must not mix the two up.
    Pairing,
}

/// Files to give to a site, and the field they are for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Upload {
    pub files: Vec<ChosenFile>,
    pub target: PageTarget,
}

/// Who asks for what, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wanted {
    pub kind: BrowserMcpAskKind,
    /// The grant the agent came in with. The ask goes when that does.
    pub app: String,
    pub session: String,
    pub client: String,
    pub tab: Option<ItemId>,
    pub site: Option<String>,
    pub message: String,
    pub reason: Option<String>,
    /// What the person is asked to allow, instead of a `message`.
    pub upload: Option<Upload>,
    pub card_brand: Option<String>,
    pub card_last4: Option<String>,
    pub card_label: Option<String>,
    pub fill_cvv: bool,
    pub sender_filter: Option<String>,
    /// Strict single-use asks (e.g. payment card blind-fill) are never rejoined
    /// or cached across separate tool calls.
    pub single_use: bool,
}

impl Wanted {
    /// Whether an answer to `self` answers `other` too, in the same tab. Leave
    /// to upload holds for the very same files, field and site.
    fn is_same(&self, other: &Self) -> bool {
        if self.single_use || other.single_use {
            return false;
        }
        self.kind == other.kind
            && self.session == other.session
            && self.message == other.message
            && self.reason == other.reason
            && self.upload == other.upload
            && (self.upload.is_none() || self.site == other.site)
    }
}

struct Ask {
    id: u64,
    wanted: Wanted,
    answer: watch::Sender<Option<bool>>,
    /// Calls that wait for it now.
    waiting: usize,
    /// When it goes, once no call waits.
    until: Option<Instant>,
}

impl Ask {
    fn open(&self) -> bool {
        self.answer.borrow().is_none()
    }
}

#[derive(Default)]
struct Table {
    asks: Vec<Ask>,
    next: u64,
}

impl Table {
    fn prune(&mut self, now: Instant) -> bool {
        let before = self.asks.len();
        self.asks
            .retain(|ask| ask.waiting > 0 || ask.until.is_none_or(|until| until > now));
        self.asks.len() != before
    }
}

#[derive(Clone)]
pub(super) struct Asks {
    table: Arc<Mutex<Table>>,
    changed: Arc<Notify>,
}

impl Asks {
    pub(super) fn new(changed: Arc<Notify>) -> Self {
        Self {
            table: Arc::default(),
            changed,
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Asks the person, or joins the same ask made before. While an app signs
    /// in, `pairing`, nothing new is asked.
    pub(super) fn ask(&self, wanted: Wanted, pairing: bool) -> Result<Waiting, Refused> {
        let wanted = Wanted {
            client: plain(&wanted.client, 40),
            message: plain(&wanted.message, MAX_MESSAGE_CHARS),
            ..wanted
        };
        let mut table = self.table();
        table.prune(Instant::now());
        let place = table
            .asks
            .iter()
            .position(|ask| ask.wanted.tab == wanted.tab);
        if let Some(place) = place {
            let ask = &mut table.asks[place];
            let same_agent = ask.wanted.session == wanted.session;
            if ask.wanted.is_same(&wanted) {
                ask.waiting += 1;
                ask.until = None;
                return Ok(self.waiting(ask, false));
            }
            if ask.open() && (!same_agent || ask.waiting > 0) {
                return Err(Refused::TabTaken);
            }
            if pairing {
                return Err(Refused::Pairing);
            }
            // Its agent now wants something else, or nobody came back for
            // the answer.
            table.asks.remove(place);
        }
        if pairing {
            return Err(Refused::Pairing);
        }
        if table.asks.iter().filter(|ask| ask.open()).count() >= MAX_OPEN {
            return Err(Refused::TooMany);
        }
        if table.asks.len() >= MAX_KEPT {
            if let Some(oldest) = table.asks.iter().position(|ask| !ask.open()) {
                table.asks.remove(oldest);
            }
        }
        table.next = table.next.wrapping_add(1);
        let ask = Ask {
            id: table.next,
            wanted,
            answer: watch::Sender::new(None),
            waiting: 1,
            until: None,
        };
        let waiting = self.waiting(&ask, true);
        table.asks.push(ask);
        drop(table);
        self.changed.notify_one();
        Ok(waiting)
    }

    fn waiting(&self, ask: &Ask, new: bool) -> Waiting {
        Waiting {
            asks: self.clone(),
            id: ask.id,
            answer: ask.answer.subscribe(),
            new,
            settled: false,
        }
    }

    /// The person's answer. False when the ask is gone or already answered.
    pub(super) fn answer(&self, id: &str, done: bool) -> bool {
        let mut table = self.table();
        table.prune(Instant::now());
        let answered = table
            .asks
            .iter()
            .find(|ask| ask.id.to_string() == id && ask.open())
            .map(|ask| ask.answer.send_replace(Some(done)))
            .is_some();
        drop(table);
        if answered {
            self.changed.notify_one();
        }
        answered
    }

    /// Forgets every ask; calls that wait for one end.
    pub(super) fn clear(&self) {
        let cleared = std::mem::take(&mut self.table().asks);
        if !cleared.is_empty() {
            self.changed.notify_one();
        }
    }

    /// Forgets the asks of one app, which may no longer be here.
    pub(super) fn forget(&self, app: &str) {
        let mut table = self.table();
        let before = table.asks.len();
        table.asks.retain(|ask| ask.wanted.app != app);
        let gone = table.asks.len() != before;
        drop(table);
        if gone {
            self.changed.notify_one();
        }
    }

    /// Returns the tab associated with an open ask, if any.
    pub(super) fn tab_of(&self, id: &str) -> Option<ItemId> {
        let mut table = self.table();
        table.prune(Instant::now());
        table
            .asks
            .iter()
            .find(|ask| ask.id.to_string() == id && ask.open())
            .and_then(|ask| ask.wanted.tab)
    }

    /// Those the person has not answered, oldest first.
    pub(super) fn views(&self) -> Vec<BrowserMcpAsk> {
        let mut table = self.table();
        table.prune(Instant::now());
        table
            .asks
            .iter()
            .filter(|ask| ask.open())
            .map(|ask| BrowserMcpAsk {
                id: ask.id.to_string(),
                kind: ask.wanted.kind,
                client: ask.wanted.client.clone(),
                site: ask.wanted.site.clone(),
                message: ask.wanted.message.clone(),
                reason: ask.wanted.reason.clone(),
                has_tab: ask.wanted.tab.is_some(),
                files: ask.wanted.upload.iter().flat_map(shown_files).collect(),
                card_brand: ask.wanted.card_brand.clone(),
                card_last4: ask.wanted.card_last4.clone(),
                card_label: ask.wanted.card_label.clone(),
                fill_cvv: ask.wanted.fill_cvv,
                sender_filter: ask.wanted.sender_filter.clone(),
            })
            .collect()
    }

    fn remove(&self, id: u64) {
        let mut table = self.table();
        table.asks.retain(|ask| ask.id != id);
        drop(table);
        self.changed.notify_one();
    }
}

/// The names as they are, but without signs that hide or reorder their ends.
fn shown_files(upload: &Upload) -> impl Iterator<Item = BrowserMcpFile> + '_ {
    upload.files.iter().map(|file| BrowserMcpFile {
        name: plain(&file.name(), 260),
        folder: plain(&file.folder(), 1_100),
        size_bytes: file.size_bytes(),
    })
}

/// One call waiting for an answer. Dropped before it settled, the agent hung
/// up or cancelled, and the ask goes unless another call waits for it.
pub(super) struct Waiting {
    asks: Asks,
    id: u64,
    answer: watch::Receiver<Option<bool>>,
    new: bool,
    settled: bool,
}

impl Waiting {
    /// Whether this call made the ask, rather than joining one.
    pub(super) fn is_new(&self) -> bool {
        self.new
    }

    /// Waits without lingering on timeout: removes the ask immediately when
    /// the deadline expires (used by `browser_pause_for_human` and single-use
    /// consent cards).
    pub(super) async fn until_strict(mut self, deadline: Instant) -> Reply {
        let heard = timeout_at(deadline, self.answer.wait_for(Option::is_some)).await;
        let reply = match heard.map(|answer| answer.map(|answer| *answer)) {
            Ok(Ok(Some(true))) => Reply::Done,
            Ok(Ok(Some(false))) => Reply::Declined,
            Ok(Ok(None) | Err(_)) => Reply::Withdrawn,
            Err(_) => Reply::Waiting,
        };
        self.settled = true;
        self.asks.remove(self.id);
        reply
    }

    pub(super) async fn until(mut self, deadline: Instant) -> Reply {
        let heard = timeout_at(deadline, self.answer.wait_for(Option::is_some)).await;
        let reply = match heard.map(|answer| answer.map(|answer| *answer)) {
            Ok(Ok(Some(true))) => Reply::Done,
            Ok(Ok(Some(false))) => Reply::Declined,
            Ok(Ok(None) | Err(_)) => Reply::Withdrawn,
            Err(_) => Reply::Waiting,
        };
        self.settled = true;
        match reply {
            // Told once: the next ask of the same words is a new one.
            Reply::Done | Reply::Declined => self.asks.remove(self.id),
            Reply::Waiting => self.linger(),
            Reply::Withdrawn => {}
        }
        reply
    }

    fn linger(&self) {
        let until = Instant::now() + LINGER;
        let mut table = self.asks.table();
        let Some(ask) = table.asks.iter_mut().find(|ask| ask.id == self.id) else {
            return;
        };
        ask.waiting = ask.waiting.saturating_sub(1);
        if ask.waiting > 0 {
            return;
        }
        ask.until = Some(until);
        drop(table);
        let asks = self.asks.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(until).await;
            let gone = asks.table().prune(Instant::now());
            if gone {
                asks.changed.notify_one();
            }
        });
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        let mut table = self.asks.table();
        let Some(place) = table.asks.iter().position(|ask| ask.id == self.id) else {
            return;
        };
        let ask = &mut table.asks[place];
        ask.waiting = ask.waiting.saturating_sub(1);
        if ask.waiting == 0 {
            table.asks.remove(place);
            drop(table);
            self.asks.changed.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks() -> Asks {
        Asks::new(Arc::new(Notify::new()))
    }

    fn wanted(session: &str, tab: ItemId, message: &str) -> Wanted {
        Wanted {
            kind: BrowserMcpAskKind::UserAction,
            app: format!("app-{session}"),
            session: session.into(),
            client: "claude-code".into(),
            tab: Some(tab),
            site: Some("github.com".into()),
            message: message.into(),
            reason: None,
            upload: None,
            card_brand: None,
            card_last4: None,
            card_label: None,
            fill_cvv: false,
            sender_filter: None,
            single_use: false,
        }
    }

    fn soon(seconds: u64) -> Instant {
        Instant::now() + Duration::from_secs(seconds)
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_reaches_the_call_that_waits() {
        for (done, reply) in [(true, Reply::Done), (false, Reply::Declined)] {
            let asks = asks();
            let waiting = asks
                .ask(wanted("a", ItemId::generate(), "Sign in"), false)
                .unwrap();
            let shown = asks.views();
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].site.as_deref(), Some("github.com"));
            let call = tokio::spawn(waiting.until(soon(45)));
            assert!(!asks.answer("nonsense", done));
            assert!(asks.answer(&shown[0].id, done));
            assert!(!asks.answer(&shown[0].id, !done), "answered once");
            assert_eq!(call.await.unwrap(), reply);
            assert!(asks.views().is_empty());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_same_ask_joins_after_a_timeout_and_finds_the_answer() {
        let asks = asks();
        let tab = ItemId::generate();
        let first = asks.ask(wanted("a", tab, "Sign in"), false).unwrap();
        assert_eq!(first.until(soon(45)).await, Reply::Waiting);
        let id = asks.views()[0].id.clone();
        // Joined while it is open, it is the same notice.
        let again = asks.ask(wanted("a", tab, "Sign in"), false).unwrap();
        assert!(!again.is_new());
        assert_eq!(asks.views()[0].id, id);
        assert_eq!(again.until(soon(45)).await, Reply::Waiting);
        // Answered between two calls, the next one hears it at once.
        assert!(asks.answer(&id, true));
        assert!(asks.views().is_empty());
        let last = asks.ask(wanted("a", tab, "Sign in"), false).unwrap();
        let began = Instant::now();
        assert_eq!(last.until(soon(45)).await, Reply::Done);
        assert_eq!(began.elapsed(), Duration::ZERO);
        // And only once: the same words now ask anew.
        let fresh = asks.ask(wanted("a", tab, "Sign in"), false).unwrap();
        assert_ne!(asks.views()[0].id, id);
        drop(fresh);
        assert!(asks.views().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_ask_nobody_returns_for_expires() {
        let asks = asks();
        let waiting = asks
            .ask(wanted("a", ItemId::generate(), "Sign in"), false)
            .unwrap();
        assert_eq!(waiting.until(soon(1)).await, Reply::Waiting);
        tokio::time::sleep(LINGER - Duration::from_secs(1)).await;
        assert_eq!(asks.views().len(), 1);
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(asks.table().asks.is_empty(), "removed without being asked");
    }

    #[tokio::test(start_paused = true)]
    async fn one_for_a_tab_and_two_in_all() {
        let asks = asks();
        let (one, two, three) = (ItemId::generate(), ItemId::generate(), ItemId::generate());
        let _first = asks.ask(wanted("a", one, "Sign in"), false).unwrap();
        let taken = asks.ask(wanted("b", one, "Sign in"), false).err();
        assert_eq!(taken, Some(Refused::TabTaken));
        let busy = asks.ask(wanted("a", one, "Something else"), false).err();
        assert_eq!(busy, Some(Refused::TabTaken));
        let second = asks.ask(wanted("a", two, "Sign in"), false).unwrap();
        let many = asks.ask(wanted("a", three, "Sign in"), false).err();
        assert_eq!(many, Some(Refused::TooMany));
        // A cancelled call takes its notice with it and makes room.
        drop(second);
        let third = asks.ask(wanted("a", three, "Sign in"), false).unwrap();
        // Its agent may change its mind once nobody waits for the old words.
        assert_eq!(third.until(soon(1)).await, Reply::Waiting);
        let _other = asks
            .ask(wanted("a", three, "Enter the code"), false)
            .unwrap();
        let shown: Vec<_> = asks.views().into_iter().map(|ask| ask.message).collect();
        assert_eq!(shown, ["Sign in", "Enter the code"]);
    }

    #[tokio::test(start_paused = true)]
    async fn answers_nobody_fetches_stay_few() {
        let asks = asks();
        for _ in 0..MAX_KEPT * 2 {
            let waiting = asks
                .ask(wanted("a", ItemId::generate(), "Sign in"), false)
                .unwrap();
            assert_eq!(waiting.until(Instant::now()).await, Reply::Waiting);
            assert!(asks.answer(&asks.views()[0].id, true));
        }
        assert_eq!(asks.table().asks.len(), MAX_KEPT);
    }

    #[tokio::test(start_paused = true)]
    async fn clearing_ends_the_calls_that_wait() {
        let asks = asks();
        let waiting = asks
            .ask(wanted("a", ItemId::generate(), "Sign in"), false)
            .unwrap();
        let call = tokio::spawn(waiting.until(soon(45)));
        tokio::task::yield_now().await;
        asks.clear();
        assert_eq!(call.await.unwrap(), Reply::Withdrawn);
        assert!(asks.views().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn an_app_takes_its_asks_with_it_and_no_others() {
        let asks = asks();
        let ask = |session: &str| {
            let waiting = asks.ask(wanted(session, ItemId::generate(), "Sign in"), false);
            tokio::spawn(waiting.unwrap().until(soon(45)))
        };
        let (gone, stays) = (ask("a"), ask("b"));
        asks.forget("app-a");
        assert_eq!(gone.await.unwrap(), Reply::Withdrawn);
        let shown = asks.views();
        assert_eq!(shown.len(), 1);
        assert!(asks.answer(&shown[0].id, true));
        assert_eq!(stays.await.unwrap(), Reply::Done);
    }

    #[tokio::test(start_paused = true)]
    async fn while_an_app_signs_in_nothing_new_is_asked() {
        let asks = asks();
        let tab = ItemId::generate();
        let open = asks.ask(wanted("a", tab, "Sign in"), false).unwrap();
        assert_eq!(open.until(soon(1)).await, Reply::Waiting);
        for (tab, message) in [(ItemId::generate(), "Sign in"), (tab, "Something else")] {
            let refused = asks.ask(wanted("a", tab, message), true).err();
            assert_eq!(refused, Some(Refused::Pairing));
        }
        // The one that is there already can still be waited for.
        assert!(!asks
            .ask(wanted("a", tab, "Sign in"), true)
            .unwrap()
            .is_new());
    }

    #[tokio::test(start_paused = true)]
    async fn leave_to_upload_holds_for_the_same_files_field_and_site_alone() {
        let tab = ItemId::generate();
        let upload = |path: &str, field: &str, site: &str| Wanted {
            site: Some(site.into()),
            upload: Some(Upload {
                files: vec![ChosenFile::test(path)],
                target: PageTarget::Ref(field.into()),
            }),
            ..wanted("a", tab, "")
        };
        let allowed = upload("C:\\work\\cv\u{202e}fdp.exe", "e1", "jobs.example");
        for (next, joins) in [
            (allowed.clone(), true),
            (upload("C:\\work\\keys.txt", "e1", "jobs.example"), false),
            (
                Wanted {
                    site: Some("evil.example".into()),
                    ..allowed.clone()
                },
                false,
            ),
            (
                upload("C:\\work\\cv\u{202e}fdp.exe", "e2", "jobs.example"),
                false,
            ),
            (wanted("a", tab, ""), false),
        ] {
            let asks = asks();
            let first = asks.ask(allowed.clone(), false).unwrap();
            assert_eq!(first.until(soon(1)).await, Reply::Waiting);
            let shown = asks.views().remove(0);
            assert_eq!(shown.files[0].name, "cvfdp.exe");
            assert!(shown.message.is_empty());
            assert!(asks.answer(&shown.id, true));
            let again = asks.ask(next, false).unwrap();
            let reply = again.until(soon(1)).await;
            assert_eq!(reply == Reply::Done, joins);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_agents_words_are_one_plain_line() {
        let asks = asks();
        let mut wanted = wanted("a", ItemId::generate(), "Sign\u{202e} in\r\n\tnow");
        wanted.message.push_str(&"x".repeat(1_000));
        let _waiting = asks.ask(wanted, false).unwrap();
        let message = asks.views()[0].message.clone();
        assert!(message.starts_with("Sign in now"));
        assert_eq!(message.chars().count(), MAX_MESSAGE_CHARS);
    }
}
