//! Tier and flags of each file, shared by the engine and the verifier (R40,
//! R43, R44, ADR 0017).
//!
//! One function classifies a whole model from its file paths, in file order,
//! and both `build_model` and the verifier call it. So the recompute agrees by
//! construction, and the verifier can check the tiers and flags of a model
//! against its own paths without trusting any field of the model that the
//! classification would produce.

use serde::Serialize;

use super::Config;
use super::content::{ContentKind, builtin_kind, content_kind};
use super::flags::HeadAttrs;
use crate::config::ascii_fold_map;
use crate::{GLOB_WORK_EXCEEDED, RuleSet, Tier, WorkMeter};

/// An attention flag. A flag only adds attention (P4): it changes no tier, no
/// content kind and no visibility except that it is shown.
///
/// The variants are declared in the order of their JSON names, so the derived
/// `Ord` is the name order and `flags` sorted by `Ord` is sorted by name.
/// `flag_declaration_order_is_name_order` pins that. M1.1 emits `ConfigError`
/// and `RulesChanged`; M1.2 adds the other five.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, schemars::JsonSchema,
)]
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

#[cfg(test)]
impl Flag {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Flag] = &[
        Flag::Bidi,
        Flag::ClaimsGenerated,
        Flag::ConfigError,
        Flag::Control,
        Flag::LockfileNewSource,
        Flag::RulesChanged,
        Flag::ZeroWidth,
    ];
}

/// What classification says about one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileClass {
    pub tier: Tier,
    pub rules_changed: bool,
    pub content_kind: ContentKind,
    /// The head `.gitattributes` claims the new path is generated (R49).
    pub claims_generated: bool,
    /// The glob meter had room for this file, `[[governs]]` globs included, so
    /// they may be matched against its path (R44, R72). False for the file that
    /// spent the meter and for every later one.
    pub globs_ok: bool,
}

/// The result for a whole model.
pub(crate) struct Classified {
    pub files: Vec<FileClass>,
    /// True if the glob work budget was spent (R44).
    pub work_exceeded: bool,
}

/// True for `.review-tool` and anything below it, with ASCII case folded (a
/// case-insensitive checkout reads `.REVIEW-TOOL/config.toml` as the config) and
/// with the characters that fold to ASCII mapped (none of them is in the name
/// today, so the map changes nothing now).
/// Leading slashes are ignored, as the matcher ignores them.
pub(crate) fn is_rules_path(path: &[u8]) -> bool {
    let start = path.iter().take_while(|&&b| b == b'/').count();
    let path = &path[start..];
    // The spelling a filesystem may fold to ASCII is tried too (F1).
    is_rules_dir(path) || ascii_fold_map(path).is_some_and(|m| is_rules_dir(&m))
}

fn is_rules_dir(path: &[u8]) -> bool {
    const DIR: &[u8] = b".review-tool";
    path.len() >= DIR.len()
        && path[..DIR.len()].eq_ignore_ascii_case(DIR)
        && matches!(path.get(DIR.len()), None | Some(b'/'))
}

/// The content kind of a file with an old and a new path (R46, R51). The new
/// path names it (the old one only for a deleted file), except that a rename is
/// `governance` if either path is: moving `AGENTS.md` to `notes/old.md` must not
/// file the change under `prose`. `kind` is the function for one path.
fn file_kind(
    old: Option<&[u8]>,
    new: Option<&[u8]>,
    kind: impl Fn(&[u8]) -> ContentKind,
) -> ContentKind {
    let by_new = kind(new.or(old).unwrap_or_default());
    match (old, new) {
        (Some(o), Some(n)) if o != n && by_new != ContentKind::Governance => {
            if kind(o) == ContentKind::Governance {
                ContentKind::Governance
            } else {
                by_new
            }
        }
        _ => by_new,
    }
}

/// Tier and `rules_changed` of one file, with the old and new path (R40, R43).
///
/// A file with a path under `.review-tool/` is `t0` and `rules_changed`, and its
/// globs are not evaluated (no charge). Otherwise the tier is the higher of the
/// tiers of the old and the new path, each charged to `meter`; equal paths are
/// charged once. If the meter is spent, the file is `t0`.
fn classify_file(
    rules: &RuleSet,
    attrs: &HeadAttrs,
    meter: &mut WorkMeter,
    old: Option<&[u8]>,
    new: Option<&[u8]>,
) -> FileClass {
    let paths = match (old, new) {
        (Some(o), Some(n)) if o == n => [Some(o), None],
        other => [other.0, other.1],
    };
    // The new path names the file's content kind, the old one only if it is
    // deleted (R46), and a rename is governance if either path is (R51).
    let kind_path = new.or(old).unwrap_or_default();
    // The file is `t0` and every later file is too, with the content kind of
    // the built-in rules alone (R44, ADR 0021).
    let spent = |rules_changed| FileClass {
        tier: Tier::T0,
        rules_changed,
        content_kind: file_kind(old, new, builtin_kind),
        claims_generated: false,
        globs_ok: false,
    };
    let rules_changed = paths.into_iter().flatten().any(is_rules_path);
    let mut tier = Tier::T0;
    if !rules_changed {
        let mut best: Option<Tier> = None;
        for path in paths.into_iter().flatten() {
            let t = rules.tier_of_metered(path, meter);
            if meter.spent() {
                return spent(false);
            }
            // `min` is the higher tier: T0 < T3.
            best = Some(best.map_or(t, |u| u.min(t)));
        }
        tier = best.unwrap_or(Tier::T2);
    }
    // The generated globs and `[[governs]]` docs of the config, and the claims
    // of the head attributes, are charged for the path that names the kind,
    // after the tier globs (R44, ADR 0021). The old path of a rename is charged
    // for the kind too, once, when it differs (R51). A deleted file has no head
    // path, so no claims.
    let attrs_units = if new.is_some() {
        attrs.units(kind_path.len())
    } else {
        0
    };
    let old_kind_units = match (old, new) {
        (Some(o), Some(n)) if o != n => rules.generated_units(o.len()),
        _ => 0,
    };
    // The `paths` globs of the `[[governs]]` entries are matched against the
    // path that names the kind, so they are charged for it, once (R72).
    let units = rules
        .generated_units(kind_path.len())
        .saturating_add(rules.governs_units(kind_path.len()))
        .saturating_add(old_kind_units)
        .saturating_add(attrs_units);
    if !meter.charge(units) {
        return spent(rules_changed);
    }
    FileClass {
        tier,
        rules_changed,
        content_kind: file_kind(old, new, |p| content_kind(rules, p)),
        claims_generated: new.is_some_and(|p| attrs.claims(p)),
        globs_ok: true,
    }
}

/// Classifies every file of a model, in the order given (the model's file
/// order, which is by path bytes), against one meter of `budget` units (R44).
pub(crate) fn classify_files<'a>(
    rules: &RuleSet,
    attrs: &HeadAttrs,
    budget: u64,
    paths: impl Iterator<Item = (Option<&'a [u8]>, Option<&'a [u8]>)>,
) -> Classified {
    let mut meter = WorkMeter::new(budget);
    let files = paths
        .map(|(old, new)| classify_file(rules, attrs, &mut meter, old, new))
        .collect();
    Classified {
        files,
        work_exceeded: meter.spent(),
    }
}

/// Sets `config.error` to `glob_work_exceeded` if the budget was spent and no
/// error is set yet (the first one is kept). Returns whether every hunk
/// carries `config_error`: the config has an error or was too large to read.
pub(crate) fn finish_config(config: &mut Config, work_exceeded: bool) -> bool {
    if work_exceeded && config.error.is_none() {
        config.error = Some(GLOB_WORK_EXCEEDED.to_owned());
    }
    config.error.is_some() || config.reason.is_some()
}

/// The flags of every hunk of a file, sorted by name and without repeats.
pub(crate) fn hunk_flags(file: &FileClass, config_error: bool) -> Vec<Flag> {
    let mut flags = Vec::new();
    if config_error {
        flags.push(Flag::ConfigError);
    }
    if file.rules_changed {
        flags.push(Flag::RulesChanged);
    }
    if file.claims_generated {
        flags.push(Flag::ClaimsGenerated);
    }
    flags.sort();
    flags.dedup();
    flags
}

/// The flags of a file's hunk and the flags its lines and file content add,
/// sorted by name and without repeats.
pub(crate) fn with_content_flags(mut flags: Vec<Flag>, content: &[Flag]) -> Vec<Flag> {
    flags.extend_from_slice(content);
    flags.sort();
    flags.dedup();
    flags
}
