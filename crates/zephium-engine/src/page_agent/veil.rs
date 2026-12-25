//! Leaves out of a page's traffic what may open an account to others: whoever
//! reads a record of it needs to know that a token was sent, never which.

use serde_json::{Map, Value};

pub(crate) const HIDDEN: &str = "<hidden>";
/// The most of one body that is told.
const MAX_BODY: usize = 64 * 1024;
const MAX_HEADERS: usize = 60;
const MAX_HEADER: usize = 1_000;
const MAX_URL: usize = 2_000;

const PARTS: [&str; 32] = [
    "token",
    "secret",
    "passw",
    "passcode",
    "passphrase",
    "passkey",
    "userpass",
    "pwd",
    "sandi",
    "signature",
    "session",
    "sessid",
    "sesskey",
    "credential",
    "api_key",
    "apikey",
    "authkey",
    "accesskey",
    "privatekey",
    "seedphrase",
    "jwt",
    "csrf",
    "xsrf",
    "nonce",
    "samlre",
    "samlart",
    "cookie",
    "authoriz",
    "cvv",
    "cardnum",
    "ccnum",
    "one_time",
];
const WORDS: [&str; 27] = [
    "key",
    "code",
    "sig",
    "auth",
    "sid",
    "sess",
    "pass",
    "pin",
    "otp",
    "ticket",
    "card",
    "cvc",
    "csc",
    "pan",
    "iban",
    "ssn",
    "bearer",
    "totp",
    "mfa",
    "2fa",
    "assertion",
    "verifier",
    "saml",
    "recovery",
    "onetime",
    "kode",
    "seed",
];
/// What a code is for when it opens something, whichever way it is written.
const CODES: [&str; 13] = [
    "verif", "secur", "auth", "sms", "otp", "mfa", "2fa", "login", "confirm", "recover", "backup",
    "reset", "keamanan",
];
/// How a pair of a name and a value calls the two.
const NAMES: [&str; 8] = [
    "name",
    "key",
    "id",
    "field",
    "fieldname",
    "param",
    "parameter",
    "header",
];
const VALUES: [&str; 5] = ["value", "val", "values", "content", "defaultvalue"];

/// `name` in lower case, its words apart.
fn words(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let (mut lower, mut upper) = (false, false);
    let mut letters = name.chars().take(200).peekable();
    while let Some(letter) = letters.next() {
        let next = letters.peek().is_some_and(char::is_ascii_lowercase);
        if letter.is_ascii_uppercase() && (lower || (upper && next)) {
            out.push('_');
        }
        lower = letter.is_ascii_lowercase() || letter.is_ascii_digit();
        upper = letter.is_ascii_uppercase();
        out.push(if letter.is_alphanumeric() {
            letter.to_ascii_lowercase()
        } else {
            '_'
        });
    }
    out
}

/// Whether what is called `name` may be something that opens an account.
pub(crate) fn opens(name: &str) -> bool {
    let name = words(name);
    let whole = name.replace('_', "");
    // Two words side by side can look like another: a compass and its width.
    let joined = |part: &str| !matches!(part, "passw" | "nonce") && whole.contains(part);
    PARTS.iter().any(|part| name.contains(part) || joined(part))
        || name.split('_').any(|word| {
            let plain = word.trim_end_matches(|letter: char| letter.is_ascii_digit());
            WORDS.contains(&word) || WORDS.contains(&plain)
        })
        || (whole.contains("code") && CODES.iter().any(|what| whole.contains(what)))
}

/// The first part of a signed token, by its look alone.
fn signed(word: &str, after: Option<&u8>) -> bool {
    word.starts_with("eyJ") && word.len() >= 11 && after == Some(&b'.')
}

fn card(text: &str) -> bool {
    let digits: Vec<u32> = text
        .chars()
        .filter(|letter| !matches!(letter, ' ' | '-'))
        .map(|letter| letter.to_digit(10).unwrap_or(99))
        .collect();
    if !matches!(digits.len(), 15 | 16) || digits.contains(&99) {
        return false;
    }
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(at, digit)| match at % 2 {
            1 if digit * 2 > 9 => digit * 2 - 9,
            1 => digit * 2,
            _ => *digit,
        })
        .sum();
    sum.is_multiple_of(10)
}

fn decoded(text: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", text.replace('&', "%26")).as_bytes())
        .next()
        .map(|pair| pair.1.into_owned())
        .unwrap_or_default()
}

/// Whether a value holds such a thing itself, written out once or twice more.
fn carries(value: &str) -> bool {
    let mut text = value.to_owned();
    for _ in 0..3 {
        if scanned(&text) != text || card(&text) {
            return true;
        }
        let further = decoded(&text);
        if further == text {
            break;
        }
        text = further;
    }
    false
}

/// `a=b&c=d` without the values that are nobody's business.
fn pairs(text: &str) -> String {
    let told = text.split('&').map(|pair| match pair.split_once('=') {
        Some((name, value)) if !value.is_empty() && (opens(&decoded(name)) || carries(value)) => {
            format!("{name}={HIDDEN}")
        }
        None if carries(pair) => HIDDEN.to_owned(),
        _ => pair.to_owned(),
    });
    told.collect::<Vec<_>>().join("&")
}

/// An address as an agent is told it.
pub(crate) fn address(text: &str) -> String {
    let Ok(mut url) = url::Url::parse(text) else {
        return super::shortened(&scanned(text), MAX_URL);
    };
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return format!("{}:", url.scheme());
    }
    let _ = url.set_username("");
    let _ = url.set_password(None);
    let asked = url.query().map(pairs);
    let spot = url.fragment().map(pairs);
    url.set_query(None);
    url.set_fragment(None);
    let mut told = scanned(url.as_str());
    for (sign, part) in [('?', asked), ('#', spot)] {
        if let Some(part) = part {
            told.push(sign);
            told.push_str(&part);
        }
    }
    super::shortened(&told, MAX_URL)
}

/// Headers without cookies, keys and tokens.
pub(crate) fn headers(headers: Option<&Value>) -> Value {
    let mut told = Map::new();
    let all = headers.and_then(Value::as_object);
    for (name, value) in all.into_iter().flatten().take(MAX_HEADERS) {
        let Some(value) = value.as_str() else {
            continue;
        };
        let value = if opens(name) {
            HIDDEN.to_owned()
        } else if value.contains("://") && url::Url::parse(value).is_ok() {
            address(value)
        } else if value.contains('?') {
            // An address within the site, as in `Location`.
            match value.split_once('?') {
                Some((path, asked)) => format!("{}?{}", scanned(path), pairs(asked)),
                None => value.to_owned(),
            }
        } else {
            scanned(value)
        };
        told.insert(
            super::shortened(name, 100),
            super::shortened(&value, MAX_HEADER).into(),
        );
    }
    Value::Object(told)
}

/// Whether a body of this type is text an agent can read.
pub(crate) fn is_text(mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime.starts_with("text/")
        || mime.ends_with("+json")
        || mime.ends_with("+xml")
        || matches!(
            mime.as_str(),
            "application/json"
                | "application/javascript"
                | "application/x-javascript"
                | "application/xml"
                | "application/x-www-form-urlencoded"
                | "application/graphql"
                | "application/x-ndjson"
        )
}

/// A body as an agent is told it, and whether its end was left out.
pub(crate) fn body(text: &str, mime: &str) -> (String, bool) {
    let mime = mime.to_ascii_lowercase();
    let html = mime.contains("html");
    let told = match serde_json::from_str::<Value>(text) {
        Ok(mut value) if value.is_object() || value.is_array() => {
            veil(&mut value, 0);
            value.to_string()
        }
        _ if mime.contains("urlencoded") => pairs(text),
        _ if html || mime.contains("xml") => scanned(&fields(text, !html)),
        _ => loose(&lines(text)),
    };
    let mut end = told.len().min(MAX_BODY);
    while !told.is_char_boundary(end) {
        end -= 1;
    }
    (told[..end].to_owned(), end < told.len())
}

/// Text of no known kind, which may have parts of a page's source in it.
fn loose(text: &str) -> String {
    scanned(&fields(text, false))
}

/// Text with a value in JSON on some of its lines, as a stream of events has.
fn lines(text: &str) -> String {
    let told = text.split_inclusive('\n').map(|line| {
        let start = line.find(['{', '[']).unwrap_or(0);
        let (before, rest) = line.split_at(start);
        match serde_json::from_str::<Value>(rest) {
            Ok(mut value) if value.is_object() || value.is_array() => {
                veil(&mut value, 0);
                let end = if line.ends_with('\n') { "\n" } else { "" };
                format!("{before}{value}{end}")
            }
            _ => line.to_owned(),
        }
    });
    told.collect()
}

fn nothing(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) => true,
        Value::String(text) => text.is_empty(),
        _ => false,
    }
}

/// Whether an object is a field of a form, whose name opens an account.
fn field_that_opens(all: &Map<String, Value>) -> bool {
    all.iter().any(|(name, value)| {
        let (name, value) = (name.to_ascii_lowercase(), value.as_str().unwrap_or(""));
        (NAMES.contains(&name.as_str()) && opens(value))
            || (matches!(name.as_str(), "type" | "autocomplete")
                && value.to_ascii_lowercase().contains("password"))
    })
}

fn veil(value: &mut Value, depth: usize) {
    match value {
        Value::Object(all) => {
            let field = field_that_opens(all);
            for (name, value) in all.iter_mut() {
                let held = field && VALUES.contains(&name.to_ascii_lowercase().as_str());
                if (held || opens(name)) && !nothing(value) {
                    *value = HIDDEN.into();
                } else {
                    veil(value, depth);
                }
            }
        }
        Value::Array(all) => {
            // A name and its value, as the entries of a form are listed.
            if let [Value::String(name), held] = all.as_mut_slice() {
                if opens(name) && !nothing(held) {
                    *held = HIDDEN.into();
                }
            }
            all.iter_mut().for_each(|value| veil(value, depth));
        }
        Value::String(text) => {
            if card(text) {
                *text = HIDDEN.into();
            } else if text.contains("://") && url::Url::parse(text).is_ok() {
                *text = address(text);
            } else {
                *text = written(text, depth);
            }
        }
        Value::Number(number) if card(&number.to_string()) => *value = HIDDEN.into(),
        _ => {}
    }
}

/// A text within JSON, which may be JSON itself.
fn written(text: &str, depth: usize) -> String {
    if depth < 8 && text.trim_start().starts_with(['{', '[']) {
        if let Ok(mut value) = serde_json::from_str::<Value>(text) {
            veil(&mut value, depth + 1);
            return value.to_string();
        }
    }
    loose(text)
}

/// Where a tag at the start of `text` ends, a `>` within quotes left out.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    let mut first = None;
    for (at, byte) in text.bytes().enumerate().take(16 * 1024) {
        match (byte, quote) {
            (b'>', None) => return Some(at),
            (b'>', _) => first = first.or(Some(at)),
            (b'"' | b'\'', None) => quote = Some(byte),
            (byte, Some(open)) if byte == open => quote = None,
            _ => {}
        }
    }
    first
}

/// Takes what is written in the secret fields and elements of a page's or a
/// document's source out of it.
fn fields(text: &str, xml: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let named = rest[1..]
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || b":-_.".contains(byte))
            .count();
        let full = &rest[1..=named];
        let end = match tag_end(rest) {
            Some(end) if named > 0 => end,
            _ => {
                out.push('<');
                rest = &rest[1..];
                continue;
            }
        };
        let own = attributes(&rest[..end]);
        let secret = own.iter().any(|(name, value)| {
            matches!(
                name.as_str(),
                "name" | "id" | "property" | "autocomplete" | "type" | "key"
            ) && opens(&rest[value.clone()])
        });
        let mut from = 0;
        for (name, value) in own {
            if secret && matches!(name.as_str(), "value" | "content") && !value.is_empty() {
                out.push_str(&rest[from..value.start]);
                out.push_str(HIDDEN);
                from = value.end;
            }
        }
        out.push_str(&rest[from..=end]);
        let closed = rest[..end].ends_with('/');
        rest = &rest[end + 1..];
        // `<code>` in a page is a piece of a program.
        let tag = full.rsplit(':').next().unwrap_or(full);
        let holds = if tag.eq_ignore_ascii_case("textarea") {
            secret
        } else {
            opens(tag) && (xml || tag != "code")
        };
        if !holds || closed {
            continue;
        }
        let whole = xml || rest.trim_start().starts_with("<![CDATA[");
        let until = if whole {
            rest.find(&format!("</{full}"))
        } else {
            rest.find('<')
        };
        let (held, after) = rest.split_at(until.unwrap_or(rest.len()));
        out.push_str(if held.trim().is_empty() { held } else { HIDDEN });
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The attributes of a tag, each with where its value stands.
fn attributes(tag: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let bytes = tag.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() && found.len() < 50 {
        let from = at;
        while at < bytes.len() && (bytes[at].is_ascii_alphanumeric() || b"-_:".contains(&bytes[at]))
        {
            at += 1;
        }
        if at == from {
            at += 1;
            continue;
        }
        let name = tag[from..at].to_ascii_lowercase();
        let mut next = at;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        if bytes.get(next) != Some(&b'=') {
            continue;
        }
        next += 1;
        while next < bytes.len() && bytes[next].is_ascii_whitespace() {
            next += 1;
        }
        let quote = bytes
            .get(next)
            .copied()
            .filter(|sign| b"\"'".contains(sign));
        let start = next + usize::from(quote.is_some());
        let mut end = start;
        while end < bytes.len()
            && match quote {
                Some(quote) => bytes[end] != quote,
                None => !bytes[end].is_ascii_whitespace(),
            }
        {
            end += 1;
        }
        found.push((name, start..end));
        at = end + usize::from(quote.is_some());
    }
    found
}

/// How near its name the value of a pair has to be.
const NEAR: usize = 300;

/// Any other text without the values that follow such a name, and without
/// signed tokens.
fn scanned(text: &str) -> String {
    let bytes = text.as_bytes();
    let part = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    let mut out = String::with_capacity(text.len());
    // What is before `kept` has been written.
    let (mut kept, mut at) = (0, 0);
    // Where a field was named whose value is to be hidden.
    let mut named: Option<usize> = None;
    while at < bytes.len() {
        if !part(bytes[at]) {
            if bytes[at] == b'}' {
                named = None;
            }
            at += 1;
            continue;
        }
        let from = at;
        while at < bytes.len() && part(bytes[at]) {
            at += 1;
        }
        let word = &text[from..at];
        if signed(word, bytes.get(at)) {
            let mut end = at;
            while end < bytes.len() && (part(bytes[end]) || bytes[end] == b'.') {
                end += 1;
            }
            out.push_str(&text[kept..from]);
            out.push_str(HIDDEN);
            (kept, at) = (end, end);
            continue;
        }
        let is = |known: &[&str]| known.iter().any(|name| word.eq_ignore_ascii_case(name));
        if is(&NAMES) {
            if let Some((start, end)) = value_after(bytes, at, false) {
                if opens(&text[start..end]) {
                    named = Some(end);
                }
            }
        }
        let held = is(&VALUES) && named.is_some_and(|name| from.saturating_sub(name) < NEAR);
        let bearer = matches!(word, "Bearer" | "bearer" | "Basic");
        if !bearer && !held && !opens(word) {
            continue;
        }
        let Some((start, end)) = value_after(bytes, at, bearer) else {
            continue;
        };
        out.push_str(&text[kept..start]);
        out.push_str(HIDDEN);
        (kept, at) = (end, end);
    }
    out.push_str(&text[kept..]);
    out
}

/// A quote at the start of `bytes`, also as a page's source writes one.
fn quote(bytes: &[u8]) -> Option<&'static [u8]> {
    const QUOTES: [&[u8]; 9] = [
        b"\"",
        b"'",
        b"`",
        b"&quot;",
        b"&#34;",
        b"&#x22;",
        b"&apos;",
        b"&#39;",
        b"&amp;quot;",
    ];
    QUOTES.into_iter().find(|quote| bytes.starts_with(quote))
}

/// How many backslashes stand at `at`.
fn slashes(bytes: &[u8], at: usize) -> usize {
    let rest = bytes[at..].iter();
    rest.take_while(|byte| **byte == b'\\').count()
}

/// Where the value stands that a name ending at `at` is given.
fn value_after(bytes: &[u8], mut at: usize, bearer: bool) -> Option<(usize, usize)> {
    let spaces = |mut at: usize| {
        while matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
        at
    };
    if bearer {
        let start = spaces(at);
        let end = (start..bytes.len())
            .find(|at| !(bytes[*at].is_ascii_alphanumeric() || b"-._~+/=".contains(&bytes[*at])))
            .unwrap_or(bytes.len());
        return (start > at && end >= start + 8).then_some((start, end));
    }
    // `"name": "value"`, also within a quoted text itself.
    loop {
        at += match bytes.get(at) {
            Some(b'\\' | b']') => 1,
            Some(_) => match quote(&bytes[at..]) {
                Some(quote) => quote.len(),
                None => break,
            },
            None => break,
        };
    }
    at = spaces(at);
    if !matches!(bytes.get(at), Some(b':' | b'=')) || matches!(bytes.get(at + 1), Some(b'=' | b'>'))
    {
        return None;
    }
    at = spaces(at + 1);
    // How deep within quoted texts this one is.
    let deep = slashes(bytes, at);
    let sign = quote(&bytes[at + deep..]);
    let start = sign.map_or(at, |sign| at + deep + sign.len());
    // The kind of a credential comes before it.
    if let Some(kind) = [&b"Bearer "[..], b"bearer ", b"Basic "]
        .into_iter()
        .find(|kind| bytes[start..].starts_with(kind))
    {
        return value_after(bytes, start + kind.len() - 1, true);
    }
    let end = match sign {
        Some(sign) => quoted_until(bytes, start, sign, deep),
        None => (start..bytes.len())
            .find(|at| bytes[*at].is_ascii_whitespace() || b"&,;}<>)\"'".contains(&bytes[*at]))
            .unwrap_or(bytes.len()),
    };
    (end > start).then_some((start, end))
}

/// Where a text begun with `sign`, itself behind `deep` backslashes, ends. One
/// with more of them before it belongs to the text, unless they are the text's.
fn quoted_until(bytes: &[u8], mut at: usize, sign: &[u8], deep: usize) -> usize {
    while at < bytes.len() {
        let before = slashes(bytes, at);
        at += before;
        if bytes[at..].starts_with(sign) {
            let more = before.saturating_sub(deep);
            if more.is_multiple_of(2 * (deep + 1)) {
                return at - deep.min(before);
            }
            at += sign.len();
        } else if before == 0 {
            at += 1;
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl";

    #[test]
    fn an_address_keeps_its_names_and_loses_its_secrets() {
        for (given, told) in [
            (
                "https://a.test/x?page=2&q=dua%20kata",
                "https://a.test/x?page=2&q=dua%20kata",
            ),
            (
                "https://me:pw@a.test/x?access_token=abc&n=1",
                "https://a.test/x?access_token=<hidden>&n=1",
            ),
            (
                "https://a.test/cb?code=123&state=",
                "https://a.test/cb?code=<hidden>&state=",
            ),
            (
                "https://a.test/cb#id_token=abc",
                "https://a.test/cb#id_token=<hidden>",
            ),
            (
                "https://a.test/?next=%2Fgo%3FapiKey%3Dabc",
                "https://a.test/?next=<hidden>",
            ),
            ("data:text/plain,secret", "data:"),
        ] {
            assert_eq!(address(given), told);
        }
        assert!(!address(&format!("https://a.test/reset/{TOKEN}")).contains("eyJ"));
        // Words that only look alike.
        for name in [
            "keyword",
            "monkey",
            "postcode_area",
            "passenger",
            "designer",
            "compassWidth",
            "decoder",
            "barcode",
        ] {
            assert!(!opens(name), "{name}");
        }
        for name in [
            "cvv2",
            "cvc2",
            "authcode",
            "securitycode",
            "smscode",
            "OTPCode",
            "sesskey",
            "SAMLResponse",
            "samlresponse",
            "JSESSIONid",
            "PHPSESSID",
            "_wpnonce",
            "PIN",
            "userPwd",
            "secretAccessKey",
        ] {
            assert!(opens(name), "{name}");
        }
    }

    #[test]
    fn headers_that_carry_an_account_are_only_named() {
        let told = headers(Some(&json!({
            "Cookie": "sid=1", "Set-Cookie": "sid=1", "authorization": "Bearer abc",
            "Proxy-Authorization": "Basic abc", "X-Auth-Token": "abc", "X-Api-Key": "abc",
            "X-CSRF-Header": "abc", "Content-Type": "application/json",
            "Referer": "https://a.test/?token=abc", "Location": "/cb?code=abc&ok=1",
            "X-Other": format!("v1 {TOKEN}"), "Content-Location": format!("/verify/{TOKEN}?next=/home"),
        })));
        let all = told.to_string();
        assert!(
            !all.contains("abc") && !all.contains("sid=1") && !all.contains("eyJ"),
            "{all}"
        );
        assert_eq!(told["Content-Type"], "application/json");
        assert_eq!(told["Location"], "/cb?code=<hidden>&ok=1");
        assert_eq!(told["Content-Location"], "/verify/<hidden>?next=/home");
        assert_eq!(headers(None), json!({}));
    }

    #[test]
    fn bodies_are_told_without_their_secrets() {
        let sent = json!({
            "user": "budi", "password": "hunter2", "nested": [{ "accessToken": "hunter2", "ok": true }],
            "session": { "id": "hunter2" }, "pin": 1234, "card": "4242 4242 4242 4242",
            "other": "4242424242424242", "note": "see https://a.test/?key=hunter2", "token": null,
            "inner": "{\"password\":\"hunter2\",\"a\":1}",
        });
        let (told, cut) = body(&sent.to_string(), "application/json");
        for secret in ["hunter2", "1234", "4242"] {
            assert!(!told.contains(secret), "{secret} in {told}");
        }
        assert!(
            told.contains("budi") && told.contains("\\\"a\\\":1") && !cut,
            "{told}"
        );
        assert_eq!(
            body(
                "user=budi&password=hunter2&otp=1",
                "application/x-www-form-urlencoded"
            )
            .0,
            "user=budi&password=<hidden>&otp=<hidden>"
        );
        for (given, mime) in [
            (
                "<input type=hidden name='csrf_token' value='hunter2'>ok",
                "text/html",
            ),
            ("<INPUT value=\"hunter2\" type=\"password\">ok", "text/html"),
            (
                "<meta content=\"hunter2\" name=\"csrf-token\">ok",
                "text/html; charset=utf-8",
            ),
            ("<script>var c={apiKey:\"hunter2\"}</script>ok", "text/html"),
            ("password = hunter2\nok", "text/plain"),
            (
                "{broken \"secret\": \"a\\\"hunter2\" ok",
                "application/json",
            ),
            ("Authorization: Bearer hunter2hunter2 ok", "text/plain"),
        ] {
            let told = body(given, mime).0;
            assert!(!told.contains("hunter2") && told.contains("ok"), "{told}");
        }
    }

    /// However a field and its value are written down, the value stays unsaid.
    #[test]
    fn no_way_of_writing_a_field_tells_its_secret() {
        let deep = json!({ "a": json!({ "b": json!({ "password": "x\\\"hunter2", "ok": 1 }).to_string() }).to_string() });
        let deep = deep.to_string();
        for (given, mime) in [
            // Elements.
            ("<s:Envelope><wsse:Password Type=\"a>b\">hunter2</wsse:Password><b>ok</b></s:Envelope>", "text/xml"),
            ("<R><SecretAccessKey>hunter2</SecretAccessKey><b>ok</b></R>", "application/xml"),
            ("<R><Password><![CDATA[a<b>hunter2]]></Password><b>ok</b></R>", "application/soap+xml"),
            ("<R><Credentials><Id>hunter2</Id></Credentials><b>ok</b></R>", "text/xml"),
            ("<add key=\"DbPassword\" value=\"hunter2\"/>ok", "text/xml"),
            ("<textarea name=\"token\">hunter2</textarea>ok", "text/html"),
            // A page's data in an attribute.
            ("<div data-page=\"{&quot;csrfToken&quot;:&quot;hunter2&quot;,&quot;a&quot;:&quot;ok&quot;}\">", "text/html"),
            ("<div data-page=\"{&quot;token&quot;:&quot;a\\&quot;hunter2&quot;}\">ok", "text/html"),
            ("<div data-x='[{&#34;name&#34;:&#34;otp&#34;,&#34;value&#34;:&#34;hunter2&#34;}]'>ok", "text/html"),
            // Source within JSON.
            (r#"{"html":"<input value=\"hunter2\" name=\"csrf_token\">ok"}"#, "application/json"),
            (r#"broken {"html":"<input name=\"csrf_token\" value=\"hunter2\">ok"}"#, "application/json"),
            (r#"{"xml":"<Password>hunter2</Password>ok"}"#, "application/json"),
            // Fields by name and value.
            (r#"[{"name":"user","value":"ok"},{"name":"password","value":"hunter2"}]"#, "application/json"),
            (r#"[{"value":"hunter2","Name":"pin_code"},"ok"]"#, "application/json"),
            (r#"{"fields":[["user","ok"],["password","hunter2"]]}"#, "application/json"),
            ("{\"ok\":1}\n{\"value\":\"hunter2\",\"name\":\"password\"}\n", "application/x-ndjson"),
            ("data: [{\"value\":\"hunter2\",\"name\":\"password\"}]\n\nok", "text/event-stream"),
            ("<script>f({name:'password', value:'hunter2'})</script>ok", "text/html"),
            // Quoted texts within quoted texts.
            (deep.as_str(), "application/json"),
            (&format!("broken {deep}"), "text/plain"),
            // Names in one word.
            ("ok=1&cvv2=hunter2&securitycode=hunter2&OTPCode=hunter2", "application/x-www-form-urlencoded"),
            ("<input type=hidden name=\"SAMLResponse\" value=\"hunter2\">ok", "text/html"),
        ] {
            let told = body(given, mime).0;
            assert!(!told.contains("hunter2") && told.contains("ok"), "{given}\n{told}");
        }
        // What is no secret is still told.
        for (given, mime) in [
            ("<p>Run <code>cargo test</code></p>", "text/html"),
            ("<session-view><p>Agenda</p></session-view>", "text/html"),
            ("<R><Name>Budi</Name><Value>7</Value></R>", "text/xml"),
            (
                r#"[{"name":"city","value":"Bandung"},["a","b"]]"#,
                "application/json",
            ),
        ] {
            assert_eq!(body(given, mime).0, given);
        }
    }

    #[test]
    fn any_text_is_read_to_its_end_and_a_long_one_is_cut() {
        for odd in [
            "key=",
            "key:\\é",
            "token: \"\\é",
            "<",
            "<input",
            "<input >",
            "<é>",
            "eyJ",
            "Bearer ",
            "é=é",
            "key='é",
            "key:\\\\\"é\\",
            "key&quot",
            "key=&quot;é",
            "<Password>é",
            "<Password é",
            "<a b='>é",
            "name:\"key\" value:",
        ] {
            for mime in [
                "text/html",
                "text/xml",
                "text/plain",
                "application/x-www-form-urlencoded",
            ] {
                let _ = body(odd, mime);
                let _ = address(odd);
            }
        }
        let (told, cut) = body(&"é".repeat(MAX_BODY), "text/plain");
        assert!(cut && told.len() <= MAX_BODY);
        assert!(is_text("application/problem+json") && is_text("TEXT/html; charset=x"));
        assert!(!is_text("image/png") && !is_text("multipart/form-data") && !is_text(""));
    }
}
