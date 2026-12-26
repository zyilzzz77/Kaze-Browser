use std::collections::BTreeMap;

use crate::segment::{split_space, Segment};
use crate::TranslateError;

/// What one request to a service may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub items: usize,
    pub chars: usize,
    pub bytes: usize,
}

/// A text of a batch: a whole segment, or one part of a long one, without the
/// whitespace around it.
#[derive(Clone, PartialEq, Eq)]
pub struct Piece {
    id: u32,
    part: usize,
    parts: usize,
    lead: String,
    text: String,
    trail: String,
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Piece")
            .field("id", &self.id)
            .field("part", &self.part)
            .field("parts", &self.parts)
            .finish_non_exhaustive()
    }
}

/// The texts of one request, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pieces: Vec<Piece>,
}

impl Batch {
    pub fn texts(&self) -> Vec<String> {
        self.pieces.iter().map(|piece| piece.text.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }
}

/// Packs segments into requests, in order. A segment over the limit is cut at
/// a sentence end where there is one.
pub fn plan(segments: &[Segment], limits: &Limits) -> Vec<Batch> {
    let mut batches = Vec::new();
    let mut batch = Batch::default();
    let (mut chars, mut bytes) = (0usize, 0usize);
    for segment in segments {
        let cut = cut(&segment.text, limits);
        let parts = cut.len();
        for (part, slice) in cut.into_iter().enumerate() {
            let (lead, text, trail) = split_space(slice);
            let count = text.chars().count();
            let full = batch.pieces.len() >= limits.items.max(1)
                || chars.saturating_add(count) > limits.chars
                || bytes.saturating_add(text.len()) > limits.bytes;
            if full && !batch.is_empty() {
                batches.push(std::mem::take(&mut batch));
                (chars, bytes) = (0, 0);
            }
            chars = chars.saturating_add(count);
            bytes = bytes.saturating_add(text.len());
            batch.pieces.push(Piece {
                id: segment.id,
                part,
                parts,
                lead: lead.to_owned(),
                text: text.to_owned(),
                trail: trail.to_owned(),
            });
        }
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// Puts a service's answers in the place of a batch's texts, whitespace and
/// all. Any count but the one asked for is refused: a shifted answer would
/// write texts over the wrong nodes.
pub fn join(batch: &Batch, texts: Vec<String>) -> Result<Vec<Piece>, TranslateError> {
    if texts.len() != batch.pieces.len() {
        return Err(TranslateError::BadReply);
    }
    Ok(batch
        .pieces
        .iter()
        .zip(texts)
        .map(|(piece, text)| Piece {
            text: text.trim().to_owned(),
            ..piece.clone()
        })
        .collect())
}

/// Collects answered pieces until a segment has all of its parts.
#[derive(Default)]
pub struct Rejoin {
    waiting: BTreeMap<u32, BTreeMap<usize, String>>,
}

impl Rejoin {
    /// Takes answered pieces; returns the segments they complete.
    pub fn add(&mut self, pieces: Vec<Piece>) -> Vec<Segment> {
        let mut whole = Vec::new();
        for piece in pieces {
            let text = format!("{}{}{}", piece.lead, piece.text, piece.trail);
            if piece.parts <= 1 {
                whole.push(Segment { id: piece.id, text });
                continue;
            }
            let held = self.waiting.entry(piece.id).or_default();
            held.insert(piece.part, text);
            if held.len() == piece.parts {
                let parts = self.waiting.remove(&piece.id).unwrap_or_default();
                whole.push(Segment {
                    id: piece.id,
                    text: parts.into_values().collect(),
                });
            }
        }
        whole
    }
}

/// `text` in slices that each fit a request on their own.
fn cut<'a>(text: &'a str, limits: &Limits) -> Vec<&'a str> {
    let mut slices = Vec::new();
    let mut rest = text;
    while let Some(limit) = overflow(rest, limits) {
        let (slice, after) = rest.split_at(boundary(rest, limit));
        slices.push(slice);
        rest = after;
    }
    slices.push(rest);
    slices
}

/// The byte the limits end at, if `text` is longer. At least one character
/// always fits, so cutting always ends.
fn overflow(text: &str, limits: &Limits) -> Option<usize> {
    let mut chars = 0usize;
    for (at, char) in text.char_indices() {
        chars += 1;
        if at > 0 && (chars > limits.chars || at + char.len_utf8() > limits.bytes) {
            return Some(at);
        }
    }
    None
}

/// Where to cut before `limit`: after a sentence, else after a space, else
/// between two characters that do not belong together.
fn boundary(text: &str, limit: usize) -> usize {
    let head = &text[..limit];
    let half = limit / 2;
    let mut sentence = None;
    let mut space = None;
    let mut before = None;
    for (at, char) in head.char_indices() {
        if char.is_whitespace() {
            let end = at + char.len_utf8();
            space = Some(end);
            if matches!(before, Some('.' | '!' | '?' | '…' | '।' | '؟')) || char == '\n' {
                sentence = Some(end);
            }
        } else if matches!(char, '。' | '！' | '？') {
            sentence = Some(at + char.len_utf8());
        }
        before = Some(char);
    }
    if let Some(at) = sentence.filter(|at| *at >= half).or(space) {
        return at;
    }
    let mut at = limit;
    while let Some(previous) = text[..at].chars().next_back() {
        let next = text[at..].chars().next();
        if !next.is_some_and(|next| belong(previous, next)) {
            return at;
        }
        at -= previous.len_utf8();
        if at < half.max(1) {
            break;
        }
    }
    limit
}

/// Whether two characters show as one, so a cut between them would break it.
fn belong(previous: char, next: char) -> bool {
    let flag = |char| matches!(char, '\u{1F1E6}'..='\u{1F1FF}');
    previous == '\u{200D}'
        || (flag(previous) && flag(next))
        || matches!(
            next,
            '\u{0300}'..='\u{036F}'
                | '\u{200D}'
                | '\u{20D0}'..='\u{20FF}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{1F3FB}'..='\u{1F3FF}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        items: 3,
        chars: 20,
        bytes: 1000,
    };

    fn segments(texts: &[&str]) -> Vec<Segment> {
        texts
            .iter()
            .enumerate()
            .map(|(id, text)| Segment {
                id: id as u32,
                text: (*text).to_owned(),
            })
            .collect()
    }

    /// Plans, answers every text with `change`, and puts it back together.
    fn round(segments: &[Segment], limits: &Limits, change: fn(&str) -> String) -> Vec<Segment> {
        let mut rejoin = Rejoin::default();
        let mut whole = Vec::new();
        for batch in plan(segments, limits) {
            assert!(batch.len() <= limits.items);
            let texts = batch.texts();
            let chars: usize = texts.iter().map(|text| text.chars().count()).sum();
            assert!(chars <= limits.chars, "{chars}");
            assert!(texts.iter().map(String::len).sum::<usize>() <= limits.bytes);
            let answers = texts.iter().map(|text| change(text)).collect();
            whole.extend(rejoin.add(join(&batch, answers).unwrap()));
        }
        whole
    }

    #[test]
    fn batches_keep_every_limit_and_the_order() {
        let texts = segments(&["one", "two", "three", "four", "a longer text here", "x"]);
        let batches = plan(&texts, &LIMITS);
        assert_eq!(
            batches.iter().map(Batch::len).collect::<Vec<_>>(),
            [3, 1, 2]
        );
        assert_eq!(round(&texts, &LIMITS, str::to_owned), texts);
        let bytes = Limits {
            items: 9,
            chars: 100,
            bytes: 8,
        };
        assert_eq!(plan(&segments(&["日本", "日本"]), &bytes).len(), 2);
        assert!(plan(&[], &LIMITS).is_empty());
    }

    #[test]
    fn whitespace_never_leaves_and_always_returns() {
        let texts = segments(&["  Hello ", "\n42\u{a0}"]);
        let batch = &plan(&texts, &LIMITS)[0];
        assert_eq!(batch.texts(), ["Hello", "42"]);
        let whole = round(&texts, &LIMITS, |text| format!(" {} ", text.to_uppercase()));
        assert_eq!(whole[0].text, "  HELLO ");
        assert_eq!(whole[1].text, "\n42\u{a0}");
    }

    #[test]
    fn a_long_segment_is_cut_at_sentences_and_put_back() {
        let texts = segments(&["First part here. Second part. Third goes on. End"]);
        let sent: Vec<_> = plan(&texts, &LIMITS)
            .iter()
            .flat_map(Batch::texts)
            .collect();
        assert_eq!(sent[0], "First part here.");
        assert!(sent.len() > 1);
        assert_eq!(round(&texts, &LIMITS, str::to_owned), texts);
    }

    #[test]
    fn a_long_run_without_spaces_is_cut_between_whole_characters() {
        for text in [
            "日本語".repeat(30),
            "👩‍👩‍👧‍👦".repeat(9),
            "e\u{301}".repeat(41),
            "🇮🇩".repeat(25),
            "x".repeat(95),
        ] {
            let texts = segments(&[&text]);
            assert_eq!(round(&texts, &LIMITS, str::to_owned), texts);
            for piece in plan(&texts, &LIMITS).iter().flat_map(Batch::texts) {
                assert!(!piece.starts_with(['\u{200D}', '\u{301}']), "{piece}");
            }
        }
    }

    #[test]
    fn an_answer_of_another_count_is_refused() {
        let batch = &plan(&segments(&["a", "b"]), &LIMITS)[0];
        for answer in [vec![], vec!["a".to_owned()], vec![String::new(); 3]] {
            assert_eq!(join(batch, answer), Err(TranslateError::BadReply));
        }
    }

    #[test]
    fn debug_shows_no_text() {
        let shown = format!("{:?}", plan(&segments(&["secret"]), &LIMITS));
        assert!(!shown.contains("secret"));
    }
}
