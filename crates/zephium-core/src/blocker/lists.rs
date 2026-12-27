//! The filter lists a person may leave out of protection.

/// Which groups of additional lists are in use, in every profile. The core
/// lists, Zephium's own rules and personal hides have no switch here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AdditionalFilterLists {
    /// Advertising on Indonesian and Malaysian sites.
    pub regional: bool,
    /// Cookie and consent notices.
    pub cookies: bool,
    /// More ad servers, and what keeps a page from being read.
    pub annoyances: bool,
}

impl Default for AdditionalFilterLists {
    fn default() -> Self {
        Self::ALL
    }
}

impl AdditionalFilterLists {
    pub const ALL: Self = Self {
        regional: true,
        cookies: true,
        annoyances: true,
    };
    pub const NONE: Self = Self {
        regional: false,
        cookies: false,
        annoyances: false,
    };

    /// The settings that hold each group, in the order of the fields.
    pub const SETTINGS: [&'static str; 3] = [
        "blocker.lists.regional",
        "blocker.lists.cookies",
        "blocker.lists.annoyances",
    ];

    /// Every group is on until a stored setting says otherwise.
    pub fn from_settings(setting: impl Fn(&str) -> Option<String>) -> Self {
        let [regional, cookies, annoyances] =
            Self::SETTINGS.map(|key| setting(key).as_deref() != Some("false"));
        Self {
            regional,
            cookies,
            annoyances,
        }
    }

    /// Whether the list with this source ID is an additional one.
    pub fn is_additional(source: &str) -> bool {
        !Self::NONE.includes(source)
    }

    /// Whether the list with this source ID is in use. A list of no group
    /// always is.
    pub fn includes(self, source: &str) -> bool {
        match source {
            "abpindo" | "adblockid" => self.regional,
            "easylist-cookie" | "ublock-cookies" => self.cookies,
            "peter-lowe" | "ublock-annoyances" => self.annoyances,
            _ => true,
        }
    }

    /// One bit for each group, to tell one selection's artifact from another's.
    pub const fn bits(self) -> u8 {
        self.regional as u8 | (self.cookies as u8) << 1 | (self.annoyances as u8) << 2
    }
}

#[cfg(test)]
mod tests {
    use super::AdditionalFilterLists as Lists;

    #[test]
    fn every_group_is_on_until_a_setting_turns_it_off() {
        assert_eq!(Lists::from_settings(|_| None), Lists::ALL);
        assert_eq!(
            Lists::from_settings(|_| Some("nonsense".into())),
            Lists::ALL
        );
        let cookies_off =
            Lists::from_settings(|key| (key == "blocker.lists.cookies").then(|| "false".into()));
        assert_eq!(
            cookies_off,
            Lists {
                cookies: false,
                ..Lists::ALL
            }
        );
        for key in Lists::SETTINGS {
            assert!(crate::preferences::KEYS.contains(&key), "{key}");
            assert!(crate::preferences::value_allowed(key, "false"), "{key}");
            assert!(!crate::preferences::value_allowed(key, "off"), "{key}");
        }
    }

    #[test]
    fn a_group_governs_its_own_lists_and_never_a_core_one() {
        for core in [
            "easylist",
            "ublock-quick-fixes",
            "ublock-badware",
            "zephium",
        ] {
            assert!(Lists::NONE.includes(core), "{core}");
            assert!(!Lists::is_additional(core), "{core}");
        }
        let regional = Lists {
            regional: true,
            ..Lists::NONE
        };
        assert!(regional.includes("abpindo") && regional.includes("adblockid"));
        assert!(!regional.includes("easylist-cookie") && !regional.includes("peter-lowe"));
        let selections = (0..8).map(|bits: u8| {
            Lists {
                regional: bits & 1 != 0,
                cookies: bits & 2 != 0,
                annoyances: bits & 4 != 0,
            }
            .bits()
        });
        assert_eq!(selections.collect::<Vec<_>>(), (0..8).collect::<Vec<_>>());
    }
}
