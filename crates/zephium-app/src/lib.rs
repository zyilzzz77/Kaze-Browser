//! The actor shell around the pure core. One thread owns all state; commands
//! enter through a queue (UI intents and engine events alike), effects leave
//! through ports, projections go to the UI.

mod diagnostics;

macro_rules! diagnostic {
    ($($argument:tt)*) => {{
        crate::diagnostics::write(format_args!($($argument)*));
    }};
}

pub(crate) use diagnostic;

mod actor;
mod api;
mod lookup;
mod onboarding;
pub mod profile_cleanup;
mod reply;
mod shell;
mod store_reads;

pub use actor::{
    spawn, spawn_suspended, spawn_suspended_with_profile_cleanup, CallbackHandle,
    ContentPolicyStatusRequest, FocusedContentPolicyStatusRequest, Handle, ShutdownRequest,
    SpawnError, SpawnFailure,
};
pub use api::{AppProxyAttachment, AppProxyReport};
pub use api::{
    BrowserPage, ChromePresentation, ChromePresentationCallback, ChromePresentationDispatch,
    Command, ContentPolicyStatusQueryOutcome, EmitFn, MiniAction, PagePermissionPromptDecision,
    PageRequestDecision, PresentationChrome, SharedBlocker, SharedChrome, SharedEngine,
    SharedStore, ShellTerminalFailure, ShellTerminalFailureCallback, ShutdownOutcome,
    SpaceStorageInfo, TabMetadata, WindowContext, WindowPage,
};
pub use lookup::{NoteMatch, TaskMatch};
pub use onboarding::{finish_onboarding, onboarding_due};
pub use shell::{
    admitted_mini_size, Shell, WebExtensionStatus, WebExtensionTarget, MAX_MINI_WINDOWS,
    MINI_PAGE_INSET, MINI_TOOLBAR_HEIGHT, MINI_WINDOW_MIN_SIZE, MINI_WINDOW_SIZE,
};

#[doc(hidden)]
pub use store_reads::{ImportWork, ImportedSite, StoreReadResult};

pub use api::{
    AddressCompletionCompletion, BookmarkCompletion, BrowsingDataCompletion, ExportCompletion,
    FaviconPageSource, FaviconProbe, FaviconProber, FaviconProberAttachment, HistoryCompletion,
    HistoryListCompletion, ImportCompletion, ImportDestination, ImportDestinationCompletion,
    NoteCompletion, NotesAttachment, PageSource, ResourceCompletion, SourceCompletion,
    SpaceCommand, TabAction, TabCompletion, TimeCompletion, ZoomCompletion,
};
pub use api::{
    AgentSpace, AgentTab, AgentTabAct, AgentTabAnswer, AgentTabCompletion, AgentTabRefusal,
    AgentTabReply, AgentTabState, AgentTabs,
};
