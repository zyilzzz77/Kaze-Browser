//! Strongly typed Autofill & Save Manager domain rules:
//! - Exact-origin normalization & HTTPS/loopback enforcement
//! - Luhn validation, card brand detection & expiry validation (a security code is kept only
//!   for a card whose owner asks for it)
//! - Strict general form-field sensitivity filter
//! - Save / Update / Never state machine

use std::fmt;

use serde::{Deserialize, Serialize};
use url::Url;
pub use zeroize::Zeroizing;

/// Maximum byte length of a normalized origin.
pub const MAX_ORIGIN_BYTES: usize = 512;
/// Maximum byte length of a saved username or cardholder name.
pub const MAX_USERNAME_BYTES: usize = 256;
/// Maximum byte length of a saved password.
pub const MAX_PASSWORD_BYTES: usize = 4096;
/// Maximum byte length of a card nickname.
pub const MAX_CARD_NICKNAME_BYTES: usize = 64;
/// Maximum byte length of a normalized general form field key.
pub const MAX_FORM_FIELD_KEY_BYTES: usize = 64;
/// Maximum character count of a general form entry value.
pub const MAX_FORM_VALUE_CHARS: usize = 256;
/// Maximum saved logins per Space (`storage_profile`).
pub const MAX_LOGINS_PER_SPACE: usize = 4096;
/// Maximum saved cards per Space (`storage_profile`).
pub const MAX_CARDS_PER_SPACE: usize = 128;
/// Maximum saved form entries per Space (`storage_profile`).
pub const MAX_FORM_ENTRIES_PER_SPACE: usize = 2048;
/// Maximum never-save site entries per Space (`storage_profile`).
pub const MAX_NEVER_SAVE_PER_SPACE: usize = 2048;

/// Validation failures for autofill domain types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutofillError {
    InvalidOrigin(&'static str),
    InsecureOrigin,
    InvalidUsername(&'static str),
    InvalidPassword(&'static str),
    InvalidCardNumber(&'static str),
    InvalidCardExpiry(&'static str),
    InvalidCardholder(&'static str),
    /// Never says what the code was, nor how long.
    InvalidSecurityCode,
    InvalidBilling(&'static str),
    InvalidNickname(&'static str),
    InvalidFormKey(&'static str),
    SensitiveOrInvalidFormValue(&'static str),
}

impl fmt::Display for AutofillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOrigin(r) => write!(f, "Invalid origin: {r}"),
            Self::InsecureOrigin => {
                f.write_str("HTTPS is required (except for localhost / 127.0.0.1)")
            }
            Self::InvalidUsername(r) => write!(f, "Invalid username: {r}"),
            Self::InvalidPassword(r) => write!(f, "Invalid password: {r}"),
            Self::InvalidCardNumber(r) => write!(f, "Invalid card number: {r}"),
            Self::InvalidCardExpiry(r) => write!(f, "Invalid expiry date: {r}"),
            Self::InvalidCardholder(r) => write!(f, "Invalid cardholder name: {r}"),
            Self::InvalidSecurityCode => f.write_str("Invalid security code for this card"),
            Self::InvalidBilling(r) => write!(f, "Invalid billing {r}"),
            Self::InvalidNickname(r) => write!(f, "Invalid nickname: {r}"),
            Self::InvalidFormKey(r) => write!(f, "Invalid form field key: {r}"),
            Self::SensitiveOrInvalidFormValue(r) => write!(f, "Refused form value: {r}"),
        }
    }
}

impl std::error::Error for AutofillError {}

/// Normalized exact origin (`scheme://host[:non-default-port]`), enforcing
/// HTTPS except for local loopback (`localhost`, `127.0.0.1`, `[::1]`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NormalizedOrigin(String);

impl NormalizedOrigin {
    /// Parses a full URL or origin string into a canonical exact origin.
    /// Rejects non-HTTPS remote origins, userinfo, opaque/non-HTTP(S) schemes.
    pub fn from_url(raw: &str) -> Result<Self, AutofillError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_ORIGIN_BYTES * 4 {
            return Err(AutofillError::InvalidOrigin("empty or oversized URL"));
        }
        if trimmed.bytes().any(|b| b.is_ascii_control()) {
            return Err(AutofillError::InvalidOrigin("contains control characters"));
        }
        let parsed =
            Url::parse(trimmed).map_err(|_| AutofillError::InvalidOrigin("malformed URL"))?;
        let scheme = parsed.scheme();
        if !matches!(scheme, "https" | "http") {
            return Err(AutofillError::InvalidOrigin("unsupported scheme"));
        }
        let Some(host) = parsed.host_str() else {
            return Err(AutofillError::InvalidOrigin("missing host"));
        };
        let host_lower = host.to_ascii_lowercase();
        let is_loopback = matches!(host_lower.as_str(), "localhost" | "127.0.0.1" | "[::1]");
        if scheme == "http" && !is_loopback {
            return Err(AutofillError::InsecureOrigin);
        }
        let canonical = match parsed.port() {
            Some(port) => format!("{scheme}://{host_lower}:{port}"),
            None => format!("{scheme}://{host_lower}"),
        };
        if canonical.len() > MAX_ORIGIN_BYTES {
            return Err(AutofillError::InvalidOrigin("origin exceeds length limit"));
        }
        Ok(Self(canonical))
    }

    /// Exact host string (for human display like `"Save password for example.com?"`).
    pub fn host(&self) -> String {
        Url::parse(&self.0)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| self.0.clone())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The domain a site's subdomains share, or none where they are not one
    /// site: an address, a name on this computer, a plain HTTP or unusual
    /// port, a public suffix, or a host whose subdomains are other people's.
    pub fn registrable_domain(&self) -> Option<String> {
        let url = Url::parse(&self.0).ok()?;
        if url.scheme() != "https" || url.port().is_some() {
            return None;
        }
        let Some(url::Host::Domain(host)) = url.host() else {
            return None;
        };
        let host = host.trim_end_matches('.');
        let domain = psl::domain(host.as_bytes()).filter(|domain| domain.suffix().is_known())?;
        let domain = std::str::from_utf8(domain.as_bytes()).ok()?;
        // Under these every subdomain is somebody's own, and the public
        // suffix list does not name them all.
        let shared = domain
            .split('.')
            .next()
            .is_some_and(|name| name == "blogspot")
            || SHARED_HOSTS.contains(&domain);
        (!shared).then(|| domain.to_owned())
    }

    /// Whether a login saved for `other` may be offered here: the same origin,
    /// or another host of one site. It is only ever offered, with its host
    /// named, and never filled unasked.
    pub fn same_site(&self, other: &Self) -> bool {
        self == other
            || self
                .registrable_domain()
                .is_some_and(|domain| other.registrable_domain().as_deref() == Some(&domain))
    }
}

/// Hosts that give each customer a subdomain, kept here so that no change to
/// the public suffix list can join two of them.
const SHARED_HOSTS: &[&str] = &[
    "github.io",
    "gitlab.io",
    "vercel.app",
    "netlify.app",
    "pages.dev",
    "workers.dev",
    "web.app",
    "firebaseapp.com",
    "herokuapp.com",
    "myshopify.com",
    "wordpress.com",
    "tumblr.com",
];

impl TryFrom<String> for NormalizedOrigin {
    type Error = AutofillError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_url(&value)
    }
}

impl From<NormalizedOrigin> for String {
    fn from(value: NormalizedOrigin) -> Self {
        value.0
    }
}

/// Validates a login username (may be empty for password-only forms, bounded, no NUL/newlines).
pub fn validate_username(raw: &str) -> Result<String, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_USERNAME_BYTES {
        return Err(AutofillError::InvalidUsername("exceeds 256 bytes"));
    }
    if trimmed.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(AutofillError::InvalidUsername(
            "contains control characters",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates a non-empty password, bounded to [`MAX_PASSWORD_BYTES`].
pub fn validate_password(raw: &str) -> Result<Zeroizing<String>, AutofillError> {
    if raw.is_empty() {
        return Err(AutofillError::InvalidPassword("password cannot be empty"));
    }
    if raw.len() > MAX_PASSWORD_BYTES {
        return Err(AutofillError::InvalidPassword("exceeds 4096 bytes"));
    }
    if raw.bytes().any(|b| b == 0) {
        return Err(AutofillError::InvalidPassword("contains NUL byte"));
    }
    Ok(Zeroizing::new(raw.to_owned()))
}

/// Payment card network brand detected from the PAN prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardBrand {
    Visa,
    Mastercard,
    Amex,
    Discover,
    Jcb,
    DinersClub,
    UnionPay,
    Unknown,
}

impl CardBrand {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Visa => "visa",
            Self::Mastercard => "mastercard",
            Self::Amex => "amex",
            Self::Discover => "discover",
            Self::Jcb => "jcb",
            Self::DinersClub => "diners_club",
            Self::UnionPay => "unionpay",
            Self::Unknown => "unknown",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Visa => "Visa",
            Self::Mastercard => "Mastercard",
            Self::Amex => "American Express",
            Self::Discover => "Discover",
            Self::Jcb => "JCB",
            Self::DinersClub => "Diners Club",
            Self::UnionPay => "UnionPay",
            Self::Unknown => "Card",
        }
    }

    pub fn from_digits(digits: &str) -> Self {
        if digits.starts_with('4') {
            return Self::Visa;
        }
        if digits.starts_with("34") || digits.starts_with("37") {
            return Self::Amex;
        }
        // Discover's cards among UnionPay's, which begin with 62 as well.
        if digits
            .get(0..6)
            .and_then(|prefix| prefix.parse::<u32>().ok())
            .is_some_and(|prefix| (622_126..=622_925).contains(&prefix))
        {
            return Self::Discover;
        }
        if digits.starts_with("62") {
            return Self::UnionPay;
        }
        if let Some(p4) = digits.get(0..4).and_then(|s| s.parse::<u32>().ok()) {
            if (2221..=2720).contains(&p4) {
                return Self::Mastercard;
            }
            if (3528..=3589).contains(&p4) {
                return Self::Jcb;
            }
            if p4 == 6011 {
                return Self::Discover;
            }
        }
        if let Some(p2) = digits.get(0..2).and_then(|s| s.parse::<u32>().ok()) {
            if (51..=55).contains(&p2) {
                return Self::Mastercard;
            }
            if matches!(p2, 36 | 38 | 39) {
                return Self::DinersClub;
            }
            if p2 == 65 {
                return Self::Discover;
            }
        }
        if let Some(p3) = digits.get(0..3).and_then(|s| s.parse::<u32>().ok()) {
            if (300..=305).contains(&p3) {
                return Self::DinersClub;
            }
            if (644..=649).contains(&p3) {
                return Self::Discover;
            }
        }
        Self::Unknown
    }

    /// The number lengths this network issues.
    pub fn takes_length(self, digits: usize) -> bool {
        match self {
            Self::Visa => matches!(digits, 13 | 16 | 19),
            Self::Mastercard => digits == 16,
            Self::Amex => digits == 15,
            Self::Discover | Self::Jcb | Self::UnionPay => (16..=19).contains(&digits),
            Self::DinersClub => (14..=19).contains(&digits),
            Self::Unknown => (13..=19).contains(&digits),
        }
    }

    fn takes_code_length(self, digits: usize) -> bool {
        match self {
            Self::Amex => digits == 4,
            Self::Unknown => matches!(digits, 3 | 4),
            _ => digits == 3,
        }
    }
}

/// The hosts payment companies serve their card fields from: Stripe, Paddle,
/// Lemon Squeezy, Midtrans, Xendit, Adyen, Braintree, PayPal and Shopify.
const PAYMENT_HOSTS: &[&str] = &[
    "js.stripe.com",
    "checkout.stripe.com",
    "buy.paddle.com",
    "sandbox-buy.paddle.com",
    "checkout.paddle.com",
    "app.lemonsqueezy.com",
    "app.midtrans.com",
    "app.sandbox.midtrans.com",
    "api.midtrans.com",
    "js.xendit.co",
    "checkout.xendit.co",
    "checkoutshopper-live.adyen.com",
    "checkoutshopper-live-us.adyen.com",
    "checkoutshopper-live-au.adyen.com",
    "checkoutshopper-live-apse.adyen.com",
    "checkoutshopper-live-in.adyen.com",
    "checkoutshopper-test.adyen.com",
    "assets.braintreegateway.com",
    "www.paypal.com",
    "www.sandbox.paypal.com",
    "checkout.pci.shopifyinc.com",
    "checkout.shopifycs.com",
];

/// Whether a frame at this address belongs to a payment company whose card
/// fields may be filled within another site's page.
pub fn is_payment_company(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| {
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .host_str()
                .is_some_and(|host| PAYMENT_HOSTS.contains(&host))
    })
}

/// How a card is issued, as its owner says. It changes nothing but its label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Virtual,
    #[default]
    Credit,
    Debit,
}

impl CardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Virtual => "virtual",
            Self::Credit => "credit",
            Self::Debit => "debit",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "virtual" => Some(Self::Virtual),
            "credit" => Some(Self::Credit),
            "debit" => Some(Self::Debit),
            _ => None,
        }
    }
}

/// Pure Luhn checksum check over ASCII digits.
pub fn luhn_valid(digits: &str) -> bool {
    if !(13..=19).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut sum = 0u32;
    let mut double = false;
    for b in digits.bytes().rev() {
        let mut d = u32::from(b - b'0');
        if double {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        double = !double;
    }
    sum.is_multiple_of(10)
}

/// Validated payment card number (PAN) held in zeroizing memory.
pub struct ValidatedCardNumber {
    digits: Zeroizing<String>,
    last4: String,
    brand: CardBrand,
}

impl fmt::Debug for ValidatedCardNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedCardNumber")
            .field("brand", &self.brand)
            .field("last4", &self.last4)
            .finish()
    }
}

impl ValidatedCardNumber {
    pub fn parse(raw: &str) -> Result<Self, AutofillError> {
        let mut digits = Zeroizing::new(String::with_capacity(19));
        for ch in raw.chars() {
            if ch.is_ascii_digit() {
                digits.push(ch);
            } else if matches!(ch, ' ' | '-') {
                continue;
            } else {
                return Err(AutofillError::InvalidCardNumber(
                    "must contain only digits, spaces, or hyphens",
                ));
            }
        }
        if !(13..=19).contains(&digits.len()) {
            return Err(AutofillError::InvalidCardNumber("must be 13–19 digits"));
        }
        if !luhn_valid(&digits) {
            return Err(AutofillError::InvalidCardNumber(
                "card number failed Luhn check",
            ));
        }
        let brand = CardBrand::from_digits(&digits);
        if !brand.takes_length(digits.len()) {
            return Err(AutofillError::InvalidCardNumber(
                "has a length this card network does not use",
            ));
        }
        let last4 = digits[digits.len() - 4..].to_owned();
        Ok(Self {
            digits,
            last4,
            brand,
        })
    }

    pub fn digits(&self) -> &str {
        &self.digits
    }

    pub fn last4(&self) -> &str {
        &self.last4
    }

    pub fn brand(&self) -> CardBrand {
        self.brand
    }
}

/// Validated payment card expiration month (`1..=12`) and 4-digit year (`2000..=2100`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardExpiry {
    pub month: u8,
    pub year: u16,
}

impl CardExpiry {
    pub fn new(month: u8, raw_year: u16) -> Result<Self, AutofillError> {
        if !(1..=12).contains(&month) {
            return Err(AutofillError::InvalidCardExpiry("month must be 1–12"));
        }
        let year = if raw_year < 100 {
            2000 + raw_year
        } else {
            raw_year
        };
        if !(2000..=2100).contains(&year) {
            return Err(AutofillError::InvalidCardExpiry("year out of valid range"));
        }
        Ok(Self { month, year })
    }

    /// Whether the card's last month is over, given the present one.
    pub fn is_over(self, now: CardExpiry) -> bool {
        (self.year, self.month) < (now.year, now.month)
    }

    /// A card that can still be paid with: its month valid and not yet over.
    pub fn current(month: u8, raw_year: u16, now: CardExpiry) -> Result<Self, AutofillError> {
        let expiry = Self::new(month, raw_year)?;
        if expiry.is_over(now) {
            return Err(AutofillError::InvalidCardExpiry("this card has expired"));
        }
        Ok(expiry)
    }

    /// The month a moment falls in, by its seconds since 1970, in UTC.
    pub fn month_of(unix_seconds: u64) -> Self {
        // Days to a civil date, in the proleptic Gregorian calendar, with
        // years that begin in March so that the leap day comes last.
        let days = unix_seconds / 86_400 + 719_468;
        let era = days / 146_097;
        let day_of_era = days % 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let from_march = (5 * day_of_year + 2) / 153;
        let month = if from_march < 10 {
            from_march + 3
        } else {
            from_march - 9
        };
        let year = year_of_era + era * 400 + u64::from(month <= 2);
        Self {
            month: u8::try_from(month).unwrap_or(1),
            year: u16::try_from(year).unwrap_or(u16::MAX),
        }
    }
}

/// A card's security code: as many digits as its network prints. It is kept
/// only for a card whose owner asked for it, and only encrypted.
pub fn validate_security_code(
    raw: &str,
    brand: CardBrand,
) -> Result<Zeroizing<String>, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.bytes().all(|b| b.is_ascii_digit()) && brand.takes_code_length(trimmed.len()) {
        return Ok(Zeroizing::new(trimmed.to_owned()));
    }
    Err(AutofillError::InvalidSecurityCode)
}

/// A postal code as written anywhere: letters, digits, spaces and hyphens.
pub fn validate_postal_code(raw: &str) -> Result<String, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.len() <= 16
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-'))
    {
        return Ok(trimmed.to_ascii_uppercase());
    }
    Err(AutofillError::InvalidBilling("postal code"))
}

/// A country by its two letters, or none.
pub fn validate_country(raw: &str) -> Result<String, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || (trimmed.len() == 2 && trimmed.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Ok(trimmed.to_ascii_uppercase());
    }
    Err(AutofillError::InvalidBilling("country"))
}

pub fn validate_cardholder_name(raw: &str) -> Result<String, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_USERNAME_BYTES
        || trimmed.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
    {
        return Err(AutofillError::InvalidCardholder("invalid cardholder name"));
    }
    Ok(trimmed.to_owned())
}

pub fn validate_card_nickname(raw: &str) -> Result<String, AutofillError> {
    let trimmed = raw.trim();
    if trimmed.len() > MAX_CARD_NICKNAME_BYTES
        || trimmed.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n')
    {
        return Err(AutofillError::InvalidNickname(
            "nickname exceeds 64 bytes or has control characters",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Category for `autofill_never_save` site suppression.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutofillNeverCategory {
    Password,
    Payment,
    Form,
}

impl AutofillNeverCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Payment => "payment",
            Self::Form => "form",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "password" => Some(Self::Password),
            "payment" => Some(Self::Payment),
            "form" => Some(Self::Form),
            _ => None,
        }
    }
}

/// Sensitive substrings that MUST NEVER be stored as general form answers.
const FORBIDDEN_FORM_KEY_PATTERNS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "passcode",
    "cc-",
    "cc_",
    "cardnumber",
    "card-number",
    "card_number",
    "cardno",
    "pan",
    "cvv",
    "cvc",
    "csc",
    "cid",
    "security-code",
    "security_code",
    "securitycode",
    "otp",
    "2fa",
    "mfa",
    "totp",
    "one-time",
    "onetime",
    "verification-code",
    "verification_code",
    "pin",
    "captcha",
    "recaptcha",
    "hcaptcha",
    "turnstile",
    "csrf",
    "xsrf",
    "token",
    "nonce",
    "secret",
    "apikey",
    "api-key",
    "api_key",
    "ssn",
    "social-security",
    "nik",
    "ktp",
    "npwp",
    "passport",
    "tax-id",
    "tax_id",
    "iban",
    "routing",
    "bank-account",
    "account-number",
    "account_number",
    "search",
    "query",
];

/// Normalizes and validates a safe general form field key.
pub fn normalize_form_field_key(raw: &str) -> Result<String, AutofillError> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return Err(AutofillError::InvalidFormKey("empty key"));
    }
    // Map standard semantic autocomplete tokens first.
    let canonical = match lower.as_str() {
        "email" | "e-mail" | "mail" => "email".to_owned(),
        "name" | "fullname" | "full-name" | "full_name" => "name".to_owned(),
        "given-name" | "firstname" | "first-name" | "first_name" | "fname" => {
            "given-name".to_owned()
        }
        "family-name" | "lastname" | "last-name" | "last_name" | "lname" => {
            "family-name".to_owned()
        }
        "tel" | "phone" | "telephone" | "mobile" | "tel-national" => "tel".to_owned(),
        "address-line1" | "street-address" | "address1" | "address" => "address-line1".to_owned(),
        "address-line2" | "address2" | "apt" | "suite" => "address-line2".to_owned(),
        "address-level2" | "city" | "locality" => "city".to_owned(),
        "address-level1" | "state" | "province" | "region" => "state".to_owned(),
        "postal-code" | "postal_code" | "postalcode" | "zip" | "zipcode" | "zip_code"
        | "postcode" => "postal-code".to_owned(),
        "country" | "country-name" => "country".to_owned(),
        "organization" | "company" => "organization".to_owned(),
        other => {
            let sanitized: String = other
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            sanitized.trim_matches('-').to_owned()
        }
    };
    if canonical.is_empty()
        || canonical.len() > MAX_FORM_FIELD_KEY_BYTES
        || canonical == "q"
        || canonical == "s"
    {
        return Err(AutofillError::InvalidFormKey(
            "key is empty, too long, or generic search parameter",
        ));
    }
    if FORBIDDEN_FORM_KEY_PATTERNS
        .iter()
        .any(|pat| canonical.contains(pat))
    {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "sensitive or excluded field key",
        ));
    }
    Ok(canonical)
}

/// Validates a general form entry against all security & sensitivity filters.
/// Rejects password/card/CVV/OTP/2FA/CAPTCHA/CSRF/token/SSN/NIK/search/off inputs,
/// >256-char blobs, multiline values, and any accidental Luhn-valid card number.
pub fn validate_form_entry(
    raw_field_key: &str,
    raw_value: &str,
    input_type: &str,
    autocomplete: &str,
) -> Result<(String, String), AutofillError> {
    let itype = input_type.trim().to_ascii_lowercase();
    if !matches!(itype.as_str(), "" | "text" | "email" | "tel" | "url") {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "excluded input type",
        ));
    }
    let ac = autocomplete.trim().to_ascii_lowercase();
    if ac == "off"
        || ac == "false"
        || ac.contains("password")
        || ac.contains("cc-")
        || ac.contains("one-time-code")
    {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "excluded autocomplete attribute",
        ));
    }
    let key = normalize_form_field_key(raw_field_key)?;
    let value = raw_value.trim();
    if value.is_empty() {
        return Err(AutofillError::SensitiveOrInvalidFormValue("empty value"));
    }
    if value.chars().count() > MAX_FORM_VALUE_CHARS {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "value exceeds 256 characters",
        ));
    }
    if value.bytes().any(|b| b.is_ascii_control()) {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "contains control or newline characters",
        ));
    }
    // Defense-in-depth: never let a payment card PAN slip into general form history!
    let digits_only: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if (13..=19).contains(&digits_only.len()) && luhn_valid(&digits_only) {
        return Err(AutofillError::SensitiveOrInvalidFormValue(
            "looks like a payment card number",
        ));
    }
    Ok((key, value.to_owned()))
}

/// Outcome of the Save / Update / Never state machine for an observed submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavePromptDecision {
    Ignore,
    Unchanged,
    OfferSave,
    OfferUpdate { existing_id: String },
}

/// Classifies an observed login submission against existing saved credentials
/// and the `autofill_never_save` table for one Space.
pub fn classify_login_candidate(
    save_enabled: bool,
    never_saved_for_origin: bool,
    existing_match: Option<(&str, &str)>,
    submitted_password: &str,
) -> SavePromptDecision {
    if !save_enabled || never_saved_for_origin || submitted_password.is_empty() {
        return SavePromptDecision::Ignore;
    }
    match existing_match {
        None => SavePromptDecision::OfferSave,
        Some((_, stored_password)) if stored_password == submitted_password => {
            SavePromptDecision::Unchanged
        }
        Some((existing_id, _)) => SavePromptDecision::OfferUpdate {
            existing_id: existing_id.to_owned(),
        },
    }
}

/// Classifies an observed payment card submission against existing saved cards
/// (matched by exact decrypted PAN) and the `autofill_never_save` table.
pub fn classify_card_candidate(
    save_enabled: bool,
    never_saved_for_origin: bool,
    existing_match: Option<(&str, &str, CardExpiry)>,
    submitted_cardholder: &str,
    submitted_expiry: CardExpiry,
) -> SavePromptDecision {
    if !save_enabled || never_saved_for_origin {
        return SavePromptDecision::Ignore;
    }
    match existing_match {
        None => SavePromptDecision::OfferSave,
        Some((_, stored_holder, stored_expiry))
            if stored_expiry == submitted_expiry
                && (submitted_cardholder.is_empty()
                    || stored_holder.eq_ignore_ascii_case(submitted_cardholder)) =>
        {
            SavePromptDecision::Unchanged
        }
        Some((existing_id, _, _)) => SavePromptDecision::OfferUpdate {
            existing_id: existing_id.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Cases {
        numbers: Vec<(String, String, bool)>,
        codes: Vec<(String, String, bool)>,
    }

    /// The same cases the interface's own checks are tested with.
    #[test]
    fn card_numbers_and_codes_are_judged_by_network() {
        let cases: Cases = serde_json::from_str(include_str!("card_cases.json")).unwrap();
        for (number, brand, valid) in cases.numbers {
            let digits: String = number.chars().filter(char::is_ascii_digit).collect();
            assert_eq!(CardBrand::from_digits(&digits).as_str(), brand, "{number}");
            assert_eq!(
                ValidatedCardNumber::parse(&number).is_ok(),
                valid,
                "{number}"
            );
        }
        let brands = [
            CardBrand::Visa,
            CardBrand::Mastercard,
            CardBrand::Amex,
            CardBrand::Unknown,
        ];
        for (code, brand, valid) in cases.codes {
            let brand = brands.into_iter().find(|b| b.as_str() == brand).unwrap();
            assert_eq!(
                validate_security_code(&code, brand).is_ok(),
                valid,
                "{code}"
            );
        }
        let refusal = validate_security_code("98765", CardBrand::Visa).unwrap_err();
        assert!(!format!("{refusal} {refusal:?}").contains("98765"));
    }

    #[test]
    fn a_card_is_good_through_the_last_day_of_its_month() {
        let month = |year, month| CardExpiry { month, year };
        for (seconds, expected) in [
            (0, month(1970, 1)),
            (951_782_399, month(2000, 2)),
            (951_868_800, month(2000, 3)),
            (1_798_761_599, month(2026, 12)),
            (1_798_761_600, month(2027, 1)),
            (4_107_542_400, month(2100, 3)),
        ] {
            assert_eq!(CardExpiry::month_of(seconds), expected, "{seconds}");
        }
        let now = month(2026, 12);
        assert!(CardExpiry::current(12, 26, now).is_ok());
        assert!(CardExpiry::current(1, 2027, now).is_ok());
        assert!(CardExpiry::current(11, 2026, now).is_err());
        assert!(CardExpiry::current(12, 2025, now).is_err());
        assert!(CardExpiry::current(13, 2030, now).is_err());
    }

    #[test]
    fn only_a_payment_company_s_own_secure_address_is_one() {
        for address in [
            "https://js.stripe.com/v3/elements-inner-card-1.html#a=b",
            "https://app.midtrans.com/snap/v4/redirection/x",
            "https://checkoutshopper-live.adyen.com/checkoutshopper/securedfields/x.html",
            "https://assets.braintreegateway.com/web/3.1/html/hosted-fields-frame.min.html",
            "https://checkout.pci.shopifyinc.com/build/x/number.html",
        ] {
            assert!(is_payment_company(address), "{address}");
        }
        for address in [
            "http://js.stripe.com/v3/",
            "https://js.stripe.com:8443/",
            "https://js.stripe.com.evil.example/",
            "https://evil.example/js.stripe.com",
            "https://js.stripe.com@evil.example/",
            "https://jsstripe.com/",
            "https://anyone.stripe.com/",
            "about:blank",
            "",
        ] {
            assert!(!is_payment_company(address), "{address}");
        }
    }

    #[test]
    fn billing_details_are_plain_and_short() {
        assert_eq!(validate_postal_code(" sw1a 1aa ").unwrap(), "SW1A 1AA");
        assert_eq!(validate_postal_code("").unwrap(), "");
        assert!(validate_postal_code("<script>").is_err());
        assert!(validate_postal_code("12345678901234567").is_err());
        assert_eq!(validate_country("id").unwrap(), "ID");
        assert_eq!(validate_country("").unwrap(), "");
        assert!(validate_country("IDN").is_err());
    }

    #[test]
    fn subdomains_share_a_site_only_where_they_belong_to_one_owner() {
        let origin = |raw: &str| NormalizedOrigin::from_url(raw).unwrap();
        for (one, other) in [
            ("https://accounts.google.com", "https://mail.google.com"),
            (
                "https://www.tokopedia.com",
                "https://accounts.tokopedia.com",
            ),
            ("https://login.bca.co.id", "https://bca.co.id"),
            ("http://localhost:3000", "http://localhost:3000"),
            ("https://10.0.0.1", "https://10.0.0.1"),
        ] {
            assert!(origin(one).same_site(&origin(other)), "{one} {other}");
            assert!(origin(other).same_site(&origin(one)), "{other} {one}");
        }
        for (one, other) in [
            ("https://ann.github.io", "https://bob.github.io"),
            ("https://ann.vercel.app", "https://bob.vercel.app"),
            ("https://ann.netlify.app", "https://bob.netlify.app"),
            ("https://ann.pages.dev", "https://bob.pages.dev"),
            ("https://ann.blogspot.com", "https://bob.blogspot.com"),
            ("https://ann.blogspot.co.id", "https://bob.blogspot.co.id"),
            ("https://ann.myshopify.com", "https://bob.myshopify.com"),
            ("https://github.io", "https://ann.github.io"),
            ("https://one.co.id", "https://two.co.id"),
            ("https://google.com", "https://google.com.evil.example"),
            ("https://google.com", "https://g00gle.com"),
            ("https://example.com", "https://example.com:8443"),
            ("http://localhost:3000", "http://localhost:4000"),
            ("https://10.0.0.1", "https://10.0.0.2"),
            ("https://intranet", "https://a.intranet"),
        ] {
            assert!(!origin(one).same_site(&origin(other)), "{one} {other}");
        }
        assert!(NormalizedOrigin::from_url("http://google.com").is_err());
    }

    #[test]
    fn origin_matching_enforces_https_except_loopback() {
        assert_eq!(
            NormalizedOrigin::from_url("https://Login.Example.com:443/path?a=1")
                .unwrap()
                .as_str(),
            "https://login.example.com"
        );
        assert_eq!(
            NormalizedOrigin::from_url("https://app.example.com:8443/sign-in")
                .unwrap()
                .as_str(),
            "https://app.example.com:8443"
        );
        assert_eq!(
            NormalizedOrigin::from_url("http://localhost:3000/login")
                .unwrap()
                .as_str(),
            "http://localhost:3000"
        );
        assert_eq!(
            NormalizedOrigin::from_url("http://127.0.0.1:8080/auth")
                .unwrap()
                .as_str(),
            "http://127.0.0.1:8080"
        );

        // Remote HTTP and non-HTTP schemes must be rejected.
        assert_eq!(
            NormalizedOrigin::from_url("http://example.com/login"),
            Err(AutofillError::InsecureOrigin)
        );
        assert!(NormalizedOrigin::from_url("javascript:alert(1)").is_err());
        assert!(NormalizedOrigin::from_url("file:///C:/login.html").is_err());
        assert!(NormalizedOrigin::from_url("data:text/html,hi").is_err());
    }

    #[test]
    fn card_luhn_brand_and_expiry_validation() {
        // Test Visa (standard test PAN 4242...)
        let visa = ValidatedCardNumber::parse("4242 4242 4242 4242").unwrap();
        assert_eq!(visa.brand(), CardBrand::Visa);
        assert_eq!(visa.last4(), "4242");
        assert!(!format!("{visa:?}").contains("42424242"));

        // Mastercard 5555...
        let mc = ValidatedCardNumber::parse("5555-5555-5555-4444").unwrap();
        assert_eq!(mc.brand(), CardBrand::Mastercard);
        assert_eq!(mc.last4(), "4444");

        // Amex 3782...
        let amex = ValidatedCardNumber::parse("378282246310005").unwrap();
        assert_eq!(amex.brand(), CardBrand::Amex);
        assert_eq!(amex.last4(), "0005");

        // Invalid Luhn must fail.
        assert!(ValidatedCardNumber::parse("4242 4242 4242 4243").is_err());
        // Too short must fail.
        assert!(ValidatedCardNumber::parse("424242").is_err());

        // Expiry validation and 2-digit year normalization.
        assert_eq!(
            CardExpiry::new(12, 29).unwrap(),
            CardExpiry {
                month: 12,
                year: 2029
            }
        );
        assert!(CardExpiry::new(0, 2028).is_err());
        assert!(CardExpiry::new(13, 2028).is_err());
    }

    #[test]
    fn form_sensitivity_filter_blocks_secrets_tokens_and_cards() {
        // Safe reusable form answers pass.
        assert_eq!(
            validate_form_entry("email", "alice@example.com", "email", "email").unwrap(),
            ("email".into(), "alice@example.com".into())
        );
        assert_eq!(
            validate_form_entry("first_name", "Alice", "text", "given-name").unwrap(),
            ("given-name".into(), "Alice".into())
        );
        assert_eq!(
            validate_form_entry("postal_code", "10110", "text", "postal-code").unwrap(),
            ("postal-code".into(), "10110".into())
        );

        // Sensitive fields, search, autocomplete=off, >256 chars, and Luhn PANs MUST be rejected.
        for (key, val, itype, ac) in [
            ("cvv", "123", "text", ""),
            ("cvc", "999", "text", ""),
            ("cc-csc", "456", "text", "cc-csc"),
            ("otp_code", "123456", "text", ""),
            ("2fa_token", "654321", "text", ""),
            ("totp", "111222", "text", ""),
            ("captcha", "ab12", "text", ""),
            ("csrf_token", "xyz", "text", ""),
            ("ssn", "123-45-6789", "text", ""),
            ("nik", "3171234567890001", "text", ""),
            ("q", "rust browser", "text", ""),
            ("name", "Alice", "search", ""),
            ("name", "Alice", "password", ""),
            ("name", "Alice", "text", "off"),
            ("name", "Alice", "text", "one-time-code"),
            ("notes", &"x".repeat(257), "text", ""),
            ("reference", "4242 4242 4242 4242", "text", ""),
        ] {
            assert!(
                validate_form_entry(key, val, itype, ac).is_err(),
                "must refuse ({key:?}, {val:?}, {itype:?}, {ac:?})"
            );
        }
    }

    #[test]
    fn save_update_never_state_machine() {
        assert_eq!(
            classify_login_candidate(true, false, None, "pw1"),
            SavePromptDecision::OfferSave
        );
        assert_eq!(
            classify_login_candidate(true, false, Some(("id-1", "pw1")), "pw1"),
            SavePromptDecision::Unchanged
        );
        assert_eq!(
            classify_login_candidate(true, false, Some(("id-1", "pw1")), "pw2"),
            SavePromptDecision::OfferUpdate {
                existing_id: "id-1".into()
            }
        );
        assert_eq!(
            classify_login_candidate(true, true, None, "pw1"),
            SavePromptDecision::Ignore
        );
        assert_eq!(
            classify_login_candidate(false, false, None, "pw1"),
            SavePromptDecision::Ignore
        );

        let exp1 = CardExpiry::new(5, 2028).unwrap();
        let exp2 = CardExpiry::new(6, 2030).unwrap();
        assert_eq!(
            classify_card_candidate(true, false, None, "Alice", exp1),
            SavePromptDecision::OfferSave
        );
        assert_eq!(
            classify_card_candidate(true, false, Some(("c-1", "Alice", exp1)), "alice", exp1),
            SavePromptDecision::Unchanged
        );
        assert_eq!(
            classify_card_candidate(true, false, Some(("c-1", "Alice", exp1)), "Alice", exp2),
            SavePromptDecision::OfferUpdate {
                existing_id: "c-1".into()
            }
        );
        assert_eq!(
            classify_card_candidate(true, true, None, "Alice", exp1),
            SavePromptDecision::Ignore
        );
    }
}
