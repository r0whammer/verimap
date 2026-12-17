//! VeriMap's native authority (CLAUDE.md §4 connected mode, §7).
//!
//! The gateway runs the shared domain [`Authority`](verimap_domain::Authority)
//! as the single writer of one scene, journals every committed event in
//! SQLite before acknowledging it, and serves the ordered journal over HTTP
//! and WebSocket. It never reimplements the reducer: recovery replays the
//! durable journal through the same [`SceneStore`](verimap_domain::SceneStore)
//! rules and checks the recorded canonical state hash.
//!
//! It binds to loopback by default. LAN exposure needs `--lan`, an explicit
//! allowed-origins list, and the bearer token printed once at startup for
//! command submission. See docs/gateway.md.

#![forbid(unsafe_code)]

pub mod cli;
pub mod config;
pub mod core;
pub mod journal;
pub mod server;

pub use config::{Config, ConfigError, Limits};
pub use core::{Core, OpenError, SubmitError};
pub use journal::{Journal, JournalError};
pub use server::{Gateway, router, serve};
