/// A language Zephium can name as a source or a target.
#[derive(Debug, PartialEq, Eq)]
pub struct Lang {
    /// The tag settings store, as in `zephium_core::preferences::LANGUAGES`.
    pub tag: &'static str,
    pub english: &'static str,
    pub native: &'static str,
    /// DeepL names some targets by region but takes a source without one.
    pub(crate) deepl_source: Option<&'static str>,
    pub(crate) deepl_target: Option<&'static str>,
}

impl Lang {
    /// Whether the language is written from right to left.
    pub fn rtl(&self) -> bool {
        matches!(self.tag, "ar" | "fa" | "he")
    }

    pub(crate) fn primary(&self) -> &'static str {
        self.tag.split('-').next().unwrap_or(self.tag)
    }
}

const fn lang(
    tag: &'static str,
    english: &'static str,
    native: &'static str,
    source: &'static str,
    target: &'static str,
) -> Lang {
    Lang {
        tag,
        english,
        native,
        deepl_source: Some(source),
        deepl_target: Some(target),
    }
}

static LANGS: &[Lang] = &[
    lang("en", "English", "English", "EN", "EN-US"),
    lang("ar", "Arabic", "العربية", "AR", "AR"),
    lang("bg", "Bulgarian", "Български", "BG", "BG"),
    lang("bn", "Bengali", "বাংলা", "BN", "BN"),
    lang("ca", "Catalan", "Català", "CA", "CA"),
    lang("cs", "Czech", "Čeština", "CS", "CS"),
    lang("da", "Danish", "Dansk", "DA", "DA"),
    lang("de", "German", "Deutsch", "DE", "DE"),
    lang("el", "Greek", "Ελληνικά", "EL", "EL"),
    lang("es", "Spanish", "Español", "ES", "ES"),
    lang(
        "es-419",
        "Spanish (Latin America)",
        "Español (Latinoamérica)",
        "ES",
        "ES-419",
    ),
    lang("et", "Estonian", "Eesti", "ET", "ET"),
    lang("fa", "Persian", "فارسی", "FA", "FA"),
    lang("fi", "Finnish", "Suomi", "FI", "FI"),
    lang("fil", "Filipino", "Filipino", "TL", "TL"),
    lang("fr", "French", "Français", "FR", "FR"),
    lang("he", "Hebrew", "עברית", "HE", "HE"),
    lang("hi", "Hindi", "हिन्दी", "HI", "HI"),
    lang("hr", "Croatian", "Hrvatski", "HR", "HR"),
    lang("hu", "Hungarian", "Magyar", "HU", "HU"),
    lang("id", "Indonesian", "Bahasa Indonesia", "ID", "ID"),
    lang("it", "Italian", "Italiano", "IT", "IT"),
    lang("ja", "Japanese", "日本語", "JA", "JA"),
    lang("ko", "Korean", "한국어", "KO", "KO"),
    lang("lt", "Lithuanian", "Lietuvių", "LT", "LT"),
    lang("lv", "Latvian", "Latviešu", "LV", "LV"),
    lang("ms", "Malay", "Bahasa Melayu", "MS", "MS"),
    lang("nb", "Norwegian", "Norsk", "NB", "NB"),
    lang("nl", "Dutch", "Nederlands", "NL", "NL"),
    lang("pl", "Polish", "Polski", "PL", "PL"),
    lang(
        "pt-BR",
        "Portuguese (Brazil)",
        "Português (Brasil)",
        "PT",
        "PT-BR",
    ),
    lang(
        "pt-PT",
        "Portuguese (Portugal)",
        "Português (Portugal)",
        "PT",
        "PT-PT",
    ),
    lang("ro", "Romanian", "Română", "RO", "RO"),
    lang("ru", "Russian", "Русский", "RU", "RU"),
    lang("sk", "Slovak", "Slovenčina", "SK", "SK"),
    lang("sl", "Slovenian", "Slovenščina", "SL", "SL"),
    lang("sr", "Serbian", "Српски", "SR", "SR"),
    lang("sv", "Swedish", "Svenska", "SV", "SV"),
    lang("sw", "Swahili", "Kiswahili", "SW", "SW"),
    lang("ta", "Tamil", "தமிழ்", "TA", "TA"),
    lang("te", "Telugu", "తెలుగు", "TE", "TE"),
    lang("th", "Thai", "ไทย", "TH", "TH"),
    lang("tr", "Turkish", "Türkçe", "TR", "TR"),
    lang("uk", "Ukrainian", "Українська", "UK", "UK"),
    lang("vi", "Vietnamese", "Tiếng Việt", "VI", "VI"),
    lang("zh-CN", "Chinese (Simplified)", "简体中文", "ZH", "ZH-HANS"),
    lang(
        "zh-TW",
        "Chinese (Traditional)",
        "繁體中文",
        "ZH",
        "ZH-HANT",
    ),
];

/// Every language, in the order settings list them.
pub fn all() -> &'static [Lang] {
    LANGS
}

fn exact(tag: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|lang| lang.tag.eq_ignore_ascii_case(tag))
}

/// The language a BCP 47 tag names: `pt_br`, `de-AT` and `zh-Hant-HK` all find
/// one. A tag outside the table finds nothing.
pub fn find(tag: &str) -> Option<&'static Lang> {
    let tag = tag.trim();
    if tag.is_empty() || tag.len() > 64 {
        return None;
    }
    let tag = tag.replace('_', "-").to_ascii_lowercase();
    if let Some(lang) = exact(&tag) {
        return Some(lang);
    }
    let mut parts = tag.split('-');
    let primary = parts.next()?;
    let mut rest = parts;
    match primary {
        "zh" | "cmn" | "yue" => {
            let traditional = rest.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo"));
            let simplified = tag.contains("hans");
            exact(if (traditional && !simplified) || primary == "yue" {
                "zh-TW"
            } else {
                "zh-CN"
            })
        }
        "pt" => exact(if rest.next().is_some() {
            "pt-PT"
        } else {
            "pt-BR"
        }),
        "no" | "nn" => exact("nb"),
        "iw" => exact("he"),
        "in" => exact("id"),
        "tl" => exact("fil"),
        other => exact(other),
    }
}

/// Whether a reader of one needs no translation of the other. Regions do not
/// count, except that the two Chinese scripts are told apart.
pub fn same(a: &Lang, b: &Lang) -> bool {
    a.tag == b.tag || (a.primary() == b.primary() && a.primary() != "zh")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(text: &str) -> Option<&'static str> {
        find(text).map(|lang| lang.tag)
    }

    #[test]
    fn the_table_holds_every_interface_language_and_no_other() {
        let expected: Vec<_> = zephium_core::preferences::LANGUAGES
            .iter()
            .copied()
            .filter(|tag| *tag != "system")
            .collect();
        let held: Vec<_> = all().iter().map(|lang| lang.tag).collect();
        assert_eq!(held, expected);
        for lang in all() {
            assert!(!lang.english.is_empty() && !lang.native.is_empty());
        }
    }

    #[test]
    fn a_tag_is_found_whatever_its_case_separator_or_region() {
        for (text, expected) in [
            ("EN", "en"),
            ("en-GB", "en"),
            ("de_AT", "de"),
            ("pt_br", "pt-BR"),
            ("pt", "pt-BR"),
            ("pt-AO", "pt-PT"),
            ("es-419", "es-419"),
            ("es-MX", "es"),
            ("zh", "zh-CN"),
            ("zh-Hans-HK", "zh-CN"),
            ("zh-Hant", "zh-TW"),
            ("zh-HK", "zh-TW"),
            ("no", "nb"),
            ("nn-NO", "nb"),
            ("iw", "he"),
            ("tl", "fil"),
        ] {
            assert_eq!(tag(text), Some(expected), "{text}");
        }
        for text in ["", " ", "xx", "mr", "english", "é", &"a".repeat(80)] {
            assert_eq!(tag(text), None, "{text}");
        }
    }

    #[test]
    fn regions_read_alike_but_the_chinese_scripts_do_not() {
        let same_tags = |a, b| same(find(a).unwrap(), find(b).unwrap());
        assert!(same_tags("pt-BR", "pt-PT"));
        assert!(same_tags("es", "es-419"));
        assert!(same_tags("zh-CN", "zh-CN"));
        assert!(!same_tags("zh-CN", "zh-TW"));
        assert!(!same_tags("id", "ms"));
    }

    #[test]
    fn only_three_languages_run_right_to_left() {
        let rtl: Vec<_> = all().iter().filter(|l| l.rtl()).map(|l| l.tag).collect();
        assert_eq!(rtl, ["ar", "fa", "he"]);
    }
}
