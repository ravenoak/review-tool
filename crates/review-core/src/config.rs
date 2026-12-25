//! The rules config and the tiers (ADR 0005, ADR 0020).

use std::sync::OnceLock;

use gix::bstr::ByteSlice;
use gix_glob::{Pattern, pattern::Case, wildmatch};
use serde::{Deserialize, Serialize};

/// The built-in rules file. `build.rs` hashes `src/`, and the analyzer version
/// names this text as an input as well (ADR 0012).
pub(crate) const BUILTIN_TOML: &str = include_str!("builtin.toml");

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
            load(BUILTIN_TOML.as_bytes(), Origin::Builtin).expect("builtin.toml is a valid config")
        })
    }

    /// Parse one config file. STUB: returns the built-in rules for any input.
    pub fn parse(_bytes: &[u8]) -> Result<RuleSet, ConfigError> {
        Ok(RuleSet::builtin().clone())
    }

    /// The tier of a repo-relative path (R40): the highest tier any glob gives
    /// it, `T2` if none matches. A built-in match is a floor: a config glob can
    /// raise the path and can lower it only if no built-in glob matches.
    pub fn tier_of(&self, path: &[u8]) -> Tier {
        let path = trim_leading_slashes(path);
        let mut builtin: Option<Tier> = None;
        let mut config: Option<Tier> = None;
        for rule in &self.rules {
            if !matches(&rule.glob, path) {
                continue;
            }
            let slot = match rule.origin {
                Origin::Builtin => &mut builtin,
                Origin::Config => &mut config,
            };
            *slot = Some(slot.map_or(rule.tier, |t| t.min(rule.tier)));
            if rule.tier == Tier::T0 {
                // Nothing is higher than the top tier.
                return Tier::T0;
            }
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

    /// Whether a `generated` glob of the config matches. Only the rules commit's
    /// config can say so (ADR 0011).
    pub fn is_generated(&self, path: &[u8]) -> bool {
        let path = trim_leading_slashes(path);
        self.generated.iter().any(|glob| matches(glob, path))
    }

    /// The `[[governs]]` entries as (doc, paths).
    pub fn governs(&self) -> &[(String, Vec<String>)] {
        &self.governs
    }

    /// Add the `t0` globs of another config, and nothing else (R41): union only
    /// adds attention (ADR 0010).
    pub fn union_t0(&mut self, _other: &RuleSet) {}
}

fn trim_leading_slashes(path: &[u8]) -> &[u8] {
    let start = path.iter().take_while(|&&b| b == b'/').count();
    &path[start..]
}

/// Whether `glob` matches the repo-relative `path` (a file), case-sensitively.
/// `*` and `?` do not cross `/`.
fn matches(glob: &Pattern, path: &[u8]) -> bool {
    glob.matches_repo_relative_path(
        path.as_bstr(),
        path.rfind_byte(b'/').map(|i| i + 1),
        Some(false),
        Case::Sensitive,
        wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
    )
}

/// Read a config file into rules, with no checks beyond the file shape.
/// The checks of R39 to R42 come with `parse`.
fn load(bytes: &[u8], origin: Origin) -> Result<RuleSet, ConfigError> {
    let raw: RawConfig = toml::from_slice(bytes).map_err(|_| ConfigError::Parse)?;
    let mut rules = Vec::new();
    for (tier, globs) in [
        (Tier::T0, &raw.tiers.t0),
        (Tier::T1, &raw.tiers.t1),
        (Tier::T2, &raw.tiers.t2),
        (Tier::T3, &raw.tiers.t3),
    ] {
        for text in globs {
            rules.push(Rule {
                glob: compile(text)?,
                tier,
                origin,
            });
        }
    }
    let generated = raw
        .generated
        .iter()
        .map(|t| compile(t))
        .collect::<Result<_, _>>()?;
    let governs = raw.governs.into_iter().map(|g| (g.doc, g.paths)).collect();
    Ok(RuleSet {
        rules,
        generated,
        governs,
    })
}

fn compile(text: &str) -> Result<Pattern, ConfigError> {
    Pattern::from_bytes_without_negation(text.as_bytes()).ok_or(ConfigError::InvalidGlob)
}
