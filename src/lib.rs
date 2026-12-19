#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]

mod badge_cache;
pub mod badge_client;
pub mod badge_stream;
pub mod cli;
pub mod client;
pub mod doors;
pub mod error;
pub mod machines;
pub mod mcp;
pub mod ops;
pub mod server;
pub mod store;
pub mod types;

pub use error::DocketError;
pub use store::DocketStore;
pub use types::*;

#[cfg(test)]
#[path = "perf_tests.rs"]
mod perf_tests;
