//! Which tabs an agent opened itself. It is told so, and can close those and
//! no other without keeping their ids.

use std::collections::{HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::time::Instant;
use zephium_app::{AgentTabAct, AgentTabRefusal, AgentTabReply};
use zephium_browser_mcp::{Answer, Caller};
use zephium_core::ids::ItemId;

use super::say::{self, failure, refused};
use super::tools::{Result, Tools};

/// Tabs remembered for all agents. Past it the oldest count as the person's.
const MAX_REMEMBERED: usize = 256;

/// Each tab with the connection that opened it: two windows of one agent do
/// not close each other's.
#[derive(Clone, Default)]
pub(super) struct Opened(Arc<Mutex<VecDeque<(ItemId, String)>>>);

impl Opened {
    fn tabs(&self) -> MutexGuard<'_, VecDeque<(ItemId, String)>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(super) fn add(&self, tab: ItemId, session: &str) {
        let mut tabs = self.tabs();
        tabs.retain(|(known, _)| *known != tab);
        if tabs.len() >= MAX_REMEMBERED {
            tabs.pop_front();
        }
        tabs.push_back((tab, session.to_owned()));
    }

    pub(super) fn by(&self, session: &str) -> HashSet<ItemId> {
        let tabs = self.tabs();
        let own = tabs.iter().filter(|(_, by)| by == session);
        own.map(|(tab, _)| *tab).collect()
    }
}

impl Tools {
    pub(super) async fn close_yours(&self, caller: &Caller, began: Instant) -> Result<Answer> {
        let AgentTabReply::Tabs(tabs) = self.ask(AgentTabAct::List).await? else {
            return Err(refused(AgentTabRefusal::Unavailable));
        };
        let yours = self.opened.by(&caller.session);
        let there: Vec<String> = tabs
            .tabs
            .iter()
            .filter(|tab| yours.contains(&tab.id))
            .map(|tab| tab.id.to_string())
            .collect();
        if there.is_empty() {
            return Err(failure(say::NONE_YOURS));
        }
        self.close(there, began).await
    }
}

/// The number a page knows an agent's connection by.
pub(super) fn number(session: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    session.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_belongs_to_the_connection_that_opened_it() {
        let opened = Opened::default();
        let (one, two) = (ItemId::generate(), ItemId::generate());
        opened.add(one, "a");
        opened.add(two, "b");
        assert_eq!(opened.by("a"), HashSet::from([one]));
        assert!(opened.by("c").is_empty());
        for _ in 0..MAX_REMEMBERED * 2 {
            opened.add(ItemId::generate(), "a");
        }
        assert_eq!(opened.tabs().len(), MAX_REMEMBERED);
        assert_ne!(number("a"), number("b"));
    }
}
