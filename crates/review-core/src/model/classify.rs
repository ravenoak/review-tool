//! Tier and flags of each file, shared by the engine and the verifier (R40,
//! R43, R44, ADR 0017).
//!
//! STUB (RED): every file is `t2` with no flags, and the work budget is never spent.

use serde::Serialize;

use super::Config;
use crate::{RuleSet, Tier};

/// An attention flag. A flag only adds attention (P4): it changes no tier, no
/// content kind and no visibility except that it is shown.
///
/// The variants are declared in the order of their JSON names, so the derived
/// `Ord` is the name order and `flags` sorted by `Ord` is sorted by name.
/// `flag_declaration_order_is_name_order` pins that. M1.1 emits `ConfigError`
/// and `RulesChanged`; the others arrive with M1.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Flag {
    Bidi,
    ClaimsGenerated,
    ConfigError,
    Control,
    LockfileNewSource,
    RulesChanged,
    ZeroWidth,
}

/// What classification says about one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileClass {
    pub tier: Tier,
    pub rules_changed: bool,
}

/// The result for a whole model.
pub(crate) struct Classified {
    pub files: Vec<FileClass>,
    /// True if the glob work budget was spent (R44).
    pub work_exceeded: bool,
}

/// STUB.
pub(crate) fn classify_files<'a>(
    _rules: &RuleSet,
    _budget: u64,
    paths: impl Iterator<Item = (Option<&'a [u8]>, Option<&'a [u8]>)>,
) -> Classified {
    Classified {
        files: paths
            .map(|_| FileClass {
                tier: Tier::T2,
                rules_changed: false,
            })
            .collect(),
        work_exceeded: false,
    }
}

/// STUB: sets nothing. Returns whether every hunk carries `config_error`.
pub(crate) fn finish_config(_config: &mut Config, _work_exceeded: bool) -> bool {
    false
}

/// STUB: no flags.
pub(crate) fn hunk_flags(_file: &FileClass, _config_error: bool) -> Vec<Flag> {
    Vec::new()
}
