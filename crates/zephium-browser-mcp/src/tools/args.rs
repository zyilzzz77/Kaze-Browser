//! Turns a tool call's JSON arguments into a [`ToolCall`], or says what is
//! wrong with them. The sentences name arguments, never their values.
use serde_json::{Map, Value};
use url::Url;

use super::schema::{Field, Kind, Tool};
use super::{
    FetchMode, HistoryAction, HttpMethod, MapsAction, MediaAction, MouseButton, NetworkAction,
    OptionChoice, PageTarget, PauseReason, ReadFrom, ScrollDirection, Since, ToolCall, TravelMode,
    WaitFor,
};
use crate::text::clean_line;

const MAX_URL_CHARS: usize = 8_192;
const MAX_TAB_CHARS: usize = 64;
const MAX_PATH_CHARS: usize = 1_024;

type Checked<T> = Result<T, String>;

pub(crate) fn parse(tool: &'static Tool, given: Map<String, Value>) -> Checked<ToolCall> {
    let mut args = Args { tool, given };
    args.check()?;
    args.build()
}

struct Args {
    tool: &'static Tool,
    given: Map<String, Value>,
}

impl Args {
    /// Leaves only known arguments of the right type, within their limits.
    fn check(&mut self) -> Checked<()> {
        // Many models send null for what they leave out.
        self.given.retain(|_, value| !value.is_null());
        let known = |name: &str| self.tool.fields.iter().any(|field| field.name == name);
        if self.given.keys().any(|name| !known(name)) {
            let names: Vec<_> = self.tool.fields.iter().map(|field| field.name).collect();
            return Err(if names.is_empty() {
                format!("{} takes no arguments.", self.tool.name)
            } else {
                format!(
                    "{} got an argument it does not have. It takes: {}.",
                    self.tool.name,
                    names.join(", ")
                )
            });
        }
        for field in self.tool.fields {
            match self.given.get_mut(field.name) {
                Some(value) => field.check(value)?,
                None if field.required => {
                    return Err(format!("{} needs {}.", self.tool.name, field.name));
                }
                None => {}
            }
        }
        Ok(())
    }

    fn build(&mut self) -> Checked<ToolCall> {
        let tab = self.text("tab_id");
        Ok(match self.tool.name {
            "browser_list_tabs" => ToolCall::ListTabs,
            "browser_new_tab" => ToolCall::NewTab {
                url: self.needed("url")?,
                active: self.flag("active"),
            },
            "browser_switch_tab" => ToolCall::SwitchTab {
                tab: tab.ok_or_else(|| self.missing("tab_id"))?,
            },
            "browser_close_tab" => match (tab, self.list("tab_ids"), self.flag("yours")) {
                (Some(tab), None, false) => ToolCall::CloseTab { tabs: vec![tab] },
                (None, Some(tabs), false) => ToolCall::CloseTab { tabs },
                (None, None, true) => ToolCall::CloseYours,
                _ => return Err(self.one_of("tab_id, tab_ids or yours")),
            },
            "browser_search" => ToolCall::Search {
                query: self.needed("query")?.trim().to_owned(),
                limit: self.size("limit"),
                since: self.text("since").map(|since| match since.as_str() {
                    "day" => Since::Day,
                    "week" => Since::Week,
                    "month" => Since::Month,
                    _ => Since::Year,
                }),
                max_chars: self.size("max_chars"),
                keep_open: self.flag("keep_open"),
            },
            super::READ_PAGES => ToolCall::ReadPages {
                urls: self.list("urls").ok_or_else(|| self.missing("urls"))?,
                max_chars: self.size("max_chars"),
            },
            "browser_navigate" => ToolCall::Navigate {
                tab,
                url: self.needed("url")?,
            },
            "browser_history" => ToolCall::History {
                tab,
                action: match self.needed("action")?.as_str() {
                    "back" => HistoryAction::Back,
                    "forward" => HistoryAction::Forward,
                    _ => HistoryAction::Reload,
                },
            },
            "browser_wait" => ToolCall::Wait {
                tab,
                until: self.wait_for()?,
                timeout_ms: self.number("timeout_ms"),
            },
            "browser_snapshot" => ToolCall::Snapshot {
                tab,
                interactive_only: self.flag("interactive_only"),
                changes_only: self.flag("changes_only"),
                max_chars: self.size("max_chars"),
            },
            "browser_get_text" => ToolCall::GetText {
                tab,
                selector: self.text("selector"),
                max_chars: self.size("max_chars"),
                article: self.flag("article"),
                from: match self.text("find") {
                    Some(_) if self.given.contains_key("offset") => {
                        return Err("Give offset or find, not both.".into())
                    }
                    Some(words) => ReadFrom::Find(words),
                    None => ReadFrom::Offset(self.size("offset")),
                },
            },
            "browser_screenshot" => ToolCall::Screenshot {
                tab,
                target: self.optional_target()?,
            },
            "browser_console_logs" => ToolCall::ConsoleLogs {
                tab,
                limit: self.size("limit"),
            },
            "browser_click" => ToolCall::Click {
                tab,
                target: self.target()?,
                button: match self.text("button").as_deref() {
                    Some("right") => MouseButton::Right,
                    Some("middle") => MouseButton::Middle,
                    _ => MouseButton::Left,
                },
                double: self.flag("double"),
                changes: self.flag("changes"),
                confirm_action: self.flag("confirm_action"),
            },
            "browser_type" => ToolCall::Type {
                tab,
                target: self.target()?,
                text: self.needed("text")?,
                clear: self.flag("clear"),
                submit: self.flag("submit"),
                changes: self.flag("changes"),
                confirm_action: self.flag("confirm_action"),
            },
            "browser_press_key" => ToolCall::PressKey {
                tab,
                key: self.needed("key")?,
                changes: self.flag("changes"),
            },
            "browser_select_option" => ToolCall::SelectOption {
                tab,
                target: self.target()?,
                choice: match (self.text("value"), self.text("label")) {
                    (Some(value), None) => OptionChoice::Value(value),
                    (None, Some(label)) => OptionChoice::Label(label),
                    _ => return Err(self.one_of("value or label")),
                },
                changes: self.flag("changes"),
            },
            "browser_hover" => ToolCall::Hover {
                tab,
                target: self.target()?,
            },
            "browser_scroll" => ToolCall::Scroll {
                tab,
                target: self.optional_target()?,
                direction: match self.needed("direction")?.as_str() {
                    "up" => ScrollDirection::Up,
                    "left" => ScrollDirection::Left,
                    "right" => ScrollDirection::Right,
                    _ => ScrollDirection::Down,
                },
                amount: u32::try_from(self.number("amount")).unwrap_or(u32::MAX),
            },
            "browser_drag" => ToolCall::Drag {
                tab,
                from: either(self.needed("from")?),
                to: either(self.needed("to")?),
            },
            "browser_upload_file" => {
                let paths = match (self.list("paths"), self.list("file_paths")) {
                    (Some(paths), None) | (None, Some(paths)) => paths,
                    _ => return Err(self.one_of("paths or file_paths")),
                };
                ToolCall::UploadFile {
                    tab,
                    target: self.target()?,
                    paths,
                }
            }
            "browser_handle_dialog" => ToolCall::HandleDialog {
                tab,
                accept: self.flag("accept"),
                text: self.text("text"),
            },
            "browser_media" => ToolCall::Media {
                tab,
                action: self.media()?,
            },
            "browser_save_pdf" => ToolCall::SavePdf { tab },
            super::NETWORK => ToolCall::Network {
                tab,
                action: match self.needed("action")?.as_str() {
                    "start" => NetworkAction::Start,
                    "list" => NetworkAction::List {
                        limit: self.size("limit"),
                        only_failed: self.flag("only_failed"),
                    },
                    "detail" if !self.given.contains_key("id") => {
                        return Err(self.missing("id"));
                    }
                    "detail" => NetworkAction::Detail {
                        id: u32::try_from(self.number("id")).unwrap_or(u32::MAX),
                    },
                    _ => NetworkAction::Stop,
                },
            },
            super::EVALUATE => ToolCall::Evaluate {
                tab,
                expression: self.needed("expression")?,
            },
            "browser_request_user_action" => {
                // The person reads this, so it is cleaned like a name.
                let message = clean_line(&self.needed("message")?, usize::MAX);
                if message.is_empty() {
                    return Err(self.missing("message"));
                }
                ToolCall::RequestUserAction {
                    tab,
                    message,
                    timeout_ms: self.number("timeout_ms"),
                }
            }
            "web_fetch" => ToolCall::WebFetch {
                url: self.needed("url")?,
                method: match self.text("method").as_deref() {
                    Some("POST") => HttpMethod::Post,
                    Some("HEAD") => HttpMethod::Head,
                    Some("PUT") => HttpMethod::Put,
                    Some("DELETE") => HttpMethod::Delete,
                    _ => HttpMethod::Get,
                },
                headers: self.headers("headers"),
                body: self.text("body"),
                mode: match self.text("mode").as_deref() {
                    Some("text") => FetchMode::Text,
                    Some("links") => FetchMode::Links,
                    Some("json") => FetchMode::Json,
                    Some("raw") => FetchMode::Raw,
                    Some("metadata") => FetchMode::Metadata,
                    _ => FetchMode::Markdown,
                },
                max_bytes: self.size("max_bytes"),
                timeout_ms: self.number("timeout_ms"),
                follow_redirects: self.flag("follow_redirects"),
            },
            "browser_input_rich" => ToolCall::InputRich {
                tab,
                target: self.target()?,
                text: self.needed("text")?,
                clear_first: self.flag("clear_first"),
                press_enter: self.flag("press_enter"),
                confirm_action: self.flag("confirm_action"),
            },
            "browser_pause_for_human" => {
                let reason = match self.needed("reason")?.as_str() {
                    "captcha" => PauseReason::Captcha,
                    "two_factor" => PauseReason::TwoFactor,
                    "sms_verification" => PauseReason::SmsVerification,
                    "account_review" => PauseReason::AccountReview,
                    _ => PauseReason::ManualStep,
                };
                let instruction = clean_line(&self.needed("instruction")?, 300);
                if instruction.is_empty() {
                    return Err(self.missing("instruction"));
                }
                ToolCall::PauseForHuman {
                    tab,
                    reason,
                    instruction,
                    timeout_secs: self.number("timeout_secs"),
                }
            }
            "browser_list_payment_cards" => ToolCall::ListPaymentCards,
            "browser_fill_payment_card" => ToolCall::FillPaymentCard {
                tab,
                card_id: self.needed("card_id")?.trim().to_owned(),
                card_label: self.text("card_label").map(|l| clean_line(&l, 120)),
                fill_cvv: self.flag("fill_cvv"),
            },
            "browser_check_email_otp" => ToolCall::CheckEmailOtp {
                tab,
                sender_filter: self.text("sender_filter").map(|s| clean_line(&s, 100)),
                max_age_minutes: self.number("max_age_minutes"),
            },
            "browser_maps_research" => {
                let action = match self.needed("action")?.as_str() {
                    "get_directions" => MapsAction::GetDirections,
                    "osm_lookup" => MapsAction::OsmLookup,
                    _ => MapsAction::SearchPlaces,
                };
                let query = self.text("query").map(|q| q.trim().to_owned());
                let origin = self.text("origin").map(|o| o.trim().to_owned());
                let destination = self.text("destination").map(|d| d.trim().to_owned());
                match action {
                    MapsAction::OsmLookup if query.is_none() => {
                        return Err("browser_maps_research with osm_lookup needs query.".into());
                    }
                    MapsAction::GetDirections if origin.is_none() || destination.is_none() => {
                        return Err(
                            "browser_maps_research with get_directions needs origin and destination."
                                .into(),
                        );
                    }
                    _ => {}
                }
                ToolCall::MapsResearch {
                    tab,
                    action,
                    query,
                    origin,
                    destination,
                    travel_mode: match self.text("travel_mode").as_deref() {
                        Some("driving") => TravelMode::Driving,
                        Some("walking") => TravelMode::Walking,
                        Some("two_wheeler") => TravelMode::TwoWheeler,
                        _ => TravelMode::Transit,
                    },
                    max_results: self.size("max_results"),
                }
            }
            _ => return Err("There is no such tool.".into()),
        })
    }

    fn wait_for(&mut self) -> Checked<WaitFor> {
        let ms = self.given.contains_key("ms").then(|| self.number("ms"));
        let quiet_ms = self
            .given
            .contains_key("network_quiet_ms")
            .then(|| self.number("network_quiet_ms"));
        let mut given = [
            self.text("selector").map(WaitFor::Selector),
            self.text("text").map(WaitFor::Text),
            self.text("url_contains").map(WaitFor::UrlContains),
            self.flag("load").then_some(WaitFor::Load),
            self.flag("network_idle")
                .then_some(WaitFor::NetworkIdle { quiet_ms: 500 }),
            quiet_ms.map(|quiet_ms| WaitFor::NetworkIdle { quiet_ms }),
            ms.map(WaitFor::Ms),
        ]
        .into_iter()
        .flatten();
        match (given.next(), given.next()) {
            (Some(until), None) => Ok(until),
            _ => Err(self.one_of(
                "selector, text, url_contains, load, network_idle, network_quiet_ms or ms",
            )),
        }
    }

    fn media(&mut self) -> Checked<MediaAction> {
        let volume = self.given.contains_key("volume");
        let action = self.needed("action")?;
        if volume != (action == "volume") {
            return Err("The action volume, and only that one, needs volume.".into());
        }
        Ok(match action.as_str() {
            "play" => MediaAction::Play,
            "pause" => MediaAction::Pause,
            "mute" => MediaAction::Mute,
            "unmute" => MediaAction::Unmute,
            "volume" => MediaAction::Volume(u8::try_from(self.number("volume")).unwrap_or(100)),
            _ => MediaAction::Status,
        })
    }

    fn optional_target(&mut self) -> Checked<Option<PageTarget>> {
        match (self.text("ref"), self.text("selector")) {
            (None, None) => Ok(None),
            (Some(name), None) => {
                // Snapshots print refs in brackets, and agents copy those.
                let name = name.trim_start_matches('[').trim_end_matches(']');
                if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Err(
                        "ref must be one from the latest browser_snapshot, such as e12.".into(),
                    );
                }
                Ok(Some(PageTarget::Ref(name.to_owned())))
            }
            (None, Some(selector)) => Ok(Some(PageTarget::Selector(selector))),
            (Some(_), Some(_)) => Err(self.one_of("ref or selector")),
        }
    }

    fn target(&mut self) -> Checked<PageTarget> {
        self.optional_target()?
            .ok_or_else(|| self.one_of("ref or selector"))
    }

    fn text(&mut self, name: &str) -> Option<String> {
        match self.given.remove(name) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        }
    }

    /// Each entry once, in the order given.
    fn list(&mut self, name: &str) -> Option<Vec<String>> {
        let Some(Value::Array(given)) = self.given.remove(name) else {
            return None;
        };
        let mut list: Vec<String> = Vec::with_capacity(given.len());
        for entry in given {
            if let Value::String(text) = entry {
                if !list.contains(&text) {
                    list.push(text);
                }
            }
        }
        Some(list)
    }

    fn headers(&mut self, name: &str) -> Vec<(String, String)> {
        let Some(Value::Object(map)) = self.given.remove(name) else {
            return Vec::new();
        };
        map.into_iter()
            .filter_map(|(k, v)| match v {
                Value::String(s) => Some((k, s)),
                _ => None,
            })
            .collect()
    }

    fn needed(&mut self, name: &str) -> Checked<String> {
        self.text(name).ok_or_else(|| self.missing(name))
    }

    fn flag(&self, name: &str) -> bool {
        let default = self.kind(name).is_some_and(|kind| match kind {
            Kind::Flag { default } => default,
            _ => false,
        });
        self.given
            .get(name)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    fn number(&self, name: &str) -> u64 {
        let default = self.kind(name).map_or(0, |kind| match kind {
            Kind::Number { default, .. } => default,
            _ => 0,
        });
        self.given
            .get(name)
            .and_then(Value::as_u64)
            .unwrap_or(default)
    }

    fn size(&self, name: &str) -> usize {
        usize::try_from(self.number(name)).unwrap_or(usize::MAX)
    }

    fn kind(&self, name: &str) -> Option<Kind> {
        let field = self.tool.fields.iter().find(|field| field.name == name)?;
        Some(field.kind)
    }

    fn missing(&self, name: &str) -> String {
        format!("{} needs {name}.", self.tool.name)
    }

    fn one_of(&self, names: &str) -> String {
        format!("{} needs exactly one of {names}.", self.tool.name)
    }
}

impl Field {
    /// Checks one argument and brings it within its limits.
    fn check(&self, value: &mut Value) -> Checked<()> {
        let name = self.name;
        match self.kind {
            Kind::Flag { .. } => match value {
                Value::Bool(_) => Ok(()),
                _ => Err(format!("{name} must be true or false.")),
            },
            Kind::Number { min, max, .. } => {
                let number = whole(value)
                    .ok_or_else(|| format!("{name} must be a whole number of at least {min}."))?;
                *value = number.clamp(min, max).into();
                Ok(())
            }
            Kind::Choice(choices) => match value.as_str() {
                Some(text) if choices.contains(&text) => Ok(()),
                _ => Err(format!("{name} must be one of {}.", choices.join(", "))),
            },
            Kind::Text { max } | Kind::Exact { max } => {
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("{name} must be text."))?;
                if text.chars().nth(max).is_some() {
                    return Err(format!("{name} can have at most {max} characters."));
                }
                if matches!(self.kind, Kind::Text { .. }) && text.trim().is_empty() {
                    return Err(format!("{name} must not be empty."));
                }
                Ok(())
            }
            Kind::Tab if value.as_str().is_some_and(is_tab) => Ok(()),
            Kind::Tab => Err(format!("{name} must be an id from browser_list_tabs.")),
            Kind::Tabs { max } => {
                let wanted =
                    || format!("{name} must be a list of 1 to {max} ids from browser_list_tabs.");
                let tabs = entries(value, max).ok_or_else(wanted)?;
                if tabs.iter().all(|tab| tab.as_str().is_some_and(is_tab)) {
                    Ok(())
                } else {
                    Err(wanted())
                }
            }
            Kind::Paths { max } => {
                let fits = |path: &str| {
                    !path.trim().is_empty()
                        && path.chars().nth(MAX_PATH_CHARS).is_none()
                        && !path.chars().any(char::is_control)
                };
                let paths = entries(value, max)
                    .filter(|paths| paths.iter().all(|path| path.as_str().is_some_and(fits)));
                paths
                    .map(|_| ())
                    .ok_or_else(|| format!("{name} must be a list of 1 to {max} file paths."))
            }
            Kind::Urls { max } => {
                let wanted = || {
                    format!("{name} must be a list of 1 to {max} full http:// or https:// addresses without a user name or password.")
                };
                for url in entries(value, max).ok_or_else(wanted)? {
                    *url = url.as_str().and_then(web_url).ok_or_else(wanted)?.into();
                }
                Ok(())
            }
            Kind::Url => {
                let url = value.as_str().and_then(web_url).ok_or_else(|| {
                    format!("{name} must be a full http:// or https:// address without a user name or password.")
                })?;
                *value = url.into();
                Ok(())
            }
            Kind::Headers {
                max_entries,
                max_value,
            } => {
                let map = value.as_object().ok_or_else(|| {
                    format!("{name} must be an object of header names to text values.")
                })?;
                if map.len() > max_entries {
                    return Err(format!("{name} can have at most {max_entries} headers."));
                }
                for (key, val) in map {
                    let valid_key = !key.is_empty()
                        && key.len() <= 128
                        && key
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
                    if !valid_key {
                        return Err(format!("{name} contains an invalid header name."));
                    }
                    let Some(text) = val.as_str() else {
                        return Err(format!("{name} values must be text."));
                    };
                    if text.len() > max_value || text.chars().any(|c| c.is_control() && c != '\t') {
                        return Err(format!("{name} contains an invalid header value."));
                    }
                }
                Ok(())
            }
        }
    }
}

/// One argument for both: what looks like a ref is one.
fn either(text: String) -> PageTarget {
    let name = text.trim().trim_start_matches('[').trim_end_matches(']');
    let number = name.strip_prefix('e').unwrap_or_default();
    if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) {
        PageTarget::Ref(name.to_owned())
    } else {
        PageTarget::Selector(text)
    }
}

fn is_tab(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_TAB_CHARS
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_:".contains(&b))
}

/// The entries of a list that has some, and no more than `max`.
fn entries(value: &mut Value, max: usize) -> Option<&mut Vec<Value>> {
    value
        .as_array_mut()
        .filter(|list| (1..=max).contains(&list.len()))
}

/// A whole number, also when it is written as 5.0.
fn whole(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let number = value.as_f64()?;
        // Converting from a float saturates, and the limits apply afterwards.
        (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
    })
}

fn web_url(text: &str) -> Option<String> {
    if text.len() > MAX_URL_CHARS {
        return None;
    }
    let url = Url::parse(text.trim()).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none();
    plain.then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::super::schema::find;
    use super::*;
    use serde_json::json;

    fn read(tool: &str, args: Value) -> Checked<ToolCall> {
        let Value::Object(args) = args else {
            unreachable!("tests pass objects");
        };
        parse(find(tool).unwrap(), args)
    }

    #[test]
    fn every_tool_reads_its_smallest_call() {
        let e1 = || PageTarget::Ref("e1".into());
        let url = || "https://example.com/".to_owned();
        let cases = [
            ("browser_list_tabs", json!({}), ToolCall::ListTabs),
            (
                "browser_new_tab",
                json!({"url": "https://example.com"}),
                ToolCall::NewTab {
                    url: url(),
                    active: true,
                },
            ),
            (
                "browser_switch_tab",
                json!({"tab_id": "t1"}),
                ToolCall::SwitchTab { tab: "t1".into() },
            ),
            (
                "browser_close_tab",
                json!({"tab_id": "t1"}),
                ToolCall::CloseTab {
                    tabs: vec!["t1".into()],
                },
            ),
            (
                "browser_search",
                json!({"query": " example.com "}),
                ToolCall::Search {
                    query: "example.com".into(),
                    limit: 8,
                    since: None,
                    max_chars: 8_000,
                    keep_open: false,
                },
            ),
            (
                "browser_read_pages",
                json!({"urls": ["https://example.com"]}),
                ToolCall::ReadPages {
                    urls: vec![url()],
                    max_chars: 6_000,
                },
            ),
            (
                "browser_navigate",
                json!({"url": "https://example.com", "tab_id": null}),
                ToolCall::Navigate {
                    tab: None,
                    url: url(),
                },
            ),
            (
                "browser_history",
                json!({"action": "forward", "tab_id": "t1"}),
                ToolCall::History {
                    tab: Some("t1".into()),
                    action: HistoryAction::Forward,
                },
            ),
            (
                "browser_wait",
                json!({"load": true}),
                ToolCall::Wait {
                    tab: None,
                    until: WaitFor::Load,
                    timeout_ms: 10_000,
                },
            ),
            (
                "browser_snapshot",
                json!({}),
                ToolCall::Snapshot {
                    tab: None,
                    interactive_only: true,
                    changes_only: false,
                    max_chars: 12_000,
                },
            ),
            (
                "browser_get_text",
                json!({}),
                ToolCall::GetText {
                    tab: None,
                    selector: None,
                    max_chars: 20_000,
                    article: false,
                    from: ReadFrom::Offset(0),
                },
            ),
            (
                "browser_screenshot",
                json!({}),
                ToolCall::Screenshot {
                    tab: None,
                    target: None,
                },
            ),
            (
                "browser_console_logs",
                json!({}),
                ToolCall::ConsoleLogs {
                    tab: None,
                    limit: 50,
                },
            ),
            (
                "browser_click",
                json!({"ref": "[e1]"}),
                ToolCall::Click {
                    tab: None,
                    target: e1(),
                    button: MouseButton::Left,
                    double: false,
                    changes: true,
                    confirm_action: false,
                },
            ),
            (
                "browser_type",
                json!({"ref": "e1", "text": " "}),
                ToolCall::Type {
                    tab: None,
                    target: e1(),
                    text: " ".into(),
                    clear: false,
                    submit: false,
                    changes: true,
                    confirm_action: false,
                },
            ),
            (
                "browser_press_key",
                json!({"key": "Enter"}),
                ToolCall::PressKey {
                    tab: None,
                    key: "Enter".into(),
                    changes: true,
                },
            ),
            (
                "browser_select_option",
                json!({"selector": "select", "value": ""}),
                ToolCall::SelectOption {
                    tab: None,
                    target: PageTarget::Selector("select".into()),
                    choice: OptionChoice::Value(String::new()),
                    changes: true,
                },
            ),
            (
                "browser_hover",
                json!({"ref": "e1"}),
                ToolCall::Hover {
                    tab: None,
                    target: e1(),
                },
            ),
            (
                "browser_scroll",
                json!({"direction": "down"}),
                ToolCall::Scroll {
                    tab: None,
                    target: None,
                    direction: ScrollDirection::Down,
                    amount: 600,
                },
            ),
            (
                "browser_drag",
                json!({"from": "[e1]", "to": "e.done"}),
                ToolCall::Drag {
                    tab: None,
                    from: e1(),
                    to: PageTarget::Selector("e.done".into()),
                },
            ),
            (
                "browser_upload_file",
                json!({"ref": "e1", "paths": ["C:\\a.txt"]}),
                ToolCall::UploadFile {
                    tab: None,
                    target: e1(),
                    paths: vec!["C:\\a.txt".into()],
                },
            ),
            (
                "browser_handle_dialog",
                json!({"accept": true}),
                ToolCall::HandleDialog {
                    tab: None,
                    accept: true,
                    text: None,
                },
            ),
            (
                "browser_media",
                json!({"action": "status"}),
                ToolCall::Media {
                    tab: None,
                    action: MediaAction::Status,
                },
            ),
            (
                "browser_save_pdf",
                json!({}),
                ToolCall::SavePdf { tab: None },
            ),
            (
                "browser_network",
                json!({"action": "list"}),
                ToolCall::Network {
                    tab: None,
                    action: NetworkAction::List {
                        limit: 50,
                        only_failed: false,
                    },
                },
            ),
            (
                "browser_evaluate",
                json!({"expression": "1"}),
                ToolCall::Evaluate {
                    tab: None,
                    expression: "1".into(),
                },
            ),
            (
                "browser_request_user_action",
                json!({"message": "Sign\n in \u{202e}please"}),
                ToolCall::RequestUserAction {
                    tab: None,
                    message: "Sign in please".into(),
                    timeout_ms: 45_000,
                },
            ),
            (
                "web_fetch",
                json!({"url": "https://example.com"}),
                ToolCall::WebFetch {
                    url: url(),
                    method: HttpMethod::Get,
                    headers: Vec::new(),
                    body: None,
                    mode: FetchMode::Markdown,
                    max_bytes: 524_288,
                    timeout_ms: 15_000,
                    follow_redirects: true,
                },
            ),
            (
                "browser_input_rich",
                json!({"ref": "e1", "text": "Hello world"}),
                ToolCall::InputRich {
                    tab: None,
                    target: e1(),
                    text: "Hello world".into(),
                    clear_first: false,
                    press_enter: false,
                    confirm_action: false,
                },
            ),
            (
                "browser_pause_for_human",
                json!({"reason": "captcha", "instruction": "Solve CAPTCHA"}),
                ToolCall::PauseForHuman {
                    tab: None,
                    reason: PauseReason::Captcha,
                    instruction: "Solve CAPTCHA".into(),
                    timeout_secs: 180,
                },
            ),
            (
                "browser_list_payment_cards",
                json!({}),
                ToolCall::ListPaymentCards,
            ),
            (
                "browser_fill_payment_card",
                json!({"card_id": "card_1"}),
                ToolCall::FillPaymentCard {
                    tab: None,
                    card_id: "card_1".into(),
                    card_label: None,
                    fill_cvv: false,
                },
            ),
            (
                "browser_check_email_otp",
                json!({}),
                ToolCall::CheckEmailOtp {
                    tab: None,
                    sender_filter: None,
                    max_age_minutes: 10,
                },
            ),
            (
                "browser_maps_research",
                json!({"action": "search_places", "query": "kuliner Sudirman"}),
                ToolCall::MapsResearch {
                    tab: None,
                    action: MapsAction::SearchPlaces,
                    query: Some("kuliner Sudirman".into()),
                    origin: None,
                    destination: None,
                    travel_mode: TravelMode::Transit,
                    max_results: 10,
                },
            ),
        ];
        assert_eq!(cases.len(), 34);
        for (tool, args, expected) in cases {
            let call = read(tool, args).unwrap();
            assert_eq!(call.name(), tool);
            assert!(call == expected, "{tool}");
        }
    }

    #[test]
    fn numbers_are_brought_within_their_limits() {
        let ms = |args| match read("browser_wait", args).unwrap() {
            ToolCall::Wait {
                until, timeout_ms, ..
            } => (until, timeout_ms),
            other => panic!("{other:?}"),
        };
        assert_eq!(ms(json!({"ms": 99_999})).0, WaitFor::Ms(15_000));
        assert_eq!(ms(json!({"ms": 0})).0, WaitFor::Ms(0));
        assert_eq!(ms(json!({"load": true, "timeout_ms": 1e9})).1, 15_000);
        assert_eq!(ms(json!({"text": "Done", "timeout_ms": 5.0})).1, 100);
        assert!(matches!(
            read("browser_snapshot", json!({"max_chars": 1_000_000})).unwrap(),
            ToolCall::Snapshot {
                max_chars: 60_000,
                ..
            }
        ));
        assert!(matches!(
            read("browser_get_text", json!({"max_chars": 1_000_000})).unwrap(),
            ToolCall::GetText {
                max_chars: 100_000,
                ..
            }
        ));
        let search = |args| match read("browser_search", args).unwrap() {
            ToolCall::Search { max_chars, .. } => max_chars,
            other => panic!("{other:?}"),
        };
        assert_eq!(search(json!({"query": "a", "max_chars": 1})), 200);
        assert_eq!(search(json!({"query": "a", "max_chars": 99_999})), 30_000);
        assert!(matches!(
            read("browser_console_logs", json!({"limit": 0})).unwrap(),
            ToolCall::ConsoleLogs { limit: 1, .. }
        ));
        assert!(matches!(
            read(
                "browser_request_user_action",
                json!({"message": "Sign in", "timeout_ms": 999_999})
            )
            .unwrap(),
            ToolCall::RequestUserAction {
                timeout_ms: 240_000,
                ..
            }
        ));
    }

    #[test]
    fn several_tabs_close_and_several_pages_are_read_in_one_call() {
        let close = |args| read("browser_close_tab", args);
        let call = close(json!({"tab_ids": ["t1", "t2", "t1"]})).unwrap();
        assert!(
            call == ToolCall::CloseTab {
                tabs: vec!["t1".into(), "t2".into()],
            }
        );
        assert_eq!(call.tab(), None);
        assert_eq!(close(json!({"tab_ids": ["t1"]})).unwrap().tab(), Some("t1"));
        let many = |count| json!({"tab_ids": (0..count).collect::<Vec<u32>>().iter().map(u32::to_string).collect::<Vec<_>>()});
        assert!(close(many(30)).is_ok());

        let pages = |args| read("browser_read_pages", args);
        let call = pages(json!({
            "urls": ["https://a.example", " https://a.example/ ", "https://b.example/"],
            "max_chars": 99_999,
        }));
        assert!(
            call.unwrap()
                == ToolCall::ReadPages {
                    urls: vec!["https://a.example/".into(), "https://b.example/".into()],
                    max_chars: 20_000,
                }
        );

        for refused in [
            close(json!({})),
            close(json!({"tab_id": "t1", "tab_ids": ["t2"]})),
            close(json!({"tab_ids": []})),
            close(json!({"tab_ids": "t1"})),
            close(json!({"tab_ids": ["t1", 2]})),
            close(json!({"tab_ids": ["s3cret/.."]})),
            close(many(31)),
            pages(json!({})),
            pages(json!({"urls": []})),
            pages(json!({"urls": ["https://a.example/", "file:///C:/s3cret"]})),
            pages(json!({"urls": ["https://s3cret:x@a.example/"]})),
            pages(json!({"urls": vec!["https://a.example/"; 7]})),
        ] {
            let error = refused.unwrap_err();
            assert!(error.ends_with('.') && !error.contains("s3cret"), "{error}");
        }
    }

    #[test]
    fn an_agent_closes_its_own_tabs_only_when_it_says_so() {
        let close = |args| read("browser_close_tab", args);
        assert!(close(json!({"yours": true})).unwrap() == ToolCall::CloseYours);
        assert!(close(json!({"yours": false})).is_err());
        assert!(close(json!({"yours": true, "tab_id": "t1"})).is_err());
    }

    #[test]
    fn text_is_read_from_a_place_or_from_words_but_not_both() {
        let from = |args| match read("browser_get_text", args) {
            Ok(ToolCall::GetText { from, .. }) => Ok(from),
            Ok(other) => panic!("{other:?}"),
            Err(said) => Err(said),
        };
        assert_eq!(from(json!({"offset": 900})), Ok(ReadFrom::Offset(900)));
        let words = json!({"find": "Install"});
        assert_eq!(from(words), Ok(ReadFrom::Find("Install".into())));
        assert!(from(json!({"find": "Install", "offset": 0})).is_err());
    }

    #[test]
    fn a_volume_goes_with_its_action_alone() {
        let media = |args| match read("browser_media", args) {
            Ok(ToolCall::Media { action, .. }) => Some(action),
            _ => None,
        };
        let loud = json!({"action": "volume", "volume": 400});
        assert_eq!(media(loud), Some(MediaAction::Volume(100)));
        let silent = json!({"action": "volume", "volume": 0});
        assert_eq!(media(silent), Some(MediaAction::Volume(0)));
        assert_eq!(media(json!({"action": "volume"})), None);
        assert_eq!(media(json!({"action": "play", "volume": 5})), None);
    }

    #[test]
    fn a_picture_can_be_of_one_element() {
        for (args, wanted) in [
            (json!({"ref": "[e7]"}), PageTarget::Ref("e7".into())),
            (
                json!({"selector": "#chart"}),
                PageTarget::Selector("#chart".into()),
            ),
        ] {
            let call = read("browser_screenshot", args).unwrap();
            assert!(
                call == ToolCall::Screenshot {
                    tab: None,
                    target: Some(wanted),
                }
            );
        }
    }

    #[test]
    fn a_query_may_have_four_hundred_characters() {
        let query = |chars| json!({"query": "é".repeat(chars)});
        assert!(read("browser_search", query(400)).is_ok());
        assert!(read("browser_search", query(401)).is_err());
    }

    #[test]
    fn wrong_arguments_are_refused_without_repeating_them() {
        let secret = "s3cret-value";
        for (tool, args) in [
            ("browser_list_tabs", json!({"s3cret-value": 1})),
            ("browser_click", json!({"s3cret-value": 1, "ref": "e1"})),
            ("browser_click", json!({})),
            ("browser_click", json!({"ref": "e1", "selector": secret})),
            ("browser_click", json!({"ref": "s3cret-value"})),
            ("browser_click", json!({"ref": "e1", "button": secret})),
            ("browser_click", json!({"ref": "e1", "double": secret})),
            ("browser_type", json!({"ref": "e1"})),
            ("browser_type", json!({"ref": "e1", "text": 5})),
            (
                "browser_type",
                json!({"ref": "e1", "text": secret.repeat(2_000)}),
            ),
            ("browser_wait", json!({})),
            ("browser_wait", json!({"load": false})),
            ("browser_wait", json!({"load": true, "text": secret})),
            ("browser_wait", json!({"ms": -1})),
            ("browser_wait", json!({"ms": 1.5})),
            ("browser_wait", json!({"text": "  "})),
            ("browser_switch_tab", json!({})),
            ("browser_switch_tab", json!({"tab_id": "s3cret-value/../"})),
            ("browser_search", json!({})),
            ("browser_search", json!({"query": " \n"})),
            ("browser_search", json!({"query": secret, "tab_id": "t1"})),
            ("browser_search", json!({"query": secret, "keep_open": 1})),
            (
                "browser_screenshot",
                json!({"ref": "e1", "selector": secret}),
            ),
            ("browser_history", json!({"action": secret})),
            ("browser_search", json!({"query": "a", "since": secret})),
            ("browser_network", json!({"action": "detail"})),
            ("browser_network", json!({"action": secret})),
            ("browser_handle_dialog", json!({"text": secret})),
            ("browser_drag", json!({"from": secret})),
            ("browser_upload_file", json!({"ref": "e1", "paths": []})),
            (
                "browser_upload_file",
                json!({"ref": "e1", "paths": ["s3cret\n"]}),
            ),
            (
                "browser_upload_file",
                json!({"ref": "e1", "paths": vec![secret; 21]}),
            ),
            ("browser_scroll", json!({"direction": 1})),
            (
                "browser_select_option",
                json!({"ref": "e1", "value": secret, "label": secret}),
            ),
            (
                "browser_request_user_action",
                json!({"message": "\u{200b}"}),
            ),
        ] {
            let error = read(tool, args).unwrap_err();
            assert!(error.ends_with('.'), "{error}");
            assert!(!error.contains("s3cret"), "{tool}: {error}");
        }
    }

    #[test]
    fn only_plain_web_addresses_pass() {
        for bad in [
            "example.com",
            "about:blank",
            "file:///C:/Windows",
            "javascript:alert(1)",
            "tauri://localhost",
            "https://user:pass@example.com",
            "https://user@example.com",
            "https://",
            "",
        ] {
            assert!(
                read("browser_navigate", json!({"url": bad})).is_err(),
                "{bad}"
            );
        }
        for good in ["http://localhost:3000/a?b#c", " https://example.com/ "] {
            assert!(
                read("browser_navigate", json!({"url": good})).is_ok(),
                "{good}"
            );
        }
    }

    #[test]
    fn debug_output_leaves_the_arguments_out() {
        let search = read("browser_search", json!({"query": "hunter2"})).unwrap();
        assert!(!format!("{search:?}").contains("hunter2"));
        let call = read(
            "browser_type",
            json!({"selector": "#hidden", "text": "hunter2", "tab_id": "t1"}),
        )
        .unwrap();
        let shown = format!("{call:?}");
        assert!(shown.contains("browser_type") && shown.contains("t1"));
        assert!(!shown.contains("hunter2") && !shown.contains("hidden"));
    }
}
