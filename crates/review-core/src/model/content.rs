//! Content kind of a file, by path (ADR 0011, ADR 0021, R45 to R47).

use serde::Serialize;

use crate::RuleSet;

/// What a file is, one value per hunk (the first axis of ADR 0011 is the change
/// kind, this is the second). It is a label and a sort position: it never hides
/// a hunk and never changes a tier (R47).
///
/// The variants are in the order of R46's precedence, except that `Code` is the
/// default and comes last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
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

/// The content kind of a repo-relative path (R46).
// RED stub: every path is code, as in M0.
pub(crate) fn content_kind(_rules: &RuleSet, _path: &[u8]) -> ContentKind {
    ContentKind::Code
}

/// The content kind from the built-in rules alone: no `generated` glob and no
/// `[[governs]]` doc of a config. Used for a file the glob work budget no longer
/// covers (R44).
// RED stub.
pub(crate) fn builtin_kind(_path: &[u8]) -> ContentKind {
    ContentKind::Code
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
            // a name that is a lockfile only in its exact spelling (R40)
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
            ("conft\u{17f}t.py", Test),
            // the other test and name rules fold the same way
            ("TESTS/a.rs", Test),
            ("Test_X.PY", Test),
            ("README.MD", Prose),
            ("a/B.TOML", Config),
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
