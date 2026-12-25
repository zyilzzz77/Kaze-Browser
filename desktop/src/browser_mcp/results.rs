//! Which links of a results page are results, and how many fit an answer.

use std::collections::HashSet;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use url::Url;

use super::say::plain;

/// A page with fewer results than this has not shown them yet.
pub(super) const FEW_LINKS: usize = 4;
const MAX_LINKS: usize = 12;
/// How much of an answer links may take, in percent.
const LINKS_SHARE: usize = 40;

/// Engines whose own pages are never what was looked for. One the person set
/// up may search a single site, whose own pages are the results.
const ENGINES: [&str; 4] = ["google", "duckduckgo", "bing", "brave"];
/// Places engines keep their own help, terms and sign-in, by the first part of
/// the host.
const SERVICES: [&str; 13] = [
    "about",
    "account",
    "accounts",
    "ads",
    "feedback",
    "help",
    "legal",
    "login",
    "myaccount",
    "policies",
    "policy",
    "privacy",
    "support",
];

/// The words of a link and where it leads.
pub(super) type Link = (String, String);

/// The results among the links of the page at `page`, each address once.
pub(super) fn results(page: &str, links: &[Link]) -> Vec<Link> {
    let page = Url::parse(page).ok();
    let own = page.as_ref().and_then(Url::host_str).map(bare);
    let mut outside = Vec::new();
    let mut every = Vec::new();
    let mut known = HashSet::new();
    for (words, address) in links {
        let Ok(url) = Url::parse(address) else {
            continue;
        };
        let target = behind(&url);
        let led = target.is_some();
        let url = target.unwrap_or(url);
        let mut once = url.clone();
        once.set_fragment(None);
        if !known.insert(String::from(once)) {
            continue;
        }
        let link = (words.clone(), String::from(url.clone()));
        let host = url.host_str().map(bare).unwrap_or_default();
        let engines_own = own.is_some_and(|own| {
            // A redirect that could not be read is still a result.
            (host == own && !(led || is_redirect(&url))) || is_service(own, host)
        });
        if !engines_own {
            outside.push(link.clone());
        }
        every.push(link);
    }
    let one_site = own.is_some_and(|own| !ENGINES.contains(&name(own)));
    if one_site && outside.len() < FEW_LINKS {
        every
    } else {
        outside
    }
}

/// The lines for the links, within their share of `max_chars`.
pub(super) fn lines(links: &[Link], max_chars: usize) -> String {
    let most = max_chars * LINKS_SHARE / 100;
    let mut said = String::from("\n\nLinks on this page:");
    let mut used = said.chars().count();
    let mut count = 0;
    for (words, url) in links {
        let line = format!("\n- {words}: {url}");
        let long = line.chars().count();
        // A shorter one after it may still fit.
        if used + long > most {
            continue;
        }
        said.push_str(&line);
        used += long;
        count += 1;
        if count == MAX_LINKS {
            break;
        }
    }
    if count == 0 {
        String::new()
    } else {
        said
    }
}

/// One result as the engine shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hit {
    pub(super) title: String,
    pub(super) url: String,
    pub(super) snippet: String,
    pub(super) date: Option<String>,
}

/// Fewer than this say too little of how the page is laid out.
const FEW_HITS: usize = 3;
/// How far below its link the lines of one result reach.
const HIT_LINES: usize = 14;
/// How far below its link a result's title may stand.
const TITLE_LINES: usize = 5;
const MAX_SNIPPET: usize = 300;
/// Shorter lines are names, menus and marks rather than sentences.
const SENTENCE: usize = 40;

/// The results one by one, from the page's links and its text, which are both
/// in the page's order. None when they cannot be told apart with confidence.
pub(super) fn tell_apart(links: &[Link], text: &str) -> Option<Vec<Hit>> {
    let lines: Vec<Line> = text.lines().filter_map(Line::read).collect();
    let mut places = Vec::new();
    let mut from = 0;
    for (words, url) in links {
        let words = plain(words, 200);
        let stands = |line: &Line| {
            !words.is_empty()
                && (line.words == words || line.words.starts_with(&format!("{words} ")))
        };
        if let Some(at) = lines.iter().skip(from).position(stands) {
            places.push((from + at, words, url));
            from += at + 1;
        }
    }
    let mut hits = Vec::new();
    for (place, (at, words, url)) in places.iter().enumerate() {
        let end = places.get(place + 1).map_or(lines.len(), |next| next.0);
        let own = &lines[*at..end.min(at + HIT_LINES)];
        let heading = own.iter().take(TITLE_LINES).position(|line| line.heading);
        let title = match heading {
            Some(at) => own[at].words.clone(),
            None if is_address(words) => continue,
            None => words.clone(),
        };
        let below = own.iter().skip(heading.unwrap_or(0) + 1);
        let below: Vec<&str> = below
            .take_while(|line| !line.heading)
            .map(|line| line.words.as_str())
            .filter(|line| *line != title && !is_address(line))
            .collect();
        let (date, snippet) = read_below(&below);
        hits.push((
            heading.is_some(),
            Hit {
                title,
                url: (*url).clone(),
                snippet,
                date,
            },
        ));
    }
    // Where results have headings, links without one are what stands beside
    // them: parts of a site, other questions, pictures.
    let headed = hits.iter().filter(|(headed, _)| *headed).count();
    if headed * 2 >= hits.len() {
        hits.retain(|(headed, _)| *headed);
    }
    let hits: Vec<Hit> = hits.into_iter().map(|(_, hit)| hit).collect();
    let told = hits.iter().filter(|hit| !hit.snippet.is_empty()).count();
    (hits.len() >= FEW_HITS && told * 2 >= hits.len()).then_some(hits)
}

struct Line {
    heading: bool,
    words: String,
}

impl Line {
    /// A line of light Markdown without its marks.
    fn read(line: &str) -> Option<Self> {
        let line = line.trim();
        let marks = line.bytes().take_while(|byte| *byte == b'#').count();
        let heading = (1..=6).contains(&marks) && line[marks..].starts_with(' ');
        let line = if heading { &line[marks..] } else { line };
        let line = line.trim_start_matches(['-', '>', '|', ' ']);
        let words = plain(&without_pictures(line), 1_000);
        (!words.is_empty()).then_some(Self { heading, words })
    }
}

fn without_pictures(line: &str) -> String {
    let mut rest = line;
    let mut kept = String::new();
    while let Some(start) = rest.find("[image: ") {
        let Some(end) = rest[start..].find(']') else {
            break;
        };
        kept.push_str(&rest[..start]);
        rest = &rest[start + end + 1..];
    }
    kept.push_str(rest);
    kept
}

/// An address, or the path to a page as engines write it.
fn is_address(line: &str) -> bool {
    line.contains(" \u{203a} ")
        || line.starts_with("http://")
        || line.starts_with("https://")
        || (line.contains('.') && !line.contains(' '))
}

/// The date and the snippet among the lines under a title.
fn read_below(lines: &[&str]) -> (Option<String>, String) {
    let mut date = None;
    let mut snippet = String::new();
    for line in lines {
        let mut line = *line;
        if date.is_none() {
            if is_date(line, true) {
                date = Some(line.to_owned());
                continue;
            }
            for mark in [" \u{2014} ", " \u{b7} ", " - "] {
                if let Some((before, after)) = line.split_once(mark) {
                    if is_date(before, false) {
                        date = Some(before.to_owned());
                        line = after;
                        break;
                    }
                }
            }
        }
        if line.chars().count() >= SENTENCE {
            if !snippet.is_empty() {
                snippet.push(' ');
            }
            snippet.push_str(line);
        }
    }
    (date, plain(&snippet, MAX_SNIPPET))
}

/// Whether `text` reads like "Dec 4, 2025" or "3 days ago", in any language
/// when it stands where engines put a date, and more strictly when `alone`.
fn is_date(text: &str, alone: bool) -> bool {
    let text = text.trim();
    let words: Vec<&str> = text.split_whitespace().collect();
    if text.chars().count() > 30 || words.len() > 5 || !text.contains(|c: char| c.is_ascii_digit())
    {
        return false;
    }
    let is_year = |word: &str| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        word.len() == 4 && matches!(word.parse(), Ok(1990..=2100))
    };
    let is_short = |word: &&str| {
        let digits = word.chars().filter(char::is_ascii_digit).count();
        digits <= 4 && word.chars().count() <= 12
    };
    let ago = matches!(words.last(), Some(&("ago" | "lalu")));
    let year = words.iter().any(|word| is_year(word));
    words.len() > 1 && words.iter().all(is_short) && (!alone || ago || year)
}

fn bare(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// What an engine is called, without the part of the host that only says that
/// it searches.
fn name(host: &str) -> &str {
    let host = ["search.", "html.", "lite."]
        .iter()
        .find_map(|part| host.strip_prefix(part))
        .unwrap_or(host);
    host.split('.').next().unwrap_or_default()
}

fn is_service(own: &str, host: &str) -> bool {
    let mut parts = host.split('.');
    // Bing's help and terms are at Microsoft.
    (name(own) == "bing" && host == "go.microsoft.com")
        || (parts.next().is_some_and(|first| SERVICES.contains(&first))
            && parts.any(|part| part == name(own)))
}

fn is_redirect(url: &Url) -> bool {
    let host = url.host_str().map(bare).unwrap_or_default();
    match name(host) {
        "bing" => url.path() == "/ck/a",
        "duckduckgo" => url.path() == "/l/",
        "google" => url.path() == "/url",
        _ => false,
    }
}

/// Where an engine's own redirect leads.
fn behind(url: &Url) -> Option<Url> {
    if !is_redirect(url) {
        return None;
    }
    let part = |wanted: &str| {
        url.query_pairs()
            .find(|(key, _)| key == wanted)
            .map(|(_, value)| value.into_owned())
    };
    let target = match url.path() {
        "/ck/a" => {
            let coded = part("u")?;
            let bytes = URL_SAFE_NO_PAD.decode(coded.strip_prefix("a1")?).ok()?;
            String::from_utf8(bytes).ok()?
        }
        "/l/" => part("uddg")?,
        _ => part("q").or_else(|| part("url"))?,
    };
    Url::parse(&target).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(page: &str, links: &[&str]) -> Vec<String> {
        let links: Vec<Link> = links
            .iter()
            .map(|url| ("Words".to_owned(), (*url).to_owned()))
            .collect();
        results(page, &links)
            .into_iter()
            .map(|(_, url)| url)
            .collect()
    }

    #[test]
    fn an_engines_own_links_and_repeats_are_left_out() {
        assert_eq!(
            kept(
                "https://duckduckgo.com/?q=rust",
                &[
                    "https://duckduckgo.com/?q=rust&ia=images",
                    "https://duckduckgo.com/y.js?ad_domain=shop.example",
                    "https://www.rust-lang.org/",
                    "https://www.rust-lang.org/#install",
                    "https://doc.rust-lang.org/book/",
                    "https://duckduckgo.com/about",
                    "nonsense",
                ]
            ),
            [
                "https://www.rust-lang.org/",
                "https://doc.rust-lang.org/book/"
            ]
        );
        // Another service of the same company can be a result.
        assert_eq!(
            kept(
                "https://www.google.co.id/search?q=docs",
                &[
                    "https://docs.google.com/document/",
                    "https://support.google.com/websearch",
                    "https://policies.google.com/terms",
                    "https://support.example.com/",
                ]
            ),
            [
                "https://docs.google.com/document/",
                "https://support.example.com/"
            ]
        );
    }

    #[test]
    fn a_redirect_is_read_for_where_it_leads() {
        assert_eq!(
            kept(
                "https://www.bing.com/search?q=a",
                &[
                    "https://www.bing.com/ck/a?!&&p=1&u=a1aHR0cHM6Ly9leGFtcGxlLmNvbS9h&ntb=1",
                    "https://www.bing.com/ck/a?p=2&u=broken",
                    "https://www.bing.com/images/search?q=a",
                    "https://go.microsoft.com/fwlink/?LinkId=1",
                ]
            ),
            [
                "https://example.com/a",
                "https://www.bing.com/ck/a?p=2&u=broken"
            ]
        );
        assert_eq!(
            kept(
                "https://html.duckduckgo.com/html/?q=a",
                &["https://duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.com%2F%3Fa%3D1&rut=x"]
            ),
            ["https://example.com/?a=1"]
        );
        // One that leads nowhere on the web is not followed.
        assert_eq!(
            kept(
                "https://www.google.com/search?q=a",
                &["https://www.google.com/url?q=javascript:alert(1)"]
            ),
            ["https://www.google.com/url?q=javascript:alert(1)"]
        );
    }

    #[test]
    fn a_site_that_is_its_own_engine_keeps_its_pages() {
        let page = "https://wiki.example/search?q=a";
        let own = ["https://wiki.example/A", "https://wiki.example/B"];
        assert_eq!(kept(page, &own), own);
        // One that finds pages elsewhere is an engine like the others.
        let elsewhere = [
            "https://a.example/",
            "https://b.example/",
            "https://c.example/",
            "https://d.example/",
        ];
        let mixed = [&own[..], &elsewhere[..]].concat();
        assert_eq!(kept(page, &mixed), elsewhere);
    }

    fn link(words: &str, url: &str) -> Link {
        (words.to_owned(), url.to_owned())
    }

    /// The title is a heading inside the link, with the address under it, as
    /// Google has it.
    #[test]
    fn results_with_a_heading_in_the_link_are_told_apart() {
        let text = "About 1,000 results\n\n### Rust Programming Language\nRust\nhttps://www.rust-lang.org\n\nA language empowering everyone to build reliable and efficient software.\n\nLearn Rust\n\n### The Rust Book\nRust Documentation\nhttps://doc.rust-lang.org \u{203a} book\n\nDec 4, 2025 \u{2014} This book is about the language and how to get started with it today.\n\n### Rust (video game)\n\n3 hari yang lalu \u{2014} Rust is a multiplayer survival video game developed by Facepunch Studios.";
        let links = [
            link("Rust Programming Language", "https://www.rust-lang.org/"),
            link("Learn Rust", "https://www.rust-lang.org/learn"),
            link("The Rust Book", "https://doc.rust-lang.org/book/"),
            link("Rust (video game)", "https://rust.example/"),
        ];
        let hits = tell_apart(&links, text).unwrap();
        assert_eq!(hits.len(), 3, "what has no heading is no result: {hits:?}");
        assert_eq!(hits[0].title, "Rust Programming Language");
        assert_eq!(hits[0].url, "https://www.rust-lang.org/");
        assert!(hits[0].snippet.starts_with("A language empowering"));
        assert_eq!(hits[0].date, None);
        assert_eq!(hits[1].date.as_deref(), Some("Dec 4, 2025"));
        assert!(hits[1].snippet.starts_with("This book is"));
        assert_eq!(hits[2].date.as_deref(), Some("3 hari yang lalu"));
    }

    /// The address comes first and is what the link says, as DuckDuckGo has
    /// it; without headings the link's words are the title.
    #[test]
    fn an_address_is_never_taken_for_a_title() {
        let text = |mark: &str| {
            ["one", "two", "three"]
                .map(|name| {
                    format!("{name}.example \u{203a} docs\n\n{mark}Title {name}\n\nA sentence about {name} that is long enough to be a snippet.\n\n2 days ago")
                })
                .join("\n\n")
        };
        let by_address = ["one", "two", "three"].map(|name| {
            link(
                &format!("{name}.example \u{203a} docs"),
                &format!("https://{name}.example/docs"),
            )
        });
        let hits = tell_apart(&by_address, &text("## ")).unwrap();
        assert_eq!(hits[1].title, "Title two");
        assert_eq!(hits[1].url, "https://two.example/docs");
        assert_eq!(hits[1].date.as_deref(), Some("2 days ago"));
        assert!(hits[1].snippet.contains("about two"));
        assert_eq!(tell_apart(&by_address, &text("")), None);

        let by_title = ["one", "two", "three"].map(|name| {
            link(
                &format!("Title {name}"),
                &format!("https://{name}.example/"),
            )
        });
        let hits = tell_apart(&by_title, &text("")).unwrap();
        assert_eq!(hits[2].title, "Title three");
    }

    #[test]
    fn what_cannot_be_told_apart_is_left_as_it_is() {
        let links = [
            link("One", "https://a.example/"),
            link("Two", "https://b.example/"),
            link("Three", "https://c.example/"),
        ];
        assert_eq!(tell_apart(&links, "One\nTwo\nThree"), None);
        assert_eq!(tell_apart(&links, "Nothing of it"), None);
        assert_eq!(tell_apart(&[], ""), None);
        assert_eq!(tell_apart(&links, "####### \u{e9}[image: \u{e9}"), None);
    }

    #[test]
    fn a_date_is_told_from_other_numbers() {
        for date in ["Dec 4, 2025", "2 days ago", "4 Des 2025", "2025 m. gruodis"] {
            assert!(is_date(date, true), "{date}");
        }
        assert!(is_date("vor 3 Tagen", false));
        for other in ["Top 10 tips", "1,240 votes", "4.8", "Rust 1.85 is out", ""] {
            assert!(!is_date(other, true), "{other}");
        }
    }

    #[test]
    fn links_keep_to_their_share() {
        let links: Vec<Link> = (0..40)
            .map(|n| (format!("Result {n}"), format!("https://r.example/{n}")))
            .collect();
        assert_eq!(lines(&links, 8_000).matches("\n- ").count(), MAX_LINKS);
        for max in [200, 500, 1_000] {
            let said = lines(&links, max);
            assert!(said.chars().count() <= max * LINKS_SHARE / 100, "{max}");
            assert!(said.contains("Result 0"));
        }
        let long = (
            "Long".to_owned(),
            format!("https://r.example/{}", "a".repeat(900)),
        );
        let said = lines(&[long.clone(), links[0].clone()], 1_000);
        assert!(!said.contains("Long") && said.contains("Result 0"));
        assert_eq!(lines(&[long], 1_000), "");
    }
}
