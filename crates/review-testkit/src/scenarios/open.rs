//! Scenarios about the repository itself: its state, refs and config.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::two_commits;
use crate::{RepoBuilder, Scenario};

/// File that the `config_trap` script creates if anything ever runs it. It sits
/// in the repository directory, next to the script.
pub const TRAP_SENTINEL: &str = "TRAP_SENTINEL";

/// Path and bytes of the file that `replace_ref` replaces. `read_at` must
/// return these bytes, not the replacement's.
pub const REPLACE_PATH: &str = "f.txt";
pub const REPLACE_ORIGINAL: &[u8] = b"original bytes\n";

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

    let repo = RepoBuilder::new();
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

/// A bare repository (no work tree, `HEAD` and `objects` at the top) with the
/// two commits of `sha256` and `reftable`. Built by fetching into an empty bare
/// repository, so it has no `.git` entry.
pub fn bare() -> Scenario {
    let mut source = RepoBuilder::new();
    let (base, head) = two_commits(&mut source);

    let repo = RepoBuilder::new_with_init(&["--bare"]);
    let url = format!("file://{}", source.path().display());
    repo.git(&["fetch", "--quiet", &url, "main:main"]);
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
    let scenario = diverged();
    scenario.repo.git(&["commit-graph", "write", "--reachable"]);
    let file = scenario.repo.path().join(".git/objects/info/commit-graph");
    let mut data = fs::read(&file).expect("cannot read the commit-graph");
    lie_about_parent(&mut data, &scenario.base, &scenario.head)
        .unwrap_or_else(|e| panic!("lying_commit_graph: {e}"));
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).expect("cannot chmod");
    fs::write(&file, &data).expect("cannot write the commit-graph");
    scenario
}

/// Rewrites commit-graph bytes so that `head`'s first parent is `base`. Only
/// for a SHA-1 graph of exactly three commits: the offsets below are 20-byte
/// ids. Any other shape is an error that says so, never an out-of-range index.
fn lie_about_parent(data: &mut [u8], base: &str, head: &str) -> Result<(), String> {
    const IDS: usize = 3;
    const ID_LEN: usize = 20;
    const RECORD: usize = 36;
    if data.len() < 8 || &data[..4] != b"CGPH" {
        return Err("the file is not a commit-graph".to_owned());
    }
    // Header: 4 bytes signature, version, hash version, chunk count, base
    // graph count. Then 12-byte chunk entries: 4-byte id, 8-byte offset.
    if data[5] != 1 {
        return Err(format!(
            "this graph uses hash version {} (SHA-256 is 2), and the patch only knows SHA-1 \
             (20-byte ids)",
            data[5]
        ));
    }
    let chunks = usize::from(data[6]);
    let (mut oidl, mut cdat) = (0, 0);
    for i in 0..=chunks {
        let entry = 8 + 12 * i;
        let end = entry + 12;
        let Some(chunk) = data.get(entry..end) else {
            return Err("the chunk table is cut short".to_owned());
        };
        let offset = u64::from_be_bytes(chunk[4..12].try_into().expect("8 bytes"));
        let offset = usize::try_from(offset).map_err(|_| "a chunk offset is too large")?;
        match &chunk[..4] {
            b"OIDL" => oidl = offset,
            b"CDAT" => cdat = offset,
            _ => {}
        }
    }
    // Sorted by id. A CDAT record is the tree id, two parent indexes, then
    // generation and time words.
    let ids: Vec<String> = (0..IDS)
        .map(|i| {
            data.get(oidl + ID_LEN * i..oidl + ID_LEN * (i + 1))
                .map(hex)
                .ok_or_else(|| "the commit list is cut short".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let at = |id: &str| {
        ids.iter()
            .position(|found| found == id)
            .ok_or_else(|| format!("{id} is not one of the {IDS} commits in the graph"))
    };
    let (main_at, feature_at) = (at(base)?, at(head)?);
    let feature = cdat + RECORD * feature_at;
    let main = cdat + RECORD * main_at;
    if data.len() < feature.max(main) + RECORD {
        return Err("the commit data is cut short".to_owned());
    }
    let main_at = u32::try_from(main_at).expect("at most three");
    data[feature + 20..feature + 24].copy_from_slice(&main_at.to_be_bytes());
    // Keep the generation numbers plausible: feature one above main.
    let main_gen = u32::from_be_bytes(data[main + 28..main + 32].try_into().expect("4 bytes")) >> 2;
    let low_bits = u32::from_be_bytes(
        data[feature + 28..feature + 32]
            .try_into()
            .expect("4 bytes"),
    ) & 3;
    data[feature + 28..feature + 32]
        .copy_from_slice(&(((main_gen + 1) << 2) | low_bits).to_be_bytes());
    Ok(())
}

/// A repository with `info/grafts` in the git directory. The file turns the
/// head commit into a root, in the old grafts format.
pub fn with_grafts() -> Scenario {
    let mut repo = RepoBuilder::new();
    let (base, head) = two_commits(&mut repo);
    repo.write(".git/info/grafts", format!("{head}\n").as_bytes());
    Scenario { repo, base, head }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{RepoBuilder, lie_about_parent, two_commits};

    #[test]
    fn lying_about_a_sha256_commit_graph_says_it_is_sha1_only() {
        let mut repo = RepoBuilder::new_with_init(&["--object-format=sha256"]);
        let (base, head) = two_commits(&mut repo);
        repo.git(&["commit-graph", "write", "--reachable"]);
        let mut data = fs::read(repo.path().join(".git/objects/info/commit-graph")).unwrap();
        let err = lie_about_parent(&mut data, &base, &head).unwrap_err();
        assert!(err.contains("SHA-256") && err.contains("SHA-1"), "{err}");
    }

    #[test]
    fn lying_about_something_that_is_not_a_commit_graph_is_an_error() {
        let err = lie_about_parent(&mut [0u8; 4], "a", "b").unwrap_err();
        assert!(err.contains("commit-graph"), "{err}");
    }
}
