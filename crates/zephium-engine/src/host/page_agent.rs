//! Whether an outside agent's request may reach a page at all, asked before
//! the page is touched and again before every later step of it.

use std::rc::Rc;

use zephium_core::ids::{ItemId, ProfileId};
use zephium_core::ports::engine::Partition;

use super::EngineHost;
use crate::page_agent::{
    told_url, Answer, PageAgentFailure, PageAgentOp, PageAgentReply, PageAgentWatch,
};

/// A page is only ever asked for by the Space it belongs to, and a private
/// one by nobody.
fn admits(partition: Option<Partition>, profile: ProfileId) -> Result<(), PageAgentFailure> {
    match partition {
        Some(Partition::Ephemeral(_)) => Err(PageAgentFailure::Private),
        Some(Partition::Default(own) | Partition::Persistent(own)) if own == profile => Ok(()),
        _ => Err(PageAgentFailure::NoPage),
    }
}

/// What a page that is still on its way to `url` says of itself.
fn on_its_way(url: Option<String>) -> PageAgentReply {
    PageAgentReply::Value(serde_json::json!({
        "url": url, "title": "", "ready_state": "loading", "navigating": true, "idle_ms": 0,
    }))
}

impl EngineHost {
    /// Carries out `op` in page `id` of the Space keeping its data in
    /// `profile`, until `watch` says that nobody waits for it any more.
    pub(crate) fn page_agent(
        &mut self,
        id: ItemId,
        profile: ProfileId,
        op: PageAgentOp,
        watch: PageAgentWatch,
        answer: Answer,
    ) {
        if watch.cancelled() {
            return;
        }
        if let Err(refusal) = admits(self.partitions.get(&id).copied(), profile) {
            return answer.give(Err(refusal));
        }
        let Some(observed) = self.views.get(&id) else {
            return answer.give(Err(PageAgentFailure::NoPage));
        };
        let permit = observed.event_permit.clone();
        let navigation = observed.navigation.clone();
        if permit.active_token().is_none() {
            return answer.give(Err(PageAgentFailure::NoPage));
        }
        // A page that is asked whether it may be left is on its way already.
        let Some((op, mut answer)) = crate::platform::imp::page_agent::first(id, op, answer) else {
            return;
        };
        let Some((epoch, committed)) = navigation.committed_snapshot() else {
            // The page now on screen is about to go. Waiting for the next one
            // is all that can be done with it.
            let resident = navigation.resident_document_snapshot();
            let url = resident.and_then(|(_, url)| told_url(&url));
            return answer.give(match op {
                PageAgentOp::State => Ok(on_its_way(url)),
                _ => Err(PageAgentFailure::Navigated),
            });
        };
        if told_url(&committed).is_none() {
            return answer.give(Err(PageAgentFailure::Blocked));
        }
        if !answer.admit() {
            return answer.give(Err(PageAgentFailure::Unavailable));
        }
        // What is written here must not be lost to a tab put to sleep: the
        // page's own events tell of a person's typing only.
        if matches!(
            op,
            PageAgentOp::Type { .. }
                | PageAgentOp::InputRich { .. }
                | PageAgentOp::Select { .. }
                | PageAgentOp::SetFiles { .. }
        ) {
            let _ = navigation.protect_assistant_edit(epoch.raw());
        }
        // The shell wakes a tab before it is asked; a page still asleep would
        // leave the script waiting for timers that never come.
        if self.dormant.contains(&id) {
            crate::platform::imp::resume(observed);
        }
        let standing = Rc::new(move || {
            if watch.cancelled() {
                return Err(PageAgentFailure::Unavailable);
            }
            if permit.active_token().is_none() {
                return Err(PageAgentFailure::NoPage);
            }
            // The address may change within the same document; the document
            // may not.
            navigation
                .committed_snapshot()
                .filter(|(now, _)| *now == epoch && !navigation.document_replaced(epoch))
                .ok_or(PageAgentFailure::Navigated)
                .and_then(|(_, url)| told_url(&url).ok_or(PageAgentFailure::Blocked))
        });
        crate::platform::imp::page_agent::run(id, &observed.view, op, standing, answer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_space_s_own_ordinary_pages_are_open_to_an_agent() {
        let (own, other) = (ProfileId::from(1), ProfileId::from(2));
        for partition in [Partition::Default(own), Partition::Persistent(own)] {
            assert_eq!(admits(Some(partition), own), Ok(()));
            assert_eq!(
                admits(Some(partition), other),
                Err(PageAgentFailure::NoPage)
            );
        }
        for profile in [own, other] {
            assert_eq!(
                admits(Some(Partition::Ephemeral(own)), profile),
                Err(PageAgentFailure::Private)
            );
        }
        assert_eq!(admits(None, own), Err(PageAgentFailure::NoPage));
    }
}
