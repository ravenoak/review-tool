//! Core of review-tool: the conserved, deterministic review model.

pub mod changes;
mod config;
pub mod error;
pub mod id;
pub mod linediff;
pub mod model;
pub mod options;
mod parse;
pub mod repo;
mod schema;
mod text;
#[rustfmt::skip]
mod text_tables;
pub mod verify;

pub use changes::{DiffStats, FileChange, Status, changed_paths, file_changes};
pub use config::{ConfigError, GLOB_WORK_EXCEEDED, RuleSet, Tier, WorkMeter};
pub use error::Error;
pub use id::{
    assign_ids, empty_hunk_file_identity, file_fingerprints, hunk_fingerprint, hunk_id,
    line_file_identity,
};
pub use linediff::{
    HunkError, HunkProblem, LineHunk, apply_hunks, diff_lines, line_count, split_lines,
    validate_hunks,
};
pub use model::{ChangeKind, ContentKind, Flag, Model, analyzer_version, build_model};
pub use options::Options;
pub use repo::{DirRead, EntryKind, Found, Repo};
pub use schema::model_schema;
pub use text::{escape_controls, escape_text, is_combining_mark};
pub use verify::check_conservation;
