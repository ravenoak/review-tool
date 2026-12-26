//! The language of a file, by path (ADR 0022, R57).
// Used by the parse step of the engine, which a later commit adds. A test build
// uses it already, so the expectation is for the other builds only.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into the engine in M1.3 Task 14")
)]

use super::content::any_spelling_ext_with;

/// A language the parse step has a grammar for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Language {
    Python,
    Rust,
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
}
