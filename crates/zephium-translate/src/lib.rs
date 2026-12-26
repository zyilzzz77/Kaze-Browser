//! Page and selection translation without a browser or a window: the language
//! table, a local detector, batching that keeps texts one to one, a bounded
//! cache, the translation services and their sealed keys.
//!
//! Page text and service replies are untrusted data. Nothing here logs, and no
//! error or `Debug` output carries text, keys or addresses beyond a host name.
#![deny(unsafe_code)]

mod batch;
mod cache;
mod client;
mod config;
mod detect;
mod error;
mod keys;
mod lang;
mod provider;
mod segment;

pub use batch::{join, plan, Batch, Limits, Piece, Rejoin};
pub use cache::Cache;
pub use client::{Client, Route};
pub use config::{Config, Service};
pub use detect::detect;
pub use error::TranslateError;
pub use keys::{forget, open, seal};
pub use lang::{all, find, same, Lang};
pub use provider::{
    address, Body, DeepL, Google, LibreTranslate, Ollama, Provider, Query, Request,
};
pub use segment::{split_space, worth_sending, Segment};
