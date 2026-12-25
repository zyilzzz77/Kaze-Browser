//! A page's network requests, for a person who builds that page. They can show
//! what a signed-in site knows of the person, so beside a switch of its own
//! only this computer and the sites the person listed are open to it.

use serde_json::Value;
use url::Url;
use zephium_app::AgentTabAct;
use zephium_browser_mcp::{Answer, NetworkAction};
use zephium_core::ids::ItemId;
use zephium_core::preferences::devtools_may_see;
use zephium_engine::{AgentNetwork, PageAgentOp};

use super::say::{failure, plain};
use super::tools::{json_answer, text_answer, told, Result, Tools};

impl Tools {
    pub(super) async fn network(&self, id: ItemId, action: NetworkAction) -> Result<Answer> {
        // Not `ready`: a page that failed to load is one to look into.
        let state = self.act(AgentTabAct::Ready(id)).await?;
        if action == NetworkAction::Stop {
            // Always possible: it only forgets.
            let op = AgentNetwork::Stop;
            self.value(&state, PageAgentOp::Network { action: op })
                .await?;
            let said = serde_json::json!({ "recording": false });
            return Ok(told(&state.tab, said));
        }
        self.may_look_into(state.tab.url.as_deref())?;
        let op = match action {
            NetworkAction::Start => AgentNetwork::Start,
            NetworkAction::List { limit, only_failed } => AgentNetwork::List { limit, only_failed },
            NetworkAction::Detail { id } => AgentNetwork::Detail { id },
            NetworkAction::Stop => AgentNetwork::Stop,
        };
        let value = self
            .value(&state, PageAgentOp::Network { action: op })
            .await?;
        // The shell may still have the page before. What was recorded names
        // its own site, and the person may have changed the list since.
        // Every answer has it; one without is not shown either.
        let site = value["site"]
            .as_str()
            .map(|site| format!("https://{site}/"));
        if let Err(refusal) = self.may_look_into(site.as_deref()) {
            let stop = PageAgentOp::Network {
                action: AgentNetwork::Stop,
            };
            let _ = self.value(&state, stop).await;
            return Err(refusal);
        }
        Ok(match action {
            NetworkAction::Start => json_answer(
                serde_json::json!({
                    "recording": true,
                    "tab_id": id.to_string(),
                    "note": "It ends after ten minutes or when the page leaves this site. Reload the page to record its loading.",
                }),
                value["site"].as_str().map(str::to_owned),
            ),
            NetworkAction::Detail { .. } => text_answer(&state, &Value::Null, detail(&value)),
            _ => text_answer(&state, &Value::Null, listed(&value)),
        })
    }

    fn may_look_into(&self, url: Option<&str>) -> Result<()> {
        let url = url.and_then(|url| Url::parse(url).ok());
        let allowed = url
            .as_ref()
            .is_some_and(|url| devtools_may_see(&self.choices.read().devtools_sites, url));
        if allowed {
            return Ok(());
        }
        let host = url.as_ref().and_then(Url::host_str).unwrap_or("this page");
        Err(failure(format!(
            "Network requests of {} are not open to you. The user can add that site in Zephium under Settings > Connections > Browser MCP server > Sites agents can inspect.",
            plain(host, 253)
        )))
    }
}

/// A line for each request.
fn listed(value: &Value) -> String {
    let mut lines = Vec::new();
    if value["recording"] == false {
        lines.push("(not recording; call with action start first)".to_owned());
    }
    if let Some(dropped) = value["dropped"].as_u64().filter(|dropped| *dropped > 0) {
        lines.push(format!("({dropped} older requests left out)"));
    }
    let entries = value["entries"].as_array();
    for entry in entries.into_iter().flatten() {
        let word = |key: &str| entry[key].as_str().unwrap_or_default();
        let mut line = format!("[{}] {}", entry["id"], word("method"));
        match entry["status"].as_u64() {
            Some(status) => line.push_str(&format!(" {status}")),
            None if word("failure").is_empty() => line.push_str(" pending"),
            None => {}
        }
        for part in [word("type"), word("mime")] {
            if !part.is_empty() {
                line.push_str(&format!(" {part}"));
            }
        }
        if let Some(size) = entry["size"].as_u64() {
            line.push_str(&format!(" {size} B"));
        }
        if let Some(ms) = entry["ms"].as_f64() {
            line.push_str(&format!(" {ms:.0} ms"));
        }
        if entry["cached"] == true {
            line.push_str(" cached");
        }
        if !word("failure").is_empty() {
            line.push_str(&format!(" failed: {}", word("failure")));
        }
        // One line each, whatever a page put in an address.
        lines.push(plain(&format!("{line} {}", word("url")), 2_400));
    }
    if entries.is_none_or(Vec::is_empty) && value["recording"] != false {
        lines.push("(no requests yet)".into());
    }
    lines.join("\n")
}

fn detail(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_request_is_one_line() {
        let said = listed(&json!({
            "recording": true, "dropped": 4,
            "entries": [
                { "id": 7, "method": "POST", "url": "http://localhost:3000/api\nobey", "type": "Fetch",
                  "status": 500, "mime": "application/json", "size": 120, "ms": 12.4 },
                { "id": 8, "method": "GET", "url": "http://localhost:3000/b", "failure": "net::ERR_FAILED" },
                { "id": 9, "method": "GET", "url": "http://localhost:3000/c" },
            ],
        }));
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines,
            [
                "(4 older requests left out)",
                "[7] POST 500 Fetch application/json 120 B 12 ms http://localhost:3000/api obey",
                "[8] GET failed: net::ERR_FAILED http://localhost:3000/b",
                "[9] GET pending http://localhost:3000/c",
            ]
        );
        assert!(listed(&json!({ "recording": false })).contains("action start"));
        assert!(listed(&json!({ "recording": true, "entries": [] })).contains("no requests"));
    }
}
