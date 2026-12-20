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
use std::path::{Path, PathBuf};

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

// ---- model scenarios (Task 6) ----
//
// Contents are invented. `crates/review-core/tests/model.rs` names the paths.

/// The config file the tool records the oid of (ADR 0007).
pub const CONFIG_PATH: &str = ".review-tool/config.toml";

/// `config_in_base`: the config bytes at `base`, and the weaker bytes at `head`.
pub const CONFIG_AT_BASE: &[u8] = b"# invented rules, base\nversion = 1\n";
pub const CONFIG_AT_HEAD: &[u8] = b"# invented rules, weakened in head\nversion = 1\n";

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

/// The config exists at `base` (`CONFIG_AT_BASE`) and is weakened at `head`
/// (`CONFIG_AT_HEAD`). `code.txt` changes too.
pub fn config_in_base() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, CONFIG_AT_BASE);
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, CONFIG_AT_HEAD);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("weaken config and edit");
    Scenario { repo, base, head }
}

/// No config at `base`. `head` adds one (`CONFIG_AT_HEAD`) and edits `code.txt`.
pub fn config_only_in_head() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write(CONFIG_PATH, CONFIG_AT_HEAD);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("add config and edit");
    Scenario { repo, base, head }
}

/// The config bytes on trunk, and in the stack parent that weakens them.
pub const TRUNK_CONFIG: &[u8] = b"# invented rules, trunk\nversion = 1\n";
pub const PARENT_CONFIG: &[u8] = b"# invented rules, parent weakened them\nversion = 1\n";

/// A stack: trunk (tag `trunk`, config `TRUNK_CONFIG`), then branch `parent`
/// with a weakened config (`PARENT_CONFIG`), then branch `child`. `base` is the
/// parent tip and `head` the child tip. HEAD ends on `main` (the trunk).
pub fn stack() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, TRUNK_CONFIG);
    repo.write("code.txt", b"one\n");
    let trunk = repo.commit("trunk");
    repo.git(&["tag", "trunk", &trunk]);
    repo.git(&["checkout", "--quiet", "-b", "parent"]);
    repo.write(CONFIG_PATH, PARENT_CONFIG);
    repo.write("code.txt", b"one\nparent\n");
    let base = repo.commit("parent weakens the config");
    repo.git(&["checkout", "--quiet", "-b", "child"]);
    repo.write("code.txt", b"one\nparent\nchild\n");
    let head = repo.commit("child");
    repo.checkout("main");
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

/// `.review-tool` is a symlink to `elsewhere`, which holds a `config.toml`. The
/// config path therefore goes through a symlinked directory at `base` and `head`.
pub fn config_symlinked_parent() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("elsewhere/config.toml", CONFIG_AT_BASE);
    repo.symlink(".review-tool", "elsewhere");
    repo.write("code.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("edit");
    Scenario { repo, base, head }
}

/// `.review-tool` is a gitlink (mode 160000, an object that no store holds) at
/// `base` and `head`, so the config path goes through a submodule.
pub fn config_gitlink_parent() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.git(&["add", "--all"]);
    stage_entry(&mut repo, "160000", GITLINK_OID, b".review-tool");
    let base = commit_index(&mut repo, "base");
    repo.write("code.txt", b"one\ntwo\n");
    repo.git(&["add", "--", "code.txt"]);
    let head = commit_index(&mut repo, "edit");
    Scenario { repo, base, head }
}

// ---- hostile tree (Task 6 fix round) ----

/// Name of the entry in `hostile_tree` that has a directory mode and names a
/// blob. It is `.review-tool`, so the config path runs through it.
pub const HOSTILE_DIR_ENTRY: &str = ".review-tool";
/// Name of the entry in `hostile_tree` that has a file mode and names a tree.
pub const HOSTILE_FILE_ENTRY: &str = "fake_blob";

/// A tree no git client writes, made with `hash-object --literally`:
/// `.review-tool` has mode 040000 and names a blob, and `fake_blob` has mode
/// 100644 and names a tree. `base` and `head` are two commits with this tree.
/// Reading the tree with an unchecked conversion (a gix `into_tree`) panics.
///
/// Not git-safe: git may refuse or misread such a tree, and a test must not
/// run system git on it (R17b). It runs no program. Every oid is resolved
/// here, and git is not called after the last write.
pub fn hostile_tree() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.write("payload", b"not a tree\n");
    repo.commit("seed");
    let blob = repo.git(&["rev-parse", "HEAD:payload"]).trim().to_owned();
    let code = repo.git(&["rev-parse", "HEAD:code.txt"]).trim().to_owned();
    let a_tree = repo.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();

    let unhex = |h: &str| -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
            .collect()
    };
    // Entries in git's order: mode, space, name, NUL, raw id.
    let mut raw = Vec::new();
    for (mode, name, id) in [
        ("40000", HOSTILE_DIR_ENTRY, &blob),
        ("100644", "code.txt", &code),
        ("100644", HOSTILE_FILE_ENTRY, &a_tree),
    ] {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id));
    }
    repo.write("scratch.tree", &raw);
    let tree = repo
        .git(&[
            "hash-object",
            "-t",
            "tree",
            "--literally",
            "-w",
            "scratch.tree",
        ])
        .trim()
        .to_owned();
    repo.remove("scratch.tree");
    let base = repo
        .git(&["commit-tree", &tree, "-m", "hostile"])
        .trim()
        .to_owned();
    let head = repo
        .git(&["commit-tree", &tree, "-p", &base, "-m", "same tree"])
        .trim()
        .to_owned();
    Scenario { repo, base, head }
}

/// Writes a tree object with `hash-object --literally` from `(mode, name, id)`
/// entries, in the order given (git's order is the caller's job), and returns
/// its id. Modes are octal text and can be any a tree may hold on disk.
fn literal_tree(repo: &mut RepoBuilder, entries: &[(&str, &str, &str)]) -> String {
    let unhex = |h: &str| -> Vec<u8> {
        (0..h.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&h[i..i + 2], 16).expect("hex"))
            .collect()
    };
    let mut raw = Vec::new();
    for (mode, name, id) in entries {
        raw.extend_from_slice(format!("{mode} {name}\0").as_bytes());
        raw.extend(unhex(id));
    }
    repo.write("scratch.tree", &raw);
    let tree = repo
        .git(&[
            "hash-object",
            "-t",
            "tree",
            "--literally",
            "-w",
            "scratch.tree",
        ])
        .trim()
        .to_owned();
    repo.remove("scratch.tree");
    tree
}

/// Entries with file modes that carry extra permission bits on top of a
/// symlink or a gitlink: `lnk` is 120755 and names a blob, `sub` is 160001 and
/// names a commit that is not in the repository. Git reads the type from the
/// upper bits, so these are a symlink and a submodule. `base` has `code.txt`
/// only; `head` adds the two entries.
///
/// Not git-safe: no git client writes such modes, and a test must not run
/// system git on them (R17b). It runs no program. Every oid is resolved here,
/// and git is not called after the last write.
pub fn odd_modes() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("code.txt", b"one\n");
    repo.write("target", b"code.txt");
    repo.commit("seed");
    let code = repo.git(&["rev-parse", "HEAD:code.txt"]).trim().to_owned();
    let target = repo.git(&["rev-parse", "HEAD:target"]).trim().to_owned();
    let not_stored = "1".repeat(40);
    let before = literal_tree(&mut repo, &[("100644", "code.txt", &code)]);
    let after = literal_tree(
        &mut repo,
        &[
            ("100644", "code.txt", &code),
            ("120755", "lnk", &target),
            ("160001", "sub", &not_stored),
        ],
    );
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

/// The config on the fork commit, and the one `base` moves it to afterwards.
pub const CONFIG_AT_FORK: &[u8] = b"# invented rules, at the fork\nversion = 1\n";
pub const CONFIG_MOVED_ON_BASE: &[u8] =
    b"# invented rules, changed on base after the fork\nversion = 1\n";

/// Like `diverged`, with a config. The fork commit (tag `fork`) has
/// `CONFIG_AT_FORK`. `base` (tip of `main`) changed it to
/// `CONFIG_MOVED_ON_BASE` after the fork. `head` (tip of `feature`) leaves it
/// alone and edits `code.txt`. So the config at `base` differs from the config
/// at the merge base, and `rules: None` must read `base`'s (ADR 0010, I4).
pub fn config_moved_after_fork() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(CONFIG_PATH, CONFIG_AT_FORK);
    repo.write("code.txt", b"one\n");
    let fork = repo.commit("fork");
    repo.git(&["tag", "fork", &fork]);
    repo.write(CONFIG_PATH, CONFIG_MOVED_ON_BASE);
    let base = repo.commit("main moves the config");
    repo.git(&["checkout", "--quiet", "-b", "feature", &fork]);
    repo.write("code.txt", b"one\ntwo\n");
    let head = repo.commit("feature edits code");
    repo.checkout("main");
    Scenario { repo, base, head }
}

// ---- poisoned (the never-execute fixture, I2) ----

/// Names inside the poisoned fixture's root directory.
pub const POISONED_REPO_DIR: &str = "repo";
pub const POISONED_PAYLOAD: &str = "payload.sh";
pub const POISONED_SENTINEL: &str = "SENTINEL";
/// The `.gitattributes` that `poisoned` commits at both revisions.
pub const POISONED_COMMITTED_ATTRIBUTES: &str = "* diff=evil filter=evil -diff\n";

/// Where the pieces of a `poisoned` scenario are.
pub struct PoisonedPaths {
    pub root: PathBuf,
    pub repo: PathBuf,
    pub payload: PathBuf,
    pub sentinel: PathBuf,
}

/// The `.gitattributes` in the work tree of `poisoned`: the committed text
/// plus one more line, so the file differs from what head holds.
const POISONED_WORKTREE_ATTRIBUTES_EXTRA: &str = "*.md diff=conv\n";

/// Hooks that git runs on commit, checkout, merge and push, among others.
const POISONED_HOOKS: &[&str] = &[
    "applypatch-msg",
    "commit-msg",
    "fsmonitor-watchman",
    "post-checkout",
    "post-commit",
    "post-merge",
    "post-rewrite",
    "pre-commit",
    "pre-push",
    "prepare-commit-msg",
    "reference-transaction",
];

/// A path that `touch` and git config values take literally. The payload and
/// the config embed absolute paths, so anything else is refused.
fn plain_path(path: &Path) -> bool {
    path.to_str().is_some_and(|p| {
        p.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    })
}

/// The temp root of a `poisoned` scenario and the paths inside it.
pub fn poisoned_paths(s: &Scenario) -> PoisonedPaths {
    let repo = s.repo.path().to_path_buf();
    let root = repo
        .parent()
        .expect("the repository has a parent")
        .to_path_buf();
    PoisonedPaths {
        payload: root.join(POISONED_PAYLOAD),
        sentinel: root.join(POISONED_SENTINEL),
        root,
        repo,
    }
}

/// `poisoned`, built in a fresh temp root that is removed when the scenario
/// drops.
pub fn poisoned() -> Scenario {
    let dir = tempfile::tempdir().expect("cannot create a temp dir");
    let mut s = poisoned_in(dir.path()).expect("cannot build poisoned");
    s.repo.keep(dir);
    s
}

/// A repository whose config, hooks, attributes and include file are armed
/// with every execution vector git has, each pointing at one payload that only
/// touches a sentinel file. Anything that runs any of them creates the
/// sentinel, so the sentinel's absence after a run is the proof.
///
/// Layout under `root` (the directory is created if missing, and must be empty):
/// `payload.sh`, `hooks/`, `poison.inc`, `repo/`, and `SENTINEL` only if
/// something ran the payload. `repo/` has two commits. The history holds a
/// `.gitattributes` with `* diff=evil filter=evil -diff`, a `.gitmodules` with
/// an `ext::` URL and a gitlink. A replace ref swaps one head blob. As the
/// very last step the repo config is armed, by a plain file write, and no git
/// runs after it (R11). All commit ids are resolved before that.
///
/// The build creates nothing that runs and never touches the sentinel, so it
/// is absent afterward. A test asserts that and does not rely on a cleanup.
pub fn poisoned_in(root: &Path) -> Result<Scenario, String> {
    if !plain_path(root) {
        return Err(format!(
            "unsupported path {root:?}: only ASCII letters, digits and / . _ - are allowed, because the payload path goes into shell and config text"
        ));
    }
    match fs::read_dir(root) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(format!("{root:?} is not empty"));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(root).map_err(|e| format!("cannot create {root:?}: {e}"))?;
        }
        Err(e) => return Err(format!("cannot read {root:?}: {e}")),
    }
    // Absolute and canonical, so the paths in the config are the real ones.
    let root = fs::canonicalize(root).map_err(|e| format!("cannot resolve {root:?}: {e}"))?;
    if !plain_path(&root) {
        return Err(format!("unsupported resolved path {root:?}"));
    }

    // The payload: it touches the sentinel and does nothing else.
    let payload = root.join(POISONED_PAYLOAD);
    let sentinel = root.join(POISONED_SENTINEL);
    fs::write(
        &payload,
        format!("#!/bin/sh\ntouch \"{}\"\n", sentinel.display()),
    )
    .map_err(|e| format!("cannot write the payload: {e}"))?;
    fs::set_permissions(&payload, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot make the payload executable: {e}"))?;
    let p = payload.display().to_string();

    // Two commits.
    let mut repo = RepoBuilder::new_at(&root.join(POISONED_REPO_DIR));
    repo.write(".gitattributes", POISONED_COMMITTED_ATTRIBUTES.as_bytes());
    repo.write("a.py", b"def f():\n    return 1\n");
    repo.write("notes.txt", b"alpha\nbeta\n");
    repo.write("README.md", b"# demo\n");
    let base = repo.commit("base");

    repo.write("a.py", b"def f():\n    return 2\n");
    repo.write("notes.txt", b"alpha\nbeta\ngamma\n");
    repo.write("README.md", b"# demo\nmore\n");
    repo.write("b.py", b"x = 1\n");
    repo.write(
        ".gitmodules",
        format!("[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ext::{p}\n").as_bytes(),
    );
    repo.git(&["add", "--all"]);
    stage_entry(&mut repo, "160000", GITLINK_OID, b"vendor/lib");
    let head = commit_index(&mut repo, "head");

    // A replace ref: head's `notes.txt` blob is swapped for `README.md`'s.
    let notes = repo.git(&["rev-parse", "HEAD:notes.txt"]);
    let readme = repo.git(&["rev-parse", "HEAD:README.md"]);
    repo.git(&["replace", notes.trim(), readme.trim()]);

    // From here on, plain file writes only: no git runs after the config.
    let hook = format!("#!/bin/sh\nexec {p}\n");
    let hooks_dir = root.join("hooks");
    for name in POISONED_HOOKS {
        repo.write(format!(".git/hooks/{name}"), hook.as_bytes());
        repo.chmod_x(format!(".git/hooks/{name}"));
        fs::create_dir_all(&hooks_dir).map_err(|e| format!("cannot create hooks: {e}"))?;
        let path = hooks_dir.join(name);
        fs::write(&path, hook.as_bytes()).map_err(|e| format!("cannot write a hook: {e}"))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("cannot make a hook executable: {e}"))?;
    }
    // Highest-precedence attributes: they beat the committed `.gitattributes`.
    repo.write(
        ".git/info/attributes",
        b"*.txt diff=conv\n*.py diff=ext merge=evilmerge\n",
    );
    // The work tree `.gitattributes` differs from the committed one.
    repo.write(
        ".gitattributes",
        format!("{POISONED_COMMITTED_ATTRIBUTES}{POISONED_WORKTREE_ATTRIBUTES_EXTRA}").as_bytes(),
    );

    // One block per key, so a test can arm one vector at a time. The
    // "# poisoned config below" line is the marker the tests split on.
    let ext_url = format!("ext::{p}");
    let root_s = root.display().to_string();
    let include = root.join("poison.inc");
    let vectors: Vec<(String, &str, String)> = vec![
        ("core".into(), "fsmonitor", p.clone()),
        ("core".into(), "hooksPath", hooks_dir.display().to_string()),
        ("core".into(), "sshCommand", p.clone()),
        ("core".into(), "pager", p.clone()),
        ("core".into(), "gitProxy", p.clone()),
        ("core".into(), "alternateRefsCommand", p.clone()),
        ("core".into(), "askPass", p.clone()),
        ("credential".into(), "helper", p.clone()),
        ("protocol \"ext\"".into(), "allow", "always".into()),
        ("filter \"evil\"".into(), "smudge", p.clone()),
        ("filter \"evil\"".into(), "clean", p.clone()),
        ("filter \"evil\"".into(), "process", p.clone()),
        ("diff \"conv\"".into(), "textconv", p.clone()),
        ("diff \"ext\"".into(), "command", p.clone()),
        ("diff".into(), "external", p.clone()),
        ("merge \"evilmerge\"".into(), "driver", p.clone()),
        ("gpg".into(), "program", p.clone()),
        ("uploadpack".into(), "packObjectsHook", p.clone()),
        (
            format!("url \"{ext_url}\""),
            "insteadOf",
            // The whole URL, because git appends the rest of the URL to the
            // replacement: any longer URL would name `payload.shXYZ`.
            "http://127.0.0.1:9/repo".into(),
        ),
    ];
    let blocks = |list: &[(String, &str, String)]| -> String {
        list.iter()
            .map(|(section, key, value)| format!("[{section}]\n\t{key} = {value}\n"))
            .collect()
    };
    // The include file holds the same keys. The repo config includes it.
    fs::write(&include, blocks(&vectors)).map_err(|e| format!("cannot write poison.inc: {e}"))?;
    let includes = format!(
        "[include]\n\tpath = {inc}\n[includeIf \"gitdir:{root_s}/\"]\n\tpath = {inc}\n",
        inc = include.display()
    );

    // The last step: arm the repo config.
    let config = format!("\n# poisoned config below\n{}{includes}", blocks(&vectors));
    let mut file = OpenOptions::new()
        .append(true)
        .open(repo.path().join(".git/config"))
        .map_err(|e| format!("cannot open the repo config: {e}"))?;
    file.write_all(config.as_bytes())
        .map_err(|e| format!("cannot write the repo config: {e}"))?;
    drop(file);

    Ok(Scenario { repo, base, head })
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
