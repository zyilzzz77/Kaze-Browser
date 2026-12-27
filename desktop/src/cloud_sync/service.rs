//! Backing up and restoring: what is asked of Google, in which order, and what
//! must never happen by itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use tokio::sync::Notify;
use zephium_cloud_sync::{
    digest, exchange, folder_name, guarded, profile, refresh, revoke, seal, Backup, Category,
    CloudError, Credentials, Endpoints, Fingerprint, Gate, Http, Layout, Loopback, Manifest,
    Outcome, Pass, Payload, Pkce, Snapshots, Step, SyncDiff, Target, SIGN_IN_FOR,
};
use zephium_core::cloud::CloudPlace;
use zephium_credentials::dpapi::Zeroizing;
use zephium_store::SqliteStore;

use super::content;
use super::keep::{Choices, Hold, Keep, Signed, State};
use super::restore::{write, Plan, Restored};
use super::Host;
use crate::autofill::cloud as vault;

/// What is going on, for the page to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Phase {
    #[default]
    Idle,
    /// The person is on Google's page.
    SigningIn,
    /// Google answered; turning the code into keys and reading who signed in.
    Connecting,
    Looking,
    Sealing,
    Uploading(Category),
    Finishing,
    Downloading,
    Restoring,
}

/// How a request of the person's ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stop {
    Failed(CloudError),
    /// Another backup or restore is under way.
    Busy,
    /// The person has to choose first; the page says between what.
    Held,
    NeedsPassphrase,
}

impl From<CloudError> for Stop {
    fn from(error: CloudError) -> Self {
        Self::Failed(error)
    }
}

/// What there is now, against what was last backed up.
#[derive(Clone, Debug, Default)]
pub(super) struct Look {
    pub prints: BTreeMap<Category, Fingerprint>,
    pub diff: SyncDiff,
    vault_look: String,
}

#[derive(Default)]
pub(super) struct Live {
    pub signed: Option<Signed>,
    /// Another number with every sign-in and sign-out. What began under one
    /// writes nothing down under the next.
    session: u64,
    pub state: State,
    pub choices: Choices,
    pub phrase: Option<Zeroizing<String>>,
    pub phase: Phase,
    pub problem: Option<CloudError>,
    /// Google no longer takes the keys: the person has to sign in again.
    pub expired: bool,
    pub look: Look,
    pub sign_in: Option<Arc<Notify>>,
}

pub(super) struct Service {
    pub store: Arc<SqliteStore>,
    pub host: Arc<dyn Host>,
    pub version: String,
    device: String,
    credentials: Option<Credentials>,
    endpoints: Endpoints,
    keep: Keep,
    snapshots: Snapshots,
    pub gate: Gate,
    live: Mutex<Live>,
    /// Whether an opened page has anything to ask. Read before all else.
    awake: AtomicBool,
}

/// What the person asked to be backed up.
pub(super) struct Asked {
    pub categories: BTreeSet<Category>,
    /// They saw what would be written over, and want it.
    pub overwrite: bool,
}

pub(super) struct Import {
    pub folder: String,
    pub categories: BTreeSet<Category>,
    pub replace: bool,
    pub passphrase: Option<Zeroizing<String>>,
    pub remember: bool,
}

pub(super) struct Setup {
    pub store: Arc<SqliteStore>,
    pub host: Arc<dyn Host>,
    pub folder: PathBuf,
    pub version: String,
    pub device: String,
    pub credentials: Option<Credentials>,
    pub endpoints: Endpoints,
}

/// What a backup began with.
struct Run {
    session: u64,
    /// The person saw what would be written over, and wants it.
    overwrite: bool,
    settled: bool,
    phrase: Option<Zeroizing<String>>,
}

/// How writing to Drive went.
enum Pushed {
    /// These were written, and these were left: the backup would have lost
    /// them.
    Written(BTreeSet<Category>, BTreeSet<Category>),
    /// There is a backup this computer knows nothing of.
    Unknown(Hold),
}

fn found(version: &str, manifest: &Manifest) -> Hold {
    Hold::Found {
        version: version.to_owned(),
        device: manifest.device.clone(),
        saved_at: manifest.saved_at,
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

/// Off the threads that answer: the store, DPAPI and Argon2 all take time.
async fn apart<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, CloudError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| CloudError::Local)
}

impl Service {
    pub fn new(setup: Setup) -> Self {
        let keep = Keep(setup.folder.join("cloud-sync"));
        let snapshots = Snapshots::new(setup.folder.join("backups"));
        let live = Live {
            signed: keep.signed(),
            state: keep.state(),
            choices: keep.choices(),
            phrase: keep.phrase(),
            ..Live::default()
        };
        let service = Self {
            store: setup.store,
            host: setup.host,
            version: setup.version,
            device: setup.device,
            credentials: setup.credentials,
            endpoints: setup.endpoints,
            keep,
            snapshots,
            gate: Gate::default(),
            live: Mutex::new(live),
            awake: AtomicBool::new(false),
        };
        service.wake();
        service
    }

    pub fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn available(&self) -> bool {
        cfg!(windows) && self.credentials.is_some()
    }

    fn wake(&self) {
        let awake = {
            let live = self.live();
            live.signed.is_some()
                && live.sign_in.is_none()
                && live.choices.auto
                && !live.expired
                && live.state.hold.is_none()
        };
        self.awake
            .store(awake && self.available(), Ordering::Release);
    }

    fn tell(&self) {
        self.wake();
        self.host.changed();
    }

    fn enter(&self, phase: Phase) {
        self.live().phase = phase;
        self.host.changed();
    }

    /// The categories that are backed up. Without its passphrase the vault is
    /// not one of them: it would look changed for ever.
    fn enabled(&self) -> BTreeSet<Category> {
        let live = self.live();
        Category::ALL
            .into_iter()
            .filter(|category| !live.choices.off.contains(category))
            .filter(|category| *category != Category::Passwords || live.phrase.is_some())
            .collect()
    }

    // ── A page was opened ────────────────────────────────────────────────

    /// The turn for a backup nobody asked for, if there may be one at all.
    /// Takes no lock on a store, no file and no network: two reads of memory.
    pub fn knock(&self) -> Option<Pass> {
        if !self.awake.load(Ordering::Acquire) {
            return None;
        }
        self.gate.automatic(Instant::now())
    }

    pub async fn opened(self: Arc<Self>, pass: Pass) {
        let done = self.clone().back_up(None).await;
        let outcome = match done {
            Err(Stop::Failed(_)) => Outcome::Failed,
            _ => Outcome::Settled,
        };
        pass.finish(outcome, Instant::now());
        // Found nothing to do: nobody has to hear of it.
        if done.is_ok() && self.live().phase == Phase::Idle {
            return;
        }
        self.look_again().await;
        self.rest();
    }

    /// Looks at everything again and says so.
    fn rest(&self) {
        self.live().phase = Phase::Idle;
        self.tell();
    }

    // ── What there is here ───────────────────────────────────────────────

    /// Compares what there is with what was backed up last. Reads the store
    /// and decrypts nothing.
    pub fn look(&self, categories: &BTreeSet<Category>) -> Option<Look> {
        let places = self.host.places()?;
        self.look_at(&places, categories)
    }

    fn look_at(&self, places: &[CloudPlace], categories: &BTreeSet<Category>) -> Option<Look> {
        let (synced, known) = {
            let live = self.live();
            (live.state.synced.clone(), live.state.vault_look.clone())
        };
        let mut look = Look::default();
        for category in categories {
            let print = if *category == Category::Passwords {
                let (sealed, items) = vault::sealed_look(&self.store, places)?;
                look.vault_look.clone_from(&sealed);
                match synced.categories.get(category) {
                    // As it was when it was backed up, so is what is in it.
                    Some(before) if sealed == known => before.clone(),
                    _ => Fingerprint {
                        sha256: format!("sealed:{sealed}"),
                        items,
                    },
                }
            } else {
                content::read(*category, &self.store, &*self.host, places)?.print
            };
            look.prints.insert(*category, print);
        }
        look.diff = SyncDiff::between(&synced, &look.prints);
        Some(look)
    }

    /// The same for the page, which shows every category.
    pub async fn look_again(self: &Arc<Self>) {
        let service = self.clone();
        let look = apart(move || service.look(&Category::ALL.into())).await;
        if let Ok(Some(look)) = look {
            self.live().look = look;
        }
    }

    // ── Google ───────────────────────────────────────────────────────────

    fn http(&self) -> Result<Http, CloudError> {
        Http::new(self.endpoints.clone(), &self.host.route()?)
    }

    /// A key that is good for now.
    pub(super) async fn token(
        &self,
        http: &Http,
        session: u64,
    ) -> Result<Zeroizing<String>, CloudError> {
        let credentials = self.credentials.as_ref().ok_or(CloudError::NoClient)?;
        let signed = {
            let live = self.live();
            live.signed
                .clone()
                .filter(|_| live.session == session)
                .ok_or(CloudError::SignedOut)?
        };
        if signed.tokens.fresh(now()) {
            return Ok(signed.tokens.access);
        }
        let tokens = refresh(http, credentials, &signed.tokens, now()).await?;
        let access = tokens.access.clone();
        let renewed = Signed {
            account: signed.account,
            tokens,
        };
        // Checked and written under one lock: signed out meanwhile, it stays so.
        let mut live = self.live();
        if live.signed.is_none() || live.session != session {
            return Err(CloudError::SignedOut);
        }
        self.keep.sign(&renewed)?;
        live.signed = Some(renewed);
        Ok(access)
    }

    /// The sign-in that is good now.
    pub(super) fn session(&self) -> Result<u64, CloudError> {
        let live = self.live();
        live.signed
            .as_ref()
            .map(|_| live.session)
            .ok_or(CloudError::SignedOut)
    }

    /// What is known of the last backup, for as long as that sign-in lasts.
    fn state_of(&self, session: u64) -> Result<State, CloudError> {
        let live = self.live();
        live.signed
            .as_ref()
            .filter(|_| live.session == session)
            .map(|_| live.state.clone())
            .ok_or(CloudError::SignedOut)
    }

    /// Writes it down, unless the person signed out or in as somebody else
    /// meanwhile: one account's state would switch the other's guards off.
    pub(super) fn keep_state(&self, session: u64, state: State) -> Result<(), CloudError> {
        let mut live = self.live();
        if live.signed.is_none() || live.session != session {
            return Err(CloudError::SignedOut);
        }
        self.keep.set_state(&state)?;
        live.state = state;
        Ok(())
    }

    fn failed(&self, session: Option<u64>, error: CloudError) {
        let mut live = self.live();
        if session != Some(live.session) {
            return;
        }
        live.problem = Some(error);
        if error == CloudError::SignedOut && live.signed.is_some() {
            live.expired = true;
        }
    }

    pub fn cancel(&self) {
        if let Some(sign_in) = &self.live().sign_in {
            sign_in.notify_one();
        }
    }

    pub async fn sign_in(self: Arc<Self>) -> Result<(), Stop> {
        let cancelled = Arc::new(Notify::new());
        {
            let mut live = self.live();
            if live.sign_in.is_some() {
                return Err(Stop::Busy);
            }
            live.sign_in = Some(cancelled.clone());
            live.problem = None;
        }
        self.enter(Phase::SigningIn);
        let done = self.signing_in(&cancelled).await;
        self.live().sign_in = None;
        match done {
            Ok(()) => {
                self.look_again().await;
                self.rest();
                // Ensure Settings is in front even if the person switched away.
                self.host.show_settings();
                Ok(())
            }
            Err(error) => {
                if error != CloudError::Cancelled {
                    self.live().problem = Some(error);
                }
                self.rest();
                if error != CloudError::Cancelled {
                    self.host.show_settings();
                }
                Err(error.into())
            }
        }
    }

    async fn signing_in(&self, cancelled: &Notify) -> Result<(), CloudError> {
        let credentials = self.credentials.as_ref().ok_or(CloudError::NoClient)?;
        let http = self.http()?;
        let pkce = Pkce::new()?;
        let port = Loopback::open().await?;
        let callback_port = port.port();
        let back = port.address();
        if !self
            .host
            .open_sign_in(pkce.page(&http, credentials, &back).as_str(), callback_port)
        {
            return Err(CloudError::Local);
        }
        let code = match port.code(&pkce, SIGN_IN_FOR, cancelled.notified()).await {
            Ok(code) => code,
            Err(error) => {
                self.host.close_sign_in(callback_port);
                return Err(error);
            }
        };
        // Return from Google's callback tab to Settings immediately so the
        // person watches the live connection progress instead of a dead tab.
        self.enter(Phase::Connecting);
        self.host.close_sign_in(callback_port);
        self.host.show_settings();

        let (tokens, account) = tokio::select! {
            biased;
            () = cancelled.notified() => return Err(CloudError::Cancelled),
            done = async {
                let tokens = exchange(&http, credentials, &pkce, &code, &back, now()).await?;
                let account = profile(&http, &tokens).await?;
                Ok::<_, CloudError>((tokens, account))
            } => done?,
        };

        let (previous_signed, previous_state, previous_expired, session, mut state) = {
            let mut live = self.live();
            let previous_signed = live.signed.clone();
            let previous_state = live.state.clone();
            let previous_expired = live.expired;
            let mut state = live.state.clone();
            if state.synced.account != account.id {
                // Another account knows nothing of what went to the last one.
                state = State::default();
                state.synced.account.clone_from(&account.id);
            }
            let signed = Signed {
                account,
                tokens: tokens.clone(),
            };
            live.session += 1;
            let session = live.session;
            self.keep.sign(&signed)?;
            self.keep.set_state(&state)?;
            live.signed = Some(signed);
            live.state = state.clone();
            live.expired = false;
            live.phase = Phase::Looking;
            (
                previous_signed,
                previous_state,
                previous_expired,
                session,
                state,
            )
        };
        self.tell();

        let prepared = tokio::select! {
            biased;
            () = cancelled.notified() => Err(CloudError::Cancelled),
            done = async {
                let backups = Backup::list(&http, &tokens.access).await?;
                // Never backed up from here, while Drive holds a backup: this is
                // a new computer, or a new Windows on the old one. What it has
                // now must not go over what is there before the person said so.
                let latest = backups
                    .iter()
                    .find_map(|backup| Some((backup, backup.manifest.as_ref()?)))
                    .filter(|(_, manifest)| !manifest.categories.is_empty());
                state.hold = match latest {
                    Some((backup, manifest)) if !state.settled => {
                        Some(found(&backup.version, manifest))
                    }
                    _ => state.hold,
                };
                state.settled |= state.hold.is_none();
                if state.hold.is_none() && state.synced.version != self.version {
                    state.layout = Layout::ensure(&http, &tokens.access, &self.version).await?;
                }
                Ok::<_, CloudError>(state)
            } => done,
        };

        match prepared {
            Ok(state) => self.keep_state(session, state),
            Err(error) => {
                self.rollback_sign_in(
                    session,
                    error,
                    previous_signed,
                    previous_state,
                    previous_expired,
                );
                Err(error)
            }
        }
    }

    fn rollback_sign_in(
        &self,
        session: u64,
        error: CloudError,
        previous_signed: Option<Signed>,
        previous_state: State,
        previous_expired: bool,
    ) {
        let mut live = self.live();
        if live.session != session {
            return;
        }
        live.session += 1;
        let restore_previous = !matches!(
            error,
            CloudError::MissingPermission | CloudError::Denied | CloudError::SignedOut
        ) && previous_signed.is_some();
        if let Some(prev) = previous_signed.filter(|_| restore_previous) {
            let _ = self.keep.sign(&prev);
            let _ = self.keep.set_state(&previous_state);
            live.signed = Some(prev);
            live.state = previous_state;
            live.expired = previous_expired;
        } else {
            self.keep.forget();
            live.signed = None;
            live.state = State::default();
            live.expired = false;
        }
    }

    pub async fn sign_out(&self) {
        let signed = {
            let mut live = self.live();
            self.keep.forget();
            let before = std::mem::take(&mut *live);
            live.choices = before.choices;
            live.session = before.session + 1;
            live.sign_in = before.sign_in;
            before.signed
        };
        self.tell();
        // The keys are gone from here whatever Google answers.
        if let (Some(signed), Ok(http)) = (signed, self.http()) {
            let _ = revoke(&http, &signed.tokens).await;
        }
    }

    // ── Backing up ───────────────────────────────────────────────────────

    pub async fn ask(self: Arc<Self>, asked: Asked) -> Result<(), Stop> {
        let pass = self.gate.asked().ok_or(Stop::Busy)?;
        let done = self.clone().back_up(Some(asked)).await;
        let outcome = match &done {
            Err(Stop::Failed(_)) => Outcome::Failed,
            _ => Outcome::Settled,
        };
        pass.finish(outcome, Instant::now());
        self.look_again().await;
        self.rest();
        done
    }

    async fn back_up(self: Arc<Self>, asked: Option<Asked>) -> Result<(), Stop> {
        let session = self.session().ok();
        let result = self.clone().backing_up(asked).await;
        match &result {
            Ok(()) => self.live().problem = None,
            Err(Stop::Failed(error)) => self.failed(session, *error),
            Err(_) => {}
        }
        result
    }

    async fn backing_up(self: Arc<Self>, asked: Option<Asked>) -> Result<(), Stop> {
        let overwrite = asked.as_ref().is_some_and(|asked| asked.overwrite);
        let by_itself = asked.is_none();
        let run = {
            let live = self.live();
            if live.signed.is_none() {
                return Err(CloudError::SignedOut.into());
            }
            if live.state.hold.is_some() && !overwrite {
                return Err(Stop::Held);
            }
            Run {
                session: live.session,
                overwrite,
                settled: live.state.settled,
                phrase: live.phrase.clone(),
            }
        };
        let categories = match asked {
            Some(asked) => {
                if asked.categories.contains(&Category::Passwords) && run.phrase.is_none() {
                    return Err(Stop::NeedsPassphrase);
                }
                asked.categories
            }
            None => self.enabled(),
        };
        let reading = self.clone();
        let wanted = categories.clone();
        let (places, look) = apart(move || {
            let places = reading.host.places()?;
            let look = reading.look_at(&places, &wanted)?;
            Some((places, look))
        })
        .await?
        .ok_or(CloudError::Local)?;

        // Nothing new: nothing is asked of anybody.
        if by_itself && !look.diff.has_changes() {
            return Ok(());
        }
        self.enter(Phase::Looking);

        // Opened only now that the vault really looks different, and compared
        // by what is in it: sealed anew, the same logins look like others.
        let mut opened = None;
        let mut prints = look.prints.clone();
        if look.diff.changed.contains(&Category::Passwords) {
            let (reading, places) = (self.clone(), places.clone());
            let (bytes, items) = apart(move || vault::open_vaults(&reading.store, &places))
                .await?
                .ok_or(CloudError::Local)?;
            let print = Fingerprint {
                sha256: digest(&bytes),
                items,
            };
            prints.insert(Category::Passwords, print);
            opened = Some(bytes);
        }
        let state = self.state_of(run.session)?;
        let changed: BTreeSet<Category> = SyncDiff::between(&state.synced, &prints)
            .changed
            .into_iter()
            .collect();
        if by_itself && changed.is_empty() {
            let mut state = state;
            state.vault_look = look.vault_look;
            self.keep_state(run.session, state)?;
            return Ok(());
        }

        let http = self.http()?;
        let token = self.token(&http, run.session).await?;
        let mut layout = state.layout.clone();
        // A new version has a folder of its own, and everything goes in it.
        let mut whole = state.synced.version != self.version || layout.root.is_empty();
        let mut tries = 0;
        let (pushed, layout, skipped) = loop {
            if whole {
                layout = Layout::ensure(&http, &token, &self.version).await?;
            }
            let attempt = self
                .push(
                    &http,
                    &token,
                    &mut layout,
                    &places,
                    &prints,
                    &changed,
                    whole,
                    &run,
                    &mut opened,
                )
                .await;
            match attempt {
                Ok(Pushed::Unknown(hold)) => {
                    let mut state = self.state_of(run.session)?;
                    state.hold = Some(hold);
                    self.keep_state(run.session, state)?;
                    return Err(Stop::Held);
                }
                // Somebody deleted the folder in Drive: once more, from the top.
                Err(CloudError::Gone) if tries == 0 => {
                    tries += 1;
                    whole = true;
                }
                Err(error) => return Err(error.into()),
                Ok(Pushed::Written(pushed, skipped)) => break (pushed, layout, skipped),
            }
        };

        let mut state = self.state_of(run.session)?;
        if whole {
            // In a new folder there is only what was written now.
            state.synced.categories.clear();
        }
        state.synced.version.clone_from(&self.version);
        state.synced.folder.clone_from(&layout.root);
        state.synced.saved_at = now();
        state.layout = layout;
        for category in &pushed {
            if let Some(print) = prints.get(category) {
                state.synced.categories.insert(*category, print.clone());
            }
        }
        // Sealed anew with the same in it, it need not be opened again to know.
        if prints
            .get(&Category::Passwords)
            .is_some_and(|print| state.synced.categories.get(&Category::Passwords) == Some(print))
        {
            state.vault_look.clone_from(&look.vault_look);
        }
        state.settled = true;
        state.hold = (!skipped.is_empty()).then(|| Hold::Emptied(skipped.clone()));
        self.keep_state(run.session, state)?;
        if skipped.is_empty() {
            Ok(())
        } else {
            Err(Stop::Held)
        }
    }

    /// Writes what has to be written, and answers with that and with what was
    /// left because it would have emptied the backup.
    #[allow(clippy::too_many_arguments)]
    async fn push(
        self: &Arc<Self>,
        http: &Http,
        token: &str,
        layout: &mut Layout,
        places: &[CloudPlace],
        prints: &BTreeMap<Category, Fingerprint>,
        changed: &BTreeSet<Category>,
        whole: bool,
        run: &Run,
        opened: &mut Option<Zeroizing<Vec<u8>>>,
    ) -> Result<Pushed, CloudError> {
        let manifest: Manifest = layout.manifest(http, token).await?;
        // What was last backed up from here is not known any more, or never
        // was, and there is a backup: whose, only the person can say.
        if !run.overwrite && !manifest.categories.is_empty() && !run.settled {
            return Ok(Pushed::Unknown(found(&self.version, &manifest)));
        }
        let skipped: BTreeSet<Category> = if run.overwrite {
            BTreeSet::new()
        } else {
            guarded(prints, &manifest.categories).into_iter().collect()
        };
        let wanted: BTreeSet<Category> = prints
            .keys()
            .copied()
            .filter(|category| {
                whole || changed.contains(category) || !manifest.categories.contains_key(category)
            })
            .filter(|category| !skipped.contains(category))
            .collect();
        let mut payloads = Vec::new();
        for category in &wanted {
            let items = prints.get(category).map_or(0, |print| print.items);
            let bytes = if *category == Category::Passwords {
                self.enter(Phase::Sealing);
                let phrase = run.phrase.clone().ok_or(CloudError::WrongPassphrase)?;
                let (reading, places) = (self.clone(), places.to_vec());
                let ready = opened.take();
                let (bytes, content) = apart(move || {
                    let content = match ready {
                        Some(content) => content,
                        None => {
                            vault::open_vaults(&reading.store, &places)
                                .ok_or(CloudError::Local)?
                                .0
                        }
                    };
                    seal(&phrase, &content).map(|bytes| (bytes, content))
                })
                .await??;
                *opened = Some(content);
                bytes
            } else {
                let (reading, places, category) = (self.clone(), places.to_vec(), *category);
                apart(move || {
                    content::read(category, &reading.store, &*reading.host, &places)
                        .map(|content| content.bytes)
                })
                .await?
                .ok_or(CloudError::Local)?
            };
            payloads.push(Payload {
                category: *category,
                bytes: Zeroizing::new(bytes),
                items,
            });
        }
        if payloads.is_empty() {
            return Ok(Pushed::Written(wanted, skipped));
        }
        let target = Target {
            version: &self.version,
            device: &self.device,
            saved_at: now(),
        };
        layout
            .push(http, token, &target, manifest, &payloads, |step| {
                self.enter(match step {
                    Step::Folder => Phase::Looking,
                    Step::Upload(category) => Phase::Uploading(category),
                    Step::Finish => Phase::Finishing,
                });
            })
            .await?;
        Ok(Pushed::Written(wanted, skipped))
    }

    // ── Restoring ────────────────────────────────────────────────────────

    pub async fn backups(&self) -> Result<Vec<Backup>, CloudError> {
        let session = self.session()?;
        let listed = async {
            let http = self.http()?;
            let token = self.token(&http, session).await?;
            Backup::list(&http, &token).await
        }
        .await;
        if let Err(error) = &listed {
            self.failed(Some(session), *error);
            self.tell();
        }
        listed
    }

    pub async fn restore(self: Arc<Self>, import: Import) -> Result<Restored, Stop> {
        let pass = self.gate.asked().ok_or(Stop::Busy)?;
        let session = self.session().ok();
        self.enter(Phase::Downloading);
        let done = self.clone().restoring(import).await;
        // What was put back is backed up in its own time.
        pass.finish(Outcome::Settled, Instant::now());
        if let Err(Stop::Failed(error)) = &done {
            // A mistyped passphrase is for the dialog to say.
            if *error != CloudError::WrongPassphrase {
                self.failed(session, *error);
            }
        } else {
            self.live().problem = None;
        }
        self.look_again().await;
        self.rest();
        done
    }

    async fn restoring(self: Arc<Self>, import: Import) -> Result<Restored, Stop> {
        let session = self.session()?;
        let http = self.http()?;
        let token = self.token(&http, session).await?;
        let backup = Backup::list(&http, &token)
            .await?
            .into_iter()
            .find(|backup| backup.folder == import.folder)
            .ok_or(CloudError::Gone)?;
        let manifest = backup.manifest.clone().ok_or(CloudError::Malformed)?;
        let wanted: Vec<Category> = import
            .categories
            .iter()
            .copied()
            .filter(|category| manifest.categories.contains_key(category))
            .collect();
        if wanted.is_empty() {
            return Err(CloudError::Gone.into());
        }
        let mut phrase = None;
        if wanted.contains(&Category::Passwords) {
            let given = import
                .passphrase
                .clone()
                .or_else(|| self.live().phrase.clone())
                .ok_or(Stop::NeedsPassphrase)?;
            phrase = Some(given);
        }
        // All of it is here, whole and understood before anything changes.
        let mut plan = Plan::default();
        for category in &wanted {
            let bytes = backup.read(&http, &token, *category).await?;
            let bytes = match (&phrase, category) {
                (Some(phrase), Category::Passwords) => {
                    let phrase = phrase.clone();
                    apart(move || zephium_cloud_sync::open(&phrase, &bytes)).await??
                }
                _ => bytes,
            };
            plan.take(*category, &bytes)?;
        }
        self.state_of(session)?;
        self.enter(Phase::Restoring);
        let (writing, replace, categories) = (self.clone(), import.replace, wanted.clone());
        let restored = apart(move || {
            writing.snapshot(&categories)?;
            write(&writing.store, &*writing.host, plan, replace)
        })
        .await??;

        if let Some(phrase) = phrase.filter(|_| import.passphrase.is_some() && import.remember) {
            self.take_phrase(Some(session), Some(phrase), true)?;
        }
        let mut state = self.state_of(session)?;
        let found = matches!(state.hold, Some(Hold::Found { .. }));
        state.hold = None;
        state.settled = true;
        // Merged, there may be more here than in the backup now. It counts as
        // changed, and the next page opened takes it there.
        for category in &wanted {
            state.synced.categories.remove(category);
        }
        self.keep_state(session, state)?;
        if found && backup.version == self.version {
            // What the person left out of the restore is still only in Drive.
            // It is not written over by itself: they can switch it on again.
            let mut choices = self.live().choices.clone();
            choices.off.extend(
                manifest
                    .categories
                    .iter()
                    .filter(|(category, entry)| entry.items > 0 && !wanted.contains(category))
                    .map(|(category, _)| *category),
            );
            self.choose(choices)?;
        }
        Ok(restored)
    }

    /// Keeps what the restore is about to change.
    fn snapshot(&self, categories: &[Category]) -> Result<(), CloudError> {
        let places = self.host.places().ok_or(CloudError::Local)?;
        let mut kept = Vec::new();
        for category in categories {
            let bytes = match category {
                Category::Passwords => vault::sealed_copy(&self.store, &places),
                other => content::read(*other, &self.store, &*self.host, &places)
                    .map(|content| content.bytes),
            };
            kept.push((*category, bytes.ok_or(CloudError::Local)?));
        }
        self.snapshots.keep(now(), &kept).map(|_| ())
    }

    // ── Choices ──────────────────────────────────────────────────────────

    pub fn choose(&self, choices: Choices) -> Result<(), CloudError> {
        self.keep.choose(&choices)?;
        self.live().choices = choices;
        self.tell();
        Ok(())
    }

    /// Takes a passphrase for the vault. Remembered it lies sealed for this
    /// Windows user; else it is good until Zephium closes.
    pub fn set_phrase(
        &self,
        phrase: Option<Zeroizing<String>>,
        remember: bool,
    ) -> Result<(), CloudError> {
        self.take_phrase(None, phrase, remember)
    }

    /// The same, only while the given sign-in lasts.
    fn take_phrase(
        &self,
        session: Option<u64>,
        phrase: Option<Zeroizing<String>>,
        remember: bool,
    ) -> Result<(), CloudError> {
        if phrase
            .as_ref()
            .is_some_and(|phrase| phrase.chars().count() < zephium_cloud_sync::MIN_PASSPHRASE)
        {
            return Err(CloudError::WeakPassphrase);
        }
        let mut live = self.live();
        if session.is_some_and(|session| live.signed.is_none() || live.session != session) {
            return Err(CloudError::SignedOut);
        }
        self.keep.set_phrase(
            phrase
                .as_ref()
                .filter(|_| remember)
                .map(|phrase| phrase.as_str()),
        )?;
        // Under another passphrase the vault in Drive has to be sealed anew.
        if live.phrase != phrase && phrase.is_some() {
            live.state.synced.categories.remove(&Category::Passwords);
            live.state.vault_look.clear();
            self.keep.set_state(&live.state)?;
        }
        live.phrase = phrase;
        drop(live);
        self.tell();
        Ok(())
    }

    pub fn folder(&self) -> String {
        folder_name(&self.version)
    }

    /// Whether the passphrase will still be there after a restart.
    pub fn remembers(&self) -> bool {
        self.keep.has_phrase()
    }
}
