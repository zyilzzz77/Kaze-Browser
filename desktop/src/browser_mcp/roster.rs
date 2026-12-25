//! Connecting an app and shutting it out: its place on the server's list and
//! the entry in the app's own settings go together. The list comes first both
//! times, so an app is never told of a door that is closed to it, and one the
//! person disconnects is out even when its settings cannot be changed.

use std::path::PathBuf;

use super::apps::{self, Found, Places, Refused, State};
use super::commands::{
    BrowserMcpApp, BrowserMcpAppAfter, BrowserMcpAppDone, BrowserMcpAppProblem as Problem,
    BrowserMcpAppState,
};
use super::service::{NotEdited, Supervisor};

/// Where the person's apps are, and the program they are told to start.
#[derive(Clone)]
pub(super) struct Desk {
    pub(super) places: Places,
    pub(super) program: PathBuf,
}

impl Desk {
    /// `None` off Windows. Reads the registry, so it does that elsewhere.
    pub(super) async fn live() -> Option<Self> {
        let program = std::env::current_exe().ok()?;
        let places = tokio::task::spawn_blocking(Places::live)
            .await
            .ok()
            .flatten()?;
        Some(Self { places, program })
    }

    async fn look(&self) -> Vec<Found> {
        let desk = self.clone();
        tokio::task::spawn_blocking(move || apps::look(&desk.places, &desk.program))
            .await
            .unwrap_or_default()
    }

    pub(super) async fn list(&self, supervisor: &Supervisor) -> Vec<BrowserMcpApp> {
        let kept = supervisor.apps().await;
        let found = self.look().await;
        let view = |found: Found| {
            let kept = kept
                .iter()
                .find(|app| app.id == found.id && !app.by_address);
            BrowserMcpApp {
                id: found.id.to_owned(),
                name: found.name.to_owned(),
                state: match found.state {
                    // Its entry leads to a door that is closed to it.
                    State::Connected if kept.is_none() => BrowserMcpAppState::Ready,
                    state => state.into(),
                },
                has_access: kept.is_some(),
                file: found.file,
                after: found.after.into(),
                last_used: kept.and_then(|app| app.last_used).map(seconds),
            }
        };
        found.into_iter().map(view).collect()
    }

    pub(super) async fn connect(&self, supervisor: &Supervisor, id: &str) -> BrowserMcpAppDone {
        let found = self.look().await.into_iter().find(|found| found.id == id);
        let Some(found) = found.filter(|found| found.state != State::NotInstalled) else {
            return failed(Problem::NotInstalled);
        };
        if found.state == State::Unreadable {
            return failed(Problem::Unreadable);
        }
        let new = match supervisor.add(found.id, found.name).await {
            Ok(new) => new,
            Err(problem) => return failed(problem.into()),
        };
        match apps::install(&self.places, &self.program, id).await {
            Ok(backup) => BrowserMcpAppDone {
                done: true,
                problem: None,
                backup,
            },
            Err(refused) => {
                // One that was connected before still is.
                if new {
                    let _ = supervisor.remove(id).await;
                }
                failed(refused.into())
            }
        }
    }

    pub(super) async fn revoke(&self, supervisor: &Supervisor, id: &str) -> BrowserMcpAppDone {
        let shut_out = supervisor.remove(id).await;
        // One that signed in by address has no entry anywhere.
        let known = self.look().await.iter().any(|found| found.id == id);
        let taken_out = if known {
            apps::remove(&self.places, id).await.map(|()| true)
        } else {
            Ok(false)
        };
        match (shut_out, taken_out) {
            // Nobody is told that it is done while the file still lets it in.
            (Err(problem), _) => failed(problem.into()),
            (Ok(_), Err(refused)) => BrowserMcpAppDone {
                done: true,
                problem: Some(refused.into()),
                backup: None,
            },
            (Ok(false), Ok(false)) => failed(Problem::NotInstalled),
            (Ok(_), Ok(_)) => BrowserMcpAppDone {
                done: true,
                problem: None,
                backup: None,
            },
        }
    }
}

pub(super) fn failed(problem: Problem) -> BrowserMcpAppDone {
    BrowserMcpAppDone {
        done: false,
        problem: Some(problem),
        backup: None,
    }
}

pub(super) fn seconds(at: u64) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

impl From<State> for BrowserMcpAppState {
    fn from(state: State) -> Self {
        match state {
            State::NotInstalled => Self::NotInstalled,
            State::Ready => Self::Ready,
            State::Connected => Self::Connected,
            State::OldPath => Self::OldPath,
            State::Manual => Self::Manual,
            State::Unreadable => Self::Unreadable,
        }
    }
}

impl From<apps::After> for BrowserMcpAppAfter {
    fn from(after: apps::After) -> Self {
        match after {
            apps::After::Nothing => Self::Nothing,
            apps::After::NewSession => Self::NewSession,
            apps::After::Restart => Self::Restart,
            apps::After::Trust => Self::Trust,
        }
    }
}

impl From<Refused> for Problem {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::NotInstalled => Self::NotInstalled,
            Refused::Unreadable => Self::Unreadable,
            Refused::ChangedMeanwhile => Self::ChangedMeanwhile,
            Refused::NotWritten => Self::NotWritten,
            Refused::CommandFailed => Self::CommandFailed,
        }
    }
}

impl From<NotEdited> for Problem {
    fn from(problem: NotEdited) -> Self {
        match problem {
            NotEdited::TooMany => Self::TooMany,
            NotEdited::Failed => Self::Unavailable,
        }
    }
}

#[cfg(all(test, windows))]
#[path = "roster_tests.rs"]
mod tests;
