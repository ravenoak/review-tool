//! Core of review-tool: the conserved, deterministic review model.

pub mod error;
pub mod repo;
pub mod text;

pub use error::Error;
pub use repo::Repo;
pub use text::escape_text;
