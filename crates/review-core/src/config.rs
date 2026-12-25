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
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    T0,
    T1,
    T2,
    T3,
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
}

/// The tier globs, the generated globs and the governs entries in force.
#[derive(Debug, Clone)]
pub struct RuleSet {
    rules: Vec<Rule>,
    generated: Vec<Pattern>,
    governs: Vec<(String, Vec<String>)>,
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
        set.rules.extend(own.rules);
        set.generated = own.generated;
        set.governs = own.governs;
        Ok(set)
    }

    /// The tier of a repo-relative path (R40): the highest tier any glob gives
    /// it, `T2` if none matches. A built-in match is a floor: a config glob can
    /// raise the path and can lower it only if no built-in glob matches.
    pub fn tier_of(&self, path: &[u8]) -> Tier {
        let path = trim_leading_slashes(path);
        let mut builtin: Option<Tier> = None;
        let mut config: Option<Tier> = None;
        for rule in &self.rules {
            if !matches(&rule.glob, path, rule.fold) {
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
        let factor = self
            .rules
            .iter()
            .fold(0u64, |sum, rule| sum.saturating_add(rule.factor));
        factor.saturating_mul((path_len as u64).saturating_add(1))
    }

    /// `tier_of`, charged to `meter` (R44). If the charge for this path would
    /// pass the meter's budget, or the meter is spent already, the path gets
    /// `T0` (attention is only added, P4), the meter is marked spent and the
    /// refused charge is not counted. A charge that brings the total to exactly
    /// the budget passes. The charge is made before any glob runs.
    pub fn tier_of_metered(&self, path: &[u8], meter: &mut WorkMeter) -> Tier {
        if meter.spent {
            return Tier::T0;
        }
        let charge = self.work_units(path.len());
        match meter.used.checked_add(charge) {
            Some(total) if total <= meter.budget => {
                meter.used = total;
                self.tier_of(path)
            }
            _ => {
                meter.spent = true;
                Tier::T0
            }
        }
    }

    /// Whether a `generated` glob of the config matches. Only the rules commit's
    /// config can say so (ADR 0011).
    pub fn is_generated(&self, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.generated.iter().any(|glob| matches(glob, path, false))
    }

    /// The `[[governs]]` entries as (doc, paths).
    pub fn governs(&self) -> &[(String, Vec<String>)] {
        &self.governs
    }

    /// Add the `t0` globs of another config, and nothing else (R41): union only
    /// adds attention (ADR 0010).
    pub fn union_t0(&mut self, other: &RuleSet) {
        let added = other
            .rules
            .iter()
            .filter(|rule| rule.origin == Origin::Config && rule.tier == Tier::T0)
            .cloned();
        self.rules.extend(added);
    }
}

fn trim_leading_slashes(path: &[u8]) -> &[u8] {
    let start = path.iter().take_while(|&&b| b == b'/').count();
    &path[start..]
}

/// Whether `glob` matches the repo-relative `path` (a file). `*` and `?` do
/// not cross `/`. `fold` ignores ASCII case.
fn matches(glob: &Pattern, path: &[u8], fold: bool) -> bool {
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
            });
        }
    }
    let generated = raw
        .generated
        .iter()
        .map(|t| compile(t))
        .collect::<Result<_, _>>()?;
    let mut governs = Vec::with_capacity(raw.governs.len());
    for entry in raw.governs {
        if entry.doc.is_empty() || entry.doc.len() > MAX_GLOB_BYTES {
            return Err(ConfigError::InvalidGlob);
        }
        for path in &entry.paths {
            compile(path)?;
        }
        governs.push((entry.doc, entry.paths));
    }
    Ok(RuleSet {
        rules,
        generated,
        governs,
    })
}

/// The work factor of a glob: its wildcards plus one (R44).
fn factor(text: &str) -> u64 {
    count_wildcards(text) as u64 + 1
}

fn count_wildcards(text: &str) -> usize {
    text.bytes()
        .filter(|b| matches!(b, b'*' | b'?' | b'['))
        .count()
}

/// Check one glob against the bounds and the dialect, then compile it.
fn compile(text: &str) -> Result<Pattern, ConfigError> {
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
