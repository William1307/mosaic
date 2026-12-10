//! Cross-platform host logic, shared by the real Windows agent and the fake host.
//!
//! Pipeline: a [`WindowSource`] is polled for a [`Snapshot`]; the [`Tracker`] diffs it
//! against the previous one and turns changes into protocol messages; the [`server`]
//! broadcasts those to every connected client and forwards client commands back to the source.
//!
//! Nothing in this crate touches Win32, so all of it is unit-testable on macOS/Linux.

pub mod arranger;
pub mod display_switch;
pub mod layout;
pub mod log;
pub mod server;
pub mod source;
pub mod tls;
pub mod tracker;
pub mod vibepollo_app;

pub use server::{spawn, ServerConfig, ServerHandle};
pub use source::{MemorySource, Snapshot, WindowSource};
pub use tracker::Tracker;
