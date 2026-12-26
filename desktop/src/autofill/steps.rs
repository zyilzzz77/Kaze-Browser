//! Logins that ask for the name on one page and the password on the next.
//!
//! What a tab's first step said, or which saved account was chosen there, is
//! kept in memory only, for that tab, that vault and that site, and for a few
//! minutes. A private window's pages are never observed, so none of it is ever
//! theirs.

use super::*;

/// How long the second step may take.
const STEP_FOR: Duration = Duration::from_secs(300);
/// Tabs remembered at once; the oldest gives way.
const MOST: usize = 32;

struct Step {
    tab: ItemId,
    vault: ProfileId,
    origin: NormalizedOrigin,
    at: Instant,
    /// The name typed, or the one of the account chosen.
    username: String,
    /// The saved account chosen, by its id in the vault.
    account: Option<String>,
}

#[derive(Default)]
pub(super) struct LoginSteps(Vec<Step>);

impl LoginSteps {
    /// The tab's first step ended with this name.
    pub(super) fn remember(
        &mut self,
        tab: ItemId,
        vault: ProfileId,
        origin: NormalizedOrigin,
        username: String,
        account: Option<String>,
        now: Instant,
    ) {
        // Sending the step tells the name the chosen account just filled in.
        let account = account.or_else(|| {
            self.current(tab, vault, &origin, now)
                .filter(|step| step.username == username)
                .and_then(|step| step.account.clone())
        });
        self.closed(tab);
        if self.0.len() == MOST {
            self.0.remove(0);
        }
        self.0.push(Step {
            tab,
            vault,
            origin,
            at: now,
            username,
            account,
        });
    }

    fn current(
        &self,
        tab: ItemId,
        vault: ProfileId,
        origin: &NormalizedOrigin,
        now: Instant,
    ) -> Option<&Step> {
        self.0.iter().find(|step| {
            step.tab == tab
                && step.vault == vault
                && step.origin.same_site(origin)
                && now.saturating_duration_since(step.at) < STEP_FOR
        })
    }

    /// The name this tab's password belongs to.
    pub(super) fn username(
        &self,
        tab: ItemId,
        vault: ProfileId,
        origin: &NormalizedOrigin,
        now: Instant,
    ) -> Option<String> {
        self.current(tab, vault, origin, now)
            .map(|step| step.username.clone())
    }

    /// Whether `login` is the account this tab is signing in with.
    pub(super) fn chose(
        &self,
        tab: ItemId,
        vault: ProfileId,
        origin: &NormalizedOrigin,
        login: &zephium_store::StoredLoginRecord,
        now: Instant,
    ) -> bool {
        self.current(tab, vault, origin, now)
            .is_some_and(|step| match &step.account {
                Some(account) => *account == login.id,
                None => step.username.eq_ignore_ascii_case(&login.username),
            })
    }

    /// The tab shows another page: a step for another site is over.
    pub(super) fn moved(&mut self, tab: ItemId, to: Option<&NormalizedOrigin>) {
        self.0
            .retain(|step| step.tab != tab || to.is_some_and(|to| step.origin.same_site(to)));
    }

    pub(super) fn closed(&mut self, tab: ItemId) {
        self.0.retain(|step| step.tab != tab);
    }

    /// Lets go of what has waited too long.
    pub(super) fn expire(&mut self, now: Instant) {
        self.0
            .retain(|step| now.saturating_duration_since(step.at) < STEP_FOR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(raw: &str) -> NormalizedOrigin {
        NormalizedOrigin::from_url(raw).unwrap()
    }

    fn login(id: &str, username: &str) -> zephium_store::StoredLoginRecord {
        zephium_store::StoredLoginRecord {
            id: id.into(),
            storage_profile: ProfileId::generate(),
            origin: "https://accounts.example.com".into(),
            username: username.into(),
            password_enc: vec![1],
            created_at: 0,
            updated_at: 0,
            last_used_at: None,
            use_count: 0,
        }
    }

    #[test]
    fn a_first_step_s_name_serves_only_its_tab_vault_and_site_for_a_while() {
        let (tab, vault, now) = (ItemId::generate(), ProfileId::generate(), Instant::now());
        let site = origin("https://accounts.example.com");
        let mut steps = LoginSteps::default();
        steps.remember(tab, vault, site.clone(), "ann".into(), None, now);
        let asked = |tab, vault, to: &str, after| {
            steps.username(tab, vault, &origin(to), now + Duration::from_secs(after))
        };
        let here = "https://accounts.example.com/two";
        assert_eq!(asked(tab, vault, here, 299).as_deref(), Some("ann"));
        assert_eq!(
            asked(tab, vault, "https://login.example.com", 1).as_deref(),
            Some("ann")
        );
        assert_eq!(asked(tab, vault, here, 300), None);
        assert_eq!(asked(tab, vault, "https://example.org", 1), None);
        assert_eq!(asked(ItemId::generate(), vault, here, 1), None);
        assert_eq!(asked(tab, ProfileId::generate(), here, 1), None);
    }

    #[test]
    fn leaving_the_site_closing_the_tab_and_time_each_end_it() {
        let (vault, now) = (ProfileId::generate(), Instant::now());
        let site = origin("https://accounts.example.com");
        let tabs = [(); 4].map(|()| ItemId::generate());
        let mut steps = LoginSteps::default();
        for tab in tabs {
            steps.remember(tab, vault, site.clone(), "ann".into(), None, now);
        }
        steps.moved(tabs[0], Some(&origin("https://www.example.com")));
        steps.moved(tabs[1], Some(&origin("https://other.example")));
        steps.moved(tabs[2], None);
        steps.closed(tabs[3]);
        let left = tabs.map(|tab| steps.username(tab, vault, &site, now).is_some());
        assert_eq!(left, [true, false, false, false]);
        steps.expire(now + STEP_FOR);
        assert!(steps.0.is_empty());
        for _ in 0..MOST + 5 {
            steps.remember(
                ItemId::generate(),
                vault,
                site.clone(),
                "ann".into(),
                None,
                now,
            );
        }
        assert_eq!(steps.0.len(), MOST);
    }

    #[test]
    fn the_account_chosen_first_is_the_one_the_password_step_offers() {
        let (tab, vault, now) = (ItemId::generate(), ProfileId::generate(), Instant::now());
        let site = origin("https://accounts.example.com");
        let mut steps = LoginSteps::default();
        let (one, two) = (login("1", "ann"), login("2", "ann"));
        steps.remember(
            tab,
            vault,
            site.clone(),
            "ann".into(),
            Some("2".into()),
            now,
        );
        // The page then sends the step, telling only the name.
        steps.remember(tab, vault, site.clone(), "ann".into(), None, now);
        assert!(!steps.chose(tab, vault, &site, &one, now));
        assert!(steps.chose(tab, vault, &site, &two, now));
        // Another name typed over it is another account.
        steps.remember(tab, vault, site.clone(), "Kim".into(), None, now);
        assert!(!steps.chose(tab, vault, &site, &two, now));
        assert!(steps.chose(tab, vault, &site, &login("3", "kim"), now));
    }
}
