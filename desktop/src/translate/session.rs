//! Which pages have a translation, and what each one is doing. Nothing here
//! waits or speaks to a page; it only decides.

use std::collections::{BTreeMap, VecDeque};

use zephium_core::ids::{ItemId, ProfileId};
use zephium_translate::{Lang, TranslateError};

const MOST: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// Another language was found; nothing has been sent.
    Offered,
    Working,
    Translated,
    /// Some of the page is translated, or the work waits for the tab.
    Partial(Option<Reason>),
    Original,
    Failed(Reason),
}

/// Why a page or a selection is not translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    Service(TranslateError),
    /// The page did not take part.
    Page,
    /// It has no text to translate.
    Nothing,
    /// It is in that language already.
    Same,
    /// It is longer than one go may send.
    Long,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Session {
    pub document: u64,
    pub storage_profile: ProfileId,
    pub private: bool,
    pub host: Option<String>,
    pub source: Option<&'static Lang>,
    pub target: &'static Lang,
    pub state: State,
    /// Grows with everything the person chooses. Work under an older number
    /// is over.
    pub run: u64,
    /// How often the tab came back into sight.
    pub shown: u64,
    /// The work stopped because the tab was out of sight.
    pub waiting: bool,
    /// Some of the page has been translated.
    pub touched: bool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("state", &self.state)
            .field("run", &self.run)
            .finish_non_exhaustive()
    }
}

/// How a run begins in the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// Put back what was translated before, then the rest.
    Resume,
    /// Take the last translation out first: it is in another language.
    Afresh,
}

#[derive(Default)]
pub(super) struct Sessions {
    by_tab: BTreeMap<ItemId, Session>,
    /// Documents lately left: a look at one can end after it is gone.
    left: VecDeque<u64>,
    runs: u64,
}

impl Sessions {
    pub const fn new() -> Self {
        Self {
            by_tab: BTreeMap::new(),
            left: VecDeque::new(),
            runs: 0,
        }
    }

    pub fn get(&self, tab: ItemId) -> Option<&Session> {
        self.by_tab.get(&tab)
    }

    /// Adds a session, and returns the tab that had to make room for it.
    /// `None` when the document has one or is gone.
    pub fn insert(&mut self, tab: ItemId, session: Session) -> Option<Option<ItemId>> {
        let held = self
            .by_tab
            .get(&tab)
            .is_some_and(|held| held.document == session.document);
        if held || self.left.contains(&session.document) {
            return None;
        }
        let full = self.by_tab.len() >= MOST && !self.by_tab.contains_key(&tab);
        let evicted = full
            .then(|| {
                self.by_tab
                    .iter()
                    .find(|(_, held)| held.state == State::Offered)
                    .or_else(|| self.by_tab.iter().next())
                    .map(|(tab, _)| *tab)
            })
            .flatten();
        if let Some(evicted) = evicted {
            self.by_tab.remove(&evicted);
        }
        self.by_tab.insert(tab, session);
        Some(evicted)
    }

    /// Ends the session of `document`, if the tab still has it.
    pub fn leave(&mut self, tab: ItemId, document: u64) -> bool {
        if self.left.len() >= MOST {
            self.left.pop_front();
        }
        self.left.push_back(document);
        let there = self
            .by_tab
            .get(&tab)
            .is_some_and(|session| session.document == document);
        if there {
            self.by_tab.remove(&tab);
        }
        there
    }

    /// Starts work on a page, in `target` if one is named. Work already under
    /// way is over from here on.
    pub fn start(&mut self, tab: ItemId, target: Option<&'static Lang>) -> Option<(u64, Start)> {
        let session = self.by_tab.get_mut(&tab)?;
        let target = target.unwrap_or(session.target);
        let start = if target == session.target {
            Start::Resume
        } else {
            Start::Afresh
        };
        self.runs += 1;
        session.run = self.runs;
        session.target = target;
        session.state = State::Working;
        session.waiting = false;
        Some((session.run, start))
    }

    /// Goes back to the page's own text, and ends any work.
    pub fn original(&mut self, tab: ItemId) -> Option<u64> {
        let session = self.by_tab.get_mut(&tab)?;
        self.runs += 1;
        session.run = self.runs;
        session.state = State::Original;
        session.waiting = false;
        Some(session.run)
    }

    /// The session, as long as `run` is still what it does.
    pub fn current(&mut self, tab: ItemId, run: u64) -> Option<&mut Session> {
        self.by_tab
            .get_mut(&tab)
            .filter(|session| session.run == run)
    }

    /// A tab is in sight again. True when its work can go on.
    pub fn shown(&mut self, tab: ItemId, document: u64) -> bool {
        let Some(session) = self
            .by_tab
            .get_mut(&tab)
            .filter(|session| session.document == document)
        else {
            return false;
        };
        session.shown += 1;
        session.waiting
    }

    /// Takes back offers that `keep` no longer allows.
    pub fn withdraw(&mut self, keep: impl Fn(&Session) -> bool) -> Vec<ItemId> {
        let gone: Vec<ItemId> = self
            .by_tab
            .iter()
            .filter(|(_, session)| session.state == State::Offered && !keep(session))
            .map(|(tab, _)| *tab)
            .collect();
        for tab in &gone {
            self.by_tab.remove(tab);
        }
        gone
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use zephium_translate::find;

    pub fn session(document: u64, state: State) -> Session {
        Session {
            document,
            storage_profile: ProfileId::from(1),
            private: false,
            host: Some("example.com".into()),
            source: find("en"),
            target: find("id").unwrap(),
            state,
            run: 0,
            shown: 0,
            waiting: false,
            touched: false,
        }
    }

    #[test]
    fn only_the_document_a_session_is_for_can_end_it() {
        let (tab, mut all) = (ItemId::generate(), Sessions::new());
        all.insert(tab, session(7, State::Offered));
        assert!(!all.leave(tab, 6));
        assert!(all.leave(tab, 7));
        assert!(!all.leave(tab, 7));
        assert_eq!(all.start(tab, None), None);
        assert_eq!(all.original(tab), None);
        // An offer that comes too late is none.
        assert_eq!(all.insert(tab, session(7, State::Offered)), None);
        assert_eq!(all.insert(tab, session(8, State::Working)), Some(None));
        assert_eq!(all.insert(tab, session(8, State::Offered)), None);
        assert_eq!(all.get(tab).unwrap().state, State::Working);
    }

    #[test]
    fn a_newer_choice_ends_older_work() {
        let (tab, mut all) = (ItemId::generate(), Sessions::new());
        all.insert(tab, session(1, State::Offered));
        let (first, start) = all.start(tab, None).unwrap();
        assert_eq!(start, Start::Resume);
        let (second, start) = all.start(tab, find("de")).unwrap();
        assert_eq!(start, Start::Afresh);
        assert!(all.current(tab, first).is_none());
        assert!(all.current(tab, second).is_some());
        all.original(tab).unwrap();
        assert!(all.current(tab, second).is_none());
        assert_eq!(all.get(tab).unwrap().state, State::Original);
        // A document opened later in the same tab shares no run with this one.
        all.leave(tab, 1);
        all.insert(tab, session(2, State::Offered));
        assert!(all.current(tab, second).is_none());
        let (third, _) = all.start(tab, None).unwrap();
        assert!(third > second);
    }

    #[test]
    fn work_goes_on_in_sight_only_where_it_waited() {
        let (tab, mut all) = (ItemId::generate(), Sessions::new());
        all.insert(tab, session(1, State::Offered));
        assert!(!all.shown(tab, 1));
        let (run, _) = all.start(tab, None).unwrap();
        all.current(tab, run).unwrap().waiting = true;
        assert!(!all.shown(tab, 2));
        assert!(all.shown(tab, 1));
        assert_eq!(all.get(tab).unwrap().shown, 2);
        all.original(tab);
        assert!(!all.shown(tab, 1));
    }

    #[test]
    fn offers_make_room_first_and_can_be_withdrawn() {
        let mut all = Sessions::new();
        let tabs: Vec<_> = (0..MOST).map(|_| ItemId::generate()).collect();
        for (index, tab) in tabs.iter().enumerate() {
            let state = if index == 5 {
                State::Offered
            } else {
                State::Translated
            };
            assert_eq!(all.insert(*tab, session(1, state)), Some(None));
        }
        assert_eq!(
            all.insert(tabs[3], session(2, State::Translated)),
            Some(None)
        );
        let new = ItemId::generate();
        assert_eq!(
            all.insert(new, session(1, State::Offered)),
            Some(Some(tabs[5]))
        );
        assert_eq!(all.by_tab.len(), MOST);
        assert_eq!(all.withdraw(|_| true), []);
        assert_eq!(all.withdraw(|_| false), [new]);
        assert_eq!(all.by_tab.len(), MOST - 1);
    }

    #[test]
    fn debug_names_no_site() {
        let shown = format!("{:?}", session(1, State::Offered));
        assert!(!shown.contains("example"));
    }
}
