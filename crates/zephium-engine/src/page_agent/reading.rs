//! Which part of a page's text an agent is told: from where it stopped, or
//! from where the words it looks for are.

use serde_json::{json, Value};

use super::PageAgentFailure;

/// The most characters an answer holds.
const MAX_CHARS: usize = 120_000;
/// The most of a page that is ever read, in UTF-16 units.
const MAX_PAGE: usize = 800_000;
const MAX_FIND: usize = 200;
/// How much is told from before a match.
const BEFORE: usize = 200;
const MAX_FOUND: usize = 20;

/// What part of the text was asked for.
pub(crate) struct Reading {
    offset: usize,
    most: usize,
    find: Option<Vec<char>>,
}

/// Text of a frame of another site.
pub(crate) struct FrameText {
    pub(crate) host: String,
    pub(crate) text: String,
}

/// Letters without their case, and every run of spaces as one; beside each
/// the place it has in `text`.
fn folded(text: &[char]) -> Vec<(char, usize)> {
    let mut out: Vec<(char, usize)> = Vec::with_capacity(text.len());
    for (at, letter) in text.iter().enumerate() {
        if letter.is_whitespace() {
            if out.last().is_none_or(|last| last.0 != ' ') {
                out.push((' ', at));
            }
        } else {
            out.extend(letter.to_lowercase().map(|lower| (lower, at)));
        }
    }
    out
}

impl Reading {
    pub(crate) fn new(
        offset: usize,
        most: usize,
        find: Option<&str>,
    ) -> Result<Self, PageAgentFailure> {
        let find = match find {
            None => None,
            Some(words) => {
                let words: Vec<char> = words.trim().chars().collect();
                if words.is_empty() || words.len() > MAX_FIND {
                    return Err(PageAgentFailure::Script(
                        "Say a few words to look for, 200 characters at most.".into(),
                    ));
                }
                Some(folded(&words).into_iter().map(|one| one.0).collect())
            }
        };
        Ok(Self {
            offset,
            most: most.min(MAX_CHARS),
            find,
        })
    }

    /// How much of the page the script has to read for it, in its own units.
    /// It counts more than it gives, so it is asked for more.
    pub(crate) fn reach(&self) -> usize {
        if self.find.is_some() {
            return MAX_PAGE;
        }
        let wanted = self.offset.saturating_add(self.most);
        wanted.saturating_mul(4).saturating_add(1_000).min(MAX_PAGE)
    }

    /// The answer to what the script `read`, with the `frames` it could not.
    pub(crate) fn told(&self, mut read: Value, frames: Vec<FrameText>) -> Value {
        let mut body = match read.get_mut("text").map(Value::take) {
            Some(Value::String(text)) => text,
            _ => String::new(),
        };
        let mut below = String::new();
        for frame in frames {
            let unread = format!("[frame from {}, whose content cannot be read]", frame.host);
            let read = format!("[frame from {}, read below]", frame.host);
            body = body.replacen(&unread, &read, 1);
            below.push_str(&format!("\n\n[In the frame from {}]\n\n", frame.host));
            below.push_str(&frame.text);
        }
        body.push_str(&below);
        let body: Vec<char> = body.chars().collect();

        let mut start = self.offset.min(body.len());
        let mut room = self.most;
        let mut head = String::new();
        if let Some(wanted) = &self.find {
            let found = places(&body, start, wanted);
            read["matches"] = found.len().into();
            read["found_at"] = json!(found.iter().take(MAX_FOUND).collect::<Vec<_>>());
            match found.first() {
                Some(first) => start = before(&body, start, *first),
                None => room = 0,
            }
        } else if self.offset == 0 {
            // What plays is told once, and is no part of the text: it changes
            // while the rest is read.
            for line in read
                .get("media")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let long = line.chars().count() + 1;
                if long < room {
                    room -= long;
                    head.push_str(line);
                    head.push('\n');
                }
            }
            if !head.is_empty() && !body.is_empty() && room > 0 {
                room -= 1;
                head.push('\n');
            }
        }
        let end = start.saturating_add(room).min(body.len());
        let nothing = read.get("matches") == Some(&json!(0));
        if end < body.len() && !nothing {
            read["next_offset"] = end.into();
        }
        let cut = read.get("truncated") == Some(&Value::Bool(true));
        read["truncated"] = (cut || (end < body.len() && !nothing)).into();
        read["offset"] = start.into();
        head.extend(&body[start..end]);
        read["text"] = head.trim_end_matches('\n').into();
        if let Some(read) = read.as_object_mut() {
            for own in ["media", "frames"] {
                read.remove(own);
            }
        }
        read
    }
}

/// Where `wanted` stands in `body` from `start` on.
fn places(body: &[char], start: usize, wanted: &[char]) -> Vec<usize> {
    let text = folded(&body[start..]);
    let mut found = Vec::new();
    let mut at = 0;
    while at + wanted.len() <= text.len() {
        let same = text[at..at + wanted.len()]
            .iter()
            .zip(wanted)
            .all(|(one, other)| one.0 == *other);
        if same {
            found.push(start + text[at].1);
            at += wanted.len();
        } else {
            at += 1;
        }
    }
    found
}

/// A little before `place`, at the beginning of a line or word.
fn before(body: &[char], start: usize, place: usize) -> usize {
    let from = place.saturating_sub(BEFORE).max(start);
    if from == start {
        return start;
    }
    let near = &body[from..place];
    let line = near.iter().position(|letter| *letter == '\n');
    let word = || near.iter().position(|letter| letter.is_whitespace());
    line.or_else(word).map_or(from, |at| from + at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(offset: usize, most: usize, find: Option<&str>, text: &str) -> Value {
        let page =
            json!({ "title": "T", "text": text, "truncated": false, "media": ["video playing"] });
        let reading = Reading::new(offset, most, find).unwrap_or_else(|_| panic!("a part"));
        reading.told(page, Vec::new())
    }

    #[test]
    fn a_text_is_read_on_to_its_end_without_a_gap() {
        let text: String = (0..300).map(|at| format!("kata{at} \u{1f33f} ")).collect();
        let mut offset = 0;
        let mut whole = String::new();
        for turn in 0.. {
            let told = read(offset, 500, None, &text);
            let part = told["text"].as_str().unwrap();
            // What plays is told with the first part alone.
            let part = if turn == 0 {
                part.strip_prefix("video playing\n\n").unwrap()
            } else {
                part
            };
            assert!(part.chars().count() <= 500);
            whole.push_str(part);
            match told.get("next_offset") {
                Some(next) => {
                    assert_eq!(told["truncated"], true);
                    offset = next.as_u64().unwrap() as usize;
                }
                None => {
                    assert_eq!(told["truncated"], false);
                    break;
                }
            }
        }
        assert_eq!(whole, text);
        let past = read(1_000_000, 500, None, "short");
        assert_eq!((&past["text"], past.get("next_offset")), (&json!(""), None));
    }

    #[test]
    fn looking_for_words_starts_a_little_before_them() {
        let text = format!(
            "{}\nThe  Old\nRiver bends.\n{} old river",
            "a ".repeat(400),
            "b ".repeat(50)
        );
        let told = read(0, 60, Some(" old RIVER "), &text);
        assert_eq!(told["matches"], 2);
        assert_eq!(told["found_at"][0], 806);
        assert!(told["text"]
            .as_str()
            .unwrap()
            .starts_with("The  Old\nRiver"));
        assert_eq!(told["offset"], 801);
        // The next match is found from past the first.
        let next = read(810, 60, Some("old river"), &text);
        assert_eq!(next["matches"], 1);
        let none = read(0, 60, Some("lake"), &text);
        assert_eq!((&none["matches"], &none["text"]), (&json!(0), &json!("")));
        assert!(none.get("next_offset").is_none());
        for wrong in ["", "  ", &"x".repeat(201)] {
            assert!(Reading::new(0, 10, Some(wrong)).is_err());
        }
    }

    #[test]
    fn a_frame_that_was_read_stands_at_the_end() {
        let page = json!({ "text": "Top\n\n[frame from b.test, whose content cannot be read]", "truncated": false });
        let frame = FrameText {
            host: "b.test".into(),
            text: "Inside".into(),
        };
        let told = Reading::new(0, 1_000, None)
            .unwrap()
            .told(page, vec![frame]);
        assert_eq!(
            told["text"],
            "Top\n\n[frame from b.test, read below]\n\n[In the frame from b.test]\n\nInside"
        );
    }

    #[test]
    fn the_page_is_asked_for_enough_and_never_for_too_much() {
        let reach = |offset, find| Reading::new(offset, 100, find).unwrap().reach();
        assert_eq!(reach(0, None), 1_400);
        assert_eq!(reach(usize::MAX, None), MAX_PAGE);
        assert_eq!(reach(0, Some("x")), MAX_PAGE);
    }
}
