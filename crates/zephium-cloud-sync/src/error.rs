//! Why something with the cloud did not work, in words the interface has its
//! own text for. None carries an address, a name or an answer's body.

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloudError {
    #[error("this build has no Google client")]
    NoClient,
    #[error("the sign-in was cancelled")]
    Cancelled,
    #[error("the sign-in was not finished in time")]
    TimedOut,
    #[error("the person did not allow it")]
    Denied,
    /// Signed in, but without the right to keep files.
    #[error("access to Drive was left out")]
    MissingPermission,
    /// Google no longer takes the key kept here.
    #[error("the sign-in is no longer valid")]
    SignedOut,
    #[error("Google could not be reached")]
    Offline,
    #[error("Google is busy")]
    Busy,
    #[error("the Drive is full")]
    Full,
    /// A file or folder that was there is not.
    #[error("it is no longer in Drive")]
    Gone,
    #[error("Google refused")]
    Refused,
    #[error("the answer or file cannot be read")]
    Malformed,
    #[error("it is larger than a backup may be")]
    TooLarge,
    #[error("the passphrase does not open the vault")]
    WrongPassphrase,
    #[error("the passphrase is too short")]
    WeakPassphrase,
    #[error("a local file could not be read or written")]
    Local,
}

impl CloudError {
    /// Whether trying again later, by itself, may help.
    pub fn passes(self) -> bool {
        matches!(self, Self::Offline | Self::Busy)
    }
}
