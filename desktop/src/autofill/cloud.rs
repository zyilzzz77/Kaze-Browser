//! The vault as a backup sees it. Telling whether it changed looks only at what
//! lies sealed in the store and opens nothing. What it holds is decrypted when
//! it is really about to be sealed for the backup, and wiped after.

use std::collections::{BTreeSet, HashSet};

use zephium_cloud_sync::digest;
use zephium_core::cloud::CloudPlace;

use super::*;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct VaultDocument {
    pub schema: u32,
    pub spaces: Vec<VaultSpace>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct VaultSpace {
    pub profile: String,
    pub main: bool,
    pub name: String,
    logins: Vec<VaultLogin>,
    cards: Vec<VaultCard>,
    never: BTreeSet<(String, String)>,
}

#[derive(Serialize, Deserialize)]
struct VaultLogin {
    origin: String,
    username: String,
    password: Zeroizing<String>,
}

#[derive(Serialize, Deserialize)]
struct VaultCard {
    number: Zeroizing<String>,
    nickname: String,
    cardholder_name: String,
    exp_month: u8,
    exp_year: u16,
    kind: CardKind,
    code: Option<Zeroizing<String>>,
    billing_postal: String,
    billing_country: String,
}

type Sealed = (
    Vec<zephium_store::StoredLoginRecord>,
    Vec<zephium_store::StoredCardRecord>,
    Vec<zephium_store::StoredNeverSaveRecord>,
);

fn sealed(store: &SqliteStore, vault: ProfileId) -> Option<Sealed> {
    let AutofillStoreReply::Logins(logins) =
        store.autofill_call(vault, AutofillStoreCall::ListLogins { origin: None })
    else {
        return None;
    };
    let AutofillStoreReply::Cards(cards) = store.autofill_call(vault, AutofillStoreCall::ListCards)
    else {
        return None;
    };
    let AutofillStoreReply::NeverSaveList(never) =
        store.autofill_call(vault, AutofillStoreCall::ListNeverSave)
    else {
        return None;
    };
    Some((logins, cards, never))
}

/// What the vaults look like from outside, and how many things are in them.
/// A saved, changed or deleted entry changes it; using one does not. Nothing
/// is decrypted.
pub(crate) fn sealed_look(store: &SqliteStore, places: &[CloudPlace]) -> Option<(String, u64)> {
    let mut lines = Vec::new();
    let mut items = 0;
    for place in places {
        let (logins, cards, never) = sealed(store, place.storage)?;
        items += (logins.len() + cards.len()) as u64;
        let mut here: Vec<String> = logins
            .iter()
            .map(|login| format!("l\0{}\0{}", login.id, digest(&login.password_enc)))
            .chain(cards.iter().map(|card| {
                format!(
                    "c\0{}\0{}\0{}\0{}\0{}\0{}\0{}\0{}\0{}",
                    card.id,
                    digest(&card.pan_enc),
                    card.nickname,
                    card.cardholder_name,
                    card.exp_month,
                    card.exp_year,
                    card.kind.as_str(),
                    card.code_enc.as_deref().map(digest).unwrap_or_default(),
                    card.billing_postal.clone() + "\0" + &card.billing_country,
                )
            }))
            .chain(
                never
                    .iter()
                    .map(|never| format!("n\0{}\0{}", never.origin, never.category.as_str())),
            )
            .collect();
        here.sort_unstable();
        lines.push(format!("{}\0{}", place.space.profile, place.space.name));
        lines.append(&mut here);
    }
    Some((digest(lines.join("\n").as_bytes()), items))
}

/// Everything in the vaults, decrypted, always in the same order. `None` when
/// they cannot be read or an entry does not open: a backup without it would
/// look whole.
pub(crate) fn open_vaults(
    store: &SqliteStore,
    places: &[CloudPlace],
) -> Option<(Zeroizing<Vec<u8>>, u64)> {
    let mut items = 0;
    let mut spaces = Vec::new();
    for place in places {
        let (logins, cards, never) = sealed(store, place.storage)?;
        items += (logins.len() + cards.len()) as u64;
        let mut logins = logins
            .into_iter()
            .map(|login| {
                Some(VaultLogin {
                    password: unseal_secret(&login.password_enc, PURPOSE_LOGIN).ok()?,
                    origin: login.origin,
                    username: login.username,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        logins.sort_by(|a, b| (&a.origin, &a.username).cmp(&(&b.origin, &b.username)));
        let mut cards = cards
            .into_iter()
            .map(|card| {
                Some(VaultCard {
                    number: unseal_secret(&card.pan_enc, PURPOSE_CARD).ok()?,
                    nickname: card.nickname,
                    cardholder_name: card.cardholder_name,
                    exp_month: card.exp_month,
                    exp_year: card.exp_year,
                    kind: card.kind,
                    code: match card.code_enc {
                        Some(code) => Some(unseal_secret(&code, PURPOSE_CODE).ok()?),
                        None => None,
                    },
                    billing_postal: card.billing_postal,
                    billing_country: card.billing_country,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        cards.sort_by(|a, b| {
            (a.number.as_str(), &a.nickname).cmp(&(b.number.as_str(), &b.nickname))
        });
        spaces.push(VaultSpace {
            profile: place.space.profile.clone(),
            main: place.space.main,
            name: place.space.name.clone(),
            logins,
            cards,
            never: never
                .into_iter()
                .map(|never| (never.origin, never.category.as_str().to_owned()))
                .collect(),
        });
    }
    let document = VaultDocument { schema: 1, spaces };
    // Room from the start: a buffer that grows leaves copies behind.
    let room = 1024 + usize::try_from(items).unwrap_or(0) * 1024;
    let mut bytes = Zeroizing::new(Vec::with_capacity(room));
    serde_json::to_writer(&mut *bytes, &document).ok()?;
    Some((bytes, items))
}

/// Reads what [`open_vaults`] wrote.
pub(crate) fn read_document(bytes: &[u8]) -> Option<VaultDocument> {
    serde_json::from_slice::<VaultDocument>(bytes)
        .ok()
        .filter(|document| document.schema == 1)
}

/// The vaults as they lie sealed for this computer, for the snapshot before a
/// restore. Nothing in it is readable elsewhere, or by anybody else here.
pub(crate) fn sealed_copy(store: &SqliteStore, places: &[CloudPlace]) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let text = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut spaces = Vec::new();
    for place in places {
        let (logins, cards, never) = sealed(store, place.storage)?;
        spaces.push(serde_json::json!({
            "profile": place.space.profile,
            "name": place.space.name,
            "logins": logins.iter().map(|login| serde_json::json!({
                "origin": login.origin,
                "username": login.username,
                "password_dpapi": text(&login.password_enc),
            })).collect::<Vec<_>>(),
            "cards": cards.iter().map(|card| serde_json::json!({
                "nickname": card.nickname,
                "cardholder_name": card.cardholder_name,
                "last4": card.last4,
                "exp_month": card.exp_month,
                "exp_year": card.exp_year,
                "number_dpapi": text(&card.pan_enc),
                "code_dpapi": card.code_enc.as_deref().map(text),
            })).collect::<Vec<_>>(),
            "never": never.iter().map(|never| (&never.origin, never.category.as_str())).collect::<Vec<_>>(),
        }));
    }
    serde_json::to_vec(&serde_json::json!({ "schema": 1, "sealed": "dpapi", "spaces": spaces }))
        .ok()
}

/// Puts one Space's entries into `vault`, and says how many were added or
/// changed. An entry there is here already stays as it is; with `replace` the
/// backup's takes its place, and what the backup does not hold goes. Every
/// entry is checked like one typed in: a file can hold anything.
pub(crate) fn restore_space(
    store: &SqliteStore,
    vault: ProfileId,
    space: &VaultSpace,
    replace: bool,
) -> Option<u32> {
    let (logins, cards, never) = sealed(store, vault)?;
    let mut changed = 0u32;

    let there: std::collections::HashMap<(&str, &str), &Vec<u8>> = logins
        .iter()
        .map(|login| {
            (
                (login.origin.as_str(), login.username.as_str()),
                &login.password_enc,
            )
        })
        .collect();
    let mut wanted = HashSet::new();
    let mut writes = Vec::new();
    for login in &space.logins {
        let Ok(origin) = NormalizedOrigin::from_url(&login.origin) else {
            continue;
        };
        let (Ok(username), Ok(password)) = (
            validate_username(&login.username),
            validate_password(&login.password),
        ) else {
            continue;
        };
        if !wanted.insert((origin.as_str().to_owned(), username.clone())) {
            continue;
        }
        let same = match there.get(&(origin.as_str(), username.as_str())) {
            None => false,
            Some(_) if !replace => true,
            Some(kept) => unseal_secret(kept, PURPOSE_LOGIN)
                .is_ok_and(|kept| kept.as_str() == password.as_str()),
        };
        if !same {
            writes.push(UpsertLoginInput {
                id: None,
                origin: origin.as_str().to_owned(),
                username,
                password_enc: seal_secret(password.as_bytes(), PURPOSE_LOGIN).ok()?,
            });
        }
    }
    for batch in writes.chunks(200) {
        match store.autofill_call(vault, AutofillStoreCall::ImportLogins(batch.to_vec())) {
            AutofillStoreReply::Count(count) => changed = changed.saturating_add(count),
            _ => return None,
        }
    }
    if replace {
        for login in &logins {
            if !wanted.contains(&(login.origin.clone(), login.username.clone())) {
                let gone = store.autofill_call(
                    vault,
                    AutofillStoreCall::DeleteLogin {
                        id: login.id.clone(),
                    },
                );
                changed = changed
                    .saturating_add(u32::from(matches!(gone, AutofillStoreReply::Bool(true))));
            }
        }
    }

    // A card is known by its number, which has to be opened to compare.
    let numbers: Vec<(Zeroizing<String>, &zephium_store::StoredCardRecord)> = cards
        .iter()
        .filter_map(|card| Some((unseal_secret(&card.pan_enc, PURPOSE_CARD).ok()?, card)))
        .collect();
    let mut kept = HashSet::new();
    for card in &space.cards {
        let Ok(number) = ValidatedCardNumber::parse(&card.number) else {
            continue;
        };
        let (Ok(nickname), Ok(cardholder_name), Ok(expiry), Ok(postal), Ok(country)) = (
            validate_card_nickname(&card.nickname),
            validate_cardholder_name(&card.cardholder_name),
            CardExpiry::new(card.exp_month, card.exp_year),
            validate_postal_code(&card.billing_postal),
            validate_country(&card.billing_country),
        ) else {
            continue;
        };
        let here = numbers
            .iter()
            .find(|(digits, _)| digits.as_str() == number.digits())
            .map(|(_, card)| *card);
        if let Some(here) = here {
            kept.insert(here.id.clone());
            if !replace {
                continue;
            }
        }
        let code = card
            .code
            .as_ref()
            .filter(|code| validate_security_code(code, number.brand()).is_ok());
        let written = store.autofill_call(
            vault,
            AutofillStoreCall::UpsertCard(UpsertCardInput {
                id: here.map(|card| card.id.clone()),
                nickname,
                cardholder_name,
                pan_enc: seal_secret(number.digits().as_bytes(), PURPOSE_CARD).ok()?,
                last4: number.last4().to_owned(),
                brand: number.brand().as_str().to_owned(),
                exp_month: expiry.month,
                exp_year: expiry.year,
                kind: card.kind,
                code_enc: seal_code(code.map(|code| code.as_str())).ok()?,
                billing_postal: postal,
                billing_country: country,
            }),
        );
        changed = changed.saturating_add(u32::from(matches!(
            written,
            AutofillStoreReply::Id(Some(_))
        )));
    }
    if replace {
        for card in cards.iter().filter(|card| !kept.contains(&card.id)) {
            let gone = store.autofill_call(
                vault,
                AutofillStoreCall::DeleteCard {
                    id: card.id.clone(),
                },
            );
            changed =
                changed.saturating_add(u32::from(matches!(gone, AutofillStoreReply::Bool(true))));
        }
    }

    for (origin, category) in &space.never {
        let (Ok(origin), Some(category)) = (
            NormalizedOrigin::from_url(origin),
            [
                AutofillNeverCategory::Password,
                AutofillNeverCategory::Payment,
                AutofillNeverCategory::Form,
            ]
            .into_iter()
            .find(|known| known.as_str() == category),
        ) else {
            continue;
        };
        if never
            .iter()
            .any(|kept| kept.origin == origin.as_str() && kept.category == category)
        {
            continue;
        }
        let _ = store.autofill_call(
            vault,
            AutofillStoreCall::AddNeverSave {
                origin: origin.as_str().to_owned(),
                category,
            },
        );
    }
    Some(changed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn login(
        store: &SqliteStore,
        vault: ProfileId,
        origin: &str,
        username: &str,
        password: &str,
    ) {
        let saved = store.autofill_call(
            vault,
            AutofillStoreCall::UpsertLogin(UpsertLoginInput {
                id: None,
                origin: origin.into(),
                username: username.into(),
                password_enc: seal_secret(password.as_bytes(), PURPOSE_LOGIN).unwrap(),
            }),
        );
        assert!(matches!(saved, AutofillStoreReply::Id(Some(_))));
    }

    /// What is saved, opened, by username.
    pub(crate) fn logins(store: &SqliteStore, vault: ProfileId) -> Vec<(String, String)> {
        let (logins, _, _) = sealed(store, vault).unwrap();
        let mut logins: Vec<_> = logins
            .into_iter()
            .map(|login| {
                let password = unseal_secret(&login.password_enc, PURPOSE_LOGIN).unwrap();
                (login.username, password.to_string())
            })
            .collect();
        logins.sort();
        logins
    }

    #[cfg(windows)]
    #[test]
    fn cards_come_back_whole_and_a_broken_one_is_left_out() {
        let (_dir, store, vault) = super::super::tests::vault();
        let card = |number: &str| VaultCard {
            number: Zeroizing::new(number.into()),
            nickname: "Belanja".into(),
            cardholder_name: "Lily".into(),
            exp_month: 4,
            exp_year: 2031,
            kind: CardKind::Debit,
            code: Some(Zeroizing::new("123".into())),
            billing_postal: String::new(),
            billing_country: String::new(),
        };
        let space = VaultSpace {
            cards: vec![card("4242424242424242"), card("4242424242424241")],
            never: BTreeSet::from([("https://bank.example".into(), "password".into())]),
            ..VaultSpace::default()
        };
        assert_eq!(restore_space(&store, vault, &space, false), Some(1));
        // Once more adds nothing.
        assert_eq!(restore_space(&store, vault, &space, false), Some(0));
        let (_, cards, never) = sealed(&store, vault).unwrap();
        assert_eq!((cards.len(), never.len()), (1, 1));
        assert_eq!(cards[0].kind, CardKind::Debit);
        let code = cards[0].code_enc.as_deref().unwrap();
        assert_eq!(unseal_secret(code, PURPOSE_CODE).unwrap().as_str(), "123");
        let empty = VaultSpace::default();
        assert_eq!(restore_space(&store, vault, &empty, true), Some(1));
    }
}
