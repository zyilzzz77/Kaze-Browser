//! The page a person sees when an app signs in. It has no script, sets no
//! cookie and may load nothing; it never holds the code, only a field for it.
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use bytes::Bytes;
use http_body_util::Full;
use hyper::header::{
    HeaderName, HeaderValue, CACHE_CONTROL, CONNECTION, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    LOCATION, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use hyper::{Response, StatusCode};

use super::pairing::{PairingEnd, Shown};
use crate::token::sha256;

const OPENER_POLICY: HeaderName = HeaderName::from_static("cross-origin-opener-policy");

const STYLE: &str = ":root{color-scheme:light dark}\
body{font:16px/1.5 system-ui,sans-serif;max-width:26rem;margin:12vh auto;padding:0 1.5rem}\
h1{font-size:1.25rem;overflow-wrap:anywhere}p{overflow-wrap:anywhere}\
label{display:block;font-weight:600}\
input,button{font:inherit;box-sizing:border-box;width:100%;padding:.6rem;margin:.5rem 0}\
input{font-size:1.5rem;letter-spacing:.2em;text-align:center}";

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Asks for the code Zephium shows.
pub(super) fn ask(shown: &Shown) -> Response<Full<Bytes>> {
    let name = escape(&shown.name);
    let returns_to = escape(&shown.returns_to);
    let flow = escape(&shown.flow);
    let wrong = shown.tries_left.map_or(String::new(), |left| {
        let tries = if left == 1 { "try" } else { "tries" };
        format!("<p role=\"alert\">That is not the code. You have {left} {tries} left.</p>")
    });
    let body = format!(
        "<h1>Connect an app to Zephium</h1>\
<p>An app that calls itself \u{201c}{name}\u{201d} wants to use your signed-in tabs. It returns to {returns_to}.</p>\
<p>Zephium now shows a code of six digits. Type it here to allow this.</p>\
{wrong}\
<form method=\"post\" action=\"/authorize\">\
<input type=\"hidden\" name=\"flow\" value=\"{flow}\">\
<label for=\"code\">Code from Zephium</label>\
<input id=\"code\" name=\"code\" inputmode=\"numeric\" autocomplete=\"off\" maxlength=\"16\" required autofocus>\
<button>Connect</button></form>\
<p>Did you not start this? Close this page and choose Cancel in Zephium.</p>"
    );
    // The browser checks where the form leads, the way back to the app included.
    let target = format!("'self' http://{}", shown.returns_to);
    render(StatusCode::OK, &body, &target)
}

/// Says one thing, and leads nowhere.
pub(super) fn say(status: StatusCode, text: &str) -> Response<Full<Bytes>> {
    let body = format!("<h1>Connect an app to Zephium</h1><p>{}</p>", escape(text));
    render(status, &body, "'none'")
}

pub(super) fn not_open() -> Response<Full<Bytes>> {
    say(
        StatusCode::FORBIDDEN,
        "Open Zephium, go to Settings > Connections, choose Connect by address, then reload this page.",
    )
}

pub(super) fn ended(end: PairingEnd) -> Response<Full<Bytes>> {
    let text = match end {
        PairingEnd::Connected => "This app is connected. You can close this page.",
        PairingEnd::TwoApps => "Two apps tried to connect at the same time, so Zephium stopped both. Start again in Zephium, with one app.",
        PairingEnd::TooManyTries => "The code was wrong too often, so Zephium stopped this. Start again in Zephium and in the app.",
        PairingEnd::TimedOut => "This took too long, so Zephium stopped it. Start again in Zephium and in the app.",
        PairingEnd::NotKept => "Zephium could not finish this. Start again in Zephium and in the app.",
    };
    say(StatusCode::FORBIDDEN, text)
}

/// Back to the app.
pub(super) fn go_to(location: &str) -> Response<Full<Bytes>> {
    match HeaderValue::from_str(location) {
        Ok(location) => {
            let mut response = respond(StatusCode::SEE_OTHER, Bytes::new(), "'none'");
            response.headers_mut().insert(LOCATION, location);
            response
        }
        Err(_) => say(StatusCode::BAD_REQUEST, "This app cannot be returned to."),
    }
}

fn render(status: StatusCode, body: &str, form_action: &str) -> Response<Full<Bytes>> {
    let page = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width\">\
<title>Connect an app to Zephium</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>"
    );
    respond(status, page.into(), form_action)
}

fn respond(status: StatusCode, body: Bytes, form_action: &str) -> Response<Full<Bytes>> {
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{}'; form-action {form_action}; base-uri 'none'; frame-ancestors 'none'",
        STANDARD.encode(sha256(STYLE.as_bytes()))
    );
    let mut response = Response::new(Full::new(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in [
        (CONTENT_TYPE, "text/html; charset=utf-8"),
        (X_FRAME_OPTIONS, "DENY"),
        // Not `no-referrer`: the form would then send `Origin: null`.
        (REFERRER_POLICY, "same-origin"),
        (OPENER_POLICY, "same-origin"),
        (CACHE_CONTROL, "no-store"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (CONNECTION, "close"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    // Only a host that passed the checks is in it, so this never fails; a
    // page without its policy must not go out all the same.
    match HeaderValue::from_str(&policy) {
        Ok(policy) => {
            headers.insert(CONTENT_SECURITY_POLICY, policy);
        }
        Err(_) => {
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            *response.body_mut() = Full::default();
        }
    }
    response
}
