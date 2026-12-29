//! The browser as the tools see it: the shell, which decides what tabs an
//! agent may reach, and the pages in them. Tests put their own in its place.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use tauri::{AppHandle, Manager as _};
use zephium_app::{AgentSpace, AgentTabAct, AgentTabAnswer, AgentTabRefusal, Handle};
use zephium_core::ids::{ItemId, ProfileId, SpaceId};
use zephium_engine::{PageAgentFailure, PageAgentOp, PageAgentReply, WebviewEngine};

use crate::prism_downloads::RecentCompletedDownload;
use crate::{shutdown_started, MAIN_LABEL};

pub(super) type Pending<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub(super) type PageAnswer = Result<PageAgentReply, PageAgentFailure>;

pub(super) trait Browser: Send + Sync + 'static {
    /// Asks at once; dropping the answer does not take the act back.
    fn tabs(&self, space: AgentSpace, act: AgentTabAct) -> Pending<AgentTabAnswer>;
    /// Dropping the answer stops the request before its next step.
    fn page(&self, tab: ItemId, storage: ProfileId, op: PageAgentOp) -> Pending<PageAnswer>;
    /// Where the downloads of that Space go, unless that cannot be told.
    fn download_folder(&self, storage: ProfileId) -> Pending<Option<PathBuf>>;
    /// Recent completed downloads of a non-private Space (safe metadata only).
    fn recent_downloads(
        &self,
        space: SpaceId,
        limit: usize,
    ) -> Pending<Vec<RecentCompletedDownload>>;
    fn closing(&self) -> bool;
    /// The person is asked for something and may be looking elsewhere.
    fn call_attention(&self);
}

pub(super) struct LiveBrowser {
    pub(super) app: AppHandle,
    pub(super) shell: Handle,
    pub(super) engine: Weak<WebviewEngine>,
}

impl LiveBrowser {
    pub(super) fn new(app: AppHandle, shell: Handle, engine: &Arc<WebviewEngine>) -> Self {
        Self {
            app,
            shell,
            engine: Arc::downgrade(engine),
        }
    }
}

impl Browser for LiveBrowser {
    fn tabs(&self, space: AgentSpace, act: AgentTabAct) -> Pending<AgentTabAnswer> {
        if self.closing() {
            return Box::pin(std::future::ready(Err(AgentTabRefusal::Unavailable)));
        }
        Box::pin(self.shell.agent_tabs(space, act))
    }

    fn page(&self, tab: ItemId, storage: ProfileId, op: PageAgentOp) -> Pending<PageAnswer> {
        let Some(engine) = self.engine.upgrade().filter(|_| !self.closing()) else {
            return Box::pin(std::future::ready(Err(PageAgentFailure::Unavailable)));
        };
        let (reply, answer) = tokio::sync::oneshot::channel();
        let ticket = engine.page_agent(tab, storage, op, move |result| {
            // Nobody listens once the agent cancelled.
            let _ = reply.send(result);
        });
        Box::pin(async move {
            let _ticket = ticket;
            answer.await.unwrap_or(Err(PageAgentFailure::Unavailable))
        })
    }

    fn download_folder(&self, storage: ProfileId) -> Pending<Option<PathBuf>> {
        Box::pin(crate::prism_downloads::destination_of(storage))
    }

    fn recent_downloads(
        &self,
        space: SpaceId,
        limit: usize,
    ) -> Pending<Vec<RecentCompletedDownload>> {
        if self.closing() {
            return Box::pin(std::future::ready(Vec::new()));
        }
        Box::pin(crate::prism_downloads::recent_completed_for_space(
            self.shell.clone(),
            space,
            limit,
        ))
    }

    fn closing(&self) -> bool {
        shutdown_started(&self.app)
    }

    fn call_attention(&self) {
        let app = self.app.clone();
        let _ = self.app.run_on_main_thread(move || {
            if crate::focus_alerts::in_front(&app) {
                return;
            }
            if let Some(window) = app.get_webview_window(MAIN_LABEL) {
                let _ =
                    window.request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        });
    }
}
