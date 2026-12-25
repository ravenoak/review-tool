//! The rules config and the tiers (ADR 0005, ADR 0020). STUB: the types exist and
//! every answer fails closed until the next commit fills them in.

use serde::Serialize;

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

/// The tier globs, the generated globs and the governs entries in force.
#[derive(Debug)]
pub struct RuleSet;

static STUB: RuleSet = RuleSet;

impl RuleSet {
    /// The built-in rules (ADR 0005).
    pub fn builtin() -> &'static RuleSet {
        &STUB
    }

    /// Parse one config file. STUB: always an error.
    pub fn parse(_bytes: &[u8]) -> Result<RuleSet, ConfigError> {
        Err(ConfigError::Parse)
    }

    /// The tier of a repo-relative path. STUB: always `T2`.
    pub fn tier_of(&self, _path: &[u8]) -> Tier {
        Tier::T2
    }

    /// Whether a `generated` glob matches. STUB: never.
    pub fn is_generated(&self, _path: &[u8]) -> bool {
        false
    }

    /// The `[[governs]]` entries, as (doc, paths). STUB: none.
    pub fn governs(&self) -> &[(String, Vec<String>)] {
        &[]
    }

    /// Add the `t0` globs of another config only (R41). STUB: nothing.
    pub fn union_t0(&mut self, _other: &RuleSet) {}
}
