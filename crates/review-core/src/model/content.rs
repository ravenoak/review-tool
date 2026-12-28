//! Content kind of a file, by path (ADR 0011, ADR 0021, R45 to R47).

use serde::Serialize;

use super::classify::is_rules_path;
use crate::RuleSet;
use crate::config::{ascii_fold_map, trim_leading_slashes};

/// What a file is, one value per hunk (the first axis of ADR 0011 is the change
/// kind, this is the second). It is a label and a sort position: it never hides
/// a hunk and never changes a tier (R47).
///
/// The variants are in the order of R46's precedence, except that `Code` is the
/// default and comes last.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Governance,
    Test,
    Config,
    Generated,
    Lockfile,
    Prose,
    Code,
}

#[cfg(test)]
impl ContentKind {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[ContentKind] = &[
        ContentKind::Governance,
        ContentKind::Test,
        ContentKind::Config,
        ContentKind::Generated,
        ContentKind::Lockfile,
        ContentKind::Prose,
        ContentKind::Code,
    ];
}

/// The built-in lockfile names: the `t3` list of `builtin.toml`. A test keeps
/// the two lists the same. They are matched as exact names, like their tier
/// (R40), so `cargo.lock` is not a lockfile.
const LOCKFILES: [&[u8]; 8] = [
    b"Cargo.lock",
    b"package-lock.json",
    b"yarn.lock",
    b"pnpm-lock.yaml",
    b"poetry.lock",
    b"uv.lock",
    b"Pipfile.lock",
    b"go.sum",
];

const CONFIG_EXTENSIONS: [&str; 6] = ["toml", "yaml", "yml", "json", "ini", "cfg"];
const PROSE_EXTENSIONS: [&str; 4] = ["md", "rst", "txt", "adoc"];

/// The content kind of a repo-relative path (R46): the first of `generated`
/// (a `generated` glob of the rules commit's config), `lockfile`, `governance`,
/// `test`, `config`, `prose`, and else `code`. A path is one file: for a
/// rename the caller passes the new path, and for a deleted file the old one.
pub(crate) fn content_kind(rules: &RuleSet, path: &[u8]) -> ContentKind {
    kind(Some(rules), path)
}

/// The content kind from the built-in rules alone: no `generated` glob and no
/// `[[governs]]` doc of a config. Used for a file the glob work budget no longer
/// covers (R44, ADR 0021).
pub(crate) fn builtin_kind(path: &[u8]) -> ContentKind {
    kind(None, path)
}

fn kind(rules: Option<&RuleSet>, path: &[u8]) -> ContentKind {
    let path = trim_leading_slashes(path);
    // Config globs and `[[governs]]` docs stay case-sensitive and are matched
    // against the path as written, like the config tiers (R40).
    if rules.is_some_and(|r| r.is_generated(path)) {
        return ContentKind::Generated;
    }
    if is_lockfile(path) {
        return ContentKind::Lockfile;
    }
    // Every other name rule matches with ASCII case folded, and with the
    // characters a filesystem folds to ASCII mapped, as the built-in `t0` floor
    // does (R40, F1 of M1.1): a head-added `agents.md` or `AGENT\u{17f}.md` is
    // governance where the tier says `t0`.
    if is_rules_path(path)
        || rules.is_some_and(|r| r.is_governs_doc(path))
        || any_spelling(path, is_governance)
    {
        return ContentKind::Governance;
    }
    if any_spelling(path, is_test) {
        return ContentKind::Test;
    }
    match any_spelling_ext(path) {
        Some(Ext::Config) => ContentKind::Config,
        Some(Ext::Prose) => ContentKind::Prose,
        None => ContentKind::Code,
    }
}

/// `f` on the path, or on the path with the characters that fold to ASCII
/// replaced by it.
fn any_spelling(path: &[u8], f: impl Fn(&[u8]) -> bool) -> bool {
    f(path) || ascii_fold_map(path).is_some_and(|m| f(&m))
}

/// The directories of a path and its file name.
fn split(path: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    let mut parts: Vec<&[u8]> = path.split(|&b| b == b'/').collect();
    let name = parts.pop().unwrap_or_default();
    (parts, name)
}

fn is(part: &[u8], name: &str) -> bool {
    part.eq_ignore_ascii_case(name.as_bytes())
}

fn is_lockfile(path: &[u8]) -> bool {
    let name = path.rsplit(|&b| b == b'/').next().unwrap_or_default();
    LOCKFILES.contains(&name)
}

/// The globs of ADR 0005's first two bullets, as `builtin.toml` holds them:
/// the four governance names at any depth, `docs/adr/**`, `docs/**/specs/**`
/// and the agent directories `**/.claude/**` and `**/.cursor/**`. `.review-tool`
/// is `is_rules_path`. Tests tie each to a tier of `t0`.
fn is_governance(path: &[u8]) -> bool {
    let (dirs, name) = split(path);
    if ["CONSTITUTION.md", "CHARTER.md", "AGENTS.md", "CLAUDE.md"]
        .iter()
        .any(|n| is(name, n))
    {
        return true;
    }
    if dirs.iter().any(|d| is(d, ".claude") || is(d, ".cursor")) {
        return true;
    }
    if dirs.first().is_some_and(|d| is(d, "docs")) {
        return dirs.get(1).is_some_and(|d| is(d, "adr"))
            || dirs[1..].iter().any(|d| is(d, "specs"));
    }
    false
}

/// A `tests`, `test` or `__tests__` directory, a `conftest.py`, or a name that
/// matches `test_*.py`, `*_test.py`, `*_test.rs`, `*.test.*` or `*.spec.*`.
fn is_test(path: &[u8]) -> bool {
    let (dirs, name) = split(path);
    if dirs
        .iter()
        .any(|d| is(d, "tests") || is(d, "test") || is(d, "__tests__"))
    {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    let has = |part: &[u8]| lower.windows(part.len()).any(|w| w == part);
    lower == b"conftest.py"
        || (lower.starts_with(b"test_") && lower.ends_with(b".py") && lower.len() >= 8)
        || lower.ends_with(b"_test.py")
        || lower.ends_with(b"_test.rs")
        || has(b".test.")
        || has(b".spec.")
}

enum Ext {
    Config,
    Prose,
}

/// The kind a file name's extension gives, on either spelling of the path.
fn any_spelling_ext(path: &[u8]) -> Option<Ext> {
    any_spelling_ext_with(path, |ext| {
        let listed = |list: &[&str]| list.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()));
        if listed(&CONFIG_EXTENSIONS) {
            Some(Ext::Config)
        } else if listed(&PROSE_EXTENSIONS) {
            Some(Ext::Prose)
        } else {
            None
        }
    })
}

/// What `f` makes of the extension of the file name (the bytes after the last
/// dot of the last component; a name that is only `.ext` has that extension), on
/// the path as written and then on the path with the characters a filesystem
/// folds to ASCII mapped. The one place that tries both spellings of an
/// extension, for the content kind and the language (R46, R57).
pub(super) fn any_spelling_ext_with<T>(path: &[u8], f: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let of = |path: &[u8]| {
        let name = path.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let dot = name.iter().rposition(|&b| b == b'.')?;
        f(&name[dot + 1..])
    };
    of(path).or_else(|| ascii_fold_map(path).and_then(|m| of(&m)))
}

#[cfg(test)]
mod tests {
    use super::ContentKind::{self, *};
    use super::*;

    /// A config with every config-side rule of R46: three `generated` globs that
    /// sit over a lockfile, a governance doc and a test directory, and a
    /// `[[governs]]` doc.
    const CONFIG: &[u8] = b"version = 1\n\
        generated = ['gen/**', 'data/*.json', 'locks/**', 'docs/adr/gen.md']\n\
        [[governs]]\n\
        doc = 'guides/team.md'\n\
        paths = ['src/**']\n";

    fn kind(path: &str) -> ContentKind {
        let rules = RuleSet::parse(CONFIG).expect("parses");
        content_kind(&rules, path.as_bytes())
    }

    /// The table of R46: at least three paths for each kind, then the
    /// precedence cases and the spellings a filesystem folds.
    #[test]
    fn content_kind_by_path() {
        let table: &[(&str, ContentKind)] = &[
            // governance: ADR 0005's first two bullets, in any directory depth
            ("CONSTITUTION.md", Governance),
            ("CHARTER.md", Governance),
            ("sub/dir/CLAUDE.md", Governance),
            ("deep/AGENTS.md", Governance),
            ("docs/adr/0001-x.md", Governance),
            ("docs/superpowers/specs/a.md", Governance),
            ("docs/specs/b.md", Governance),
            (".review-tool/config.toml", Governance),
            (".claude/settings.json", Governance),
            ("pkg/.cursor/rules/x.mdc", Governance),
            // a `[[governs]]` doc of the config, spelled as written
            ("guides/team.md", Governance),
            // test
            ("tests/a.rs", Test),
            ("pkg/test/b.py", Test),
            ("web/__tests__/c.js", Test),
            ("conftest.py", Test),
            ("sub/conftest.py", Test),
            ("test_x.py", Test),
            ("pkg/x_test.py", Test),
            ("pkg/y_test.rs", Test),
            ("web/app.test.ts", Test),
            ("web/app.spec.js", Test),
            // config
            ("Cargo.toml", Config),
            ("package.json", Config),
            (".github/workflows/ci.yml", Config),
            ("x/settings.ini", Config),
            ("setup.cfg", Config),
            ("a.yaml", Config),
            ("pytest.ini", Config),
            // generated, by the `generated` globs of the config
            ("gen/a.rs", Generated),
            ("data/x.json", Generated),
            // lockfile: the built-in `t3` names
            ("Cargo.lock", Lockfile),
            ("a/package-lock.json", Lockfile),
            ("yarn.lock", Lockfile),
            ("pnpm-lock.yaml", Lockfile),
            ("poetry.lock", Lockfile),
            ("uv.lock", Lockfile),
            ("Pipfile.lock", Lockfile),
            ("x/y/go.sum", Lockfile),
            // prose
            ("README.md", Prose),
            ("notes/a.rst", Prose),
            ("x.txt", Prose),
            ("guide.adoc", Prose),
            ("docs/guide.md", Prose),
            // code
            ("src/lib.rs", Code),
            ("a.py", Code),
            ("build.rs", Code),
            ("LICENSE", Code),
            ("Makefile", Code),
            // precedence: generated, lockfile, governance, test, config, prose
            ("locks/Cargo.lock", Generated),
            ("docs/adr/gen.md", Generated),
            ("gen/tests/t.rs", Generated),
            ("docs/adr/Cargo.lock", Lockfile),
            ("tests/Cargo.lock", Lockfile),
            ("docs/adr/tests/x.md", Governance),
            ("tests/CLAUDE.md", Governance),
            ("tests/data.json", Test),
            ("tests/notes.md", Test),
            // a name that is a lockfile only in its exact spelling (R40). The
            // flag `lockfile_new_source` follows the folded name instead (R50,
            // checked below), so these are `code` at `t2` and still flagged.
            ("cargo.lock", Code),
            ("Cargo.LOCK", Code),
            // config globs and `[[governs]]` docs stay case-sensitive
            ("GEN/a.rs", Code),
            ("guides/TEAM.md", Prose),
            // a directory is `test` only above the file name
            ("tests", Code),
            ("src/tests.rs", Code),
        ];
        for (path, want) in table {
            assert_eq!(kind(path), *want, "{path}");
        }
        // The kind is exact, and the flag is not: these spellings are the file
        // Cargo reads on a case-insensitive filesystem (R50, F2 of the review).
        for name in [
            "cargo.lock",
            "Cargo.LOCK",
            "CARGO.LOCK",
            "x/Cargo.loc\u{212a}",
        ] {
            assert!(
                crate::model::flags::is_cargo_lock(name.as_bytes()),
                "{name}"
            );
        }
    }

    /// Lesson of M1.1 (F1): a built-in `t0` path is matched with ASCII case
    /// folded and with the characters a filesystem folds to ASCII mapped, and
    /// so is its content kind. A head that adds `agents.md` or `AGENT\u{17f}.md`
    /// must not get `code` or `prose` while the tier says `t0`.
    #[test]
    fn governance_and_conftest_match_with_the_fold_of_the_tier() {
        let rules = RuleSet::builtin();
        let table: &[(&str, ContentKind)] = &[
            ("agents.md", Governance),
            ("Agents.MD", Governance),
            ("sub/claude.md", Governance),
            ("constitution.MD", Governance),
            ("AGENT\u{17f}.md", Governance),
            ("a/AGENT\u{17f}.MD", Governance),
            ("docs/ADR/0002.md", Governance),
            ("Docs/Superpowers/Specs/x.md", Governance),
            ("docs/\u{17f}pecs/x.md", Governance),
            ("docs/adr/\u{fb01}x.md", Governance),
            (".REVIEW-TOOL/a.toml", Governance),
            (".Claude/x.json", Governance),
            ("p/.CURSOR/rules.mdc", Governance),
            ("CONFTEST.PY", Test),
            ("a/Conftest.py", Test),
            ("confte\u{17f}t.py", Test),
            // the other test and name rules fold the same way
            ("TESTS/a.rs", Test),
            ("Test_X.PY", Test),
            ("README.MD", Prose),
            ("a/B.TOML", Config),
            ("notes.r\u{17f}t", Prose),
            ("a/set.in\u{131}", Config),
        ];
        for (path, want) in table {
            assert_eq!(content_kind(rules, path.as_bytes()), *want, "{path:?}");
            // Never `code` or `prose` for a path the tier floor puts at `t0`
            // as governance.
            if *want == Governance {
                assert_eq!(rules.tier_of(path.as_bytes()), crate::Tier::T0, "{path:?}");
            }
        }
    }

    #[test]
    fn a_generated_glob_is_case_sensitive_and_not_mapped() {
        let rules = RuleSet::parse(CONFIG).expect("parses");
        assert_eq!(content_kind(&rules, b"gen/a.rs"), Generated);
        assert_eq!(content_kind(&rules, b"GEN/a.rs"), Code);
        assert_eq!(content_kind(&rules, "g\u{17f}n/a.rs".as_bytes()), Code);
    }

    #[test]
    fn builtin_kind_ignores_the_config() {
        // No `generated` glob and no `[[governs]]` doc: the built-in rules only.
        for (path, want) in [
            ("gen/a.rs", Code),
            ("data/x.json", Config),
            ("locks/Cargo.lock", Lockfile),
            ("docs/adr/gen.md", Governance),
            ("guides/team.md", Prose),
            ("AGENTS.md", Governance),
            ("tests/a.rs", Test),
            ("README.md", Prose),
        ] {
            assert_eq!(builtin_kind(path.as_bytes()), want, "{path}");
        }
    }

    /// The lockfile names are the built-in `t3` list, so a name added to the
    /// file and not here, or the reverse, shows.
    #[test]
    fn every_builtin_t3_name_is_a_lockfile() {
        let rules = RuleSet::builtin();
        for name in [
            "Cargo.lock",
            "package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "poetry.lock",
            "uv.lock",
            "Pipfile.lock",
            "go.sum",
        ] {
            assert_eq!(rules.tier_of(name.as_bytes()), crate::Tier::T3, "{name}");
            assert_eq!(content_kind(rules, name.as_bytes()), Lockfile, "{name}");
        }
        let table: toml::Table = toml::from_str(crate::config::BUILTIN_TOML).expect("parses");
        let t3 = table["tiers"]["t3"].as_array().expect("a list");
        assert_eq!(t3.len(), 8, "a new t3 name needs a content kind decision");
    }
}
