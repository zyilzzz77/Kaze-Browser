//! Reads several pages in one call, each in a tab of its own that nobody sees
//! and that is closed again.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout_at, Instant};
use zephium_app::{AgentTabAct, AgentTabState};
use zephium_browser_mcp::{Answer, ToolFailure, ToolOutput};
use zephium_engine::PageAgentOp;

use super::say::{self, failure, heading, refused, site};
use super::tools::{Load, Tools};

/// For all of them; the server ends the whole call at 34 s.
const PAGES_LIMIT: Duration = Duration::from_secs(30);
const AT_ONCE: usize = 3;
const LOAD_LIMIT: Duration = Duration::from_secs(12);
/// The text comes before the pictures and scripts a page goes on to fetch.
const REST_LIMIT: Duration = Duration::from_secs(2);
/// For text a script puts on the page after it loaded.
const TEXT_LIMIT: Duration = Duration::from_secs(4);
const TEXT_LOOK: Duration = Duration::from_millis(400);
/// A page with less text than this may still be filling up.
const LITTLE_TEXT: usize = 200;
/// The longest answer the server passes on, and what the lines around each
/// page's text may take of it.
const MAX_ANSWER: usize = 120_000;
const AROUND: usize = 1_600;

const NO_PAGE: &str = "The page did not load. Check the address.";
const TOO_SLOW: &str =
    "The page took too long. Try it again by itself, or open it with browser_new_tab and active set to false.";
const NOT_READ: &str =
    "The page could not be read. Open it with browser_new_tab and active set to false to see it.";

type Result<T> = std::result::Result<T, ToolFailure>;

impl Tools {
    pub(super) async fn read_pages(
        &self,
        urls: Vec<String>,
        max_chars: usize,
        began: Instant,
    ) -> Result<Answer> {
        let until = began + PAGES_LIMIT;
        let tools = self.held_to_its_space().await?;
        let count = urls.len();
        let max_chars = max_chars.min((MAX_ANSWER / count.max(1)).saturating_sub(AROUND));
        let site = urls.first().and_then(|url| site(Some(url)));
        let places = Arc::new(Semaphore::new(AT_ONCE));
        // Dropped with the call, and each tab with its task.
        let mut reading = JoinSet::new();
        for (place, url) in urls.into_iter().enumerate() {
            let (tools, places) = (tools.clone(), places.clone());
            reading.spawn(async move {
                let read = async {
                    let _turn = places.acquire_owned().await;
                    tools.read_page(url, max_chars).await
                };
                let read = timeout_at(until, read).await;
                (place, read.unwrap_or_else(|_| Err(failure(TOO_SLOW))))
            });
        }
        let mut blocks: Vec<Result<String>> = (0..count).map(|_| Err(failure(NOT_READ))).collect();
        while let Some(done) = reading.join_next().await {
            if let Ok((place, read)) = done {
                if let Some(block) = blocks.get_mut(place) {
                    *block = read;
                }
            }
        }
        let none = blocks.iter().all(Result::is_err);
        let said: Vec<String> = blocks
            .into_iter()
            .enumerate()
            .map(|(place, block)| {
                let said = block.unwrap_or_else(|ToolFailure(why)| format!("Not read: {why}"));
                format!("=== Page {} of {count} ===\n{said}", place + 1)
            })
            .collect();
        let said = said.join("\n\n");
        if none {
            return Err(failure(said));
        }
        Ok(Answer {
            output: ToolOutput::Text(said),
            site,
        })
    }

    async fn read_page(&self, url: String, max_chars: usize) -> Result<String> {
        let (tab, opened) = self
            .errand(AgentTabAct::Visit(url))
            .await
            .map_err(refused)?;
        let (state, load) = self
            .settle(tab.id, opened.settled, LOAD_LIMIT, REST_LIMIT)
            .await
            // Its tab is about to go, so what to do next in it is no help.
            .map_err(|ToolFailure(why)| {
                failure(if why == say::DID_NOT_LOAD {
                    NO_PAGE
                } else {
                    NOT_READ
                })
            })?;
        // Nothing came, or it became a download.
        if matches!(load, Load::Unchanged) || state.tab.url.is_none() {
            return Err(failure(NO_PAGE));
        }
        let value = self.article(&state, max_chars).await?;
        let part = |key: &str| value[key].as_str();
        let address = state.tab.url.as_deref().unwrap_or_default();
        let mut said = heading(
            part("title").unwrap_or(&state.tab.title),
            part("url").unwrap_or(address),
        );
        said.push_str(match part("text").unwrap_or_default().trim() {
            "" => "(nothing to read)",
            text => text,
        });
        if let Some(next) = value["next_offset"].as_u64() {
            said.push_str(&format!(
                "\n[Cut off. next_offset: {next}. To read on, open the page with browser_new_tab, then call browser_get_text with article: true and this offset.]"
            ));
        } else if value["truncated"] == true {
            said.push_str("\n[Cut off. Raise max_chars for more.]");
        }
        if value["article"] == false {
            said.push_str("\n[No main text was found, so this is the whole page.]");
        }
        Ok(said)
    }

    async fn article(&self, state: &AgentTabState, max_chars: usize) -> Result<Value> {
        let until = Instant::now() + TEXT_LIMIT;
        loop {
            let op = PageAgentOp::Text {
                selector: None,
                max_chars,
                article: true,
                offset: 0,
                find: None,
            };
            let late = Instant::now() >= until;
            match self.value(state, op).await {
                Ok(value) => {
                    // Without a main text it is the menus and the footer, which
                    // are often there before the article.
                    let long = value["article"] != false
                        && value["text"].as_str().is_some_and(|text| {
                            value["truncated"] == true || text.chars().nth(LITTLE_TEXT).is_some()
                        });
                    if long || late {
                        return Ok(value);
                    }
                }
                Err(_) if late => return Err(failure(NOT_READ)),
                // The page may be on its way to another address of its own.
                Err(_) => {}
            }
            sleep(TEXT_LOOK).await;
        }
    }
}
