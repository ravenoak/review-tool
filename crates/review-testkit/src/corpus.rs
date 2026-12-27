//! The local corpus runner (ADR 0029). STUB: every function fails closed.
#![deny(clippy::disallowed_methods)]

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use review_core::{Error, Model, Options};

/// The largest manifest file read, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;
/// The most `[[change]]` tables.
pub const MAX_CHANGES: usize = 1_000;
/// The longest label, in bytes.
pub const MAX_LABEL_BYTES: usize = 16;
/// The longest `base` or `head`, in bytes.
pub const MAX_REVISION_BYTES: usize = 256;
/// The longest `shape`, in bytes.
pub const MAX_SHAPE_BYTES: usize = 200;
/// The longest `repo`, in bytes.
pub const MAX_REPO_BYTES: usize = 4_096;

/// One change of the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub label: String,
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub shape: String,
    pub late_find: bool,
}

/// Why a manifest was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    HomeNotSet,
    Usage,
    Unreadable,
    TooLarge,
    NotUtf8,
    Invalid,
    NoChanges,
    TooMany,
    Label,
    DuplicateLabel,
    Repo,
    BaseOrHead,
    Shape,
}

impl ManifestError {
    /// A fixed lower-case word.
    pub fn class(self) -> &'static str {
        "unreadable"
    }
}

/// Why one change failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Open,
    Revision,
    Build,
    Panic,
    Verifier(String),
}

impl Failure {
    /// The short fixed category.
    pub fn code(&self) -> &str {
        "build"
    }
}

/// What `check_change` is, as a function type.
pub type Check<'a> = &'a dyn Fn(&Change) -> Result<(), Failure>;

pub fn parse_manifest(_text: &str) -> Result<Vec<Change>, ManifestError> {
    Err(ManifestError::Invalid)
}

pub fn load_manifest(_path: &Path) -> Result<Vec<Change>, ManifestError> {
    Err(ManifestError::Unreadable)
}

/// The verifier code at the start of a conservation message, or `conservation`.
pub fn verifier_code(_message: &str) -> String {
    "conservation".to_owned()
}

pub fn verify_model(_repo: &Path, _model: &Model, _opts: &Options) -> Result<(), Failure> {
    Err(Failure::Build)
}

pub fn classify_error(_error: &Error) -> Failure {
    Failure::Build
}

pub fn check_change(_change: &Change) -> Result<(), Failure> {
    Err(Failure::Build)
}

/// Runs every change, prints one line each and the last line. True if all passed.
pub fn run_changes(
    _changes: &[Change],
    _check: Check<'_>,
    _out: &mut dyn Write,
) -> std::io::Result<bool> {
    Ok(false)
}

/// Installs a panic hook that prints nothing.
pub fn silence_panics() {}

/// The whole program after argument and environment lookup. Returns the exit code.
pub fn main_with(
    _args: &[OsString],
    _home: Option<OsString>,
    _check: Check<'_>,
    _out: &mut dyn Write,
) -> u8 {
    2
}
