//! Bounded text for the agent, and safe text for the person.

/// The text of one tool result, in characters.
pub(crate) const MAX_RESULT_CHARS: usize = 120_000;

const CUT: &str = "\n[Cut here: the result was too long.]";

/// Cuts on a character boundary and says so, staying within `max` characters.
pub(crate) fn cap(mut text: String, max: usize) -> String {
    // A character is at least one byte, so short text needs no counting.
    if text.len() <= max || text.char_indices().nth(max).is_none() {
        return text;
    }
    let keep = max.saturating_sub(CUT.chars().count());
    if let Some((end, _)) = text.char_indices().nth(keep) {
        text.truncate(end);
    }
    text.push_str(CUT);
    text
}

/// Invisible characters that can reorder or hide what the person reads.
fn is_deceptive(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// One line that is safe to show: an agent chose it, so it gets no control
/// characters, no direction tricks and no endless length.
pub(crate) fn clean_line(text: &str, max: usize) -> String {
    let mut out = String::new();
    let mut chars = 0;
    let mut gap = false;
    for c in text.chars() {
        if is_deceptive(c) {
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            gap = chars > 0;
            continue;
        }
        if chars + 1 + usize::from(gap) > max {
            break;
        }
        if gap {
            out.push(' ');
            chars += 1;
            gap = false;
        }
        out.push(c);
        chars += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_left_alone() {
        assert_eq!(cap("héllo".into(), 5), "héllo");
        assert_eq!(cap(String::new(), 0), "");
    }

    #[test]
    fn long_text_is_cut_between_characters_and_marked() {
        let cut = cap("é".repeat(500), 100);
        assert_eq!(cut.chars().count(), 100);
        assert!(cut.starts_with('é') && cut.ends_with(CUT));
    }

    #[test]
    fn a_line_loses_tricks_and_extra_space() {
        assert_eq!(
            clean_line("  Claude\u{202e}\r\n\tCode\u{0} ", 40),
            "Claude Code"
        );
        assert_eq!(clean_line("abcdef", 3), "abc");
        assert_eq!(clean_line("ab cd", 3), "ab");
        assert_eq!(clean_line("\u{200b}\n", 9), "");
    }
}
