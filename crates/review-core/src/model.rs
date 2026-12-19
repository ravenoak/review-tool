//! The review model: what `build_model` returns and the CLI prints.

use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{Error, Options};

/// The schema version of the model JSON. 0 means unstable until M2 (ADR 0012).
pub const SCHEMA_VERSION: u32 = 0;

/// The revisions the model is a function of, as full lowercase hex ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Revisions {
    pub base: String,
    pub head: String,
    /// The left side of the diff: the merge base of `base` and `head`.
    pub merge_base: String,
}

/// Where the rules came from (ADR 0010).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rules {
    /// True if the caller named the rules commit, false if it defaulted to `base`.
    pub explicit: bool,
    /// The rule-source commit ids. In M0b exactly one.
    pub oids: Vec<String>,
}

/// The config file in the rules commit. M0b records its blob id and does not
/// parse it (M1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Config {
    /// `"base"` if the rules commit has the file, else `"builtin"`.
    pub source: String,
    pub path: String,
    pub oid: Option<String>,
}

/// One changed file. Paths are `escape_text` of the raw bytes, so the JSON is
/// valid text whatever the name holds. The `_bytes_hex` fields carry the exact
/// bytes (lowercase hex), for tools that must open the file or compare raw
/// names: the escaped form is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelFile {
    /// `added`, `deleted`, `modified`, `renamed`, `copied` or `type_change`.
    pub status: String,
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub old_path_bytes_hex: Option<String>,
    pub new_path_bytes_hex: Option<String>,
    /// Git file modes in octal, such as `"100644"`.
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
    /// 100 for an exact rename, the whole-number similarity for a fuzzy one,
    /// absent for every other status.
    pub similarity_percent: Option<u32>,
}

/// One hunk. Line numbers are 0-based offsets and counts. A hunk with no lines
/// is all zeros (a pure rename, a mode change, a file that is not analyzed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelHunk {
    pub id: String,
    pub fingerprint: String,
    /// Index into `files`.
    pub file: usize,
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub change_kind: String,
    pub content_kind: String,
}

/// Why a file is not fully analyzed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Binary,
    Submodule,
    Symlink,
    TooLarge,
    LfsPointer,
    NonUtf8,
    RenameLimitExceeded,
    HunkCapExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotAnalyzed {
    /// `escape_text` of the path.
    pub path: String,
    pub reason: Reason,
}

/// The review model: a pure function of the two commits, the rules commit and
/// the analyzer version (ADR 0012).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Model {
    pub schema_version: u32,
    pub analyzer_version: String,
    pub revisions: Revisions,
    pub rules: Rules,
    pub config: Config,
    /// Sorted by path bytes.
    pub files: Vec<ModelFile>,
    /// Sorted by (file, old_start). Every file has at least one.
    pub hunks: Vec<ModelHunk>,
    pub not_analyzed: Vec<NotAnalyzed>,
}

impl Model {
    /// Pretty JSON with a trailing newline.
    pub fn to_json(&self) -> String {
        String::new()
    }
}

/// Builds the model of `base..head` (stub).
pub fn build_model(
    _repo_path: &Path,
    _base: &str,
    _head: &str,
    _rules: Option<&str>,
    _opts: &Options,
) -> Result<Model, Error> {
    Err(Error::Git("not implemented".into()))
}

/// The built-in config, as far as it exists in M0b: a version constant. Config
/// is not parsed until M1, and this changes when the built-in rules do.
const BUILTIN_CONFIG: &[u8] = b"builtin-0";

/// The analyzer version stamp (ADR 0012): the hash of the lockfile, the
/// toolchain file, the serialized options, the built-in config and the hash of
/// this crate's sources (computed by `build.rs`). Any change to one of them
/// gives a new version. Over-invalidating is the safe direction.
pub fn analyzer_version(opts: &Options) -> String {
    // Plain numbers: serializing cannot fail.
    let options = serde_json::to_vec(opts).expect("options serialize as JSON");
    version_of(
        include_bytes!("../../../Cargo.lock"),
        include_bytes!("../../../rust-toolchain.toml"),
        &options,
        BUILTIN_CONFIG,
        env!("REVIEW_CORE_SRC_HASH").as_bytes(),
    )
}

/// The hash over the five inputs. Each is framed by its length (8 bytes, little
/// endian), so a byte moved from one input to the next changes the result (R21).
pub(crate) fn version_of(
    lock: &[u8],
    toolchain: &[u8],
    options_json: &[u8],
    builtin_config: &[u8],
    source_hash: &[u8],
) -> String {
    let mut sha = Sha256::new();
    for input in [lock, toolchain, options_json, builtin_config, source_hash] {
        sha.update((input.len() as u64).to_le_bytes());
        sha.update(input);
    }
    sha.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::version_of;

    fn base() -> [&'static [u8]; 5] {
        [b"lock", b"toolchain", b"{}", b"builtin-0", b"src"]
    }

    fn with(i: usize, bytes: &'static [u8]) -> String {
        let mut inputs = base();
        inputs[i] = bytes;
        version_of(inputs[0], inputs[1], inputs[2], inputs[3], inputs[4])
    }

    #[test]
    fn every_input_changes_the_version() {
        let same = with(0, b"lock");
        for i in 0..5 {
            assert_ne!(with(i, b"changed"), same, "input {i} does not count");
        }
    }

    #[test]
    fn a_byte_moved_between_inputs_changes_the_version() {
        let a = version_of(b"ab", b"c", b"{}", b"builtin-0", b"src");
        let b = version_of(b"a", b"bc", b"{}", b"builtin-0", b"src");
        assert_ne!(a, b);
    }
}
