//! 100% Blind-Fill Saved Payment Card tools (`browser_list_payment_cards` &
//! `browser_fill_payment_card`).
//!
//! Security invariants:
//! - `browser_list_payment_cards` returns ONLY sanitized metadata (`card_id`,
//!   `label`, `cardholder_masked`, `brand`, `last4`, `exp_year`, `has_cvv`).
//! - `browser_fill_payment_card` rejects non-`https://` pages and internal
//!   browser pages BEFORE any prompt or decryption.
//! - Requires a **strict single-use** native `McpAsks` approval card showing
//!   exact `https://<host>`, `brand •••• last4`, and explicit `fill_cvv` flag.
//! - Decryption occurs strictly inside Rust DPAPI (`Zeroizing` buffers) and is
//!   dispatched directly to the main UI thread (`WebviewEngine::blind_fill_payment_card`).
//! - ZERO digits of PAN, CVV, or full expiry ever cross to MCP or logs.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::time::Instant;
use url::Url;
use zephium_app::{AgentTabAct, AgentTabReply};
use zephium_browser_mcp::{Answer, Caller, ToolOutput};
use zephium_core::autofill::NormalizedOrigin;

use super::commands::BrowserMcpAskKind;
use super::handoff::{Reply, Wanted};
use super::say::{self, failure, plain, site};
use super::tools::{Result, Tools};
use crate::autofill::{self, SafeCardMeta};

const PAYMENT_CONSENT_LIMIT: Duration = Duration::from_secs(40);

/// Validates that `raw_url` is strictly `https://` with a valid host (rejects
/// `http://`, `file://`, `kaze://`, `zephium://`, `about:`, and empty URLs).
pub(super) fn validate_https_checkout_origin(raw_url: Option<&str>) -> Result<(String, String)> {
    let raw = raw_url
        .ok_or_else(|| failure("Payment card fill requires an active HTTPS checkout page."))?;
    let parsed = Url::parse(raw)
        .map_err(|_| failure("Payment card fill requires a valid HTTPS checkout page."))?;
    if parsed.scheme() != "https" {
        return Err(failure(
            "Payment card fill is refused on non-HTTPS pages. Only https:// checkout pages are allowed.",
        ));
    }
    let origin = NormalizedOrigin::from_url(raw)
        .map_err(|_| failure("Payment card fill is refused on this page origin."))?;
    let host = origin.host();
    if host.is_empty() {
        return Err(failure("Payment card fill requires a valid HTTPS host."));
    }
    Ok((origin.as_str().to_owned(), host))
}

fn format_card_metadata(cards: &[SafeCardMeta]) -> Value {
    let list: Vec<Value> = cards
        .iter()
        .map(|c| {
            json!({
                "card_id": c.id,
                "label": plain(&c.label, 80),
                "cardholder_masked": plain(&c.cardholder_masked, 60),
                "brand": plain(&c.brand, 32),
                "last4": plain(&c.last4, 4),
                "exp_year": c.exp_year,
                "kind": c.kind,
                "has_cvv": c.has_cvv,
            })
        })
        .collect();
    json!({
        "count": list.len(),
        "cards": list,
        "note": "Only non-secret card metadata is returned. Use browser_fill_payment_card for consent-gated blind fill.",
    })
}

fn format_blind_fill_result(fields_filled: &[&'static str], host: &str) -> Value {
    json!({
        "filled": true,
        "origin_host": host,
        "fields_filled": fields_filled,
    })
}

impl Tools {
    pub(super) async fn list_payment_cards(&self) -> Result<Answer> {
        // Resolve the active Space's storage_profile through the shell.
        let AgentTabReply::Tabs(tabs) = self.ask(AgentTabAct::List).await? else {
            return Err(failure("Could not resolve active Space for payment cards."));
        };
        let Some(first_tab) = tabs.tabs.first() else {
            return Ok(Answer {
                output: ToolOutput::Json(format_card_metadata(&[])),
                site: None,
            });
        };
        let state = self.act(AgentTabAct::Ready(first_tab.id)).await?;
        let storage_profile = state.storage_profile;
        let cards =
            tokio::task::spawn_blocking(move || autofill::list_cards_metadata(storage_profile))
                .await
                .unwrap_or_default();
        Ok(Answer {
            output: ToolOutput::Json(format_card_metadata(&cards)),
            site: None,
        })
    }

    pub(super) async fn fill_payment_card(
        &self,
        caller: Caller,
        tab: Option<String>,
        card_id: String,
        card_label: Option<String>,
        fill_cvv: bool,
    ) -> Result<Answer> {
        let id = self.resolve(tab.as_deref()).await?;
        let state = self.ready(id).await?;
        // 1. Hard-reject non-HTTPS or internal pages BEFORE any ask or decryption.
        let (expected_origin, host) = validate_https_checkout_origin(state.tab.url.as_deref())?;

        // 2. Look up non-secret metadata so the confirmation card shows exact
        //    brand + `•••• last4` before any DPAPI decryption ever happens.
        let storage_profile = state.storage_profile;
        let cid = card_id.clone();
        let meta = tokio::task::spawn_blocking(move || {
            autofill::list_cards_metadata(storage_profile)
                .into_iter()
                .find(|c| c.id == cid)
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(|| {
            failure(
                "Saved payment card not found in this Space. Call browser_list_payment_cards first.",
            )
        })?;

        let display_label = card_label
            .filter(|l| !l.trim().is_empty())
            .unwrap_or_else(|| meta.label.clone());
        let will_fill_cvv = fill_cvv && meta.has_cvv;

        // 3. STRICT SINGLE-USE native user consent card (never cached).
        let wanted = Wanted {
            kind: BrowserMcpAskKind::PaymentFill,
            app: caller.app,
            session: caller.session,
            client: caller.client,
            tab: Some(id),
            site: Some(host.clone()),
            message: String::new(),
            reason: None,
            upload: None,
            card_brand: Some(plain(&meta.brand, 32)),
            card_last4: Some(plain(&meta.last4, 4)),
            card_label: Some(plain(&display_label, 80)),
            fill_cvv: will_fill_cvv,
            sender_filter: None,
            single_use: true,
        };
        let waiting = self
            .asks
            .ask(wanted, self.supervisor.is_pairing())
            .map_err(say::not_asked)?;
        if waiting.is_new() {
            let _ = self.shell(AgentTabAct::Focus(id)).await;
            self.browser.call_attention();
        }
        let deadline = Instant::now() + PAYMENT_CONSENT_LIMIT;
        match waiting.until_strict(deadline).await {
            Reply::Done => {}
            Reply::Declined | Reply::Waiting => {
                return Err(failure(
                    "The user declined or did not approve filling the payment card.",
                ));
            }
            Reply::Withdrawn => return Err(failure(say::WITHDRAWN)),
        }

        // 4. Re-verify tab URL is still the exact approved HTTPS origin.
        let latest = self.ready(id).await?;
        let (latest_origin, _) = validate_https_checkout_origin(latest.tab.url.as_deref())?;
        if latest_origin != expected_origin {
            return Err(failure(
                "The page origin changed after approval; payment card fill aborted.",
            ));
        }

        // 5. Decrypt via DPAPI inside Rust & blind-fill on UI thread.
        let cid_fill = card_id;
        let origin_fill = expected_origin;
        let fields_filled = tokio::task::spawn_blocking(move || {
            autofill::blind_fill_card(id, storage_profile, origin_fill, &cid_fill, will_fill_cvv)
        })
        .await
        .map_err(|_| failure("Payment blind-fill worker failed."))?
        .map_err(failure)?;

        Ok(Answer {
            output: ToolOutput::Json(format_blind_fill_result(&fields_filled, &host)),
            site: site(latest.tab.url.as_deref()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_http_and_internal_pages_for_payment_fill() {
        for bad in [
            None,
            Some(""),
            Some("http://checkout.example.com/pay"),
            Some("file:///C:/Users/USER/checkout.html"),
            Some("kaze://settings/autofill"),
            Some("zephium://settings/autofill"),
            Some("about:blank"),
        ] {
            assert!(
                validate_https_checkout_origin(bad).is_err(),
                "expected refusal for {bad:?}"
            );
        }
        let (origin, host) =
            validate_https_checkout_origin(Some("https://checkout.tokopedia.com/pay?id=1"))
                .unwrap();
        assert_eq!(origin, "https://checkout.tokopedia.com");
        assert_eq!(host, "checkout.tokopedia.com");
    }

    #[test]
    fn mcp_payment_payloads_contain_zero_pan_cvv_or_full_expiry_digits() {
        let pan = "4111222233334444";
        let cvv = "893";
        let meta = SafeCardMeta {
            id: "card_abc".into(),
            label: "Personal Visa".into(),
            cardholder_masked: "B*** S******".into(),
            brand: "Visa".into(),
            last4: "4444".into(),
            exp_year: 2029,
            kind: "credit",
            has_cvv: true,
        };
        let list_json = format_card_metadata(&[meta]).to_string();
        assert!(!list_json.contains(pan));
        assert!(!list_json.contains("4111"));
        assert!(!list_json.contains(cvv));
        assert!(list_json.contains("4444"));

        let fill_json = format_blind_fill_result(
            &["card_number", "expiry", "name", "cvv"],
            "shop.example.com",
        )
        .to_string();
        assert!(!fill_json.contains(pan));
        assert!(!fill_json.contains("4111"));
        assert!(!fill_json.contains(cvv));
        assert!(fill_json.contains("\"filled\":true"));
    }
}
