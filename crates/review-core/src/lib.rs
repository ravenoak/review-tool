//! Core of review-tool: the conserved, deterministic review model.

pub mod changes;
pub mod error;
pub mod id;
pub mod linediff;
pub mod model;
pub mod options;
pub mod repo;
pub mod text;

pub use changes::{DiffStats, FileChange, Status, file_changes};
pub use error::Error;
pub use id::{
    assign_ids, empty_hunk_file_identity, file_fingerprints, hunk_fingerprint, hunk_id,
    line_file_identity,
};
pub use linediff::{LineHunk, apply_hunks, diff_lines, split_lines};
pub use model::{Model, analyzer_version, build_model};
pub use options::Options;
pub use repo::{Found, Repo};
pub use text::escape_text;
