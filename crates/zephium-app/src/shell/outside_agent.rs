//! The tabs an outside agent, such as a coding tool on this computer, may
//! reach: the ordinary web tabs of one regular space. Every request resolves
//! that space and its tab afresh, so a private window, another space or one of
//! the browser's own pages is never more than a tab that does not exist.

use super::*;
use crate::{
    AgentSpace, AgentTab, AgentTabAct, AgentTabAnswer, AgentTabCompletion, AgentTabRefusal,
    AgentTabReply, AgentTabState, AgentTabs,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use zephium_core::item::TabContent;
use zephium_core::ports::engine::NavigationPresentationId;
use zephium_core::search::SearchAge;

/// How long after its last request a tab stays loaded and awake.
const HOLD: Duration = Duration::from_secs(2 * 60);
/// Tabs held at once. An agent walking a long list must not keep them all in
/// memory; the one it used longest ago is let go first.
const MAX_HELD: usize = 8;

#[derive(Default)]
pub(super) struct OutsideAgentState {
    /// The tabs in use, oldest first, and until when each is held.
    pub(super) held: Vec<(ItemId, Instant)>,
    /// How often each tab showed another page or ended a load without one.
    settled: HashMap<ItemId, u64>,
    /// The page and address each tab was last told to show.
    shown: HashMap<ItemId, (NavigationPresentationId, String)>,
    /// Views created that have shown nothing yet.
    fresh: HashSet<ItemId>,
    /// Tabs opened for a search, or to read one page, that were never in front
    /// of the person.
    errands: HashSet<ItemId>,
}

impl OutsideAgentState {
    pub(super) fn view_created(&mut self, id: ItemId) {
        self.fresh.insert(id);
    }

    pub(super) fn settled(&self, id: ItemId) -> u64 {
        self.settled.get(&id).copied().unwrap_or_default()
    }

    /// Whether an agent opened the tab for a search or a quick read and the
    /// person never looked at it. Recently Closed is theirs: it holds only a
    /// few tabs, and the next one they reopen must not be a page they do not
    /// know.
    pub(super) fn is_unseen_errand(&self, id: ItemId) -> bool {
        self.errands.contains(&id)
    }

    pub(super) fn seen(&mut self, id: ItemId) {
        self.errands.remove(&id);
    }

    fn hold(&mut self, id: ItemId, now: Instant) {
        self.held.retain(|(held, _)| *held != id);
        if self.held.len() >= MAX_HELD {
            self.held.remove(0);
        }
        self.held.push((id, now + HOLD));
    }
}

/// The space one request may work in.
#[derive(Clone, Copy)]
struct Scope {
    profile: ProfileId,
    space: SpaceId,
    storage: ProfileId,
    /// Private tabs are what the window shows.
    behind_private: bool,
}

/// An address an agent may open: a whole web address, never words to search
/// for, a page of the browser's own, or one with a password in it.
fn destination(url: &str) -> Result<url::Url, AgentTabRefusal> {
    navigation::external_target(url)
        .filter(navigation::outside_agent_may_see)
        .ok_or(AgentTabRefusal::Blocked)
}

fn shown_address(url: &url::Url) -> String {
    let mut url = url.clone();
    // Neither fails for a web address, which always has a host.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.into()
}

impl Shell {
    /// Whether an agent asked something of the tab a moment ago. Suspending or
    /// discarding it would pull the page away between two of its steps.
    pub(super) fn outside_agent_uses(&self, id: ItemId) -> bool {
        let now = Instant::now();
        self.outside_agent
            .held
            .iter()
            .any(|(held, until)| *held == id && *until > now)
    }

    pub(super) fn prune_outside_agent(&mut self) {
        let now = Instant::now();
        let items = &self.items;
        let state = &mut self.outside_agent;
        state
            .held
            .retain(|(id, until)| *until > now && items.tab(*id).is_some());
        state.settled.retain(|id, _| items.tab(*id).is_some());
        state.errands.retain(|id| items.tab(*id).is_some());
        state.shown.retain(|id, _| items.tab(*id).is_some());
        state
            .fresh
            .retain(|id| items.tab(*id).is_some_and(TabState::has_view));
    }

    /// The engine named the page a tab shows, on its commit and again once it
    /// finished. The bounded queue may keep only the second, so that one
    /// counts too when it names something not heard of yet.
    pub(super) fn note_page_shown(
        &mut self,
        id: ItemId,
        navigation: NavigationPresentationId,
        url: &str,
        committed: bool,
    ) {
        let known = self
            .outside_agent
            .shown
            .get(&id)
            .is_some_and(|(last, address)| *last == navigation && address == url);
        if (known && !committed) || self.items.tab(id).is_none() {
            return;
        }
        self.outside_agent
            .shown
            .insert(id, (navigation, url.to_owned()));
        self.note_page_settled(id);
    }

    /// The tab shows another page or address, or a load ended without one.
    pub(super) fn note_page_settled(&mut self, id: ItemId) {
        if self.items.tab(id).is_none() {
            return;
        }
        self.outside_agent.fresh.remove(&id);
        let settled = self.outside_agent.settled.entry(id).or_default();
        *settled = settled.saturating_add(1);
    }

    pub(super) fn on_agent_tabs(
        &mut self,
        space: AgentSpace,
        act: AgentTabAct,
        done: AgentTabCompletion,
    ) {
        let shows = matches!(
            act,
            AgentTabAct::Focus(_) | AgentTabAct::Open { focus: true, .. }
        );
        if !shows || self.active_browser_page().is_none() || self.browser_return_ready {
            done.finish(self.agent_act(space, act));
            return;
        }
        // A browser page in front hands the window back to Browse first. The
        // request then runs from the start: by then another space, or a
        // private window, may be what is shown.
        if let Err(refusal) = self.agent_may_show(space, &act) {
            done.finish(Err(refusal));
            return;
        }
        if self.browser_after_return.is_some() {
            // What the person asked for next comes first.
            done.finish(Err(AgentTabRefusal::Busy));
            return;
        }
        self.browser_after_return = Some(Box::new(Command::AgentTabs { space, act, done }));
        let returning = self.operation_show_browser_page(None);
        if returning.outcome != OperationOutcome::Deferred {
            // Dropping the request answers it.
            self.browser_after_return = None;
        }
    }

    fn agent_may_show(
        &self,
        space: AgentSpace,
        act: &AgentTabAct,
    ) -> Result<Scope, AgentTabRefusal> {
        let scope = self.agent_scope(space)?;
        match act {
            AgentTabAct::Focus(id) => self.agent_reaches(&scope, *id)?,
            AgentTabAct::Open { url, .. } => {
                destination(url)?;
            }
            _ => {}
        }
        if scope.behind_private {
            return Err(AgentTabRefusal::PrivateShown);
        }
        Ok(scope)
    }

    fn agent_act(&mut self, space: AgentSpace, act: AgentTabAct) -> AgentTabAnswer {
        if let AgentTabAct::Close(id) = act {
            // Its errand is over wherever the page went meanwhile, and whatever
            // profile or space the person is in now.
            if let Some(own) = self.errand_scope(id) {
                self.agent_close(&own, id)?;
                let scope = self.agent_scope(space)?;
                return Ok(AgentTabReply::Tabs(self.agent_tab_list(&scope)));
            }
        }
        let scope = self.agent_scope(space)?;
        let id = match act {
            AgentTabAct::List => return Ok(AgentTabReply::Tabs(self.agent_tab_list(&scope))),
            AgentTabAct::Open { ref url, focus } => {
                let url = destination(url)?;
                if focus {
                    self.agent_may_show(space, &act)?;
                }
                let id = self.agent_open(&scope, &url)?;
                if focus {
                    // The page is open either way; its state says whether it
                    // came to the front, and a refusal would only have the
                    // agent open it again.
                    let _ = self.agent_focus(id);
                }
                id
            }
            AgentTabAct::Search { ref query, since } => {
                let url = self.agent_search(query, since)?;
                let id = self.agent_open(&scope, &url)?;
                self.outside_agent.errands.insert(id);
                id
            }
            AgentTabAct::Visit(ref url) => {
                let url = destination(url)?;
                let id = self.agent_open(&scope, &url)?;
                self.outside_agent.errands.insert(id);
                id
            }
            AgentTabAct::Focus(id) => {
                self.agent_may_show(space, &act)?;
                self.agent_uses(id);
                self.agent_focus(id)?;
                id
            }
            AgentTabAct::Close(id) => {
                self.agent_reaches(&scope, id)?;
                self.agent_close(&scope, id)?;
                return Ok(AgentTabReply::Tabs(self.agent_tab_list(&scope)));
            }
            AgentTabAct::Navigate(id, ref url) => {
                self.agent_reaches(&scope, id)?;
                let url = destination(url)?;
                self.agent_uses(id);
                let result = self.navigate_tab(id, url.into());
                self.agent_result(id, &result)?;
                id
            }
            AgentTabAct::Back(id) | AgentTabAct::Forward(id) => {
                self.agent_reaches(&scope, id)?;
                self.agent_uses(id);
                let forward = matches!(act, AgentTabAct::Forward(_));
                let result = self.step_history(id, forward);
                self.agent_result(id, &result)?;
                id
            }
            AgentTabAct::Reload(id) => {
                self.agent_reaches(&scope, id)?;
                self.agent_uses(id);
                let blank = self.items.tab(id).is_some_and(|tab| tab.url.is_none())
                    && !self.items.tab(id).is_some_and(TabState::has_view);
                if blank {
                    return Err(AgentTabRefusal::NoHistory);
                }
                let result = self.reload_tab(id, false);
                self.agent_result(id, &result)?;
                id
            }
            AgentTabAct::Ready(id) => {
                self.agent_reaches(&scope, id)?;
                self.agent_uses(id);
                self.agent_ready(id)?;
                id
            }
        };
        self.agent_tab_state(&scope, id)
            .map(AgentTabReply::Tab)
            .ok_or(AgentTabRefusal::Unavailable)
    }

    fn agent_scope(&self, asked: AgentSpace) -> Result<Scope, AgentTabRefusal> {
        if !self.bootstrapped {
            return Err(AgentTabRefusal::Unavailable);
        }
        let window = self.windows.focused().ok_or(AgentTabRefusal::Unavailable)?;
        let behind = self
            .private
            .as_ref()
            .and_then(|session| session.regular_scope());
        let (profile, shown) = behind.unwrap_or((window.profile, window.space));
        let space = match asked {
            AgentSpace::Active => shown,
            AgentSpace::Pinned(space) => space,
        };
        // Another profile's pages are not running, and its spaces are for
        // when the person switches to it.
        let storage = self
            .spaces
            .get(space)
            .filter(|found| found.profile == profile)
            .map(|found| found.storage_profile)
            .ok_or(AgentTabRefusal::NoSpace)?;
        if self.incognito_profile(profile)
            || self.storage_profile_incognito(storage)
            || self.profile_deletion_quarantines(profile)
        {
            return Err(AgentTabRefusal::NoSpace);
        }
        Ok(Scope {
            profile,
            space,
            storage,
            behind_private: behind.is_some(),
        })
    }

    /// The space of a tab an agent opened for an errand of its own, and that
    /// the person never looked at.
    fn errand_scope(&self, id: ItemId) -> Option<Scope> {
        if !self.outside_agent.is_unseen_errand(id) {
            return None;
        }
        let Placement::Space { space, .. } = self.items.get(id)?.placement else {
            return None;
        };
        let found = self.spaces.get(space)?;
        Some(Scope {
            profile: found.profile,
            space,
            storage: found.storage_profile,
            behind_private: false,
        })
    }

    /// Leaves tabs of such errands out of what is saved: with Zephium gone
    /// there is nobody left to close them.
    pub(super) fn without_errands(
        &self,
        mut state: zephium_core::session::SessionState,
    ) -> zephium_core::session::SessionState {
        let shown = state.active_item;
        let errand = |id: ItemId| {
            self.outside_agent.is_unseen_errand(id)
                && shown != Some(id)
                && !state.splits.as_ref().is_some_and(|tree| tree.contains(id))
        };
        let gone: HashMap<ItemId, Option<ItemId>> = state
            .items
            .iter()
            .filter(|item| errand(item.id))
            .map(|item| (item.id, item.parent))
            .collect();
        state.items.retain(|item| !gone.contains_key(&item.id));
        for item in &mut state.items {
            // A page it opened moves up in its place.
            if let Some(parent) = item.parent.and_then(|parent| gone.get(&parent)) {
                item.parent = *parent;
            }
        }
        state
    }

    /// Whether the agent may know of and act on a tab. One it may not is
    /// refused the same way whether it is private, elsewhere or made up.
    fn agent_reaches(&self, scope: &Scope, id: ItemId) -> Result<(), AgentTabRefusal> {
        let tab = self
            .items
            .tab(id)
            .filter(|tab| tab.content == TabContent::Web)
            .filter(|_| self.item_in_scope(id, scope.profile, scope.space))
            .filter(|_| self.work_pane.as_ref().is_none_or(|pane| pane.tab != id))
            .ok_or(AgentTabRefusal::NotFound)?;
        match &tab.url {
            Some(url) if !navigation::outside_agent_may_see(url) => Err(AgentTabRefusal::Blocked),
            _ => Ok(()),
        }
    }

    /// The tab a space has in front, when the window shows that space or
    /// returns to it from private tabs.
    fn agent_front(&self, scope: &Scope) -> Option<ItemId> {
        let (shown, active, _) = self.persisted_scope();
        active.filter(|_| shown == Some(scope.space))
    }

    fn agent_tab_list(&self, scope: &Scope) -> AgentTabs {
        AgentTabs {
            space: scope.space,
            space_name: self
                .spaces
                .get(scope.space)
                .map(|space| space.name.clone())
                .unwrap_or_default(),
            tabs: self
                .keyboard_tabs(scope.space)
                .into_iter()
                .filter(|id| self.agent_reaches(scope, *id).is_ok())
                .filter_map(|id| self.agent_tab(scope, id))
                .collect(),
        }
    }

    fn agent_tab(&self, scope: &Scope, id: ItemId) -> Option<AgentTab> {
        let tab = self.items.tab(id)?;
        // A view waiting for its content policy, or one that has shown
        // nothing yet, has not said so itself.
        let starting = tab.has_view()
            && (self.outside_agent.fresh.contains(&id)
                || !self.residency.resident_since.contains_key(&id));
        Some(AgentTab {
            id,
            title: tab.title.clone(),
            url: tab.url.as_ref().map(shown_address),
            active: self.agent_front(scope) == Some(id),
            loading: tab.loading
                || starting
                || self.items.pending_navigation_request(id).is_some()
                || matches!(
                    self.residency.discard_probes.get(&id),
                    Some(PendingDiscardProbe::Closing { recreate: true, .. })
                )
                || matches!(
                    self.capacity_presentation(id),
                    Some(zephium_ipc::TabAvailability::WaitingForCapacity { .. })
                ),
            discarded: tab.url.is_some() && !tab.has_view(),
        })
    }

    fn agent_tab_state(&self, scope: &Scope, id: ItemId) -> Option<AgentTabState> {
        let tab = self.items.tab(id)?;
        Some(AgentTabState {
            tab: self.agent_tab(scope, id)?,
            storage_profile: scope.storage,
            can_go_back: tab.can_go_back,
            can_go_forward: tab.can_go_forward,
            live: tab.has_view()
                && self.residency.resident_since.contains_key(&id)
                && !self.agent_page_closing(id),
            failed: tab.failure.is_some(),
            settled: self.outside_agent.settled(id),
        })
    }

    /// The page is being let go; a tab an agent uses gets a new one.
    fn agent_page_closing(&self, id: ItemId) -> bool {
        matches!(
            self.residency.discard_probes.get(&id),
            Some(PendingDiscardProbe::Closing { .. })
        )
    }

    fn agent_uses(&mut self, id: ItemId) {
        self.outside_agent.hold(id, Instant::now());
        // A suspended page takes no commands: it wakes before the one to come.
        if self.residency.dormant_sent.contains(&id) {
            self.maintain_views();
        }
    }

    /// The results page for a query, on the engine the person chose. The
    /// query is only ever words: no address to go to, no shortcut to another
    /// site, and nothing to offer the person as a search of their own.
    fn agent_search(
        &self,
        query: &str,
        since: Option<SearchAge>,
    ) -> Result<url::Url, AgentTabRefusal> {
        let engine = self.search.engine;
        let mut url = engine
            .configured_search(query, &self.search.custom_url)
            .ok_or(AgentTabRefusal::Blocked)?;
        if let Some(since) = since {
            engine.limit_age(&mut url, since);
        }
        destination(url.as_str())
    }

    /// A new tab at the end of the space's open tabs, not shown.
    fn agent_open(&mut self, scope: &Scope, url: &url::Url) -> Result<ItemId, AgentTabRefusal> {
        let id = ItemId::generate();
        let today = Placement::Space {
            space: scope.space,
            section: SpaceSection::Today,
        };
        if !self.items.insert_tab(id, today) {
            return Err(AgentTabRefusal::Busy);
        }
        self.agent_uses(id);
        // The content policy of a space never shown starts on the way to its
        // first view, before the page can load without it.
        let effects = self.items.navigate(id, url.as_str());
        let _ = self.commit(effects);
        if let Err(refusal) = self.agent_has_view(id) {
            // Nothing was opened, so nothing is left behind.
            self.close_in_any_space(id);
            return Err(refusal);
        }
        Ok(id)
    }

    fn agent_focus(&mut self, id: ItemId) -> Result<(), AgentTabRefusal> {
        let result = self.show_media_tab(id);
        self.agent_result(id, &result)
    }

    fn agent_ready(&mut self, id: ItemId) -> Result<(), AgentTabRefusal> {
        // A page already on its way out stays, or comes back.
        self.cancel_discard_probe(id);
        let effects = self.items.ensure_view(id);
        if effects.is_empty() {
            return Ok(());
        }
        let _ = self.commit(effects);
        self.agent_has_view(id)
    }

    fn agent_close(&mut self, scope: &Scope, id: ItemId) -> Result<(), AgentTabRefusal> {
        let lone = self.regular_tabs(scope.space) == [id]
            && self.is_new_tab_stand_in(id)
            && self.agent_front(scope).is_none_or(|front| front == id);
        if lone {
            return Err(AgentTabRefusal::LastTab);
        }
        if self.item_in_focused_scope(id) {
            let _ = self.close(id);
            return Ok(());
        }
        // Closing in a space not shown leaves out what closing in view does:
        // Recently Closed, the player, and an Essential keeping its place.
        let kept = self.kept_slot(id);
        let closed = (kept.is_none() && !self.is_new_tab_stand_in(id))
            .then(|| self.closed_record(id, tabs::unix_millis()))
            .flatten();
        self.forget_tab_media(id);
        if let Some(closed) = closed {
            self.remember_closed(closed);
        }
        self.close_behind_private(id);
        if let Some(kept) = kept {
            self.restore_kept_slot(kept);
            let _ = self.commit(Vec::new());
        }
        Ok(())
    }

    fn agent_has_view(&self, id: ItemId) -> Result<(), AgentTabRefusal> {
        if self.items.tab(id).is_some_and(TabState::has_view) {
            Ok(())
        } else {
            Err(self.agent_refused_view(id))
        }
    }

    fn agent_refused_view(&self, id: ItemId) -> AgentTabRefusal {
        if self.capacity_presentation(id).is_some() {
            AgentTabRefusal::Busy
        } else {
            AgentTabRefusal::Unavailable
        }
    }

    fn agent_result(
        &self,
        id: ItemId,
        result: &OperationDisposition,
    ) -> Result<(), AgentTabRefusal> {
        match (result.outcome, result.reason) {
            // Its history goes with the page being let go.
            (OperationOutcome::Rejected, OperationReason::HistoryUnavailable) => {
                Err(AgentTabRefusal::Busy)
            }
            (_, OperationReason::HistoryUnavailable) => Err(AgentTabRefusal::NoHistory),
            (_, OperationReason::InvalidInput) => Err(AgentTabRefusal::Blocked),
            (
                OperationOutcome::Applied | OperationOutcome::Deferred | OperationOutcome::NoOp,
                _,
            ) => Ok(()),
            _ => Err(self.agent_refused_view(id)),
        }
    }
}
