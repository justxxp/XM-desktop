//! Shared pieces for every music platform crate.
//!
//! Data shapes follow LX Music v2 (`src/common/types/music.d.ts` upstream), so lists
//! exported from LX Music load here and custom-source scripts get the same fields.

pub mod http;
pub mod models;
pub mod util;

pub use anyhow::{anyhow, bail, Context, Error, Result};
pub use models::*;

// Re-exported so platform crates use the exact same versions.
pub use regex;
pub use reqwest;
pub use serde;
pub use serde_json;
pub use serde_json::{json, Value};
pub use tokio;
pub use urlencoding;
