use std::time::Duration;

/// Why a translation did not come back. It holds no text from outside, so it
/// may be logged and shown as a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TranslateError {
    #[error("the service cannot be reached")]
    Offline,
    #[error("the service took too long")]
    TimedOut,
    #[error("the service is busy")]
    Busy { after: Option<Duration> },
    #[error("the service's quota is used up")]
    Quota,
    #[error("the service refused the key")]
    BadKey,
    #[error("the service's address cannot be used")]
    BadAddress,
    #[error("the text is too long for the service")]
    TooLong,
    #[error("the service does not take this language")]
    Unsupported,
    #[error("the service's answer cannot be used")]
    BadReply,
    #[error("the service answered {0}")]
    Failed(u16),
}
