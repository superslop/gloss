//! Error types for Gloss.
//!
//! The definitions live in `gloss_runtime` so compiled programs carry
//! exactly the same error type as the interpreter; this module keeps
//! the historical `crate::error::GlossError` path working.

pub use crate::gloss_runtime::{ErrorKind, GlossError};
