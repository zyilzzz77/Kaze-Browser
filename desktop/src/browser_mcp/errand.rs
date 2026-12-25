//! Tabs an agent opens for one purpose, behind the others, that go again when
//! it is served: a search, or a page to read.

use std::sync::Arc;

use tokio::time::{sleep, Duration};
use zephium_app::{AgentSpace, AgentTabAct, AgentTabRefusal, AgentTabReply, AgentTabState};
use zephium_browser_mcp::ToolFailure;
use zephium_core::ids::ItemId;

use super::say::refused;
use super::tools::Tools;
use super::Choices;

/// How often closing is tried while the shell has too much to do.
const CLOSE_TRIES: usize = 10;
const CLOSE_AGAIN: Duration = Duration::from_millis(500);

/// Dropped, the tab closes, whatever became of the call; the agent may have
/// hung up at any point.
pub(super) struct ErrandTab {
    tools: Tools,
    pub(super) id: ItemId,
    pub(super) keep: bool,
}

impl Drop for ErrandTab {
    fn drop(&mut self) {
        if !self.keep {
            let (browser, id) = (self.tools.browser.clone(), self.id);
            let space = self.tools.choices.read().space;
            // Asked at once; there is no one left to tell.
            let mut asked = browser.tabs(space, AgentTabAct::Close(id));
            let Ok(runtime) = tokio::runtime::Handle::try_current() else {
                return;
            };
            runtime.spawn(async move {
                for _ in 1..CLOSE_TRIES {
                    let answer = asked.await;
                    let later = matches!(
                        answer,
                        Err(AgentTabRefusal::Busy | AgentTabRefusal::Unavailable)
                    );
                    if !later || browser.closing() {
                        return;
                    }
                    sleep(CLOSE_AGAIN).await;
                    asked = browser.tabs(space, AgentTabAct::Close(id));
                }
                let _ = asked.await;
            });
        }
    }
}

impl Tools {
    /// Held to the Space of this moment: the person may switch Spaces while
    /// the errand runs, and its tabs are to be found again.
    pub(super) async fn held_to_its_space(&self) -> Result<Self, ToolFailure> {
        let AgentTabReply::Tabs(tabs) = self.ask(AgentTabAct::List).await? else {
            return Err(refused(AgentTabRefusal::Unavailable));
        };
        let mut settings = self.choices.read();
        settings.space = AgentSpace::Pinned(tabs.space);
        Ok(Self {
            choices: Arc::new(Choices::new(settings)),
            ..self.clone()
        })
    }

    /// Opens the tab. Runs on its own, so that a call cancelled before the
    /// shell answered does not leave a tab nobody knows of.
    pub(super) async fn errand(
        &self,
        act: AgentTabAct,
    ) -> Result<(ErrandTab, AgentTabState), AgentTabRefusal> {
        let tools = self.clone();
        let (tell, told) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let opened = match tools.shell(act).await {
                Ok(AgentTabReply::Tab(state)) => {
                    let tab = ErrandTab {
                        id: state.tab.id,
                        tools,
                        keep: false,
                    };
                    Ok((tab, state))
                }
                Ok(AgentTabReply::Tabs(_)) => Err(AgentTabRefusal::Unavailable),
                Err(refusal) => Err(refusal),
            };
            // Not taken, it is dropped here and the tab closes.
            drop(tell.send(opened));
        });
        told.await.unwrap_or(Err(AgentTabRefusal::Unavailable))
    }
}
