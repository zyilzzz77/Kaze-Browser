//! A browser for tests: tabs that load after a few looks, and pages that
//! answer as a test tells them to.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::json;
use tokio::sync::Notify;
use zephium_app::{
    AgentSpace, AgentTab, AgentTabAct, AgentTabAnswer, AgentTabRefusal, AgentTabReply,
    AgentTabState, AgentTabs,
};
use zephium_core::ids::{ItemId, ProfileId, SpaceId};
use zephium_core::search::SearchAge;
use zephium_engine::{PageAgentOp, PageAgentReply};

use super::browser::{Browser, PageAnswer, Pending};
use super::connection::ConnectionFile;
use super::handoff::Asks;
use super::service::{Supervisor, Task};
use super::tools::{Tools, Turns};
use super::{Choices, Settings};
use crate::prism_downloads::RecentCompletedDownload;

type Page = Box<dyn FnMut(&PageAgentOp) -> PageAnswer + Send>;
type Refuse = Box<dyn Fn(&AgentTabAct) -> Option<AgentTabRefusal> + Send>;

pub(super) struct World {
    pub(super) space: SpaceId,
    pub(super) storage: ProfileId,
    pub(super) tabs: Vec<AgentTabState>,
    pub(super) acts: Vec<(AgentSpace, AgentTabAct)>,
    pub(super) ops: Vec<PageAgentOp>,
    pub(super) page: Page,
    /// Refuses whatever this says no to.
    pub(super) refuse: Refuse,
    /// Looks at a tab before a load that began has ended.
    pub(super) looks: u32,
    pub(super) loading: Vec<(ItemId, u32, String)>,
    pub(super) attention: u32,
    pub(super) closing: bool,
    pub(super) folder: Option<PathBuf>,
    pub(super) downloads: Vec<RecentCompletedDownload>,
}

#[derive(Clone)]
pub(super) struct Fake(Arc<Mutex<World>>);

pub(super) fn tab(
    url: Option<&str>,
    active: bool,
    live: bool,
    storage: ProfileId,
) -> AgentTabState {
    AgentTabState {
        tab: AgentTab {
            id: ItemId::generate(),
            title: "A page".into(),
            url: url.map(str::to_owned),
            active,
            loading: false,
            discarded: !live && url.is_some(),
        },
        storage_profile: storage,
        can_go_back: false,
        can_go_forward: false,
        live,
        failed: false,
        settled: 1,
    }
}

impl Fake {
    /// One Space with a page in front.
    pub(super) fn new() -> Self {
        let storage = ProfileId::generate();
        Self(Arc::new(Mutex::new(World {
            space: SpaceId::generate(),
            storage,
            tabs: vec![tab(
                Some("https://example.com/inbox?id=1"),
                true,
                true,
                storage,
            )],
            acts: Vec::new(),
            ops: Vec::new(),
            page: Box::new(|_| Ok(PageAgentReply::Value(json!({ "text": "Hello" })))),
            refuse: Box::new(|_| None),
            looks: 3,
            loading: Vec::new(),
            attention: 0,
            closing: false,
            folder: Some("downloads".into()),
            downloads: Vec::new(),
        })))
    }

    pub(super) fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }

    pub(super) fn answering(
        self,
        page: impl FnMut(&PageAgentOp) -> PageAnswer + Send + 'static,
    ) -> Self {
        self.world().page = Box::new(page);
        self
    }

    /// Without a server, and nobody who starts one.
    pub(super) fn tools(&self) -> Tools {
        let nowhere = ConnectionFile::of(std::path::Path::new("nowhere"));
        self.tools_of(nowhere, |_| {}).0
    }

    /// With the task that keeps the server and `file`.
    pub(super) fn tools_of(&self, file: ConnectionFile, own_port: fn(u16)) -> (Tools, Task) {
        let changed = Arc::new(Notify::new());
        let asks = Asks::new(changed.clone());
        let (supervisor, task) =
            Supervisor::new(file, asks.clone(), changed.clone(), true, own_port);
        let tools = Tools {
            browser: Arc::new(self.clone()),
            choices: Arc::new(Choices::new(Settings::read(|_| None))),
            asks,
            changed,
            turns: Turns::default(),
            opened: super::yours::Opened::default(),
            supervisor,
            started: Arc::new(true.into()),
        };
        (tools, task)
    }
}

impl World {
    pub(super) fn count(&self, wanted: impl Fn(&AgentTabAct) -> bool) -> usize {
        self.acts.iter().filter(|(_, act)| wanted(act)).count()
    }

    pub(super) fn load(&mut self, id: ItemId, url: &str) {
        self.loading.push((id, self.looks, url.to_owned()));
        let tab = self.tabs.iter_mut().find(|state| state.tab.id == id);
        tab.unwrap().tab.loading = true;
    }

    /// One look closer to the end of a load.
    fn look(&mut self, id: ItemId) {
        let Some(place) = self.loading.iter().position(|load| load.0 == id) else {
            return;
        };
        self.loading[place].1 = self.loading[place].1.saturating_sub(1);
        if self.loading[place].1 > 0 {
            return;
        }
        let (_, _, url) = self.loading.remove(place);
        let state = self.tabs.iter_mut().find(|state| state.tab.id == id);
        let state = state.unwrap();
        state.tab.loading = false;
        state.tab.url = Some(url);
        state.tab.discarded = false;
        state.live = true;
        state.settled += 1;
    }

    fn act(&mut self, act: &AgentTabAct) -> AgentTabAnswer {
        if let Some(refusal) = (self.refuse)(act) {
            return Err(refusal);
        }
        let known = |id: &ItemId| self.tabs.iter().any(|state| state.tab.id == *id);
        let id = match act {
            AgentTabAct::List => return Ok(self.list()),
            AgentTabAct::Open { url, .. } => {
                let opened = tab(None, false, false, self.storage);
                let id = opened.tab.id;
                self.tabs.push(opened);
                self.load(id, url);
                id
            }
            AgentTabAct::Search { query, since } => {
                let opened = tab(None, false, false, self.storage);
                let id = opened.tab.id;
                self.tabs.push(opened);
                // Only one of the ages has a parameter here.
                let age = since.filter(|age| *age == SearchAge::Week);
                let age = age.map(|_| "&df=w").unwrap_or_default();
                self.load(id, &format!("https://search.example/?q={query}{age}"));
                id
            }
            AgentTabAct::Visit(url) => {
                let opened = tab(None, false, false, self.storage);
                let id = opened.tab.id;
                self.tabs.push(opened);
                self.load(id, url);
                id
            }
            AgentTabAct::Focus(id)
            | AgentTabAct::Close(id)
            | AgentTabAct::Navigate(id, _)
            | AgentTabAct::Back(id)
            | AgentTabAct::Forward(id)
            | AgentTabAct::Reload(id)
            | AgentTabAct::Ready(id) => {
                if !known(id) {
                    return Err(AgentTabRefusal::NotFound);
                }
                *id
            }
        };
        match act {
            AgentTabAct::Close(_) => {
                self.tabs.retain(|state| state.tab.id != id);
                return Ok(self.list());
            }
            AgentTabAct::Navigate(_, url) => self.load(id, url),
            AgentTabAct::Back(_) | AgentTabAct::Forward(_) | AgentTabAct::Reload(_) => {
                self.load(id, "https://example.com/other");
            }
            AgentTabAct::Focus(_) => {
                for state in &mut self.tabs {
                    state.tab.active = state.tab.id == id;
                }
            }
            AgentTabAct::Ready(_) => {
                let asleep = self
                    .tabs
                    .iter()
                    .find(|state| state.tab.id == id && state.tab.discarded && !state.tab.loading)
                    .and_then(|state| state.tab.url.clone());
                match asleep {
                    Some(url) => self.load(id, &url),
                    None => self.look(id),
                }
            }
            _ => {}
        }
        let state = self.tabs.iter().find(|state| state.tab.id == id);
        Ok(AgentTabReply::Tab(state.unwrap().clone()))
    }

    fn list(&self) -> AgentTabReply {
        AgentTabReply::Tabs(AgentTabs {
            space: self.space,
            space_name: "Home".into(),
            tabs: self.tabs.iter().map(|state| state.tab.clone()).collect(),
        })
    }
}

impl Browser for Fake {
    fn tabs(&self, space: AgentSpace, act: AgentTabAct) -> Pending<AgentTabAnswer> {
        let mut world = self.world();
        let answer = world.act(&act);
        world.acts.push((space, act));
        Box::pin(async move {
            tokio::task::yield_now().await;
            answer
        })
    }

    fn page(&self, tab: ItemId, storage: ProfileId, op: PageAgentOp) -> Pending<PageAnswer> {
        let mut world = self.world();
        assert_eq!(storage, world.storage, "the identity the shell gave");
        assert!(world.tabs.iter().any(|state| state.tab.id == tab));
        let answer = (world.page)(&op);
        world.ops.push(op);
        Box::pin(async move {
            tokio::task::yield_now().await;
            answer
        })
    }

    fn download_folder(&self, _: ProfileId) -> Pending<Option<PathBuf>> {
        Box::pin(std::future::ready(self.world().folder.clone()))
    }

    fn recent_downloads(
        &self,
        _space: SpaceId,
        limit: usize,
    ) -> Pending<Vec<RecentCompletedDownload>> {
        let items = self.world().downloads.iter().take(limit).cloned().collect();
        Box::pin(std::future::ready(items))
    }

    fn closing(&self) -> bool {
        self.world().closing
    }

    fn call_attention(&self) {
        self.world().attention += 1;
    }
}
