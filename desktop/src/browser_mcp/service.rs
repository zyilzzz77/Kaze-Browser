//! Keeps the server as the person wants it, and the list of who may use it.
//! One task does all the starting, stopping and writing, one thing after
//! another; whatever is wished for meanwhile, only the last wish counts.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch, Notify};
use tokio::time::{interval_at, Instant, MissedTickBehavior};
use zephium_browser_mcp::{BrowserTools, Grant, PairingStep, Server, StartError, Token, MANUAL};

use super::commands::{BrowserMcpProblem as Problem, BrowserMcpState as State};
use super::connection::{AppRecord, ConnectionFile, NotAdded, Record, Trouble};
use super::handoff::Asks;

/// How often it is written down who was here, and forgotten who was not.
const TIDY_EVERY: Duration = Duration::from_secs(60 * 60);
const MAX_WAITING_EDITS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wish {
    /// Nothing was asked for yet.
    None,
    On(u16),
    Off,
    /// Zephium closes. The file keeps saying what the person chose.
    Closing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Condition {
    pub(super) state: State,
    pub(super) problem: Option<Problem>,
}

impl Condition {
    fn plain(state: State) -> Self {
        Self {
            state,
            problem: None,
        }
    }

    fn failed(problem: Problem) -> Self {
        Self {
            state: State::Failed,
            problem: Some(problem),
        }
    }
}

/// A change to who may use the server.
enum Edit {
    NewManualToken,
    /// Connects an app of this computer, by id and name.
    Add(&'static str, &'static str),
    Remove(String),
    /// An app that signed in by address, during the sitting of this number.
    Keep(Grant, u64),
    /// Writes down whether an agent may start Zephium.
    AutoStart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NotEdited {
    TooMany,
    Failed,
}

impl From<NotAdded> for NotEdited {
    fn from(not_added: NotAdded) -> Self {
        match not_added {
            NotAdded::TooMany => Self::TooMany,
            NotAdded::Failed => Self::Failed,
        }
    }
}

/// Whether there was something to do. Given only once the change is on disk
/// and the server follows it.
type Edited = Result<bool, NotEdited>;

struct Job {
    edit: Edit,
    done: oneshot::Sender<Edited>,
}

struct Running {
    server: Server,
    /// The port that was asked for.
    wanted: u16,
}

/// The person letting apps sign in by address.
#[derive(Default)]
struct Sitting {
    /// Counts what the person did, so that an app that was let in before a
    /// cancel, and finishes after it, is not kept.
    serial: u64,
    /// The app kept in this sitting. It may not have its token yet.
    kept: Option<String>,
}

struct Inner {
    file: ConnectionFile,
    asks: Asks,
    changed: Arc<Notify>,
    condition: Mutex<Condition>,
    running: Mutex<Option<Running>>,
    /// The token for apps set up by hand, once it was read.
    token: Mutex<Option<Token>>,
    /// The connected apps, once they were read.
    apps: Mutex<Option<Vec<AppRecord>>>,
    /// When each app was last here, in Unix seconds, finer than in the file.
    used: Mutex<HashMap<String, u64>>,
    /// Apps that were shut out, but are still in the file because it could
    /// not be written.
    out: Mutex<HashSet<String>>,
    auto_start: AtomicBool,
    sitting: Mutex<Sitting>,
    /// Told the port while the server has one, and 0 when it stopped.
    own_port: fn(u16),
}

/// The handle every other part holds.
#[derive(Clone)]
pub(super) struct Supervisor {
    inner: Arc<Inner>,
    wishes: watch::Sender<Wish>,
    jobs: mpsc::Sender<Job>,
}

/// The one task behind a [`Supervisor`], not running yet.
pub(super) struct Task {
    inner: Arc<Inner>,
    wishes: watch::Receiver<Wish>,
    jobs: mpsc::Receiver<Job>,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// File work and sealing wait for the disk, which no async task may.
async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Trouble> + Send + 'static,
) -> Result<T, Trouble> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or(Err(Trouble::Failed))
}

fn note(reason: &str) {
    crate::write_diagnostic(format_args!("browser mcp: {reason}"));
}

pub(super) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

impl Supervisor {
    /// The returned task has to be [run](Task::run) before anything happens.
    pub(super) fn new(
        file: ConnectionFile,
        asks: Asks,
        changed: Arc<Notify>,
        auto_start: bool,
        own_port: fn(u16),
    ) -> (Self, Task) {
        let inner = Arc::new(Inner {
            file,
            asks,
            changed,
            condition: Mutex::new(Condition::plain(State::Off)),
            running: Mutex::new(None),
            token: Mutex::new(None),
            apps: Mutex::new(None),
            used: Mutex::default(),
            out: Mutex::default(),
            auto_start: AtomicBool::new(auto_start),
            sitting: Mutex::default(),
            own_port,
        });
        let (wishes, wished) = watch::channel(Wish::None);
        let (jobs, waiting) = mpsc::channel(MAX_WAITING_EDITS);
        let task = Task {
            inner: inner.clone(),
            wishes: wished,
            jobs: waiting,
        };
        (
            Self {
                inner,
                wishes,
                jobs,
            },
            task,
        )
    }

    /// Asked for again, a server that failed tries once more.
    pub(super) fn wish(&self, wish: Wish) {
        self.wishes.send_if_modified(|last| {
            if *last == Wish::Closing {
                return false;
            }
            *last = wish;
            true
        });
    }

    pub(super) fn condition(&self) -> Condition {
        *held(&self.inner.condition)
    }

    /// Reads the running server, if there is one. `look` must not wait.
    pub(super) fn with_server<T>(&self, look: impl FnOnce(&Server) -> T) -> Option<T> {
        held(&self.inner.running)
            .as_ref()
            .map(|running| look(&running.server))
    }

    /// The token for apps set up by hand: the one in use, or the one kept
    /// while the server is off.
    pub(super) async fn token(&self) -> Option<Token> {
        let known = held(&self.inner.token).clone();
        if known.is_some() {
            return known;
        }
        let file = self.inner.file.clone();
        on_disk(move || file.read()?.manual()).await.ok()
    }

    /// The connected apps, with the time each was last here.
    pub(super) async fn apps(&self) -> Vec<AppRecord> {
        let known = held(&self.inner.apps).clone();
        let mut apps = match known {
            Some(apps) => apps,
            None => {
                let file = self.inner.file.clone();
                on_disk(move || Ok(file.read()?.apps))
                    .await
                    .unwrap_or_default()
            }
        };
        self.inner.note_use();
        let used = held(&self.inner.used);
        for app in &mut apps {
            app.last_used = app.last_used.max(used.get(&app.id).copied());
        }
        apps
    }

    async fn edit(&self, edit: Edit) -> Edited {
        let (done, edited) = oneshot::channel();
        let job = Job { edit, done };
        if self.jobs.send(job).await.is_err() {
            return Err(NotEdited::Failed);
        }
        edited.await.unwrap_or(Err(NotEdited::Failed))
    }

    /// Signs out every app that was set up by hand. False when there was
    /// never a token, or the new one could not be kept.
    pub(super) async fn renew(&self) -> bool {
        self.edit(Edit::NewManualToken).await == Ok(true)
    }

    /// Lets an app of this computer in. `false` when it could come in before.
    pub(super) async fn add(&self, id: &'static str, name: &'static str) -> Edited {
        self.edit(Edit::Add(id, name)).await
    }

    /// Shuts an app out and ends what it was doing. `false` when it was not
    /// let in.
    pub(super) async fn remove(&self, id: &str) -> Edited {
        self.edit(Edit::Remove(id.to_owned())).await
    }

    /// Keeps an app that signed in by address. It gets its token only if this
    /// is `true`. Dropped before that, the app is not kept.
    pub(super) async fn keep(&self, grant: Grant) -> bool {
        let serial = held(&self.inner.sitting).serial;
        let mut unheard = Unheard {
            supervisor: self.clone(),
            id: Some(grant.id.clone()),
        };
        let kept = self.edit(Edit::Keep(grant, serial)).await == Ok(true);
        unheard.id = None;
        kept
    }

    /// Whether an agent that finds Zephium closed may start it.
    pub(super) async fn set_auto_start(&self, auto_start: bool) {
        self.inner.auto_start.store(auto_start, Ordering::Release);
        // The task reads the switch when it gets there, so of two changes the
        // last one counts in whatever order they arrive.
        if self.edit(Edit::AutoStart).await.is_err() {
            note("the connection file could not be updated");
        }
    }

    /// Whether the person is letting an app sign in just now.
    pub(super) fn is_pairing(&self) -> bool {
        self.with_server(is_pairing).unwrap_or(false)
    }

    /// Lets one app sign in by address for five minutes, or ends that. False
    /// when no server listens.
    pub(super) async fn pair(&self, open: bool) -> bool {
        let done = self.with_server(|server| {
            let unfinished = is_pairing(server);
            let kept = {
                let mut sitting = held(&self.inner.sitting);
                sitting.serial = sitting.serial.wrapping_add(1);
                sitting.kept.take()
            };
            let done = if open {
                server.open_pairing()
            } else {
                server.close_pairing();
                true
            };
            (done, kept.filter(|_| unfinished))
        });
        let Some((done, kept)) = done else {
            return false;
        };
        // It was kept but never got its token, so nobody can use it.
        if let Some(id) = kept {
            let _ = self.remove(&id).await;
        }
        self.inner.changed.notify_one();
        done
    }
}

/// Takes an app off the list again when whoever wanted it kept did not wait
/// for the answer, and so never gave the app its token.
struct Unheard {
    supervisor: Supervisor,
    id: Option<String>,
}

impl Drop for Unheard {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let supervisor = self.supervisor.clone();
        // Behind the request to keep it, in the same queue.
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move { supervisor.remove(&id).await });
        }
    }
}

fn is_pairing(server: &Server) -> bool {
    server
        .pairing()
        .is_some_and(|pairing| !matches!(pairing.step, PairingStep::Ended(_)))
}

impl Task {
    /// Runs until [`Wish::Closing`].
    pub(super) async fn run(self, tools: Arc<dyn BrowserTools>) {
        let Self {
            inner,
            mut wishes,
            mut jobs,
        } = self;
        let mut tidy = interval_at(Instant::now() + TIDY_EVERY, TIDY_EVERY);
        tidy.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let wish = *wishes.borrow_and_update();
            inner.follow(wish, &tools).await;
            if wish == Wish::Closing {
                return;
            }
            loop {
                tokio::select! {
                    changed = wishes.changed() => {
                        if changed.is_err() {
                            inner.stop().await;
                            return;
                        }
                        break;
                    }
                    Some(job) = jobs.recv() => {
                        // A token that could not be read kept the server off;
                        // the round that follows starts it.
                        let again = matches!(job.edit, Edit::NewManualToken);
                        inner.work(job, wish).await;
                        if again {
                            break;
                        }
                    }
                    _ = tidy.tick() => inner.tidy().await,
                }
            }
        }
    }
}

impl Inner {
    fn become_(&self, condition: Condition) {
        let before = std::mem::replace(&mut *held(&self.condition), condition);
        if before != condition {
            self.changed.notify_one();
        }
    }

    async fn stop(&self) {
        self.tidy().await;
        let running = held(&self.running).take();
        // Before the calls end, so that one waiting for the person says why.
        self.asks.clear();
        if let Some(running) = running {
            running.server.stop().await;
            (self.own_port)(0);
        }
    }

    async fn follow(&self, wish: Wish, tools: &Arc<dyn BrowserTools>) {
        match wish {
            Wish::None => {}
            Wish::Closing => {
                // First: the rest of Zephium does not wait for this.
                self.say(|record| record.close(now())).await;
                self.stop().await;
                self.become_(Condition::plain(State::Off));
            }
            Wish::Off => {
                self.stop().await;
                // Tells bridges there is no server to reach.
                self.say(|record| record.turn(false)).await;
                self.become_(Condition::plain(State::Off));
            }
            Wish::On(port) => {
                let listening = held(&self.running)
                    .as_ref()
                    .is_some_and(|running| running.wanted == port);
                if listening {
                    return;
                }
                self.stop().await;
                self.become_(Condition::plain(State::Starting));
                let condition = match self.start(port, tools).await {
                    Ok(()) => Condition::plain(State::Listening),
                    Err(problem) => {
                        note(match problem {
                            Problem::PortInUse => "not started: the port is in use",
                            Problem::TokenUnreadable => "not started: the token is unreadable",
                            Problem::Unavailable => "not started",
                        });
                        Condition::failed(problem)
                    }
                };
                self.become_(condition);
            }
        }
    }

    /// Leaves word for the bridges, if there is a file for them. All else is
    /// kept, even what this account cannot read.
    async fn say(&self, change: impl FnOnce(&mut Record) + Send + 'static) {
        let file = self.file.clone();
        let said = on_disk(move || match file.edit(change) {
            // A bridge can make nothing of either.
            Ok(_) | Err(Trouble::Missing | Trouble::Unreadable) => Ok(()),
            Err(Trouble::Failed) => Err(Trouble::Failed),
        });
        if said.await.is_err() {
            note("the connection file could not be updated");
        }
    }

    async fn start(&self, port: u16, tools: &Arc<dyn BrowserTools>) -> Result<(), Problem> {
        let token = self.read().await?;
        let grants = self.grants(&token);
        let started = Server::start(port, grants, tools.clone()).await;
        let server = match started {
            Ok(server) => server,
            Err(problem) => {
                // Whoever holds the port is not for the bridges to ask. The
                // server stays switched on, as the person has it: a Zephium
                // that starts later may find the port free.
                self.say(move |record| {
                    record.listen(port, true);
                    record.turn(true);
                })
                .await;
                return Err(match problem {
                    StartError::PortInUse => Problem::PortInUse,
                    StartError::Unavailable => Problem::Unavailable,
                });
            }
        };
        let bound = server.port();
        (self.own_port)(bound);
        let file = self.file.clone();
        let auto_start = self.auto_start.load(Ordering::Acquire);
        let saved = on_disk(move || {
            file.edit(|record| {
                record.listen(bound, false);
                record.turn(true);
                record.set_auto_start(auto_start);
            })
        });
        if saved.await.is_err() {
            server.stop().await;
            (self.own_port)(0);
            return Err(Problem::Unavailable);
        }
        *held(&self.running) = Some(Running {
            server,
            wanted: port,
        });
        Ok(())
    }

    /// Reads who may use the server, and makes the first token ever.
    async fn read(&self) -> Result<Token, Problem> {
        let file = self.file.clone();
        let used = held(&self.used).clone();
        let read = on_disk(move || {
            let (record, ()) = file.edit_or_create(|record| {
                record.open();
                record.tidy(&used, now());
            })?;
            Ok((record.manual()?, record.apps))
        });
        let (token, apps) = read.await.map_err(|trouble| match trouble {
            Trouble::Unreadable => Problem::TokenUnreadable,
            Trouble::Missing | Trouble::Failed => Problem::Unavailable,
        })?;
        *held(&self.token) = Some(token.clone());
        *held(&self.apps) = Some(apps);
        Ok(token)
    }

    fn grants(&self, manual: &Token) -> Vec<Grant> {
        let mut apps = held(&self.apps).clone().unwrap_or_default();
        let out = held(&self.out);
        apps.retain(|app| !out.contains(&app.id));
        Record::grants(manual, &apps)
    }

    /// Has the running server let in who is on the list.
    fn allow(&self) {
        let Some(token) = held(&self.token).clone() else {
            return;
        };
        let grants = self.grants(&token);
        if let Some(running) = held(&self.running).as_ref() {
            running.server.allow(grants);
        }
    }

    /// Takes over what was just written.
    fn learn(&self, record: Record) {
        *held(&self.apps) = Some(record.apps);
        self.allow();
        self.changed.notify_one();
    }

    async fn work(&self, job: Job, wish: Wish) {
        let Job { edit, done } = job;
        // The app hung up. Only what the person asked for is done all the same.
        if done.is_closed() && matches!(edit, Edit::Keep(..)) {
            return;
        }
        match edit {
            Edit::NewManualToken => {
                let _ = done.send(self.renew(wish).await);
            }
            Edit::Add(id, name) => {
                let was_out = held(&self.out).remove(id);
                let added = self
                    .change(true, move |record| {
                        if was_out {
                            // The person cut this token off.
                            record.remove(id);
                        }
                        record.connect(id, name, now())
                    })
                    .await;
                if was_out && added.is_err() {
                    held(&self.out).insert(id.to_owned());
                }
                let _ = done.send(added);
            }
            Edit::Remove(id) => {
                let _ = done.send(self.remove(id).await);
            }
            Edit::Keep(grant, serial) => {
                let _ = done.send(self.keep(grant, serial).await);
            }
            Edit::AutoStart => {
                let auto_start = self.auto_start.load(Ordering::Acquire);
                let file = self.file.clone();
                let written = on_disk(move || match file.edit(|r| r.set_auto_start(auto_start)) {
                    Ok(_) => Ok(true),
                    // It is written with whatever is written first.
                    Err(Trouble::Missing | Trouble::Unreadable) => Ok(false),
                    Err(Trouble::Failed) => Err(Trouble::Failed),
                });
                let _ = done.send(written.await.map_err(|_| NotEdited::Failed));
            }
        }
    }

    /// Changes the list and has the server follow it.
    async fn change(
        &self,
        create: bool,
        change: impl FnOnce(&mut Record) -> Result<bool, NotAdded> + Send + 'static,
    ) -> Edited {
        let file = self.file.clone();
        let auto_start = self.auto_start.load(Ordering::Acquire);
        let change = move |record: &mut Record| {
            record.set_auto_start(auto_start);
            change(record)
        };
        let written = on_disk(move || {
            if create {
                file.edit_or_create(change)
            } else {
                file.edit(change)
            }
        });
        let (record, changed) = match written.await {
            Ok(written) => written,
            // There is nothing to change.
            Err(Trouble::Missing) => return Ok(false),
            Err(Trouble::Unreadable | Trouble::Failed) => return Err(NotEdited::Failed),
        };
        self.learn(record);
        Ok(changed?)
    }

    async fn remove(&self, id: String) -> Edited {
        let gone = id.clone();
        let removed = self
            .change(false, move |record| Ok(record.remove(&gone)))
            .await;
        if removed.is_err() {
            // It is still in the file and stays on the list, for the person
            // to try again. Until Zephium starts anew it is out already.
            held(&self.out).insert(id.clone());
            self.allow();
        } else {
            held(&self.out).remove(&id);
        }
        held(&self.used).remove(&id);
        self.asks.forget(&id);
        removed
    }

    async fn keep(&self, grant: Grant, serial: u64) -> Edited {
        if held(&self.sitting).serial != serial {
            return Err(NotEdited::Failed);
        }
        let id = grant.id.clone();
        self.change(true, move |record| record.keep(&grant, now()))
            .await?;
        let in_time = {
            let mut sitting = held(&self.sitting);
            let in_time = sitting.serial == serial;
            if in_time {
                sitting.kept = Some(id.clone());
            }
            in_time
        };
        if !in_time {
            let _ = self.remove(id).await;
            return Err(NotEdited::Failed);
        }
        Ok(true)
    }

    async fn renew(&self, wish: Wish) -> Edited {
        let bound = held(&self.running)
            .as_ref()
            .map(|running| running.server.port());
        let wanted = match wish {
            Wish::On(port) => Some(port),
            _ => None,
        };
        let file = self.file.clone();
        let renewed = on_disk(move || {
            // Off and never on, there is nothing to replace.
            if wanted.is_none() && matches!(file.read(), Err(Trouble::Missing)) {
                return Err(Trouble::Missing);
            }
            let port = bound
                .or(wanted)
                .unwrap_or(zephium_core::preferences::MCP_PORT);
            let token = Token::generate().ok_or(Trouble::Failed)?;
            let record = file.renew(port, &token)?;
            Ok((token, record))
        });
        let (token, record) = renewed.await.map_err(|_| NotEdited::Failed)?;
        *held(&self.token) = Some(token);
        self.asks.forget(MANUAL);
        self.learn(record);
        Ok(true)
    }

    /// Takes over from the server who was here. It forgets that when it stops.
    fn note_use(&self) {
        let seen = held(&self.running)
            .as_ref()
            .map(|running| running.server.last_used())
            .unwrap_or_default();
        let mut used = held(&self.used);
        for (id, at_ms) in seen {
            used.insert(id, at_ms / 1_000);
        }
    }

    /// Writes down who was here, at most once a day for each app, and forgets
    /// the apps by address that were not here for a month.
    async fn tidy(&self) {
        let Some(before) = held(&self.apps).clone() else {
            return;
        };
        self.note_use();
        let used = held(&self.used).clone();
        let file = self.file.clone();
        let tidied = on_disk(move || file.edit(|record| record.tidy(&used, now()))).await;
        let Ok((record, ())) = tidied else {
            return;
        };
        for app in &before {
            if !record.apps.iter().any(|kept| kept.id == app.id) {
                held(&self.used).remove(&app.id);
                self.asks.forget(&app.id);
            }
        }
        if record.apps != before {
            self.learn(record);
        }
    }
}

#[cfg(all(test, windows))]
#[path = "service_tests.rs"]
mod tests;
