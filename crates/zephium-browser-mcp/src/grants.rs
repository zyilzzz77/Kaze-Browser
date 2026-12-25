//! Who may use the browser: one grant for each app the person connected.
use crate::TokenHash;

/// The id of the grant for apps the person sets up by hand.
pub const MANUAL: &str = "manual";

/// An app that may connect with its own token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    pub id: String,
    /// Shown instead of what the agent calls itself. Without a name, as for
    /// [`MANUAL`], the agent's own is shown.
    pub name: Option<String>,
    pub hash: TokenHash,
}

impl Grant {
    /// The one for apps the person sets up by hand.
    pub fn manual(hash: TokenHash) -> Self {
        Self {
            id: MANUAL.to_owned(),
            name: None,
            hash,
        }
    }
}

/// Which grant let a request in, and with which token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Pass {
    pub(crate) grant: String,
    pub(crate) hash: TokenHash,
}
