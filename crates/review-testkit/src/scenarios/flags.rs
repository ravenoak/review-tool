//! Scenarios for the character and marker flags (ADR 0021, R48 to R50).
//! Builders only: the tests that use them live in `review-core`. Every name,
//! registry and checksum here is invented.

use super::{commit_index, hash_blob, stage_entry};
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
/// * `broken`: head is not TOML (base is). Flagged: the tool cannot prove there
///   is no new source (R50 as ruled in M1.2). Still listed as a lockfile.
/// * `old_broken`: base is not TOML, head holds a registry source. Flagged.
/// * `old_broken_no_source`: base is not TOML, head holds a package with no
///   source. Not flagged.
/// * `both_broken`: neither side is TOML. Flagged.
/// * `deleted`: the file is removed in head, so there is no new side. Not flagged.
/// * `other_names/yarn.lock`: another lockfile name with a new `source` text.
///   Only `Cargo.lock` is read, so not flagged.
pub fn lockfile_new_source() -> Scenario {
    let mut repo = RepoBuilder::new();
    let alpha = |v| cargo_lock(&[("alpha", v, Some(REGISTRY))]);
    repo.write("new_registry/Cargo.lock", &alpha("1.0.0"));
    repo.write("new_git/Cargo.lock", &alpha("1.0.0"));
    repo.write("same_sources/Cargo.lock", &alpha("1.0.0"));
    repo.write("path_package/Cargo.lock", &alpha("1.0.0"));
    repo.write("broken/Cargo.lock", &alpha("1.0.0"));
    repo.write("old_broken/Cargo.lock", b"version = 3\n[[package\n");
    repo.write(
        "old_broken_no_source/Cargo.lock",
        b"version = 3\n[[package\n",
    );
    repo.write("both_broken/Cargo.lock", b"version = 3\n[[package\n");
    // Not the text of any added file, so git does not pair it as a rename.
    let omega: Vec<(String, &str, Option<&str>)> = (0..12)
        .map(|i| (format!("omega{i}"), "9.9.9", Some(MIRROR)))
        .collect();
    let omega: Vec<(&str, &str, Option<&str>)> =
        omega.iter().map(|(n, v, s)| (n.as_str(), *v, *s)).collect();
    repo.write("deleted/Cargo.lock", &cargo_lock(&omega));
    repo.write("other_names/yarn.lock", b"alpha@1:\n  version \"1.0.0\"\n");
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
    repo.write("old_broken/Cargo.lock", &alpha("1.0.0"));
    repo.write(
        "old_broken_no_source/Cargo.lock",
        &cargo_lock(&[("local", "0.0.1", None)]),
    );
    repo.write(
        "both_broken/Cargo.lock",
        b"version = 3\n[[package\nname = \n",
    );
    repo.remove("deleted/Cargo.lock");
    repo.write(
        "other_names/yarn.lock",
        b"alpha@1:\n  version \"1.0.0\"\nbeta@2:\n  resolved \"https://mirror.example.invalid/beta\"\n",
    );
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

// ---- fixtures for M1.4 (data only) ----
//
// The next change kinds (whitespace-only, mechanical group) read these. M1.2
// builds them so the registry loops check that each opens, passes `check` and
// agrees with git. Every name is invented.

/// The Rust source of `whitespace_changes`, in its two layouts. The tokens are
/// the same in both.
const RUST_COMPACT: &str = "fn total(items: &[u32]) -> u32 {\nlet mut sum = 0;\nfor item in items {\nsum += item;\n}\nsum\n}\n";
const RUST_SPREAD: &str = "fn total(items: &[u32]) -> u32 {\n    let mut sum = 0;\n\n    for item in items {\n        sum += item;\n    }\n\n    sum\n}\n";

/// Changes that only move white space, and ones that do not.
///
/// Whitespace only (a later milestone may collapse these): `src/layout.rs`
/// (re-indented with blank lines, the same tokens), `src/trailing.txt`
/// (trailing blanks added to a line), `src/endings.txt` (LF to CRLF).
/// Not whitespace only: `src/value.rs` (a literal changes inside a re-indented
/// block), `src/indent.py` (Python's indentation is its syntax: a line moves
/// into a different block) and `src/joined.rs` (two tokens joined by removing
/// the space between them, `a b` to `ab`).
pub fn whitespace_changes() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("src/layout.rs", RUST_COMPACT.as_bytes());
    repo.write("src/trailing.txt", b"alpha\nbeta\ngamma\n");
    repo.write("src/endings.txt", b"alpha\nbeta\ngamma\n");
    repo.write("src/value.rs", RUST_COMPACT.as_bytes());
    repo.write(
        "src/indent.py",
        b"def run(xs):\n    for x in xs:\n        show(x)\n    done()\n",
    );
    repo.write("src/joined.rs", b"fn f() { let a = 1; let b = a + 1; }\n");
    let base = repo.commit("base");
    repo.write("src/layout.rs", RUST_SPREAD.as_bytes());
    repo.write("src/trailing.txt", b"alpha\nbeta   \ngamma\n");
    repo.write("src/endings.txt", b"alpha\r\nbeta\r\ngamma\r\n");
    repo.write(
        "src/value.rs",
        RUST_SPREAD.replace("= 0;", "= 1;").as_bytes(),
    );
    repo.write(
        "src/indent.py",
        b"def run(xs):\n    for x in xs:\n        show(x)\n        done()\n",
    );
    repo.write("src/joined.rs", b"fn f() { let a = 1; leta = a + 1; }\n");
    let head = repo.commit("move white space");
    Scenario { repo, base, head }
}

/// The config of `lockfile_and_generated`: one generated glob.
const LOCKFILE_AND_GENERATED_CONFIG: &[u8] = b"version = 1\ngenerated = ['gen/**']\n";

/// A lockfile change next to generated files and the code that makes them.
///
/// * `Cargo.lock`: gains a package from a new registry (a lockfile, `t3`, and
///   `lockfile_new_source`).
/// * `package-lock.json`: gains a package (a lockfile; no source flag, as
///   M1.2 reads only `Cargo.lock`).
/// * `gen/schema.rs`: matches the `generated` glob of the config (content kind
///   `generated`). The config is in `base`, so it is the rules.
/// * `src/proto.pb.rs`: claims `linguist-generated` in the head
///   `.gitattributes` and holds an `@generated` first line (content kind
///   `code`, flag `claims_generated`).
/// * `src/lib.rs`: the code, an ordinary edit.
pub fn lockfile_and_generated() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(".review-tool/config.toml", LOCKFILE_AND_GENERATED_CONFIG);
    repo.write(
        "Cargo.lock",
        &cargo_lock(&[("alpha", "1.0.0", Some(REGISTRY))]),
    );
    repo.write(
        "package-lock.json",
        b"{\n  \"name\": \"demo\",\n  \"lockfileVersion\": 3,\n  \"packages\": {}\n}\n",
    );
    repo.write(
        "gen/schema.rs",
        b"// table of fields\npub const N: u32 = 1;\n",
    );
    repo.write(
        "src/proto.pb.rs",
        b"// @generated by a tool\npub struct A;\n",
    );
    repo.write("src/lib.rs", b"pub fn one() -> u32 { 1 }\n");
    let base = repo.commit("base");
    repo.write(
        "Cargo.lock",
        &cargo_lock(&[
            ("alpha", "1.0.0", Some(REGISTRY)),
            ("beta", "0.2.0", Some(MIRROR)),
        ]),
    );
    repo.write(
        "package-lock.json",
        b"{\n  \"name\": \"demo\",\n  \"lockfileVersion\": 3,\n  \"packages\": {\n    \"node_modules/beta\": { \"version\": \"0.2.0\" }\n  }\n}\n",
    );
    repo.write(
        "gen/schema.rs",
        b"// table of fields\npub const N: u32 = 2;\n",
    );
    repo.write(".gitattributes", b"*.pb.rs linguist-generated\n");
    repo.write(
        "src/proto.pb.rs",
        b"// @generated by a tool\npub struct A;\npub struct B;\n",
    );
    repo.write(
        "src/lib.rs",
        b"pub fn one() -> u32 { 1 }\npub fn two() -> u32 { 2 }\n",
    );
    let head = repo.commit("update lockfiles, generated files and code");
    Scenario { repo, base, head }
}

/// Twelve call sites changed the same way, one that is changed differently,
/// and one that has a second edit in the same hunk.
///
/// `calls/c00.rs` to `calls/c11.rs` each go from `log("start");` to
/// `log_with(Level::Info, "start");`. The edited line is the same text in every
/// file (only the function name around it differs), so the twelve hunks have one
/// key and form a mechanical group. `calls/c13.rs` has the same removed line and
/// another added line (`Level::Warn`), so it is a deviant of that group.
/// `calls/c12.rs` has the same edit and a second one on the next line (`retry(3)`
/// becomes `retry(5)`) in the same hunk: its removed text differs, so it is not
/// in the group and not a deviant, the case that the key cannot see.
/// `calls/other.rs` changes one line in an unrelated way.
pub fn mechanical_group_with_deviant() -> Scenario {
    let mut repo = RepoBuilder::new();
    let file = |n: usize, call: &str| -> String { format!("fn site_{n}() {{\n    {call}\n}}\n") };
    let old_call = "log(\"start\");";
    let info = "log_with(Level::Info, \"start\");";
    for n in 0..12 {
        repo.write(format!("calls/c{n:02}.rs"), file(n, old_call).as_bytes());
    }
    repo.write(
        "calls/c12.rs",
        b"fn site_12() {\n    log(\"start\");\n    retry(3);\n}\n",
    );
    repo.write("calls/c13.rs", file(13, old_call).as_bytes());
    repo.write("calls/other.rs", b"fn other() {\n    size(1);\n}\n");
    let base = repo.commit("base");
    for n in 0..12 {
        repo.write(format!("calls/c{n:02}.rs"), file(n, info).as_bytes());
    }
    repo.write(
        "calls/c12.rs",
        b"fn site_12() {\n    log_with(Level::Info, \"start\");\n    retry(5);\n}\n",
    );
    repo.write(
        "calls/c13.rs",
        file(13, "log_with(Level::Warn, \"start\");").as_bytes(),
    );
    repo.write("calls/other.rs", b"fn other() {\n    size(2);\n}\n");
    let head = repo.commit("move the call sites to log_with");
    Scenario { repo, base, head }
}

// ---- a lockfile the tool cannot compare (F1 of the M1.2 review) ----

/// A `Cargo.lock` body of one registry package and `extra` more, then `pad`
/// comment lines.
fn lock_body(extra: &[(&str, &str)], pad: usize) -> Vec<u8> {
    let mut text = String::from("version = 3\n");
    text.push_str(&format!(
        "\n[[package]]\nname = \"alpha\"\nversion = \"1.0.0\"\nsource = \"{REGISTRY}\"\n"
    ));
    for (name, source) in extra {
        text.push_str(&format!(
            "\n[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\nsource = \"{source}\"\n"
        ));
    }
    for i in 0..pad {
        text.push_str(&format!("# padding line {i:03}\n"));
    }
    text.into_bytes()
}

/// Bytes of the base `Cargo.lock` of `lockfile_unprovable`: under
/// `LOCKFILE_UNPROVABLE_CAP`. The head one is over it.
pub const LOCKFILE_UNPROVABLE_CAP: u64 = 300;

/// A `Cargo.lock` that gains a source and that the tool may not be able to
/// compare, next to the cases that must not flag. A bound (blob cap, diff
/// budget, line bound or hunk cap) that keeps the pair from being diffed must
/// still flag the new source: the tool cannot prove there is none (R50).
///
/// * `Cargo.lock`: head changes the version line and adds a package from
///   `registry+https://evil.example.invalid/index`, with comment padding that
///   takes it over `LOCKFILE_UNPROVABLE_CAP`. Two line hunks. The base is under
///   the cap.
/// * `modeonly/Cargo.lock`: head makes it executable. Equal blobs, no flag.
/// * `other/yarn.lock`: head grows it over the cap. Another name, no flag (#66).
/// * `renamed/cargo.lock` to `renamed/Cargo.lock`: an exact, case-only rename
///   (staged by name, so it needs no case-sensitive checkout). Equal blobs, no
///   flag. (A rename into another directory has an empty baseline: R53.)
pub fn lockfile_unprovable() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("Cargo.lock", &lock_body(&[], 0));
    repo.write("modeonly/Cargo.lock", &lock_body(&[("m", MIRROR)], 0));
    repo.write("other/yarn.lock", b"alpha@1:\n  version \"1.0.0\"\n");
    repo.git(&["add", "--all"]);
    let renamed = lock_body(&[("r", GIT)], 0);
    let renamed_oid = hash_blob(&mut repo, &renamed);
    stage_entry(&mut repo, "100644", &renamed_oid, b"renamed/cargo.lock");
    let base = commit_index(&mut repo, "base");
    let mut head_lock = lock_body(
        &[("evil", "registry+https://evil.example.invalid/index")],
        60,
    );
    head_lock = String::from_utf8(head_lock)
        .expect("text")
        .replacen("version = 3", "version = 4", 1)
        .into_bytes();
    repo.write("Cargo.lock", &head_lock);
    repo.chmod_x("modeonly/Cargo.lock");
    let mut yarn = String::from("alpha@1:\n  version \"1.0.0\"\n");
    for i in 0..40 {
        yarn.push_str(&format!("# padding line {i:03}\n"));
    }
    repo.write("other/yarn.lock", yarn.as_bytes());
    repo.git(&["add", "--all"]);
    stage_entry(&mut repo, "100644", &renamed_oid, b"renamed/Cargo.lock");
    let head = commit_index(&mut repo, "add a source to a lockfile");
    Scenario { repo, base, head }
}

// ---- the baseline of lockfile_new_source (R50) ----

/// A lock-like body that holds `tag` and has `packages` packages, each from
/// `source` if given. No two tags give blobs that look alike to rename search.
fn tagged_lock(tag: &str, packages: usize, source: Option<&str>) -> Vec<u8> {
    let mut text = format!("version = 3\n# {tag}\n");
    for i in 0..packages {
        text.push_str(&format!(
            "\n[[package]]\nname = \"{tag}-{i}\"\nversion = \"{i}.0.0\"\n"
        ));
        if let Some(source) = source {
            text.push_str(&format!("source = \"{source}\"\n"));
        }
    }
    text.into_bytes()
}

/// The baseline of `lockfile_new_source` is the old blob only when the old and
/// the new path are both `Cargo.lock` names (folded) in the same directory, so
/// only a case-only rename keeps it (R50, R53). Renames, all at 100 percent
/// unless noted:
///
/// * `vendor/x.toml` to `exact_in/Cargo.lock`: a source-bearing file takes the
///   lockfile's name, so every source is new. Flagged.
/// * `a/Cargo.lock` to `b/Cargo.lock`: the same file moved to another
///   directory. Its sources are new where it lands, so it is flagged (R53).
/// * `tests/fixtures/Cargo.lock` (a git source) to `Cargo.lock` at the root: a
///   fixture that takes the real lockfile's place. Flagged.
/// * `out/Cargo.lock` to `vendor/out.dat`: no longer a lockfile. Not flagged.
/// * `plain/y.toml` to `plain/Cargo.lock`: no source at all. Not flagged.
/// * `junk/z.toml` to `junk/Cargo.lock`: does not parse. Flagged.
/// * `fold/cargo.lock` to `fold/CARGO.LOCK`: both are Cargo.lock names for a
///   case-insensitive filesystem, in one directory. Not flagged.
/// * `edit/e.toml` to `edit/Cargo.lock`, with a comment line added and no new
///   source: the baseline is empty, so it is flagged.
/// * `x/Cargo.lock` to `y/Cargo.lock` with a comment added and no new source: a
///   move across directories has the empty baseline, so it is flagged.
/// * `case/cargo.lock` to `case/Cargo.lock` with a comment added and no new
///   source: the old blob is the baseline. Not flagged.
/// * The shared pair: `m/Cargo.lock` and `v/s.toml` both change from the same old
///   blob to the same new blob. `m/Cargo.lock` is modified in place and not
///   flagged (its sources were there), `v/s.toml` becomes `w/Cargo.lock` and is
///   flagged (every source is new to it).
pub fn lockfile_baseline() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("vendor/x.toml", &tagged_lock("x", 4, Some(REGISTRY)));
    repo.write("a/Cargo.lock", &tagged_lock("a", 4, Some(REGISTRY)));
    repo.write("out/Cargo.lock", &tagged_lock("out", 4, Some(MIRROR)));
    repo.write("plain/y.toml", &tagged_lock("plain", 4, None));
    repo.write(
        "junk/z.toml",
        b"junk [[package\nthis is not toml\nzzz\nzzz\n",
    );
    repo.write(
        "tests/fixtures/Cargo.lock",
        &tagged_lock("fixture", 4, Some(GIT)),
    );
    repo.write("x/Cargo.lock", &tagged_lock("across", 8, Some(REGISTRY)));
    repo.write("edit/e.toml", &tagged_lock("edit", 8, Some(REGISTRY)));
    let shared_old = tagged_lock("shared", 8, Some(REGISTRY));
    repo.write("m/Cargo.lock", &shared_old);
    repo.write("v/s.toml", &shared_old);
    // The two case-only renames are staged by name, with no work tree file: a
    // case-insensitive checkout cannot hold `cargo.lock` and `CARGO.LOCK` as two
    // paths, and the index can.
    repo.git(&["add", "--all"]);
    let fold = tagged_lock("fold", 4, Some(GIT));
    let casefold_old = tagged_lock("casefold", 8, Some(MIRROR));
    let fold_oid = hash_blob(&mut repo, &fold);
    let case_oid = hash_blob(&mut repo, &casefold_old);
    stage_entry(&mut repo, "100644", &fold_oid, b"fold/cargo.lock");
    stage_entry(&mut repo, "100644", &case_oid, b"case/cargo.lock");
    let base = commit_index(&mut repo, "base");
    repo.remove("vendor/x.toml");
    repo.write("exact_in/Cargo.lock", &tagged_lock("x", 4, Some(REGISTRY)));
    repo.remove("a/Cargo.lock");
    repo.write("b/Cargo.lock", &tagged_lock("a", 4, Some(REGISTRY)));
    repo.remove("out/Cargo.lock");
    repo.write("vendor/out.dat", &tagged_lock("out", 4, Some(MIRROR)));
    repo.remove("plain/y.toml");
    repo.write("plain/Cargo.lock", &tagged_lock("plain", 4, None));
    repo.remove("junk/z.toml");
    repo.write(
        "junk/Cargo.lock",
        b"junk [[package\nthis is not toml\nzzz\nzzz\n",
    );
    repo.remove("tests/fixtures/Cargo.lock");
    repo.write("Cargo.lock", &tagged_lock("fixture", 4, Some(GIT)));
    repo.remove("x/Cargo.lock");
    let mut across = String::from_utf8(tagged_lock("across", 8, Some(REGISTRY))).expect("text");
    across.push_str("# moved\n");
    repo.write("y/Cargo.lock", across.as_bytes());
    let mut casefold = String::from_utf8(tagged_lock("casefold", 8, Some(MIRROR))).expect("text");
    casefold.push_str("# renamed\n");
    let casefold_new_oid = hash_blob(&mut repo, casefold.as_bytes());
    repo.remove("edit/e.toml");
    let mut edited = String::from_utf8(tagged_lock("edit", 8, Some(REGISTRY))).expect("text");
    edited.push_str("# one more comment\n");
    repo.write("edit/Cargo.lock", edited.as_bytes());
    // The same text change for both paths of the shared pair: the new blob
    // drops one package and adds a comment, with no new source.
    let mut shared_new = String::from_utf8(tagged_lock("shared", 7, Some(REGISTRY))).expect("text");
    shared_new.push_str("# a comment\n");
    repo.write("m/Cargo.lock", shared_new.as_bytes());
    repo.remove("v/s.toml");
    repo.write("w/Cargo.lock", shared_new.as_bytes());
    repo.git(&["add", "--all"]);
    stage_entry(&mut repo, "100644", &fold_oid, b"fold/CARGO.LOCK");
    stage_entry(&mut repo, "100644", &casefold_new_oid, b"case/Cargo.lock");
    let head = commit_index(&mut repo, "move and change lockfiles");
    Scenario { repo, base, head }
}

/// `size` bytes of TOML comment starting `# tag`: it parses and holds no source.
/// Two blobs with one `tag` and one `size` are one blob.
pub fn lock_comment_blob(tag: &str, size: usize) -> Vec<u8> {
    let mut text = format!("# {tag} ");
    while text.len() + 1 < size {
        text.push('x');
    }
    text.push('\n');
    assert_eq!(text.len(), size, "size {size} is too small for tag {tag}");
    text.into_bytes()
}

/// `size` bytes that start like a comment and hold a NUL, so the tool calls them
/// binary: the shape that a TOML parser may still accept.
pub fn lock_binary_blob(tag: &str, size: usize) -> Vec<u8> {
    let mut bytes = lock_comment_blob(tag, size);
    bytes[2] = 0;
    bytes
}

/// A canonical Git LFS pointer whose object id depends on `tag` (at most 32
/// ASCII characters), so two tags are two blobs.
pub fn lock_pointer_blob(tag: &str) -> Vec<u8> {
    assert!(tag.len() <= 32, "tag {tag} is too long");
    let hex: String = tag.bytes().map(|b| format!("{b:02x}")).collect();
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hex:0>64}\nsize 5\n")
        .into_bytes()
}

/// Exact renames from a non-lock name into a `Cargo.lock` name, one for each
/// entry of `blobs`: `(directory, bytes)`. `old/<directory>.txt` becomes
/// `<directory>/Cargo.lock`. Two entries with equal bytes share a blob. Builds
/// the baseline-budget tests of R53 (F3 of the second review) with blobs far
/// under the real cap.
pub fn exact_renames_into_lock_names(blobs: &[(&str, Vec<u8>)]) -> Scenario {
    let mut repo = RepoBuilder::new();
    for (dir, bytes) in blobs {
        repo.write(format!("old/{dir}.txt"), bytes);
    }
    let base = repo.commit("base");
    for (dir, bytes) in blobs {
        repo.remove(format!("old/{dir}.txt"));
        repo.write(format!("{dir}/Cargo.lock"), bytes);
    }
    let head = repo.commit("move the files into lockfile names");
    Scenario { repo, base, head }
}

/// `exact_renames_into_lock_names` with comment blobs: `(directory, tag, size)`.
pub fn exact_lock_renames(blobs: &[(&str, &str, usize)]) -> Scenario {
    let blobs: Vec<(&str, Vec<u8>)> = blobs
        .iter()
        .map(|(dir, tag, size)| (*dir, lock_comment_blob(tag, *size)))
        .collect();
    exact_renames_into_lock_names(&blobs)
}
