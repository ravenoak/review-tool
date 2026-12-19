//! Core of review-tool: the conserved, deterministic review model.

pub mod changes;
pub mod error;
pub mod options;
pub mod repo;
pub mod text;

pub use changes::{DiffStats, FileChange, Status, file_changes};
pub use error::Error;
pub use options::Options;
pub use repo::Repo;
pub use text::escape_text;
