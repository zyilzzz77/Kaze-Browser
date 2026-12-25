//! The last things agents did, for the person to look over. It holds the
//! tool, the agent and the site's host; never arguments, page text or paths.
use std::collections::VecDeque;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const KEPT: usize = 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionOutcome {
    Running,
    Done,
    /// The browser said no, or the call ran out of time.
    Refused,
    /// The agent or the person stopped it.
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionView {
    pub tool: &'static str,
    pub client: String,
    /// The host the call worked on, when it is known.
    pub site: Option<String>,
    /// When it started, in Unix milliseconds.
    pub at_ms: u64,
    /// How long it took, or has been running.
    pub duration_ms: u64,
    pub outcome: ActionOutcome,
}

pub(crate) fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| whole_ms(since.as_millis()))
}

pub(crate) fn whole_ms(ms: u128) -> u64 {
    u64::try_from(ms).unwrap_or(u64::MAX)
}

struct Entry {
    id: u64,
    started: Instant,
    view: ActionView,
}

#[derive(Default)]
pub(crate) struct Audit {
    entries: VecDeque<Entry>,
    next: u64,
}

impl Audit {
    pub(crate) fn begin(&mut self, tool: &'static str, client: String) -> u64 {
        let id = self.next;
        self.next = self.next.wrapping_add(1);
        self.entries.truncate(KEPT - 1);
        self.entries.push_front(Entry {
            id,
            started: Instant::now(),
            view: ActionView {
                tool,
                client,
                site: None,
                at_ms: unix_ms(),
                duration_ms: 0,
                outcome: ActionOutcome::Running,
            },
        });
        id
    }

    pub(crate) fn finish(&mut self, id: u64, outcome: ActionOutcome, site: Option<String>) {
        // A long call may have been pushed out by newer ones.
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
            entry.view.duration_ms = whole_ms(entry.started.elapsed().as_millis());
            entry.view.outcome = outcome;
            entry.view.site = site.filter(|site| is_host(site));
        }
    }

    /// Newest first.
    pub(crate) fn views(&self) -> Vec<ActionView> {
        self.entries
            .iter()
            .map(|entry| {
                let mut view = entry.view.clone();
                if view.outcome == ActionOutcome::Running {
                    view.duration_ms = whole_ms(entry.started.elapsed().as_millis());
                }
                view
            })
            .collect()
    }
}

/// A path or a query can carry private things, so only a bare host is kept.
fn is_host(site: &str) -> bool {
    !site.is_empty()
        && site.len() <= 260
        && site
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_twenty_first() {
        let mut audit = Audit::default();
        for n in 0..30 {
            let id = audit.begin("browser_click", format!("agent {n}"));
            audit.finish(id, ActionOutcome::Done, Some("example.com".into()));
        }
        let views = audit.views();
        assert_eq!(views.len(), KEPT);
        assert_eq!(views[0].client, "agent 29");
        assert_eq!(views[KEPT - 1].client, "agent 10");
        // One that fell off the list no longer matters.
        audit.finish(0, ActionOutcome::Refused, None);
        assert_eq!(audit.views(), views);
    }

    #[test]
    fn only_a_host_is_kept() {
        let mut audit = Audit::default();
        for (site, kept) in [
            ("localhost:3000", true),
            ("[::1]:80", true),
            ("example.com/inbox?id=1", false),
            ("https://example.com", false),
            ("", false),
        ] {
            let id = audit.begin("browser_click", "a".into());
            audit.finish(id, ActionOutcome::Done, Some(site.into()));
            assert_eq!(audit.views()[0].site.is_some(), kept, "{site}");
        }
    }
}
