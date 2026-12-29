//! The tools and their arguments, in one table. The JSON schemas an agent
//! reads and the checks its arguments go through both come from here.
use serde_json::{json, Map, Value};

use crate::text::MAX_RESULT_CHARS;

pub(crate) const EVALUATE: &str = "browser_evaluate";
pub(crate) const NETWORK: &str = "browser_network";
pub(crate) const READ_PAGES: &str = "browser_read_pages";

/// Tools whose answers can be long. Claude Code puts a long answer in a file
/// unless the tool says how long it may be.
const LONG_ANSWERS: [&str; 10] = [
    "browser_list_tabs",
    "browser_search",
    "browser_snapshot",
    "browser_get_text",
    READ_PAGES,
    "browser_console_logs",
    NETWORK,
    EVALUATE,
    "web_fetch",
    "browser_maps_research",
];

/// The tools the person has switched on beside the ordinary ones.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Allowed {
    pub(crate) js: bool,
    pub(crate) devtools: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Text {
        max: usize,
    },
    /// Text where every character counts, so it may also be empty or blank.
    Exact {
        max: usize,
    },
    Tab,
    /// At least one tab, and at most this many.
    Tabs {
        max: usize,
    },
    Url,
    /// At least one address, and at most this many.
    Urls {
        max: usize,
    },
    /// At least one path, and at most this many.
    Paths {
        max: usize,
    },
    Flag {
        default: bool,
    },
    Number {
        default: u64,
        min: u64,
        max: u64,
    },
    Choice(&'static [&'static str]),
    /// A JSON object mapping header names to string values.
    Headers {
        max_entries: usize,
        max_value: usize,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Field {
    pub(super) name: &'static str,
    pub(super) kind: Kind,
    pub(super) required: bool,
    about: &'static str,
}

/// What a call can do to the page or the tabs.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Effect {
    Reads,
    /// It reads, and what it is asked goes out to the web.
    ReadsTheWeb,
    Changes,
    /// It can send, buy or lose something.
    Destroys,
}

pub(crate) struct Tool {
    pub(crate) name: &'static str,
    title: &'static str,
    about: &'static str,
    effect: Effect,
    pub(super) fields: &'static [Field],
}

const fn optional(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field {
        name,
        kind,
        required: false,
        about,
    }
}

const fn required(name: &'static str, kind: Kind, about: &'static str) -> Field {
    Field {
        name,
        kind,
        required: true,
        about,
    }
}

const TAB: Field = optional(
    "tab_id",
    Kind::Tab,
    "Tab id from browser_list_tabs. Default: the active tab.",
);
const THIS_TAB: Field = required("tab_id", Kind::Tab, "Tab id from browser_list_tabs.");
const REF: Field = optional(
    "ref",
    Kind::Text { max: 32 },
    "Element ref from the latest browser_snapshot, such as e12.",
);
const SELECTOR: Field = optional(
    "selector",
    Kind::Text { max: 1_000 },
    "CSS selector. Prefer ref.",
);
const CHANGES: Field = optional(
    "changes",
    Kind::Flag { default: true },
    "Answer with the lines of the page that changed.",
);
const URL: Field = required("url", Kind::Url, "Full http:// or https:// address.");

static TOOLS: [Tool; 34] = [
    Tool {
        name: "browser_list_tabs",
        title: "List tabs",
        about: "List the open tabs with their ids, titles and addresses. Those you opened have yours: true.",
        effect: Effect::Reads,
        fields: &[],
    },
    Tool {
        name: "browser_new_tab",
        title: "Open a tab",
        about: "Open an address in a new tab. Returns the new tab's id. Pass active: false unless the user should see the page now.",
        effect: Effect::Changes,
        fields: &[
            URL,
            optional(
                "active",
                Kind::Flag { default: true },
                "Show the tab in place of the one the user is looking at. False opens it in the background, where it can be read and used as well.",
            ),
        ],
    },
    Tool {
        name: "browser_switch_tab",
        title: "Switch tab",
        about: "Show a tab to the user.",
        effect: Effect::Changes,
        fields: &[THIS_TAB],
    },
    Tool {
        name: "browser_close_tab",
        title: "Close tabs",
        about: "Close tabs. Give exactly one of tab_id, tab_ids or yours. Unsaved input on their pages is lost.",
        effect: Effect::Destroys,
        fields: &[
            optional("tab_id", Kind::Tab, "Tab id from browser_list_tabs."),
            optional(
                "tab_ids",
                Kind::Tabs { max: 30 },
                "Tab ids from browser_list_tabs. One that can't be closed does not stop the others.",
            ),
            optional(
                "yours",
                Kind::Flag { default: false },
                "True closes all tabs you opened, and none of the user's.",
            ),
        ],
    },
    Tool {
        name: "browser_search",
        title: "Search the web",
        about: "Search the web with the user's own search engine. Returns a list of results.",
        effect: Effect::ReadsTheWeb,
        fields: &[
            required(
                "query",
                Kind::Text { max: 400 },
                "What to search for. Start with a plain word: file paths, and names such as std::sync at the start, are refused.",
            ),
            optional(
                "limit",
                Kind::Number {
                    default: 8,
                    min: 1,
                    max: 15,
                },
                "How many results.",
            ),
            optional(
                "since",
                Kind::Choice(&["day", "week", "month", "year"]),
                "Only results of the last day, week, month or year.",
            ),
            optional(
                "max_chars",
                Kind::Number {
                    default: 8_000,
                    min: 200,
                    max: 30_000,
                },
                "Longest answer.",
            ),
            optional(
                "keep_open",
                Kind::Flag { default: false },
                "Keep the results tab open to work in it.",
            ),
        ],
    },
    Tool {
        name: READ_PAGES,
        title: "Read pages",
        about: "Read the main text of up to six addresses in one call, such as results of browser_search. Each opens in a background tab that is closed again. A page that fails does not stop the others.",
        // Like browser_new_tab: it visits any address as the signed-in person.
        effect: Effect::Changes,
        fields: &[
            required(
                "urls",
                Kind::Urls { max: 6 },
                "Full http:// or https:// addresses.",
            ),
            optional(
                "max_chars",
                Kind::Number {
                    default: 6_000,
                    min: 200,
                    max: 20_000,
                },
                "Longest text of each page.",
            ),
        ],
    },
    Tool {
        name: "browser_navigate",
        title: "Go to an address",
        about: "Load an address in a tab. Old refs stop working.",
        effect: Effect::Changes,
        fields: &[URL, TAB],
    },
    Tool {
        name: "browser_history",
        title: "Back, forward, reload",
        about: "Go back, go forward or reload a tab.",
        effect: Effect::Changes,
        fields: &[
            required(
                "action",
                Kind::Choice(&["back", "forward", "reload"]),
                "What to do.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_wait",
        title: "Wait",
        about: "Wait for one thing: give exactly one of selector, text, url_contains, load, network_idle, network_quiet_ms or ms.",
        effect: Effect::Reads,
        fields: &[
            optional(
                "selector",
                Kind::Text { max: 1_000 },
                "Until a CSS selector matches.",
            ),
            optional(
                "text",
                Kind::Text { max: 1_000 },
                "Until the page shows this text.",
            ),
            optional(
                "url_contains",
                Kind::Text { max: 1_000 },
                "Until the tab's URL contains this substring.",
            ),
            optional(
                "load",
                Kind::Flag { default: false },
                "Until the page has loaded.",
            ),
            optional(
                "network_idle",
                Kind::Flag { default: false },
                "Until the page's requests have settled (500 ms quiet).",
            ),
            optional(
                "network_quiet_ms",
                Kind::Number {
                    default: 0,
                    min: 100,
                    max: 10_000,
                },
                "Until the page's requests have been quiet for this many milliseconds.",
            ),
            optional(
                "ms",
                Kind::Number {
                    default: 0,
                    min: 0,
                    max: 15_000,
                },
                "For this many milliseconds.",
            ),
            optional(
                "timeout_ms",
                Kind::Number {
                    default: 10_000,
                    min: 100,
                    max: 15_000,
                },
                "When to give up.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_snapshot",
        title: "Page snapshot",
        about: "Read the page as an outline whose elements have refs such as [e12]. Link addresses that start with / are on the page's own site. Take one before acting and again after the page changes.",
        effect: Effect::Reads,
        fields: &[
            optional(
                "interactive_only",
                Kind::Flag { default: true },
                "Only controls, with headings for context. False adds readable text.",
            ),
            optional(
                "changes_only",
                Kind::Flag { default: false },
                "Only what is new, changed or gone since your last snapshot of this page.",
            ),
            optional(
                "max_chars",
                Kind::Number {
                    default: 12_000,
                    min: 200,
                    max: 60_000,
                },
                "Longest answer.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_get_text",
        title: "Page text",
        about: "Read the visible text of the page or of one element.",
        effect: Effect::Reads,
        fields: &[
            optional(
                "selector",
                Kind::Text { max: 1_000 },
                "CSS selector of the element to read. Default: the whole page.",
            ),
            optional(
                "article",
                Kind::Flag { default: false },
                "Only the main text, without menus, ads and related links. Best for news, blogs and documentation.",
            ),
            optional(
                "offset",
                Kind::Number {
                    default: 0,
                    min: 0,
                    max: 10_000_000,
                },
                "Read on from here: the next_offset of the answer before.",
            ),
            optional(
                "find",
                Kind::Text { max: 200 },
                "Begin just before the first place with these words.",
            ),
            optional(
                "max_chars",
                Kind::Number {
                    default: 20_000,
                    min: 200,
                    max: 100_000,
                },
                "Longest answer.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_screenshot",
        title: "Screenshot",
        about: "Take a picture of the visible part of a tab, or of one element given by ref or selector. The tab must be on screen.",
        effect: Effect::Reads,
        fields: &[REF, SELECTOR, TAB],
    },
    Tool {
        name: "browser_console_logs",
        title: "Console messages",
        about: "Read the page's latest console messages and errors.",
        effect: Effect::Reads,
        fields: &[
            optional(
                "limit",
                Kind::Number {
                    default: 50,
                    min: 1,
                    max: 200,
                },
                "How many, newest kept.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_click",
        title: "Click",
        about: "Click an element. Give exactly one of ref or selector. Set confirm_action: true before posting, commenting, submitting account registration, or clicking checkout/pay.",
        effect: Effect::Destroys,
        fields: &[
            REF,
            SELECTOR,
            optional(
                "button",
                Kind::Choice(&["left", "right", "middle"]),
                "Mouse button. Default: left.",
            ),
            optional("double", Kind::Flag { default: false }, "Double-click."),
            CHANGES,
            optional(
                "confirm_action",
                Kind::Flag { default: false },
                "Require explicit native user confirmation before executing a high-impact public submit/post/checkout click.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_type",
        title: "Type text",
        about: "Type into a field. Give exactly one of ref or selector. Never ask for or type passwords or codes; use browser_pause_for_human.",
        effect: Effect::Destroys,
        fields: &[
            REF,
            SELECTOR,
            required(
                "text",
                Kind::Exact { max: 20_000 },
                "What to type.",
            ),
            optional(
                "clear",
                Kind::Flag { default: false },
                "Empty the field first.",
            ),
            optional(
                "submit",
                Kind::Flag { default: false },
                "Press Enter afterwards.",
            ),
            optional(
                "changes",
                Kind::Flag { default: true },
                "With submit, answer with the lines of the page that changed.",
            ),
            optional(
                "confirm_action",
                Kind::Flag { default: false },
                "Require explicit native user confirmation before submitting.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_press_key",
        title: "Press a key",
        about: "Press a key or a combination on the focused element.",
        effect: Effect::Destroys,
        fields: &[
            required(
                "key",
                Kind::Text { max: 64 },
                "Such as Enter, Escape, ArrowDown or Control+A.",
            ),
            CHANGES,
            TAB,
        ],
    },
    Tool {
        name: "browser_select_option",
        title: "Choose an option",
        about: "Choose an option of a select element. Give exactly one of ref or selector, and exactly one of value or label.",
        effect: Effect::Destroys,
        fields: &[
            REF,
            SELECTOR,
            optional("value", Kind::Exact { max: 2_000 }, "The option's value."),
            optional(
                "label",
                Kind::Exact { max: 2_000 },
                "The option's visible text.",
            ),
            CHANGES,
            TAB,
        ],
    },
    Tool {
        name: "browser_hover",
        title: "Hover",
        about: "Move the pointer over an element. Give exactly one of ref or selector.",
        effect: Effect::Changes,
        fields: &[REF, SELECTOR, TAB],
    },
    Tool {
        name: "browser_scroll",
        title: "Scroll",
        about: "Scroll the page, or the element given by ref or selector.",
        effect: Effect::Changes,
        fields: &[
            required(
                "direction",
                Kind::Choice(&["up", "down", "left", "right"]),
                "Which way.",
            ),
            optional(
                "amount",
                Kind::Number {
                    default: 600,
                    min: 1,
                    max: 20_000,
                },
                "Pixels.",
            ),
            REF,
            SELECTOR,
            TAB,
        ],
    },
    Tool {
        name: "browser_drag",
        title: "Drag",
        about: "Drag one element onto another.",
        effect: Effect::Destroys,
        fields: &[
            required("from", Kind::Text { max: 1_000 }, "Ref or CSS selector."),
            required("to", Kind::Text { max: 1_000 }, "Ref or CSS selector."),
            TAB,
        ],
    },
    Tool {
        name: "browser_upload_file",
        title: "Choose files",
        about: "Attach local files onto a file input (including hidden dropzones) via native CDP. Sensitive paths are blocked and Zephium requires user confirmation showing filename, size, and origin. Provide paths or file_paths.",
        effect: Effect::Destroys,
        fields: &[
            REF,
            SELECTOR,
            optional(
                "paths",
                Kind::Paths { max: 20 },
                "Absolute local paths of files (up to 20 files, 100 MB each).",
            ),
            optional(
                "file_paths",
                Kind::Paths { max: 20 },
                "Alias for paths: absolute local paths of files (up to 20 files, 100 MB each).",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_handle_dialog",
        title: "Answer a dialog",
        about: "Answer the alert, confirm or prompt that your own action opened.",
        effect: Effect::Destroys,
        fields: &[
            required("accept", Kind::Flag { default: false }, "OK or Cancel."),
            optional("text", Kind::Exact { max: 2_000 }, "For a prompt."),
            TAB,
        ],
    },
    Tool {
        name: "browser_media",
        title: "Sound and video",
        about: "Control the page's main sound or video, or tell its state.",
        effect: Effect::Changes,
        fields: &[
            required(
                "action",
                Kind::Choice(&["status", "play", "pause", "mute", "unmute", "volume"]),
                "What to do.",
            ),
            optional(
                "volume",
                Kind::Number {
                    default: 0,
                    min: 0,
                    max: 100,
                },
                "Percent, for the action volume.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_save_pdf",
        title: "Save as PDF",
        about: "Save the page as a PDF in the user's download folder. Returns the file name.",
        effect: Effect::Changes,
        fields: &[TAB],
    },
    Tool {
        name: NETWORK,
        title: "Network requests",
        about: "Record the page's requests: start, do what sends them, then list, or detail with an id. Works on localhost and on sites the user allowed.",
        effect: Effect::Reads,
        fields: &[
            required(
                "action",
                Kind::Choice(&["start", "list", "detail", "stop"]),
                "What to do.",
            ),
            optional(
                "id",
                Kind::Number {
                    default: 0,
                    min: 0,
                    max: 4_294_967_295,
                },
                "A request's id, for detail.",
            ),
            optional(
                "only_failed",
                Kind::Flag { default: false },
                "List only requests that failed.",
            ),
            optional(
                "limit",
                Kind::Number {
                    default: 50,
                    min: 1,
                    max: 300,
                },
                "How many to list, newest kept.",
            ),
            TAB,
        ],
    },
    Tool {
        name: EVALUATE,
        title: "Run JavaScript",
        about: "Run a JavaScript expression in the page and return its JSON value. Promises are awaited.",
        effect: Effect::Destroys,
        fields: &[
            required("expression", Kind::Text { max: 50_000 }, "The expression."),
            TAB,
        ],
    },
    Tool {
        name: "browser_request_user_action",
        title: "Ask the user (legacy)",
        about: "Legacy compatibility alias for asking the user to act in the browser. Prefer browser_pause_for_human for CAPTCHA, SMS, 2FA, and manual verification checkpoints.",
        effect: Effect::Changes,
        fields: &[
            required(
                "message",
                Kind::Text { max: 500 },
                "What the user should do, in one or two sentences.",
            ),
            optional(
                "timeout_ms",
                Kind::Number {
                    default: 45_000,
                    min: 5_000,
                    max: 240_000,
                },
                "How long this call waits. Many agents drop a call after 60 seconds.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_pause_for_human",
        title: "Pause for human verification",
        about: "Primary handoff tool for CAPTCHA, SMS, 2FA, account review, or manual verification checkpoints. Focuses the tab, shows a native handoff card with Focus Tab / Resume / Cancel, and returns structured status (resumed, cancelled, tab_closed, timed_out).",
        effect: Effect::Changes,
        fields: &[
            required(
                "reason",
                Kind::Choice(&[
                    "captcha",
                    "two_factor",
                    "sms_verification",
                    "account_review",
                    "manual_step",
                ]),
                "Checkpoint category.",
            ),
            required(
                "instruction",
                Kind::Text { max: 300 },
                "Short plain-text instruction shown to the user.",
            ),
            optional(
                "timeout_secs",
                Kind::Number {
                    default: 180,
                    min: 10,
                    max: 300,
                },
                "Seconds to wait before timing out (default 180, max 300).",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_list_payment_cards",
        title: "List saved payment cards",
        about: "List non-secret metadata of saved payment cards in the active Space (card_id, label, brand, last4). Never returns card numbers, CVV, or full expiry.",
        effect: Effect::Reads,
        fields: &[],
    },
    Tool {
        name: "browser_fill_payment_card",
        title: "Blind-fill payment card",
        about: "Request native DPAPI blind-fill of a saved payment card into an HTTPS checkout page. Requires explicit single-use user confirmation showing exact HTTPS origin, card brand, last4, and CVV fill flag. Card secrets never reach MCP.",
        effect: Effect::Destroys,
        fields: &[
            required(
                "card_id",
                Kind::Text { max: 64 },
                "Card id from browser_list_payment_cards.",
            ),
            optional(
                "card_label",
                Kind::Text { max: 120 },
                "Optional human label for display in confirmation.",
            ),
            optional(
                "fill_cvv",
                Kind::Flag { default: false },
                "Whether to also fill stored CVV/CVC if saved. Default: false.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_check_email_otp",
        title: "Check email OTP",
        about: "Consent-gated, read-only OTP reader for an already-open HTTPS webmail tab (Gmail, Outlook, Proton, Yahoo). Returns only structured OTP candidates; never dumps raw email HTML or bodies.",
        effect: Effect::Reads,
        fields: &[
            optional(
                "sender_filter",
                Kind::Text { max: 100 },
                "Optional sender or service name filter (e.g. 'instagram', 'github', 'tokopedia').",
            ),
            optional(
                "max_age_minutes",
                Kind::Number {
                    default: 10,
                    min: 1,
                    max: 30,
                },
                "Maximum age hint in minutes (default 10, max 30).",
            ),
            TAB,
        ],
    },
    Tool {
        name: "web_fetch",
        title: "Fetch a web URL",
        about: "Fetch a public http:// or https:// URL directly in native Rust with SSRF protection, per-hop redirect validation, bounded decompression, and clean extraction modes (markdown, text, links, json, raw, metadata).",
        effect: Effect::ReadsTheWeb,
        fields: &[
            URL,
            optional(
                "method",
                Kind::Choice(&["GET", "POST", "HEAD", "PUT", "DELETE"]),
                "HTTP method. Default: GET.",
            ),
            optional(
                "headers",
                Kind::Headers {
                    max_entries: 32,
                    max_value: 2_048,
                },
                "Optional HTTP request headers (hop-by-hop/forbidden headers are rejected).",
            ),
            optional(
                "body",
                Kind::Exact { max: 262_144 },
                "Optional UTF-8/JSON request body for POST/PUT/DELETE.",
            ),
            optional(
                "mode",
                Kind::Choice(&["markdown", "text", "links", "json", "raw", "metadata"]),
                "Response extraction mode. Default: markdown.",
            ),
            optional(
                "max_bytes",
                Kind::Number {
                    default: 524_288,
                    min: 1_024,
                    max: 4_194_304,
                },
                "Maximum decompressed response bytes (default 512 KiB, hard cap 4 MiB).",
            ),
            optional(
                "timeout_ms",
                Kind::Number {
                    default: 15_000,
                    min: 1_000,
                    max: 30_000,
                },
                "Request timeout in milliseconds (default 15000, cap 30000).",
            ),
            optional(
                "follow_redirects",
                Kind::Flag { default: true },
                "Follow up to 5 HTTP redirects with per-hop SSRF and cross-origin header stripping.",
            ),
        ],
    },
    Tool {
        name: "browser_input_rich",
        title: "Type in rich editor",
        about: "Type reliably into standard inputs or contenteditable rich editors (Lexical, Draft.js, Slate, React controlled inputs on Instagram/X/TikTok/YouTube/Threads/Facebook). Give exactly one of ref or selector.",
        effect: Effect::Destroys,
        fields: &[
            REF,
            SELECTOR,
            required(
                "text",
                Kind::Exact { max: 20_000 },
                "Text to insert.",
            ),
            optional(
                "clear_first",
                Kind::Flag { default: false },
                "Clear existing editor content before inserting.",
            ),
            optional(
                "press_enter",
                Kind::Flag { default: false },
                "Press Enter after inserting.",
            ),
            optional(
                "confirm_action",
                Kind::Flag { default: false },
                "Require explicit native user confirmation before submitting.",
            ),
            TAB,
        ],
    },
    Tool {
        name: "browser_maps_research",
        title: "Research Maps & transit",
        about: "Extract structured places (restaurants, ratings, addresses, hours, stations) or public transit/driving/walking directions (KRL, MRT, LRT, TransJakarta, bus segments) from Google Maps, or run a lightweight OpenStreetMap/Nominatim lookup.",
        effect: Effect::ReadsTheWeb,
        fields: &[
            required(
                "action",
                Kind::Choice(&["search_places", "get_directions", "osm_lookup"]),
                "Research action to run.",
            ),
            optional(
                "query",
                Kind::Text { max: 400 },
                "Search query for search_places or osm_lookup (e.g. 'kuliner dekat Stasiun Sudirman').",
            ),
            optional(
                "origin",
                Kind::Text { max: 300 },
                "Starting point for get_directions.",
            ),
            optional(
                "destination",
                Kind::Text { max: 300 },
                "Destination for get_directions.",
            ),
            optional(
                "travel_mode",
                Kind::Choice(&["transit", "driving", "walking", "two_wheeler"]),
                "Travel mode for get_directions. Default: transit.",
            ),
            optional(
                "max_results",
                Kind::Number {
                    default: 10,
                    min: 1,
                    max: 25,
                },
                "Maximum number of places or route options to extract.",
            ),
            TAB,
        ],
    },
];

pub(crate) fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|tool| tool.name == name)
}

#[cfg(test)]
pub(crate) fn all_names() -> Vec<&'static str> {
    TOOLS.iter().map(|tool| tool.name).collect()
}

/// The tools an agent is told about.
pub(crate) fn listing(allowed: Allowed) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|tool| match tool.name {
            EVALUATE => allowed.js,
            NETWORK => allowed.devtools,
            _ => true,
        })
        .map(Tool::describe)
        .collect()
}

impl Tool {
    fn describe(&self) -> Value {
        let properties: Map<String, Value> = self
            .fields
            .iter()
            .map(|field| (field.name.to_owned(), field.describe()))
            .collect();
        let mut schema = json!({
            "type": "object",
            "properties": properties,
            "additionalProperties": false,
        });
        let required: Vec<_> = self
            .fields
            .iter()
            .filter(|field| field.required)
            .map(|field| field.name)
            .collect();
        if !required.is_empty() {
            schema["required"] = json!(required);
        }
        let reads = matches!(self.effect, Effect::Reads | Effect::ReadsTheWeb);
        let mut annotations = json!({
            "title": self.title,
            "readOnlyHint": reads,
        });
        // The hint has a meaning only for tools that change something.
        if !reads {
            annotations["destructiveHint"] = json!(self.effect == Effect::Destroys);
        }
        if self.effect == Effect::ReadsTheWeb {
            annotations["openWorldHint"] = json!(true);
        }
        let mut tool = json!({
            "name": self.name,
            "description": self.about,
            "inputSchema": schema,
            "annotations": annotations,
        });
        if LONG_ANSWERS.contains(&self.name) {
            tool["_meta"] = json!({"anthropic/maxResultSizeChars": MAX_RESULT_CHARS});
        }
        tool
    }
}

impl Field {
    fn describe(&self) -> Value {
        match self.kind {
            Kind::Text { .. } | Kind::Exact { .. } | Kind::Tab | Kind::Url => {
                json!({"type": "string", "description": self.about})
            }
            Kind::Tabs { max } | Kind::Urls { max } | Kind::Paths { max } => json!({
                "type": "array",
                "description": self.about,
                "items": {"type": "string"},
                "minItems": 1,
                "maxItems": max,
            }),
            Kind::Flag { default } => {
                json!({"type": "boolean", "description": self.about, "default": default})
            }
            Kind::Number { default, min, max } => {
                let mut schema = json!({"type": "integer", "description": self.about, "minimum": min, "maximum": max});
                if default > 0 {
                    schema["default"] = json!(default);
                }
                schema
            }
            Kind::Choice(choices) => {
                json!({"type": "string", "description": self.about, "enum": choices})
            }
            Kind::Headers { .. } => json!({
                "type": "object",
                "description": self.about,
                "additionalProperties": {"type": "string"},
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const EVERY: Allowed = Allowed {
        js: true,
        devtools: true,
    };

    #[test]
    fn every_schema_is_closed_and_every_tool_is_annotated() {
        let tools = listing(EVERY);
        assert_eq!(tools.len(), 34);
        let names: HashSet<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names.len(), 34);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert!(
                name.starts_with("browser_") || name == "web_fetch",
                "{name}"
            );
            assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
            assert!(!tool["description"].as_str().unwrap().is_empty(), "{name}");
            let read_only = tool["annotations"]["readOnlyHint"].as_bool().unwrap();
            assert_eq!(
                tool["annotations"]["destructiveHint"].is_boolean(),
                !read_only,
                "{name}"
            );
        }
    }

    #[test]
    fn what_the_person_switches_on_is_listed_only_then() {
        let named = |js, devtools| {
            let tools = listing(Allowed { js, devtools });
            let has = |name: &str| tools.iter().any(|tool| tool["name"] == name);
            (has(EVALUATE), has(NETWORK), tools.len())
        };
        assert_eq!(named(false, false), (false, false, 32));
        assert_eq!(named(true, false), (true, false, 33));
        assert_eq!(named(false, true), (false, true, 33));
        assert_eq!(named(true, true), (true, true, 34));
    }

    /// Every agent reads all of it in every session; scaled for 30+ tools.
    #[test]
    fn the_list_stays_short() {
        let long = serde_json::to_string(&listing(Allowed::default())).unwrap();
        assert!(long.len() < 28_000, "{} bytes", long.len());
    }

    /// Shown by default, a tab takes the place of what the person looks at.
    #[test]
    fn an_agent_is_told_to_open_tabs_behind() {
        let open = find("browser_new_tab").unwrap().describe();
        let about = open["description"].as_str().unwrap();
        assert!(about.contains("active: false"), "{about}");
        let active = &open["inputSchema"]["properties"]["active"];
        assert_eq!(active["default"], true);
        assert!(active["description"]
            .as_str()
            .unwrap()
            .contains("background"));
    }

    #[test]
    fn a_search_reads_and_reaches_the_web() {
        let search = find("browser_search").unwrap().describe();
        assert_eq!(
            search["annotations"],
            json!({"title": "Search the web", "readOnlyHint": true, "openWorldHint": true})
        );
    }

    #[test]
    fn tools_with_long_answers_say_how_long() {
        let mut marked = 0;
        for tool in listing(EVERY) {
            let name = tool["name"].as_str().unwrap();
            if LONG_ANSWERS.contains(&name) {
                marked += 1;
                assert_eq!(
                    tool["_meta"],
                    json!({"anthropic/maxResultSizeChars": 120_000}),
                    "{name}"
                );
            } else {
                assert!(tool.get("_meta").is_none(), "{name}");
            }
        }
        assert_eq!(marked, LONG_ANSWERS.len());
    }
}
