//! Named fixture scenarios for the repository-open and file-change tests.
//!
//! Scenarios that `Repo::open` accepts are listed in `openable_scenarios`.
//! The ones it must refuse (`with_alternates`, `shallow`) are exported by name
//! only. `sha256` and `reftable` are exported by name, and listed only if the
//! engine reads them correctly.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::{RepoBuilder, Scenario};

/// File that the `config_trap` script creates if anything ever runs it. It sits
/// in the repository directory, next to the script.
pub const TRAP_SENTINEL: &str = "TRAP_SENTINEL";

/// Path and bytes of the file that `replace_ref` replaces. `read_at` must
/// return these bytes, not the replacement's.
pub const REPLACE_PATH: &str = "f.txt";
pub const REPLACE_ORIGINAL: &[u8] = b"original bytes\n";

/// Path and bytes at `head` in `sha256`, `reftable`, `annotated_tag` and the
/// other two-commit scenarios.
pub const BASIC_PATH: &str = "a.txt";
pub const BASIC_HEAD_BYTES: &[u8] = b"one\nmore\n";

/// Two commits: `a.txt` changes and `dir/b.txt` appears.
fn two_commits(repo: &mut RepoBuilder) -> (String, String) {
    repo.write(BASIC_PATH, b"one\n");
    let base = repo.commit("first");
    repo.write(BASIC_PATH, BASIC_HEAD_BYTES);
    repo.write("dir/b.txt", b"two\n");
    let head = repo.commit("second");
    (base, head)
}

/// A repository whose local config names a harmless script for every setting
/// that could run a program, plus an `[include]`. The script only touches
/// `TRAP_SENTINEL` in the repository directory. The config is written as the
/// very last step, with no git call after it, so building the fixture runs
/// nothing either.
pub fn config_trap() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (base, head) = two_commits(&mut repo);

    let dir = repo.path().to_path_buf();
    let script = dir.join("trap.sh");
    let include = dir.join("trap.inc");
    repo.write(
        "trap.sh",
        format!("#!/bin/sh\ntouch \"$(dirname \"$0\")/{TRAP_SENTINEL}\"\n").as_bytes(),
    );
    repo.chmod_x("trap.sh");
    repo.write("trap.inc", b"[trap]\n\tincluded = yes\n");

    let config = format!(
        "[core]\n\tfsmonitor = {script}\n\thooksPath = {dir}\n\teditor = {script}\n\
         [diff \"x\"]\n\ttextconv = {script}\n\
         [filter \"y\"]\n\tsmudge = {script}\n\
         [user]\n\tname = Trap Name\n\
         [include]\n\tpath = {include}\n",
        script = script.display(),
        dir = dir.display(),
        include = include.display(),
    );
    let mut file = OpenOptions::new()
        .append(true)
        .open(dir.join(".git/config"))
        .expect("cannot open the repo config");
    file.write_all(config.as_bytes())
        .expect("cannot write the repo config");
    drop(file);

    Scenario { repo, base, head }
}

/// `f.txt` holds `REPLACE_ORIGINAL` at `head`, and `refs/replace/` swaps its
/// blob for a different one.
pub fn replace_ref() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("seed.txt", b"seed\n");
    let base = repo.commit("first");
    repo.write(REPLACE_PATH, REPLACE_ORIGINAL);
    repo.write("other.txt", b"a different and longer replacement blob\n");
    let head = repo.commit("second");
    let original = repo.git(&["rev-parse", &format!("HEAD:{REPLACE_PATH}")]);
    let other = repo.git(&["rev-parse", "HEAD:other.txt"]);
    repo.git(&["replace", original.trim(), other.trim()]);
    Scenario { repo, base, head }
}

/// An empty donor object store, named in `objects/info/alternates`.
pub fn with_alternates() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (base, head) = two_commits(&mut repo);
    repo.git(&["init", "--quiet", "--bare", "--template=", "donor.git"]);
    let donor = repo.path().join("donor.git/objects");
    write_alternates(repo.path(), &donor);
    Scenario { repo, base, head }
}

fn write_alternates(repo: &Path, donor_objects: &Path) {
    let file = repo.join(".git/objects/info/alternates");
    fs::create_dir_all(file.parent().unwrap()).expect("cannot create objects/info");
    fs::write(file, format!("{}\n", donor_objects.display())).expect("cannot write alternates");
}

/// A depth-1 fetch of a three-commit fixture into the repository, so the
/// `shallow` file exists. `base` and `head` are both the one commit it holds.
/// (Fetch, not clone: the builder owns the initialized directory.)
pub fn shallow() -> Scenario {
    let mut source = RepoBuilder::new();
    source.write("a.txt", b"one\n");
    source.commit("first");
    source.write("a.txt", b"two\n");
    source.commit("second");
    source.write("a.txt", b"three\n");
    let tip = source.commit("third");

    let mut repo = RepoBuilder::new();
    let url = format!("file://{}", source.path().display());
    repo.git(&[
        "fetch",
        "--quiet",
        "--update-head-ok",
        "--depth",
        "1",
        &url,
        "main:main",
    ]);
    Scenario {
        repo,
        base: tip.clone(),
        head: tip,
    }
}

/// A SHA-256 repository with two commits.
pub fn sha256() -> Scenario {
    let mut repo = RepoBuilder::new_with_init(&["--object-format=sha256"]);
    let (base, head) = two_commits(&mut repo);
    Scenario { repo, base, head }
}

/// A repository with the reftable ref backend and two commits.
pub fn reftable() -> Scenario {
    let mut repo = RepoBuilder::new_with_init(&["--ref-format=reftable"]);
    let (base, head) = two_commits(&mut repo);
    Scenario { repo, base, head }
}

/// Tag `v1` is an annotated tag object that points at `head`.
pub fn annotated_tag() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (base, head) = two_commits(&mut repo);
    repo.git(&["tag", "-a", "v1", "-m", "release", &head]);
    Scenario { repo, base, head }
}

/// `base` is the tip of `main`, `head` the tip of `feature`. Both branch from
/// one fork commit, which has the lightweight tag `fork`. HEAD ends on `main`.
pub fn diverged() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"fork\n");
    let fork = repo.commit("fork");
    repo.git(&["tag", "fork", &fork]);
    repo.write("main.txt", b"main side\n");
    let base = repo.commit("main work");
    repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
    repo.write("feature.txt", b"feature side\n");
    let head = repo.commit("feature work");
    repo.checkout("main");
    Scenario { repo, base, head }
}

/// `base` is a root commit on `main`, `head` a second root commit on `other`.
pub fn unrelated() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("a.txt", b"one\n");
    let base = repo.commit("main root");
    repo.git(&["checkout", "--quiet", "--orphan", "other"]);
    repo.git(&["rm", "-r", "-f", "--quiet", "."]);
    repo.write("z.txt", b"unrelated\n");
    let head = repo.commit("other root");
    repo.checkout("main");
    Scenario { repo, base, head }
}

/// Hex of `bytes`, lowercase.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `diverged`, plus a commit-graph file that lies: it says the feature tip's
/// parent is the main tip, so a reader that trusts the cache finds the main tip
/// as the merge base instead of the fork commit (tag `fork`). The file is
/// patched by plain file write as the last step, with no git call after it
/// (R11). Git itself ignores nothing here: only the cache is wrong.
pub fn lying_commit_graph() -> Scenario {
    let mut scenario = diverged();
    scenario.repo.git(&["commit-graph", "write", "--reachable"]);
    let file = scenario.repo.path().join(".git/objects/info/commit-graph");
    let mut data = fs::read(&file).expect("cannot read the commit-graph");

    // Header: 4 bytes signature, version, hash version, chunk count, base
    // graph count. Then 12-byte chunk entries: 4-byte id, 8-byte offset.
    let chunks = usize::from(data[6]);
    let (mut oidl, mut cdat) = (0, 0);
    for i in 0..=chunks {
        let entry = 8 + 12 * i;
        let offset = u64::from_be_bytes(data[entry + 4..entry + 12].try_into().unwrap());
        match &data[entry..entry + 4] {
            b"OIDL" => oidl = offset as usize,
            b"CDAT" => cdat = offset as usize,
            _ => {}
        }
    }
    // Three commits, SHA-1 (20-byte ids), sorted by id. A CDAT record is the
    // tree id, two parent indexes, then generation and time words: 36 bytes.
    let ids: Vec<String> = (0..3)
        .map(|i| hex(&data[oidl + 20 * i..oidl + 20 * (i + 1)]))
        .collect();
    let main_at = ids.iter().position(|id| *id == scenario.base).unwrap();
    let feature_at = ids.iter().position(|id| *id == scenario.head).unwrap();
    let feature = cdat + 36 * feature_at;
    let main = cdat + 36 * main_at;
    data[feature + 20..feature + 24].copy_from_slice(&(main_at as u32).to_be_bytes());
    // Keep the generation numbers plausible: feature one above main.
    let main_gen = u32::from_be_bytes(data[main + 28..main + 32].try_into().unwrap()) >> 2;
    let low_bits = u32::from_be_bytes(data[feature + 28..feature + 32].try_into().unwrap()) & 3;
    data[feature + 28..feature + 32]
        .copy_from_slice(&(((main_gen + 1) << 2) | low_bits).to_be_bytes());

    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("cannot chmod");
    fs::write(&file, &data).expect("cannot write the commit-graph");
    scenario
}

/// A repository with `info/grafts` in the git directory. The file turns the
/// head commit into a root, in the old grafts format.
pub fn with_grafts() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (base, head) = two_commits(&mut repo);
    repo.write(".git/info/grafts", format!("{head}\n").as_bytes());
    Scenario { repo, base, head }
}

// ---- file-level change scenarios (Task 4) ----
//
// Each has a seed commit (`base`) and one change commit (`head`). Contents are
// invented. The test file `crates/review-core/tests/changes.rs` names the paths.

/// The id of a submodule commit that no object store holds.
pub const GITLINK_OID: &str = "1111111111111111111111111111111111111111";

/// The id of the empty blob.
pub const EMPTY_BLOB_OID: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

/// `n` lines that start with `tag`, so files with different tags share no
/// line. Line `edit` (1-based), if given, is changed.
fn numbered(tag: &str, n: usize, edit: Option<usize>) -> Vec<u8> {
    (1..=n)
        .map(|i| {
            if edit == Some(i) {
                format!("{tag} line {i} EDITED\n")
            } else {
                format!("{tag} line {i}\n")
            }
        })
        .collect::<String>()
        .into_bytes()
}

/// Stages one index entry with git's plumbing: no work tree file is needed,
/// and the name may be any bytes except NUL.
fn stage_entry(repo: &mut RepoBuilder, mode: &str, oid: &str, path: &[u8]) {
    let mut spec = format!("{mode},{oid},").into_bytes();
    spec.extend_from_slice(path);
    repo.git(&[
        OsStr::new("update-index"),
        OsStr::new("--add"),
        OsStr::new("--cacheinfo"),
        OsStr::from_bytes(&spec),
    ]);
}

/// Commits what is in the index, with no `add --all` (which would unstage an
/// entry that has no work tree file). Advances the commit clock like `commit`.
fn commit_index(repo: &mut RepoBuilder, msg: &str) -> String {
    repo.git(&["commit", "--quiet", "--allow-empty", "-m", msg]);
    let oid = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.commits += 1;
    oid
}

/// Writes a blob of `bytes` into the object store and returns its id.
fn hash_blob(repo: &mut RepoBuilder, bytes: &[u8]) -> String {
    repo.write("scratch.tmp", bytes);
    let oid = repo
        .git(&["hash-object", "-w", "scratch.tmp"])
        .trim()
        .to_owned();
    repo.remove("scratch.tmp");
    oid
}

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
