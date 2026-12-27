//! The language of a file, by path (ADR 0022, R57).
use super::ContentKind;
use super::content::any_spelling_ext_with;

/// A language the parse step has a grammar for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Python,
    Rust,
}

#[cfg(test)]
impl Language {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Language] = &[Language::Python, Language::Rust];
}

impl Language {
    /// The text that serializes and enters a symbol id (R77).
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Language::Python => "python",
            Language::Rust => "rust",
        }
    }
}

/// The language of a repo-relative path, by its extension alone: no shebang and
/// no content (the result must not depend on the bytes). The name is compared
/// with ASCII case folded, on the path as written and then with the characters a
/// filesystem folds to ASCII mapped, as the content kind does (R46).
pub(crate) fn language_for_path(path: &[u8]) -> Option<Language> {
    any_spelling_ext_with(path, |ext| {
        let is = |name: &str| ext.eq_ignore_ascii_case(name.as_bytes());
        if is("py") || is("pyi") {
            Some(Language::Python)
        } else if is("rs") {
            Some(Language::Rust)
        } else {
            None
        }
    })
}

/// Whether a file gets `unsupported_language` (R58): it has line hunks, and its
/// content kind is `code` or `test`, and it has no grammar. One function for the
/// engine and the verifier. The caller has checked that the text is UTF-8: the
/// verifier cannot, from the model alone, and the recompute does.
pub(crate) fn unsupported_language(
    kind: ContentKind,
    lang: Option<Language>,
    has_line_hunks: bool,
) -> bool {
    has_line_hunks && lang.is_none() && matches!(kind, ContentKind::Code | ContentKind::Test)
}

#[cfg(test)]
mod tests {
    use super::Language::{Python, Rust};
    use super::*;

    #[test]
    fn language_by_path() {
        let table: &[(&str, Option<Language>)] = &[
            ("a.py", Some(Python)),
            ("A.PY", Some(Python)),
            ("x/y.pyi", Some(Python)),
            ("pkg/Stub.PyI", Some(Python)),
            ("lib.rs", Some(Rust)),
            ("LIB.RS", Some(Rust)),
            ("src/deep/mod.rs", Some(Rust)),
            // A folded spelling: U+017F folds to `s`, so this is `lib.rs`.
            ("lib.r\u{17f}", Some(Rust)),
            // The same leading-dot reading as `content.rs`, where `.md` is prose:
            // a name that is only an extension has that extension. Pinned here.
            (".py", Some(Python)),
            (".rs", Some(Rust)),
            ("a.rs.txt", None),
            ("a.py.orig", None),
            ("README.md", None),
            ("Makefile", None),
            ("a.go", None),
            ("rs", None),
            ("py", None),
            ("a.pyx", None),
            ("a.rs/", None),
            ("dir.rs/file", None),
            ("", None),
        ];
        for (path, want) in table {
            assert_eq!(language_for_path(path.as_bytes()), *want, "{path:?}");
        }
    }

    /// R58: only a file with line hunks, no grammar and kind `code` or `test`.
    #[test]
    fn unsupported_language_is_for_code_and_test_only() {
        use ContentKind::*;
        for kind in [Governance, Test, Config, Generated, Lockfile, Prose, Code] {
            for lang in [None, Some(Python), Some(Rust)] {
                for hunks in [false, true] {
                    let want = hunks && lang.is_none() && matches!(kind, Test | Code);
                    assert_eq!(
                        unsupported_language(kind, lang, hunks),
                        want,
                        "{kind:?} {lang:?} {hunks}"
                    );
                }
            }
        }
    }
}
