//! The local corpus runner (ADR 0029).
//!
//! `task corpus` checks real changes on the owner's machine: for each change in a
//! manifest outside this repository it opens the repository, builds the model and
//! runs `check_conservation`, all in this process. It runs no git and no other
//! program (I2).
//!
//! This repository is public, so the output says almost nothing. Each change
//! gets one line, `<label>: ok` or `<label>: FAILED <code>`, then one last line.
//! The code is a short fixed word. The output never holds a path, a revision, a
//! `shape`, a count, a time or the text of an error: that text can name things
//! from a private repository. Nothing is written to stderr that comes from a
//! manifest or a repository, and no file is written anywhere.
//!
//! No test here reads a real manifest: every test gives a synthetic one.

// This crate builds fixtures by running git, and allows that for the whole
// crate. This module never runs a program, and a test reads its source to
// check that. Deny the lint here so that a call would also fail clippy.
#![deny(clippy::disallowed_methods)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use review_core::{Error, Model, Options, Repo, build_model, check_conservation};
use serde::Deserialize;

/// The largest manifest file read, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;
/// The most `[[change]]` tables.
pub const MAX_CHANGES: usize = 1_000;
/// The longest label, in bytes: `C` and 15 digits.
pub const MAX_LABEL_BYTES: usize = 16;
/// The longest `base` or `head`, in bytes.
pub const MAX_REVISION_BYTES: usize = 256;
/// The longest `shape`, in bytes.
pub const MAX_SHAPE_BYTES: usize = 200;
/// The longest `repo`, in bytes.
pub const MAX_REPO_BYTES: usize = 4_096;
/// The longest failure code, in bytes.
const MAX_CODE_BYTES: usize = 40;
/// What a conservation failure is called when its code is not a code.
const FALLBACK_CODE: &str = "conservation";

/// One change of the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// `C` and ASCII digits, unique in the manifest. The only manifest text
    /// that is printed.
    pub label: String,
    /// An absolute path to a local clone.
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    /// Free text for the owner. Checked and never printed or used.
    pub shape: String,
    /// Whether review found something late. Never printed or used.
    pub late_find: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    #[serde(default)]
    change: Vec<RawChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChange {
    label: String,
    repo: String,
    base: String,
    head: String,
    shape: String,
    late_find: LateFind,
}

/// `late_find` is a bool. An older manifest keeps a short text there, so a text
/// is accepted too. The runner never reads the key: a text is checked for size
/// and control characters and is not kept, and the change reads as not marked.
#[derive(Deserialize)]
#[serde(untagged)]
enum LateFind {
    Flag(bool),
    Note(String),
}

/// Why a manifest (or the way it was named) was refused. Nothing in it holds
/// text from the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// No argument, and `HOME` is unset or empty.
    HomeNotSet,
    /// More than one argument.
    Usage,
    /// The file is missing, is not a regular file, or cannot be read.
    Unreadable,
    /// The file is over 1 MiB.
    TooLarge,
    NotUtf8,
    /// Not TOML, or not the layout: an unknown key, a missing key, a wrong type.
    Invalid,
    NoChanges,
    /// More than 1,000 `[[change]]` tables.
    TooMany,
    Label,
    DuplicateLabel,
    Repo,
    BaseOrHead,
    Shape,
}

impl ManifestError {
    /// A fixed lower-case word, the only thing printed about a refusal.
    pub fn class(self) -> &'static str {
        match self {
            ManifestError::HomeNotSet => "home_not_set",
            ManifestError::Usage => "usage",
            ManifestError::Unreadable => "unreadable",
            ManifestError::TooLarge => "too_large",
            ManifestError::NotUtf8 => "not_utf8",
            ManifestError::Invalid => "invalid",
            ManifestError::NoChanges => "no_changes",
            ManifestError::TooMany => "too_many",
            ManifestError::Label => "label",
            ManifestError::DuplicateLabel => "duplicate_label",
            ManifestError::Repo => "repo",
            ManifestError::BaseOrHead => "base_or_head",
            ManifestError::Shape => "shape",
        }
    }
}

/// Why one change failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The repository could not be opened or was refused.
    Open,
    /// `base` or `head` is not one commit, or the two have no merge base.
    Revision,
    /// The model could not be built, or the verifier could not run.
    Build,
    /// The check panicked.
    Panic,
    /// `check_conservation` refused the model. Holds the verifier's stable code.
    Verifier(String),
}

impl Failure {
    /// The short fixed category. A verifier code that is not one prints as
    /// `conservation`, so that no text can reach the output through it.
    pub fn code(&self) -> &str {
        match self {
            Failure::Open => "open",
            Failure::Revision => "revision",
            Failure::Build => "build",
            Failure::Panic => "panic",
            Failure::Verifier(code) if is_code(code) => code,
            Failure::Verifier(_) => FALLBACK_CODE,
        }
    }
}

/// The check of one change, as a function type: `check_change`, or a test's.
pub type Check<'a> = &'a dyn Fn(&Change) -> Result<(), Failure>;

/// `[a-z][a-z0-9_]*`, at most 40 bytes.
fn is_code(s: &str) -> bool {
    let mut bytes = s.bytes();
    s.len() <= MAX_CODE_BYTES
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// `C` and one or more ASCII digits, at most 16 bytes.
fn is_label(s: &str) -> bool {
    s.len() <= MAX_LABEL_BYTES
        && s.strip_prefix('C')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Parses and checks manifest text. Every refusal happens here, before any
/// repository is opened.
pub fn parse_manifest(text: &str) -> Result<Vec<Change>, ManifestError> {
    let raw: RawManifest = toml::from_str(text).map_err(|_| ManifestError::Invalid)?;
    if raw.change.is_empty() {
        return Err(ManifestError::NoChanges);
    }
    if raw.change.len() > MAX_CHANGES {
        return Err(ManifestError::TooMany);
    }
    let mut seen = BTreeSet::new();
    let mut changes = Vec::with_capacity(raw.change.len());
    for c in raw.change {
        if !is_label(&c.label) {
            return Err(ManifestError::Label);
        }
        if !seen.insert(c.label.clone()) {
            return Err(ManifestError::DuplicateLabel);
        }
        // Not expanded. `~` and a relative path are not absolute, so both are refused.
        let repo = PathBuf::from(&c.repo);
        if c.repo.len() > MAX_REPO_BYTES || c.repo.contains('\0') || !repo.is_absolute() {
            return Err(ManifestError::Repo);
        }
        for rev in [&c.base, &c.head] {
            if rev.is_empty() || rev.len() > MAX_REVISION_BYTES {
                return Err(ManifestError::BaseOrHead);
            }
        }
        if c.shape.len() > MAX_SHAPE_BYTES || c.shape.chars().any(char::is_control) {
            return Err(ManifestError::Shape);
        }
        let late_find = match c.late_find {
            LateFind::Flag(b) => b,
            LateFind::Note(t) => {
                if t.len() > MAX_SHAPE_BYTES || t.chars().any(char::is_control) {
                    return Err(ManifestError::Shape);
                }
                false
            }
        };
        changes.push(Change {
            label: c.label,
            repo,
            base: c.base,
            head: c.head,
            shape: c.shape,
            late_find,
        });
    }
    Ok(changes)
}

/// Reads the manifest at `path`, at most 1 MiB, and parses it. The file must be
/// a regular file. The size is taken from its metadata before any byte is read,
/// and the read is bounded too, so a file that grows after the check is still
/// refused.
pub fn load_manifest(path: &Path) -> Result<Vec<Change>, ManifestError> {
    // `metadata` first, then open: opening a named pipe would wait for a writer.
    let meta = std::fs::metadata(path).map_err(|_| ManifestError::Unreadable)?;
    if !meta.is_file() {
        return Err(ManifestError::Unreadable);
    }
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let file = File::open(path).map_err(|_| ManifestError::Unreadable)?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ManifestError::Unreadable)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| ManifestError::NotUtf8)?;
    parse_manifest(text)
}

/// The verifier's stable code: the first word of a conservation message
/// (`graph_cohort (file 3 ...)` gives `graph_cohort`). Anything that is not
/// shaped like a code gives `conservation`, never a part of the message.
pub fn verifier_code(message: &str) -> String {
    let word = message.split(' ').next().unwrap_or("");
    if is_code(word) { word } else { FALLBACK_CODE }.to_owned()
}

/// A core error as a failure. The text of the error is dropped.
pub fn classify_error(error: &Error) -> Failure {
    match error {
        Error::Conservation(message) => Failure::Verifier(verifier_code(message)),
        Error::Usage(_) | Error::Git(_) => Failure::Build,
    }
}

/// `check_conservation`, the same call as `review-tool check`, with a failure
/// reduced to its category.
pub fn verify_model(repo: &Path, model: &Model, opts: &Options) -> Result<(), Failure> {
    check_conservation(repo, model, opts).map_err(|e| classify_error(&e))
}

/// Checks one change: open the repository, resolve `base` and `head` and their
/// merge base, build the model with the default options and rules from the
/// base, and verify it. `Repo::open` has the isolated gix options (ADR 0008).
pub fn check_change(change: &Change) -> Result<(), Failure> {
    let opts = Options::default();
    {
        let repo = Repo::open(&change.repo).map_err(|_| Failure::Open)?;
        let base = repo
            .resolve_commit(&change.base)
            .map_err(|_| Failure::Revision)?;
        let head = repo
            .resolve_commit(&change.head)
            .map_err(|_| Failure::Revision)?;
        repo.merge_base(base, head).map_err(|_| Failure::Revision)?;
    }
    let model = build_model(&change.repo, &change.base, &change.head, None, &opts)
        .map_err(|_| Failure::Build)?;
    verify_model(&change.repo, &model, &opts)
}

/// Runs `check` on each change in order and writes one line each, then the last
/// line. A panic in one check is a `panic` for that label and the run goes on.
/// Returns whether every change passed. Each line is flushed, so the owner sees
/// progress on a long run.
pub fn run_changes(
    changes: &[Change],
    check: Check<'_>,
    out: &mut dyn Write,
) -> std::io::Result<bool> {
    let mut all_passed = true;
    for change in changes {
        let result =
            catch_unwind(AssertUnwindSafe(|| check(change))).unwrap_or(Err(Failure::Panic));
        match result {
            Ok(()) => writeln!(out, "{}: ok", change.label)?,
            Err(failure) => {
                all_passed = false;
                writeln!(out, "{}: FAILED {}", change.label, failure.code())?;
            }
        }
        out.flush()?;
    }
    let last = if all_passed {
        "corpus: every change passed"
    } else {
        "corpus: some change failed"
    };
    writeln!(out, "{last}")?;
    out.flush()?;
    Ok(all_passed)
}

/// Installs a panic hook that prints nothing: the default hook writes the
/// panic message to stderr, and that text can come from a repository.
pub fn silence_panics() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// The program after the lookup of arguments and `HOME`, for tests. Returns the
/// exit code: 0 when every change passed, 1 when one failed, 2 for a manifest
/// error or an output error. `args` are the arguments after the program name.
pub fn main_with(
    args: &[OsString],
    home: Option<OsString>,
    check: Check<'_>,
    out: &mut dyn Write,
) -> u8 {
    silence_panics();
    let path = match args {
        [] => match home.filter(|h| !h.is_empty()) {
            Some(home) => Ok(PathBuf::from(home).join(".config/review-tool/corpus.toml")),
            None => Err(ManifestError::HomeNotSet),
        },
        [path] => Ok(PathBuf::from(path)),
        _ => Err(ManifestError::Usage),
    };
    let changes = match path.and_then(|p| load_manifest(&p)) {
        Ok(changes) => changes,
        Err(e) => {
            // A failed write is not reported: the exit code is already 2.
            let _ =
                writeln!(out, "corpus: manifest error ({})", e.class()).and_then(|()| out.flush());
            return 2;
        }
    };
    match run_changes(&changes, check, out) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(_) => 2,
    }
}
