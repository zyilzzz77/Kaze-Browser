/// One text to translate, under the id its page gave it.
#[derive(Clone, PartialEq, Eq)]
pub struct Segment {
    pub id: u32,
    pub text: String,
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segment")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// The whitespace before, the text, and the whitespace after. Services trim,
/// and a lost space joins two words of an inline run.
pub fn split_space(text: &str) -> (&str, &str, &str) {
    let rest = text.trim_start();
    let lead = &text[..text.len() - rest.len()];
    let body = rest.trim_end();
    (lead, body, &rest[body.len()..])
}

/// Whether a service could do anything with the text: it has a letter, and it
/// is not just an address.
pub fn worth_sending(text: &str) -> bool {
    let text = text.trim();
    if !text.chars().any(char::is_alphabetic) {
        return false;
    }
    if text.contains(char::is_whitespace) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let email = lower.split_once('@').is_some_and(|(name, host)| {
        !name.is_empty() && host.contains('.') && !host.contains('@') && !host.ends_with('.')
    });
    !(email || lower.contains("://") || lower.starts_with("www."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_comes_back_exactly() {
        for text in [
            "",
            " ",
            "a",
            "  42 ",
            "\n\t Hello there \u{a0}",
            "\u{3000}日本\u{3000}",
        ] {
            let (lead, body, trail) = split_space(text);
            assert_eq!(format!("{lead}{body}{trail}"), text);
            assert_eq!(body.trim(), body);
        }
        assert_eq!(split_space(" a b "), (" ", "a b", " "));
    }

    #[test]
    fn numbers_addresses_and_symbols_stay_home() {
        for text in [
            "",
            "42",
            "12:30 – 13:00",
            "€ 9.99",
            "https://example.com/a",
            "www.example.com",
            "a.b@example.com",
            "→",
        ] {
            assert!(!worth_sending(text), "{text}");
        }
        for text in [
            "Hi",
            "日",
            "see https://example.com",
            "@name",
            "a@b",
            "3 days",
        ] {
            assert!(worth_sending(text), "{text}");
        }
    }

    #[test]
    fn debug_shows_no_text() {
        let shown = format!(
            "{:?}",
            Segment {
                id: 7,
                text: "private words".into()
            }
        );
        assert!(shown.contains('7') && !shown.contains("private"));
    }
}
