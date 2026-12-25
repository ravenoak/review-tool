//! The poisoned fixture: every execution vector armed, none allowed to run.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::{GITLINK_OID, commit_index, stage_entry};
use crate::{RepoBuilder, Scenario};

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

/// A file of attributes that `core.attributesFile` names. It sits in the temp
/// root, and assigns the merge driver that `.git/info/attributes` also names.
const POISONED_ATTRIBUTES_FILE: &str = "attributes";
const POISONED_ATTRIBUTES_FILE_BODY: &str = "*.py merge=evilmerge\n";

/// The URL of the `hascfg` remote, and the pattern of the `hasconfig` include
/// that matches it.
const HASCONFIG_URL: &str = "https://example.invalid/hasconfig.git";
const HASCONFIG_PATTERN: &str = "https://example.invalid/**";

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
/// `payload.sh`, `hooks/`, `poison.inc`, `attributes`, `repo/`, and `SENTINEL` only if
/// something ran the payload. `repo/` has two commits. The history holds a
/// `.gitattributes` with `* diff=evil filter=evil -diff`, a `.gitmodules` with
/// an `ext::` URL and a gitlink. The URL is the absolute payload path, so the
/// head commit id follows the build directory (#10). A relative URL would keep
/// the id stable but fire only from one working directory, and the trap must
/// fire from any. The base commit holds no path and is the same everywhere.
/// A replace ref swaps one head blob. As the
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
        format!(
            "[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ext::{p}\n\
             \tupdate = !{p}\n"
        )
        .as_bytes(),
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
    // The work tree `.gitmodules` lacks the committed `update = !cmd` line. Git
    // refuses to run that line, and dies when it reads the file, so with the
    // line in the work tree no other vector could be shown live.
    repo.write(
        ".gitmodules",
        format!("[submodule \"lib\"]\n\tpath = vendor/lib\n\turl = ext::{p}\n").as_bytes(),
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
    let attributes_file = root.join(POISONED_ATTRIBUTES_FILE);
    fs::write(&attributes_file, POISONED_ATTRIBUTES_FILE_BODY)
        .map_err(|e| format!("cannot write the attributes file: {e}"))?;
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
        ("gpg \"ssh\"".into(), "program", p.clone()),
        ("gpg \"x509\"".into(), "program", p.clone()),
        (
            "core".into(),
            "attributesFile",
            attributes_file.display().to_string(),
        ),
        ("core".into(), "editor", p.clone()),
        ("sequence".into(), "editor", p.clone()),
        // Runs nothing by itself: it picks the argument style for ssh.
        ("ssh".into(), "variant", "ssh".into()),
        ("alias".into(), "evil", format!("!{p}")),
        ("difftool \"evil\"".into(), "cmd", p.clone()),
        ("mergetool \"evil\"".into(), "cmd", p.clone()),
        ("submodule \"lib\"".into(), "update", format!("!{p}")),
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
    // Keys that only the repo config holds. A `remote.*.url` must not sit in a
    // file that a `hasconfig:remote.*.url:` include reads: git refuses that.
    let config_only: Vec<(String, &str, String)> = vec![
        // A local remote with an upload-pack program: `ls-remote` runs it. The
        // URL names no repository, so if git ever ignored the key, the real
        // `git-upload-pack` would find nothing and would not read the trap
        // (R11, review F2).
        (
            "remote \"evil\"".into(),
            "url",
            root.join("no-such-repository").display().to_string(),
        ),
        ("remote \"evil\"".into(), "uploadpack", p.clone()),
        // The URL that the `hasconfig` include below matches.
        ("remote \"hascfg\"".into(), "url", HASCONFIG_URL.into()),
    ];
    // The include file holds the same keys. The repo config includes it.
    fs::write(&include, blocks(&vectors)).map_err(|e| format!("cannot write poison.inc: {e}"))?;
    let inc = include.display();
    let includes = format!(
        "[include]\n\tpath = {inc}\n\
         [includeIf \"gitdir:{root_s}/\"]\n\tpath = {inc}\n\
         [includeIf \"onbranch:main\"]\n\tpath = {inc}\n\
         [includeIf \"hasconfig:remote.*.url:{HASCONFIG_PATTERN}\"]\n\tpath = {inc}\n"
    );

    // The last step: arm the repo config.
    let config = format!(
        "\n# poisoned config below\n{}{}{includes}",
        blocks(&vectors),
        blocks(&config_only)
    );
    let mut file = OpenOptions::new()
        .append(true)
        .open(repo.path().join(".git/config"))
        .map_err(|e| format!("cannot open the repo config: {e}"))?;
    file.write_all(config.as_bytes())
        .map_err(|e| format!("cannot write the repo config: {e}"))?;
    drop(file);

    Ok(Scenario { repo, base, head })
}
