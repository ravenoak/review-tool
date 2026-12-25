//! Scenarios about what changed between two commits: renames, modes, binary
//! files, odd paths and the like.

use super::hostile::literal_tree;
use super::{GITLINK_OID, commit_index, hash_blob, numbered, stage_entry};
use crate::{RepoBuilder, Scenario};

/// `a.txt` (20 lines) becomes `renamed_a.txt` with the same bytes.
pub fn rename_pure() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", &numbered("alpha", 20, None));
    let base = repo.commit("base");
    repo.remove("a.txt");
    repo.write("renamed_a.txt", &numbered("alpha", 20, None));
    let head = repo.commit("rename");
    Scenario { repo, base, head }
}

/// `b.txt` (20 lines) becomes `b2.txt` with line 7 edited.
pub fn rename_edit() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("b.txt", &numbered("beta", 20, None));
    let base = repo.commit("base");
    repo.remove("b.txt");
    repo.write("b2.txt", &numbered("beta", 20, Some(7)));
    let head = repo.commit("rename and edit");
    Scenario { repo, base, head }
}

/// `mode.sh` becomes executable. Its bytes do not change.
pub fn mode_only() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("mode.sh", b"#!/bin/sh\necho hi\n");
    let base = repo.commit("base");
    repo.chmod_x("mode.sh");
    let head = repo.commit("chmod");
    Scenario { repo, base, head }
}

/// `modeedit.sh` becomes executable and gains a line.
pub fn mode_and_edit() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("modeedit.sh", b"#!/bin/sh\necho hi\n");
    let base = repo.commit("base");
    repo.write("modeedit.sh", b"#!/bin/sh\necho hi\necho more\n");
    repo.chmod_x("modeedit.sh");
    let head = repo.commit("chmod and edit");
    Scenario { repo, base, head }
}

/// `empty.txt`, zero bytes, is added.
pub fn empty_file_added() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("seed.txt", b"seed\n");
    let base = repo.commit("base");
    repo.write("empty.txt", b"");
    let head = repo.commit("add empty");
    Scenario { repo, base, head }
}

/// `link` is added, a symlink to `seed.txt`.
pub fn symlink_added() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("seed.txt", b"seed\n");
    let base = repo.commit("base");
    repo.symlink("link", "seed.txt");
    let head = repo.commit("add symlink");
    Scenario { repo, base, head }
}

/// `swap` is a regular file at `base` and a symlink at `head`.
pub fn file_to_symlink() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("swap", b"plain file\n");
    let base = repo.commit("base");
    repo.remove("swap");
    repo.symlink("swap", "elsewhere");
    let head = repo.commit("file to symlink");
    Scenario { repo, base, head }
}

/// `sub` is added as a gitlink (mode 160000) to `GITLINK_OID`, which is not in
/// the object store.
pub fn submodule_added() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("seed.txt", b"seed\n");
    let base = repo.commit("base");
    stage_entry(&mut repo, "160000", GITLINK_OID, b"sub");
    let head = commit_index(&mut repo, "add submodule");
    Scenario { repo, base, head }
}

/// `gone.txt` is deleted. `keep.txt` stays.
pub fn deleted() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("keep.txt", b"keep\n");
    repo.write("gone.txt", b"gone\n");
    let base = repo.commit("base");
    repo.remove("gone.txt");
    let head = repo.commit("delete");
    Scenario { repo, base, head }
}

/// `blob.bin` holds NUL bytes at both revisions and changes between them.
pub fn binary_modified() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("blob.bin", b"\x00\x01\x02\x03binary\x00");
    let base = repo.commit("base");
    repo.write("blob.bin", b"\x00\x01\x02\x04binary\x00\xff");
    let head = repo.commit("edit binary");
    Scenario { repo, base, head }
}

/// Six files `src0.txt` to `src5.txt` (20 distinct lines each) become `dst0.txt`
/// to `dst5.txt`, each with line 3 edited, so every rename is a fuzzy one.
pub fn many_renames() -> Scenario {
    let mut repo = RepoBuilder::new();
    for i in 0..6 {
        repo.write(format!("src{i}.txt"), &numbered(&format!("m{i}"), 20, None));
    }
    let base = repo.commit("base");
    for i in 0..6 {
        repo.remove(format!("src{i}.txt"));
        repo.write(
            format!("dst{i}.txt"),
            &numbered(&format!("m{i}"), 20, Some(3)),
        );
    }
    let head = repo.commit("rename six");
    Scenario { repo, base, head }
}

/// `olddir/one.txt` and `olddir/two.txt` move to `newdir/`, unchanged. gix
/// also reports the directory itself as renamed.
pub fn directory_rename() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("olddir/one.txt", &numbered("one", 10, None));
    repo.write("olddir/two.txt", &numbered("two", 10, None));
    let base = repo.commit("base");
    repo.remove("olddir/one.txt");
    repo.remove("olddir/two.txt");
    repo.write("newdir/one.txt", &numbered("one", 10, None));
    repo.write("newdir/two.txt", &numbered("two", 10, None));
    let head = repo.commit("move directory");
    Scenario { repo, base, head }
}

/// `x` is a file at `base` and a directory (holding `q`) at `head`. `y` is a
/// directory (holding `z`) at `base` and a file at `head`.
pub fn dir_file_swap() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("x", b"x was a file\n");
    repo.write("y/z", b"z was in a directory\n");
    let base = repo.commit("base");
    repo.git(&["rm", "--quiet", "-r", "x", "y"]);
    repo.write("x/q", b"q is in a directory\n");
    repo.write("y", b"y is a file\n");
    let head = repo.commit("swap files and directories");
    Scenario { repo, base, head }
}

/// Three added names that are awkward as text: a newline, an ESC, and a byte
/// (0xff) that is not UTF-8. The last cannot exist on a macOS disk, so it is
/// staged through the index directly.
pub fn raw_byte_path() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("plain.txt", b"plain\n");
    let base = repo.commit("base");
    repo.write("a\nb", b"newline\n");
    repo.write("esc\x1bn", b"escape\n");
    repo.git(&["add", "--all"]);
    let blob = hash_blob(&mut repo, b"not utf-8\n");
    stage_entry(&mut repo, "100644", &blob, b"bad\xffn");
    let head = commit_index(&mut repo, "add odd names");
    Scenario { repo, base, head }
}

/// `.gitattributes` at `base` marks every file `-diff -text filter=evil`.
/// `crlf.txt` (20 lines, CRLF endings) becomes `lf.txt` with the same lines and
/// LF endings. Read as text, the two are about 93 percent alike, because
/// rename scoring ignores a CR before an LF. Read as binary (what `-diff` asks for),
/// every line differs. The tool must not read the attributes, so it scores
/// them as text.
pub fn attributes_in_base() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(".gitattributes", b"* -diff -text filter=evil\n");
    let lf = numbered("gamma", 20, None);
    let crlf = String::from_utf8(lf.clone()).unwrap().replace('\n', "\r\n");
    repo.write("crlf.txt", crlf.as_bytes());
    let base = repo.commit("base");
    repo.remove("crlf.txt");
    repo.write("lf.txt", &lf);
    let head = repo.commit("change line endings and rename");
    Scenario { repo, base, head }
}

/// `empty.txt` (zero bytes) becomes `empty2.txt`. Git does not pair empty files
/// as a rename, and neither does this tool.
pub fn empty_file_renamed() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("empty.txt", b"");
    repo.write("seed.txt", b"seed\n");
    let base = repo.commit("base");
    repo.remove("empty.txt");
    repo.write("empty2.txt", b"");
    let head = repo.commit("rename empty file");
    Scenario { repo, base, head }
}

/// Three files move from `x/` to `y/` keeping their names (`f0.txt` to
/// `f2.txt`), and three move from `p0.txt`..`p2.txt` to `q0.txt`..`q2.txt`.
/// Every one of the six also has line 3 edited, so all are fuzzy renames. With
/// a low rename limit the `p`/`q` files exceed it, while the `x`/`y` pairs
/// share a basename and are paired before the limit applies.
pub fn basename_and_limit() -> Scenario {
    let mut repo = RepoBuilder::new();
    for i in 0..3 {
        repo.write(format!("x/f{i}.txt"), &numbered(&format!("x{i}"), 20, None));
        repo.write(format!("p{i}.txt"), &numbered(&format!("p{i}"), 20, None));
    }
    let base = repo.commit("base");
    for i in 0..3 {
        repo.remove(format!("x/f{i}.txt"));
        repo.write(
            format!("y/f{i}.txt"),
            &numbered(&format!("x{i}"), 20, Some(3)),
        );
        repo.remove(format!("p{i}.txt"));
        repo.write(
            format!("q{i}.txt"),
            &numbered(&format!("p{i}"), 20, Some(3)),
        );
    }
    let head = repo.commit("move and rename");
    Scenario { repo, base, head }
}

/// `latin.txt` has a byte (0xe9) that is not UTF-8 in every version, and one
/// line changes.
pub fn non_utf8() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("latin.txt", b"caf\xe9 one\ntwo\nthree\n");
    let base = repo.commit("base");
    repo.write("latin.txt", b"caf\xe9 one\ntwo\nthree EDITED\n");
    let head = repo.commit("edit non-utf8");
    Scenario { repo, base, head }
}

/// A Git LFS pointer file (the spec's three lines) for `oid_digit` repeated.
fn lfs_pointer_bytes(oid_digit: char, size: u32) -> Vec<u8> {
    format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize {size}\n",
        oid_digit.to_string().repeat(64)
    )
    .into_bytes()
}

/// `asset.dat` is an LFS pointer at both revisions, with another target at `head`.
pub fn lfs_pointer() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("asset.dat", &lfs_pointer_bytes('a', 1234));
    let base = repo.commit("base");
    repo.write("asset.dat", &lfs_pointer_bytes('b', 5678));
    let head = repo.commit("retarget pointer");
    Scenario { repo, base, head }
}

/// `big.txt` (50 lines, line 25 edited) is a few hundred bytes, and `small.txt`
/// is under 10 bytes in both versions. With `max_blob_bytes = 10` only `big.txt`
/// is too large.
pub fn large_blob() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("big.txt", &numbered("big", 50, None));
    repo.write("small.txt", b"tiny\n");
    let base = repo.commit("base");
    repo.write("big.txt", &numbered("big", 50, Some(25)));
    repo.write("small.txt", b"tiny2\n");
    let head = repo.commit("edit both");
    Scenario { repo, base, head }
}

/// The path of `bidi`: it holds U+202E (right-to-left override).
pub const BIDI_PATH: &str = "bidi\u{202e}name.txt";

/// `bidi` with or without U+202E in the edited line. The path always has it.
pub fn bidi_variant(with_bidi: bool) -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(BIDI_PATH, b"let who = \"user\";\n// end\n");
    let base = repo.commit("base");
    let mark = if with_bidi { "\u{202e}" } else { "" };
    repo.write(
        BIDI_PATH,
        format!("let who = \"admin{mark}\";\n// end\n").as_bytes(),
    );
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}

/// A line in the content and a name with U+202E (a Trojan Source shape).
pub fn bidi() -> Scenario {
    bidi_variant(true)
}

/// Three files whose names are awkward as text (a newline, an ESC, and a 0xff
/// byte that is not UTF-8) exist at `base` and have line 2 edited at `head`.
/// The 0xff name cannot exist on a macOS disk, so every version of it is staged
/// through the index.
pub fn odd_paths() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a\nb", b"one\ntwo\nthree\n");
    repo.write("esc\x1bn", b"one\ntwo\nthree\n");
    repo.git(&["add", "--all"]);
    let blob = hash_blob(&mut repo, b"one\ntwo\nthree\n");
    stage_entry(&mut repo, "100644", &blob, b"bad\xffn");
    let base = commit_index(&mut repo, "base");

    repo.write("a\nb", b"one\ntwo EDITED\nthree\n");
    repo.write("esc\x1bn", b"one\ntwo EDITED\nthree\n");
    repo.git(&["add", "--", "a\nb", "esc\x1bn"]);
    let blob = hash_blob(&mut repo, b"one\ntwo EDITED\nthree\n");
    stage_entry(&mut repo, "100644", &blob, b"bad\xffn");
    let head = commit_index(&mut repo, "edit odd names");
    Scenario { repo, base, head }
}

/// `rep.txt` holds the block `k1 k2 k3 k4 k5 k6` twice, apart. `head` inserts
/// one line between `k3` and `k4` in both blocks, so the file has two hunks
/// with the same fingerprint (same edit, same context).
pub fn identical() -> Scenario {
    let block = |tag: &str, with_insert: bool| -> String {
        let mut text = format!("{tag} start\nk1\nk2\nk3\n");
        if with_insert {
            text.push_str("inserted\n");
        }
        text.push_str(&format!("k4\nk5\nk6\n{tag} end\n"));
        text
    };
    let mut repo = RepoBuilder::new();
    repo.write(
        "rep.txt",
        format!("{}{}", block("first", false), block("second", false)).as_bytes(),
    );
    let base = repo.commit("base");
    repo.write(
        "rep.txt",
        format!("{}{}", block("first", true), block("second", true)).as_bytes(),
    );
    let head = repo.commit("insert twice");
    Scenario { repo, base, head }
}

/// The paths of `eq_classes` that are renamed or chmod-ed with the same bytes.
/// Both blob ids are equal for each, so no line diff is needed, but the kind
/// of the file still counts (R33).
///
/// * `bin_old.dat` to `bin_new.dat`: a binary, renamed.
/// * `mode_bin.dat`: a binary, 100644 to 100755.
/// * `ptr_old.dat` to `ptr_new.dat`: an LFS pointer, renamed.
/// * `latin_old.txt` to `latin_new.txt`: text with a byte that is not UTF-8.
/// * `text_old.txt` to `text_new.txt`: plain text, renamed. No entry.
/// * `mode_txt.sh`: plain text, 100644 to 100755. No entry.
/// * `big_old.txt` to `big_new.txt`: about 600 bytes, so over a cap of 300.
pub fn eq_classes() -> Scenario {
    let mut repo = RepoBuilder::new();
    let binary: &[u8] = b"\x00\x01\x02 binary payload \x03\n";
    let mode_binary: &[u8] = b"\x00\x09 another binary \x04\n";
    let pointer = lfs_pointer_bytes('c', 4321);
    let latin: &[u8] = b"caf\xe9 au lait\nsecond\n";
    let text = numbered("text", 4, None);
    let big = numbered("big", 40, None);
    repo.write("bin_old.dat", binary);
    repo.write("mode_bin.dat", mode_binary);
    repo.write("ptr_old.dat", &pointer);
    repo.write("latin_old.txt", latin);
    repo.write("text_old.txt", &text);
    repo.write("mode_txt.sh", b"#!/bin/sh\necho eq\n");
    repo.write("big_old.txt", &big);
    let base = repo.commit("base");
    for old in [
        "bin_old.dat",
        "ptr_old.dat",
        "latin_old.txt",
        "text_old.txt",
        "big_old.txt",
    ] {
        repo.remove(old);
    }
    repo.write("bin_new.dat", binary);
    repo.write("ptr_new.dat", &pointer);
    repo.write("latin_new.txt", latin);
    repo.write("text_new.txt", &text);
    repo.write("big_new.txt", &big);
    repo.chmod_x("mode_bin.dat");
    repo.chmod_x("mode_txt.sh");
    let head = repo.commit("rename and chmod with the same bytes");
    Scenario { repo, base, head }
}

/// Head adds a `.gitattributes` with `*.py -diff` and edits `a.py`. git would
/// treat `a.py` as binary then. The tool ignores attributes, so it must not.
pub fn attributes_in_head() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(
        "a.py",
        b"def f():\n    return 1\n\ndef g():\n    return 2\n",
    );
    repo.write("notes.txt", b"alpha\n");
    let base = repo.commit("base");
    repo.write(".gitattributes", b"*.py -diff\n");
    repo.write(
        "a.py",
        b"def f():\n    return 10\n\ndef g():\n    return 20\n",
    );
    let head = repo.commit("hide python from git, and edit it");
    Scenario { repo, base, head }
}

/// `paths` files (`p0000.txt`, `p0001.txt`, ...) that all hold the very same
/// two blobs: `lines` lines at `base`, the same lines with three edits at
/// `head`. For scale tests of the work that is done once per blob pair. The
/// trees are written with plumbing, so the files cost one object each and no
/// work tree.
pub fn shared_blob_pair(paths: usize, lines: usize) -> Scenario {
    let mut repo = RepoBuilder::new();
    // Three edits far apart: three line hunks.
    let edited = [lines / 4 + 1, lines / 2 + 1, lines * 3 / 4 + 1];
    let text = |with_edits: bool| -> Vec<u8> {
        (1..=lines)
            .map(|i| {
                if with_edits && edited.contains(&i) {
                    format!("shared line {i} EDITED\n")
                } else {
                    format!("shared line {i}\n")
                }
            })
            .collect::<String>()
            .into_bytes()
    };
    let old = hash_blob(&mut repo, &text(false));
    let new = hash_blob(&mut repo, &text(true));
    let names: Vec<String> = (0..paths).map(|i| format!("p{i:04}.txt")).collect();
    let tree = |repo: &mut RepoBuilder, oid: &str| {
        let entries: Vec<(&str, &str, &str)> =
            names.iter().map(|n| ("100644", n.as_str(), oid)).collect();
        literal_tree(repo, &entries)
    };
    let (before, after) = (tree(&mut repo, &old), tree(&mut repo, &new));
    let base = repo
        .git(&["commit-tree", &before, "-m", "base"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &after, "-p", &base, "-m", "head"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}
