//! The MCP server that lets the person's own coding agents use Zephium's live
//! tabs, and the stdio bridge for agents that only start programs.
//!
//! This crate owns the wire: who may connect, what a message may look like,
//! how much may run at once. It knows nothing about tabs. Every tool call goes
//! through [`BrowserTools`], which the desktop implements.
//!
//! Any program and any web page on this computer can reach a loopback port, so
//! no tool answers without a token, and nothing at all to a web page. Each app
//! has a token of its own, so the person can cut off one and keep the others.
//!
//! None of this stops a program that already runs as the same user.

#![deny(clippy::dbg_macro, clippy::print_stderr, clippy::print_stdout)]
#![cfg_attr(
    not(test),
    deny(
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::unwrap_used
    )
)]

mod audit;
pub mod bridge;
mod dispatch;
mod grants;
mod hello;
mod http;
mod listener;
mod peer;
mod prompts;
mod protocol;
mod resources;
mod server;
mod session;
mod signin;
mod text;
mod token;
mod tools;

pub use audit::{ActionOutcome, ActionView};
pub use grants::{Grant, MANUAL};
pub use prompts::{PROMPT_COUNT, SKILL_MARKDOWN};
pub use resources::{
    sanitize_resource_url, LiveResource, URI_DOWNLOADS_RECENT, URI_SKILLS_GUIDE, URI_TABS_OPEN,
    URI_TAB_ACTIVE,
};
pub use server::{Server, StartError};
pub use session::ClientView;
pub use signin::{Pairing, PairingEnd, PairingStep};
pub use token::{Token, TokenHash};
pub use tools::{
    Answer, BrowserTools, Caller, FetchMode, HistoryAction, HttpMethod, MapsAction, MediaAction,
    MouseButton, NetworkAction, OptionChoice, PageTarget, PauseReason, ReadFrom, ResourceFuture,
    ScrollDirection, Since, ToolCall, ToolFailure, ToolFuture, ToolOutput, TravelMode, WaitFor,
};

/// The port the server uses unless the person picked another one.
pub const DEFAULT_PORT: u16 = 47831;

/// One request, or one line on the bridge, at most.
pub(crate) const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// Reads a lock whose holder may have panicked; what it guards stays usable.
pub(crate) fn locked<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
