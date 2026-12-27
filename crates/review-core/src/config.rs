//! The rules config and the tiers (ADR 0005, ADR 0020).

use std::sync::OnceLock;

use gix::bstr::ByteSlice;
use gix_glob::{Pattern, pattern::Case, wildmatch};
use serde::{Deserialize, Serialize};

/// The built-in rules file. `build.rs` hashes `src/`, and the analyzer version
/// names this text as an input as well (ADR 0012).
pub(crate) const BUILTIN_TOML: &str = include_str!("builtin.toml");

/// Most globs one config may hold, over `tiers`, `generated` and the `governs`
/// paths and docs together (ADR 0020). Past it the config is `too_many_globs`.
pub const MAX_CONFIG_GLOBS: usize = 2048;
/// Longest glob, or `governs` doc, in bytes. Past it the config is `invalid_glob`.
pub const MAX_GLOB_BYTES: usize = 256;
/// Most wildcards in one glob: each `*`, `?` and `[` counts, so `**` is two.
/// Past it the config is `invalid_glob`.
pub const MAX_GLOB_WILDCARDS: usize = 8;

/// The `config.error` code for a spent glob work budget (R44).
pub const GLOB_WORK_EXCEEDED: &str = "glob_work_exceeded";

/// How much attention a path needs: `T0` the most, `T3` the least (R40).
/// `T0 < T1 < T2 < T3`, so the smaller value is the higher tier.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    T0,
    T1,
    T2,
    T3,
}

#[cfg(test)]
impl Tier {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Tier] = &[Tier::T0, Tier::T1, Tier::T2, Tier::T3];
}

/// Why a config at a rules commit is not applied (R42).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Parse,
    UnknownVersion,
    UnknownKey,
    InvalidGlob,
    NegatedGlob,
    TooManyGlobs,
}

impl ConfigError {
    /// The stable code, as it appears in `config.error`.
    pub fn code(self) -> &'static str {
        match self {
            ConfigError::Parse => "parse_error",
            ConfigError::UnknownVersion => "unknown_version",
            ConfigError::UnknownKey => "unknown_key",
            ConfigError::InvalidGlob => "invalid_glob",
            ConfigError::NegatedGlob => "negated_glob",
            ConfigError::TooManyGlobs => "too_many_globs",
        }
    }
}

/// The glob work spent so far in one model, against its budget (R44).
///
/// It only counts; `RuleSet::tier_of_metered` does the charging.
#[derive(Debug, Clone)]
pub struct WorkMeter {
    budget: u64,
    used: u64,
    spent: bool,
}

impl WorkMeter {
    /// A meter with `budget` units to spend.
    pub fn new(budget: u64) -> WorkMeter {
        WorkMeter {
            budget,
            used: 0,
            spent: false,
        }
    }

    /// True once a charge would have passed the budget.
    pub fn spent(&self) -> bool {
        self.spent
    }

    /// Units charged so far.
    pub fn used(&self) -> u64 {
        self.used
    }

    /// The budget this meter was made with.
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// Spends `units`. False, and the meter is marked spent, if the meter is
    /// spent already or the charge would pass the budget; a refused charge is
    /// not counted. A charge that brings the total to exactly the budget
    /// passes, and so does a charge of zero while the meter has room. The sum
    /// is checked, not wrapped (R44).
    pub(crate) fn charge(&mut self, units: u64) -> bool {
        if self.spent {
            return false;
        }
        match self.used.checked_add(units) {
            Some(total) if total <= self.budget => {
                self.used = total;
                true
            }
            _ => {
                self.spent = true;
                false
            }
        }
    }
}

/// Where a tier glob came from. A built-in glob is a floor (R40).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Builtin,
    Config,
}

#[derive(Debug, Clone)]
struct Rule {
    glob: Pattern,
    tier: Tier,
    origin: Origin,
    /// Match with ASCII case folded. Set for the built-in `t0` globs only
    /// (R40): macOS and Windows checkouts are case-insensitive, so `agents.md`
    /// is `AGENTS.md` there, and a head could add the governance file under
    /// another spelling. A config glob and the built-in lockfile names keep
    /// the case they were written in.
    fold: bool,
    /// The wildcards in the glob plus one: its share of the work units per
    /// byte of path (R44).
    factor: u64,
    /// The glob as written, to leave a repeat out of the union (F7).
    text: String,
}

/// The tier globs, the generated globs and the governs entries in force.
#[derive(Debug, Clone)]
pub struct RuleSet {
    rules: Vec<Rule>,
    /// The sum of `factor` over `rules`, and over the `fold` rules alone. Kept
    /// with the list (`parse`, `union_t0`), so a charge does not walk it (R44).
    glob_factor: u64,
    fold_factor: u64,
    generated: Vec<Pattern>,
    governs: Vec<(String, Vec<String>)>,
    /// The compiled `paths` of each `governs` entry, in the order of `governs`.
    governs_globs: Vec<Vec<Pattern>>,
    /// The wildcards of every `governs` path plus one each: the factor of the
    /// work units charged for the `[[governs]]` globs of one path (R44, R72).
    governs_factor: u64,
    /// The work factor of the content kind rules of the config: the wildcards
    /// of each `generated` glob plus one, and one for each `[[governs]]` doc
    /// (R44, ADR 0021).
    kind_factor: u64,
}

/// The file as written. Unknown keys are refused at every level.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(rename = "version")]
    _version: i64,
    #[serde(default)]
    tiers: RawTiers,
    #[serde(default)]
    generated: Vec<String>,
    #[serde(default)]
    governs: Vec<RawGoverns>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTiers {
    #[serde(default)]
    t0: Vec<String>,
    #[serde(default)]
    t1: Vec<String>,
    #[serde(default)]
    t2: Vec<String>,
    #[serde(default)]
    t3: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGoverns {
    doc: String,
    paths: Vec<String>,
}

impl RuleSet {
    /// The built-in rules (ADR 0005). Parsed once from `builtin.toml`.
    pub fn builtin() -> &'static RuleSet {
        static BUILTIN: OnceLock<RuleSet> = OnceLock::new();
        BUILTIN.get_or_init(|| {
            // The text is compiled in, not repository data. A test parses it
            // (`builtin_parses`), so this cannot fire in a released build.
            read(BUILTIN_TOML.as_bytes(), Origin::Builtin).expect("builtin.toml is a valid config")
        })
    }

    /// Parse one config file and add it to the built-in rules (ADR 0020). The
    /// result is the full rule set of that config: the built-ins, which a
    /// config cannot lower, plus its own globs. An error means the config is
    /// not usable and the caller applies `RuleSet::builtin()` instead (R42).
    ///
    /// The checks run in this order: TOML syntax (`parse_error`), `version`
    /// (`unknown_version`, or `parse_error` if missing or not an integer), the
    /// key names (`unknown_key`) and types, the glob count (`too_many_globs`),
    /// then each glob (`negated_glob`, `invalid_glob`). The counts and lengths
    /// are checked before any glob is compiled.
    pub fn parse(bytes: &[u8]) -> Result<RuleSet, ConfigError> {
        let own = read(bytes, Origin::Config)?;
        let mut set = RuleSet::builtin().clone();
        set.glob_factor = set.glob_factor.saturating_add(own.glob_factor);
        set.fold_factor = set.fold_factor.saturating_add(own.fold_factor);
        set.rules.extend(own.rules);
        set.generated = own.generated;
        set.governs = own.governs;
        set.governs_globs = own.governs_globs;
        set.governs_factor = own.governs_factor;
        set.kind_factor = own.kind_factor;
        Ok(set)
    }

    /// The tier of a repo-relative path (R40): the highest tier any glob gives
    /// it, `T2` if none matches. A built-in match is a floor: a config glob can
    /// raise the path and can lower it only if no built-in glob matches.
    pub fn tier_of(&self, path: &[u8]) -> Tier {
        let path = trim_leading_slashes(path);
        // A filesystem may name an ASCII file with other characters (F1): the
        // built-in `t0` floor is matched against that spelling as well.
        let mapped = ascii_fold_map(path);
        let mut builtin: Option<Tier> = None;
        let mut config: Option<Tier> = None;
        for rule in &self.rules {
            let hit = matches(&rule.glob, path, rule.fold)
                || (rule.fold
                    && mapped
                        .as_deref()
                        .is_some_and(|m| matches(&rule.glob, m, true)));
            if !hit {
                continue;
            }
            let slot = match rule.origin {
                Origin::Builtin => &mut builtin,
                Origin::Config => &mut config,
            };
            *slot = Some(slot.map_or(rule.tier, |t| t.min(rule.tier)));
        }
        match (builtin, config) {
            // The floor: the config's tier cannot be lower than the built-in
            // one, because `min` is the higher tier. Taking `config` here would
            // let a config lower `AGENTS.md`, and a change to the config would
            // then remove governance from the top tier (I4).
            (Some(b), Some(c)) => b.min(c),
            (Some(b), None) => b,
            (None, Some(c)) => c,
            (None, None) => Tier::T2,
        }
    }

    /// The units of work `tier_of_metered` charges for one path of `path_len`
    /// bytes (R44): for each tier glob of the rule set, the number of wildcards
    /// in the glob plus one, times `path_len + 1`. Every glob is evaluated for
    /// each path, so a literal glob is not free. Saturating, so no length can
    /// overflow it.
    pub fn work_units(&self, path_len: usize) -> u64 {
        self.glob_factor
            .saturating_mul((path_len as u64).saturating_add(1))
    }

    /// The units charged for the generated globs and the `[[governs]]` docs of
    /// the config, against the path that names a file's content kind (R44,
    /// ADR 0021): the wildcards of each glob plus one, and one for each doc,
    /// times `path_len + 1`. Saturating. Zero for a rule set with none.
    pub fn generated_units(&self, path_len: usize) -> u64 {
        self.kind_factor
            .saturating_mul((path_len as u64).saturating_add(1))
    }

    /// The units charged for the `paths` globs of the `[[governs]]` entries
    /// against the path that names a file (R44, R72): the wildcards of each glob
    /// plus one, times `path_len + 1`, saturating. Zero for a rule set with none.
    pub fn governs_units(&self, path_len: usize) -> u64 {
        self.governs_factor
            .saturating_mul((path_len as u64).saturating_add(1))
    }

    /// Whether a glob of `[[governs]]` entry `entry` (an index of `governs()`)
    /// matches `path`. The match is case-sensitive, like a `generated` glob.
    pub(crate) fn governs_matches(&self, entry: usize, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.governs_globs
            .get(entry)
            .is_some_and(|globs| globs.iter().any(|glob| matches(glob, path, false)))
    }

    /// The units `tier_of_metered` charges for `path`: `work_units` for the
    /// path as it is, plus, if the path has a character that folds to ASCII,
    /// the folded built-in `t0` globs once more for the mapped path (R40, R44).
    /// Saturating.
    pub fn path_units(&self, path: &[u8]) -> u64 {
        let path = trim_leading_slashes(path);
        let units = self.work_units(path.len());
        let Some(mapped) = ascii_fold_map(path) else {
            return units;
        };
        units.saturating_add(
            self.fold_factor
                .saturating_mul((mapped.len() as u64).saturating_add(1)),
        )
    }

    /// `tier_of`, charged to `meter` (R44). If the charge for this path would
    /// pass the meter's budget, or the meter is spent already, the path gets
    /// `T0` (attention is only added, P4), the meter is marked spent and the
    /// refused charge is not counted. A charge that brings the total to exactly
    /// the budget passes. The charge (`path_units`) is made before any glob runs.
    pub fn tier_of_metered(&self, path: &[u8], meter: &mut WorkMeter) -> Tier {
        if meter.charge(self.path_units(path)) {
            self.tier_of(path)
        } else {
            Tier::T0
        }
    }

    /// Whether a `generated` glob of the config matches. Only the rules commit's
    /// config can say so (ADR 0011).
    pub fn is_generated(&self, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.generated.iter().any(|glob| matches(glob, path, false))
    }

    /// Whether `path` is the `doc` of a `[[governs]]` entry of the config: the
    /// same bytes, case-sensitive (ADR 0021).
    pub(crate) fn is_governs_doc(&self, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.governs.iter().any(|(doc, _)| doc.as_bytes() == path)
    }

    /// The `[[governs]]` entries as (doc, paths).
    pub fn governs(&self) -> &[(String, Vec<String>)] {
        &self.governs
    }

    /// Add the `t0` globs of another config, and nothing else (R41): union only
    /// adds attention (ADR 0010). A glob that is here already as a config `t0`
    /// glob, with the same text, is not added again: a merge base with the same
    /// config as `base` is the usual case, and each copy would be charged to the
    /// meter for every path (F7). The built-ins `other` carries are not added,
    /// either: they are here already.
    pub fn union_t0(&mut self, other: &RuleSet) {
        for rule in &other.rules {
            if rule.origin != Origin::Config || rule.tier != Tier::T0 {
                continue;
            }
            let repeat = self
                .rules
                .iter()
                .any(|r| r.origin == Origin::Config && r.tier == Tier::T0 && r.text == rule.text);
            if repeat {
                continue;
            }
            self.glob_factor = self.glob_factor.saturating_add(rule.factor);
            self.rules.push(rule.clone());
        }
    }
}

/// The code points above U+007F whose full Unicode case fold, or whose simple
/// uppercase, is plain ASCII, with that ASCII (F1). Sorted by code point. It is
/// the union of two lists, derived with
///
/// ```text
/// python3 -c "print([(hex(c), chr(c).casefold()) for c in range(0x80, 0x110000)
///   if chr(c).casefold().isascii() and chr(c).casefold().isalnum()])"
/// python3 -c "print([(hex(c), chr(c).upper()) for c in range(0x80, 0x110000)
///   if chr(c).upper().isascii() and chr(c).upper().isalpha()])"
/// ```
///
/// The first gives U+00DF and U+1E9E (`ss`), U+017F (`s`), U+212A (`k`) and
/// U+FB00 to U+FB06 (`ff`, `fi`, `fl`, `ffi`, `ffl`, `st`, `st`). The second adds
/// only U+0131 (dotless i, `i`) to those. On the APFS volume of the development
/// machine U+0131 does not name the ASCII file, so it is over-mapping that is
/// kept as safe: it can only add attention, never hide it (P4). Every other
/// entry was observed to collide with its ASCII name (a file created under both
/// names was one file). U+0130 folds to `i` and a
/// combining dot, which is not ASCII, so it is not here. Of the characters here
/// only U+212A has a canonical decomposition (to `K`, which the ASCII fold
/// already matches), so a path in NFD needs nothing more.
const FOLDS_TO_ASCII: [(char, &str); 12] = [
    ('\u{DF}', "ss"),
    ('\u{131}', "i"),
    ('\u{17F}', "s"),
    ('\u{1E9E}', "ss"),
    ('\u{212A}', "k"),
    ('\u{FB00}', "ff"),
    ('\u{FB01}', "fi"),
    ('\u{FB02}', "fl"),
    ('\u{FB03}', "ffi"),
    ('\u{FB04}', "ffl"),
    ('\u{FB05}', "st"),
    ('\u{FB06}', "st"),
];

#[cfg(test)]
thread_local! {
    /// The bytes that `ascii_fold_map` has scanned character by character, on this
    /// thread (a path that is ASCII is not scanned): a test says that a function
    /// does not fold a long path (G1).
    pub(crate) static FOLDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The path with every code point of `FOLDS_TO_ASCII` replaced by its ASCII, or
/// `None` if the path has none (R40). On APFS and NTFS those characters name the
/// ASCII file (`\u{17F}ECURITY.md` is `SECURITY.md`), so the built-in `t0` floor is
/// matched against this path as well. Bytes that are not UTF-8 are kept.
pub(crate) fn ascii_fold_map(path: &[u8]) -> Option<Vec<u8>> {
    // Every mapped character is above U+007F, so an ASCII path has none.
    if path.is_ascii() {
        return None;
    }
    #[cfg(test)]
    FOLDED.with(|c| c.set(c.get() + path.len()));
    let mut out = Vec::with_capacity(path.len());
    let mut changed = false;
    for (start, end, c) in path.char_indices() {
        match FOLDS_TO_ASCII.binary_search_by_key(&c, |&(from, _)| from) {
            // `U+FFFD` stands for invalid bytes, and is not in the table.
            Ok(i) => {
                out.extend_from_slice(FOLDS_TO_ASCII[i].1.as_bytes());
                changed = true;
            }
            Err(_) => out.extend_from_slice(&path[start..end]),
        }
    }
    changed.then_some(out)
}

pub(crate) fn trim_leading_slashes(path: &[u8]) -> &[u8] {
    let start = path.iter().take_while(|&&b| b == b'/').count();
    &path[start..]
}

/// Whether `glob` matches the repo-relative `path` (a file). `*` and `?` do
/// not cross `/`. `fold` ignores ASCII case.
pub(crate) fn matches(glob: &Pattern, path: &[u8], fold: bool) -> bool {
    glob.matches_repo_relative_path(
        path.as_bstr(),
        path.rfind_byte(b'/').map(|i| i + 1),
        Some(false),
        if fold { Case::Fold } else { Case::Sensitive },
        wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
}

/// Read one config file into its own rules (no built-ins), with every check of
/// R39 to R42. `origin` is `Builtin` for `builtin.toml` and `Config` for a
/// repository's file.
fn read(bytes: &[u8], origin: Origin) -> Result<RuleSet, ConfigError> {
    // Syntax first. A table is read so that `version` can be checked before the
    // keys: a file from a newer format is `unknown_version`, not a list of
    // unknown keys.
    let table: toml::Table = toml::from_slice(bytes).map_err(|_| ConfigError::Parse)?;
    match table.get("version") {
        Some(toml::Value::Integer(1)) => {}
        Some(toml::Value::Integer(_)) => return Err(ConfigError::UnknownVersion),
        _ => return Err(ConfigError::Parse),
    }
    let raw: RawConfig = table.try_into().map_err(|e: toml::de::Error| {
        // serde words the refusal of a field "unknown field `x`, expected ...".
        // A test pins the wording for the pinned toml version.
        if e.message().starts_with("unknown field") {
            ConfigError::UnknownKey
        } else {
            ConfigError::Parse
        }
    })?;

    // Count before compiling anything.
    let count = raw.tiers.t0.len()
        + raw.tiers.t1.len()
        + raw.tiers.t2.len()
        + raw.tiers.t3.len()
        + raw.generated.len()
        + raw.governs.iter().map(|g| 1 + g.paths.len()).sum::<usize>();
    if count > MAX_CONFIG_GLOBS {
        return Err(ConfigError::TooManyGlobs);
    }

    let mut rules = Vec::with_capacity(count);
    for (tier, globs) in [
        (Tier::T0, &raw.tiers.t0),
        (Tier::T1, &raw.tiers.t1),
        (Tier::T2, &raw.tiers.t2),
        (Tier::T3, &raw.tiers.t3),
    ] {
        for text in globs {
            // Only the built-in `t0` globs fold case (R40).
            let fold = origin == Origin::Builtin && tier == Tier::T0;
            rules.push(Rule {
                glob: compile(text)?,
                tier,
                origin,
                fold,
                factor: factor(text),
                text: text.clone(),
            });
        }
    }
    let generated = raw
        .generated
        .iter()
        .map(|t| compile(t))
        .collect::<Result<_, _>>()?;
    let raw_generated_factor = raw
        .generated
        .iter()
        .fold(0u64, |sum, t| sum.saturating_add(factor(t)));
    let mut governs = Vec::with_capacity(raw.governs.len());
    let mut governs_globs = Vec::with_capacity(raw.governs.len());
    let mut governs_factor = 0u64;
    for entry in raw.governs {
        // The doc is a repo-relative path: not absolute, no `..` (M1.5 reads it).
        if entry.doc.is_empty()
            || entry.doc.len() > MAX_GLOB_BYTES
            || entry.doc.starts_with('/')
            || has_dotdot_component(&entry.doc)
        {
            return Err(ConfigError::InvalidGlob);
        }
        let mut compiled = Vec::with_capacity(entry.paths.len());
        for path in &entry.paths {
            if has_dotdot_component(path) {
                return Err(ConfigError::InvalidGlob);
            }
            compiled.push(compile(path)?);
            governs_factor = governs_factor.saturating_add(factor(path));
        }
        governs_globs.push(compiled);
        governs.push((entry.doc, entry.paths));
    }
    let glob_factor = rules
        .iter()
        .fold(0u64, |sum, r| sum.saturating_add(r.factor));
    let fold_factor = rules
        .iter()
        .filter(|r| r.fold)
        .fold(0u64, |sum, r| sum.saturating_add(r.factor));
    let kind_factor = raw_generated_factor.saturating_add(governs.len() as u64);
    Ok(RuleSet {
        rules,
        glob_factor,
        fold_factor,
        generated,
        governs,
        governs_globs,
        governs_factor,
        kind_factor,
    })
}

/// True if a `/`-separated path has a component that is exactly `..`.
fn has_dotdot_component(path: &str) -> bool {
    path.split('/').any(|c| c == "..")
}

/// The work factor of a glob: its wildcards plus one (R44).
pub(crate) fn factor(text: &str) -> u64 {
    count_wildcards(text) as u64 + 1
}

fn count_wildcards(text: &str) -> usize {
    text.bytes()
        .filter(|b| matches!(b, b'*' | b'?' | b'['))
        .count()
}

/// Check one glob against the bounds and the dialect, then compile it.
pub(crate) fn compile(text: &str) -> Result<Pattern, ConfigError> {
    if text.starts_with('!') {
        return Err(ConfigError::NegatedGlob);
    }
    let wildcards = text
        .bytes()
        .filter(|b| matches!(b, b'*' | b'?' | b'['))
        .count();
    // A trailing slash names a directory, and a file path never is one.
    if text.len() > MAX_GLOB_BYTES || wildcards > MAX_GLOB_WILDCARDS || text.ends_with('/') {
        return Err(ConfigError::InvalidGlob);
    }
    // `None` for an empty or blank glob. No leading `!` reaches here, so the
    // text is kept exactly.
    Pattern::from_bytes_without_negation(text.as_bytes()).ok_or(ConfigError::InvalidGlob)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An independent copy of the table above: the code points above U+007F
    /// whose full case fold, or whose simple uppercase, is plain ASCII. It is
    /// written out here so that a wrong entry in the const shows.
    const FOLDS_TO_ASCII: [(char, &str); 12] = [
        ('\u{DF}', "ss"),
        ('\u{131}', "i"),
        ('\u{17F}', "s"),
        ('\u{1E9E}', "ss"),
        ('\u{212A}', "k"),
        ('\u{FB00}', "ff"),
        ('\u{FB01}', "fi"),
        ('\u{FB02}', "fl"),
        ('\u{FB03}', "ffi"),
        ('\u{FB04}', "ffl"),
        ('\u{FB05}', "st"),
        ('\u{FB06}', "st"),
    ];

    /// The cached factor sums are the sums of the rules' factors, after a parse
    /// and after a union (F9).
    #[test]
    fn the_cached_factors_are_the_sums() {
        fn check(set: &RuleSet) {
            let all: u64 = set.rules.iter().map(|r| r.factor).sum();
            let folded: u64 = set.rules.iter().filter(|r| r.fold).map(|r| r.factor).sum();
            assert_eq!((set.glob_factor, set.fold_factor), (all, folded));
        }
        let builtin = RuleSet::builtin();
        check(builtin);
        assert!(builtin.fold_factor > 0 && builtin.fold_factor < builtin.glob_factor);
        let mut set =
            RuleSet::parse(b"version = 1\n[tiers]\nt0 = ['a/**']\nt1 = ['b?']\n").expect("parses");
        check(&set);
        set.union_t0(
            &RuleSet::parse(b"version = 1\n[tiers]\nt0 = ['c*', 'a/**']\n").expect("parses"),
        );
        check(&set);
    }

    #[test]
    fn every_code_point_that_folds_to_ascii_is_mapped() {
        for (c, ascii) in FOLDS_TO_ASCII {
            let path = format!("a/{c}.md");
            let mapped = ascii_fold_map(path.as_bytes()).unwrap_or_else(|| panic!("{c:?}"));
            assert_eq!(mapped, format!("a/{ascii}.md").into_bytes(), "{c:?}");
        }
        // A path with none of them, or with other non-ASCII text, is not mapped.
        for path in ["a/b.md", "a/\u{e9}.md", "a/\u{130}.md", "\u{3b1}\u{3b2}"] {
            assert_eq!(ascii_fold_map(path.as_bytes()), None, "{path}");
        }
        // Bytes that are not UTF-8 are kept as they are around a mapped character.
        let mut raw = b"\xff/".to_vec();
        raw.extend("\u{17F}".as_bytes());
        raw.extend(b"\x80");
        assert_eq!(ascii_fold_map(&raw), Some(b"\xff/s\x80".to_vec()));
        // The table is sorted by code point.
        assert!(FOLDS_TO_ASCII.windows(2).all(|w| w[0].0 < w[1].0));
    }

    /// The running total is checked, not wrapped: a meter close to `u64::MAX`
    /// trips on a charge that would wrap it back under the budget (R44).
    #[test]
    fn the_meter_total_does_not_wrap() {
        let rules = RuleSet::builtin();
        let charge = rules.work_units(10);
        assert!(charge > 1);
        let mut meter = WorkMeter::new(u64::MAX);
        meter.used = u64::MAX - (charge - 1);
        assert_eq!(rules.tier_of_metered(b"0123456789", &mut meter), Tier::T0);
        assert!(meter.spent());
        assert_eq!(
            meter.used,
            u64::MAX - (charge - 1),
            "a refused charge is not counted"
        );
        // One unit of room less than the charge is the exact boundary: it fits.
        let mut meter = WorkMeter::new(u64::MAX);
        meter.used = u64::MAX - charge;
        assert_eq!(rules.tier_of_metered(b"0123456789", &mut meter), Tier::T2);
        assert!(!meter.spent());
        assert_eq!(meter.used, u64::MAX);
    }
}
