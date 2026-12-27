//! Whether anything changed since the last backup, and when a backup may run
//! by itself. Both cost nothing on the network, and the gate costs nothing at
//! all: it is asked first, before anything is read.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{Category, Entry, Fingerprint};

/// The least time between two backups that run by themselves.
pub const COOLDOWN: Duration = Duration::from_secs(60);
/// The longest wait after failures.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

/// What was last backed up from this computer, and where to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncedState {
    /// The Google account it went to, by its id there.
    pub account: String,
    /// The version whose folder it is in.
    pub version: String,
    pub folder: String,
    /// Unix seconds.
    pub saved_at: i64,
    pub categories: BTreeMap<Category, Fingerprint>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncDiff {
    pub changed: Vec<Category>,
    /// How many things more, or fewer, than at the last backup.
    pub added: BTreeMap<Category, i64>,
}

impl SyncDiff {
    /// Compares what there is `now` with what was last backed up. Only the
    /// categories in `now` are looked at.
    pub fn between(synced: &SyncedState, now: &BTreeMap<Category, Fingerprint>) -> Self {
        let mut diff = Self::default();
        for (category, print) in now {
            let before = synced.categories.get(category);
            if before.is_some_and(|before| before.sha256 == print.sha256) {
                continue;
            }
            let count = |items: u64| i64::try_from(items).unwrap_or(i64::MAX);
            diff.changed.push(*category);
            diff.added.insert(
                *category,
                count(print.items) - before.map_or(0, |before| count(before.items)),
            );
        }
        diff
    }

    pub fn has_changes(&self) -> bool {
        !self.changed.is_empty()
    }
}

/// The categories whose backup would put nothing in place of something: what a
/// new or emptied computer would do to the bookmarks or logins of a good one.
/// Those wait for the person.
pub fn guarded(
    now: &BTreeMap<Category, Fingerprint>,
    remote: &BTreeMap<Category, Entry>,
) -> Vec<Category> {
    now.iter()
        .filter(|(category, print)| {
            category.precious()
                && print.items == 0
                && remote.get(category).is_some_and(|entry| entry.items > 0)
        })
        .map(|(category, _)| *category)
        .collect()
}

#[derive(Default)]
struct Turn {
    running: bool,
    not_before: Option<Instant>,
    failures: u32,
}

/// Lets one backup run at a time, and those that run by themselves only so
/// often. Kept in memory: asking takes no file, no store and no network.
#[derive(Clone, Default)]
pub struct Gate(Arc<Mutex<Turn>>);

/// How a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Backed up, or found that there was nothing to.
    Settled,
    /// Could not. Each failure in a row doubles the wait.
    Failed,
}

/// The turn itself. Dropped without an outcome it only ends.
pub struct Pass {
    gate: Gate,
    outcome: Option<(Outcome, Instant)>,
}

impl Gate {
    fn turn(&self) -> std::sync::MutexGuard<'_, Turn> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A turn for a backup nobody asked for: not beside another, and not
    /// before its time.
    pub fn automatic(&self, now: Instant) -> Option<Pass> {
        let mut turn = self.turn();
        if turn.running || turn.not_before.is_some_and(|at| now < at) {
            return None;
        }
        turn.running = true;
        Some(self.pass())
    }

    /// A turn the person asked for: only not beside another.
    pub fn asked(&self) -> Option<Pass> {
        let mut turn = self.turn();
        if std::mem::replace(&mut turn.running, true) {
            return None;
        }
        Some(self.pass())
    }

    /// Whether a backup or a restore is under way.
    pub fn busy(&self) -> bool {
        self.turn().running
    }

    fn pass(&self) -> Pass {
        Pass {
            gate: self.clone(),
            outcome: None,
        }
    }
}

impl Pass {
    pub fn finish(mut self, outcome: Outcome, now: Instant) {
        self.outcome = Some((outcome, now));
    }
}

impl Drop for Pass {
    fn drop(&mut self) {
        let mut turn = self.gate.turn();
        turn.running = false;
        match self.outcome {
            Some((Outcome::Settled, now)) => {
                turn.failures = 0;
                turn.not_before = Some(now + COOLDOWN);
            }
            Some((Outcome::Failed, now)) => {
                turn.failures = turn.failures.saturating_add(1);
                let wait = COOLDOWN
                    .saturating_mul(1 << turn.failures.min(6))
                    .min(LONGEST_WAIT);
                turn.not_before = Some(now + wait);
            }
            None => {}
        }
    }
}
