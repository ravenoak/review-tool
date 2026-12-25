//! Scenarios for the character and marker flags (ADR 0021, R48 to R50).
//! Builders only: the tests that use them live in `review-core`. Every name,
//! registry and checksum here is invented.

use crate::{RepoBuilder, Scenario};

/// `n` lines `tag 0` to `tag n-1`, each ending in a newline.
fn lines(tag: &str, n: usize) -> String {
    (0..n).map(|i| format!("{tag} {i}\n")).collect()
}

/// Added lines with characters a reader cannot see or that move the cursor, in
/// files of several kinds, and the cases that must stay unflagged.
///
/// * `Cargo.lock`: head adds a line with U+202E (bidi). It stays a lockfile.
/// * `docs/notes.md`: head adds a line with U+200B (zero width).
/// * `src/ctl.py`: head adds a line with ESC (control).
/// * `src/midcr.txt`: head adds a line with a CR that does not end it (control).
/// * `src/removed.rs`: base has U+202E on a line and head removes that line.
///   Only added lines count, so no flag.
/// * `src/crlf.txt`: head adds a CRLF line. A CR before the LF is the line
///   ending, so no flag.
/// * `src/clean.rs`: head adds a line with a tab and one with an accent. No flag.
pub fn bidi_added_line() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("Cargo.lock", b"# synthetic lock\nversion = 3\n");
    repo.write("docs/notes.md", b"intro\n");
    repo.write("src/ctl.py", b"x = 1\n");
    repo.write("src/midcr.txt", b"one\n");
    repo.write(
        "src/removed.rs",
        "let a = 1;\n// \u{202e} gone\nlet b = 2;\n".as_bytes(),
    );
    repo.write("src/crlf.txt", b"one\r\ntwo\r\n");
    repo.write("src/clean.rs", b"fn a() {}\n");
    let base = repo.commit("base");
    repo.write(
        "Cargo.lock",
        "# synthetic lock\nversion = 3\n# note \u{202e}hidden\n".as_bytes(),
    );
    repo.write("docs/notes.md", "intro\nzero\u{200b}width\n".as_bytes());
    repo.write("src/ctl.py", b"x = 1\ny = '\x1b[2J'\n");
    repo.write("src/midcr.txt", b"one\nab\rcd\n");
    repo.write("src/removed.rs", b"let a = 1;\nlet b = 2;\n");
    repo.write("src/crlf.txt", b"one\r\ntwo\r\nthree\r\n");
    repo.write(
        "src/clean.rs",
        "fn a() {}\n\tfn b() {} // caf\u{e9}\n".as_bytes(),
    );
    let head = repo.commit("add lines with hidden characters");
    Scenario { repo, base, head }
}

const REGISTRY: &str = "registry+https://registry.example.invalid/index";
const MIRROR: &str = "registry+https://mirror.example.invalid/index";
const GIT: &str = "git+https://git.example.invalid/crate#0123abc";

/// A `Cargo.lock` body with `packages` as (name, version, source).
fn cargo_lock(packages: &[(&str, &str, Option<&str>)]) -> Vec<u8> {
    let mut text = String::from("version = 3\n");
    for (name, version, source) in packages {
        text.push_str(&format!(
            "\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n"
        ));
        if let Some(source) = source {
            text.push_str(&format!("source = \"{source}\"\n"));
        }
    }
    text.into_bytes()
}

/// Lockfiles whose `source` strings change, one per directory (all `Cargo.lock`).
///
/// * `new_registry`: head adds a package from a registry the base lacks. Flagged.
/// * `new_git`: head adds a package from a git source. Flagged.
/// * `added`: the file is new and holds a registry source. Flagged.
/// * `same_sources`: a version bump from the same registry. Not flagged.
/// * `path_package`: head adds a package with no `source`. Not flagged.
/// * `broken`: head is not TOML. Not flagged, and still listed as a lockfile.
pub fn lockfile_new_source() -> Scenario {
    let mut repo = RepoBuilder::new();
    let alpha = |v| cargo_lock(&[("alpha", v, Some(REGISTRY))]);
    repo.write("new_registry/Cargo.lock", &alpha("1.0.0"));
    repo.write("new_git/Cargo.lock", &alpha("1.0.0"));
    repo.write("same_sources/Cargo.lock", &alpha("1.0.0"));
    repo.write("path_package/Cargo.lock", &alpha("1.0.0"));
    repo.write("broken/Cargo.lock", &alpha("1.0.0"));
    let base = repo.commit("base");
    repo.write(
        "new_registry/Cargo.lock",
        &cargo_lock(&[
            ("alpha", "1.0.0", Some(REGISTRY)),
            ("beta", "2.0.0", Some(MIRROR)),
        ]),
    );
    repo.write(
        "new_git/Cargo.lock",
        &cargo_lock(&[
            ("alpha", "1.0.0", Some(REGISTRY)),
            ("gamma", "0.1.0", Some(GIT)),
        ]),
    );
    repo.write("added/Cargo.lock", &alpha("1.0.0"));
    repo.write("same_sources/Cargo.lock", &alpha("1.0.1"));
    repo.write(
        "path_package/Cargo.lock",
        &cargo_lock(&[("alpha", "1.0.0", Some(REGISTRY)), ("local", "0.0.1", None)]),
    );
    repo.write("broken/Cargo.lock", b"version = 3\n[[package\nname = \n");
    let head = repo.commit("change lockfile sources");
    Scenario { repo, base, head }
}

/// The `.gitattributes` at `head` of `generated_markers`. Last match wins.
pub const MARKER_ATTRIBUTES: &[u8] = b"# synthetic\n\
    *.pb.rs linguist-generated\n\
    vendor/** linguist-generated=true\n\
    keep/** linguist-generated\n\
    keep/handwritten.rs -linguist-generated\n\
    docs/** linguist-generated=false\n";

/// Markers that claim a file is generated, in `head`.
///
/// Added `@generated` lines: `gen/marked.rs` (line 1), `docs/adr/0001-x.md` (a
/// governance file: tier and content kind stay), `lib/edge40.rs` (line 40, the
/// last line that counts), `lib/edge41.rs` and `lib/late.rs` (line 41 and line
/// 50: too late, no flag), and `lib/old_marker.rs` (the marker is in `base`
/// already and `head` edits another line: not added, no flag).
///
/// The `.gitattributes` of `MARKER_ATTRIBUTES` is added in `head`. It flags
/// `api.pb.rs`, `vendor/x.rs` and `keep/a.rs`; `keep/handwritten.rs` (a later
/// line unsets it) and `docs/guide.md` (`=false`) are not flagged.
pub fn generated_markers() -> Scenario {
    let mut repo = RepoBuilder::new();
    let plain = |tag: &str| lines(tag, 60);
    repo.write("gen/marked.rs", b"fn f() {}\n");
    repo.write("docs/adr/0001-x.md", b"# decision\n");
    repo.write("lib/edge40.rs", plain("e40").as_bytes());
    repo.write("lib/edge41.rs", plain("e41").as_bytes());
    repo.write("lib/late.rs", plain("late").as_bytes());
    repo.write(
        "lib/old_marker.rs",
        format!("// @generated by a tool\n{}", lines("old", 5)).as_bytes(),
    );
    for path in [
        "api.pb.rs",
        "vendor/x.rs",
        "keep/a.rs",
        "keep/handwritten.rs",
        "docs/guide.md",
    ] {
        repo.write(path, b"one\n");
    }
    let base = repo.commit("base");
    let insert_at = |tag: &str, index: usize| -> String {
        let mut all: Vec<String> = plain(tag).lines().map(str::to_owned).collect();
        all.insert(index, "// @generated".to_owned());
        all.join("\n") + "\n"
    };
    repo.write("gen/marked.rs", b"// @generated by a tool\nfn f() {}\n");
    repo.write("docs/adr/0001-x.md", b"<!-- @generated -->\n# decision\n");
    repo.write("lib/edge40.rs", insert_at("e40", 39).as_bytes());
    repo.write("lib/edge41.rs", insert_at("e41", 40).as_bytes());
    repo.write("lib/late.rs", insert_at("late", 49).as_bytes());
    repo.write(
        "lib/old_marker.rs",
        format!("// @generated by a tool\n{}\nnew tail\n", lines("old", 5)).as_bytes(),
    );
    repo.write(".gitattributes", MARKER_ATTRIBUTES);
    for path in [
        "api.pb.rs",
        "vendor/x.rs",
        "keep/a.rs",
        "keep/handwritten.rs",
        "docs/guide.md",
    ] {
        repo.write(path, b"one\ntwo\n");
    }
    let head = repo.commit("add markers and attributes");
    Scenario { repo, base, head }
}
