//! Core engine for SaveSync: game save discovery, snapshotting, encryption and sync.

pub mod capture;
pub mod config;
pub mod console;
pub mod crypto;
pub mod custom;
pub mod detect;
pub mod discovery;
pub mod error;
pub mod glob_path;
pub mod manifest;
pub mod model;
pub mod path_resolver;
pub mod process;
pub mod registry;
pub mod remote;
pub mod scan;
pub mod state;
pub mod sync;
pub mod util;

pub use error::{Error, Result};
pub use model::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
