//! Hardened repository access (I2, ADR 0008). Nothing here runs a program
//! named by the reviewed repository, and nothing here reads repo-local config
//! values.

use std::fs;
use std::io;
use std::path::Path;

use gix::config::source::Kind;

use crate::{Error, escape_text};

/// Config filter: accepts a section only if it is not repo-local. gix applies
/// it to its own lookups. It does not hide anything from
/// `config_snapshot().string(key)`, so our code never reads repo config values.
///
/// Public (and hidden from docs) only so that the integration tests can use
/// the very function `Repo::open` installs.
#[doc(hidden)]
pub fn reject_repo_local(meta: &gix::config::file::Metadata) -> bool {
    meta.source.kind() != Kind::Repository
}

/// The options `Repo::open` uses. Isolated (no user, system or environment
/// config, no `[include]`), the repo-local filter, replace refs off, and the
/// commit-graph cache off. A commit-graph file in the repository is data the
/// reviewed repository controls: a forged one moves the merge base with no
/// error, and `core.commitGraph` is read from repo-local config, which the
/// filter does not hide from gix's own lookup of that key.
///
/// gix's own 16 MiB allocation limit for a repository owned by another user
/// (reduced trust) stays on, on purpose (#45). Our `max_blob_bytes` checks blob
/// headers only, so that limit is the only bound on a commit or a tree there.
///
/// Public (and hidden from docs) for the same reason as `reject_repo_local`:
/// the tests open a repository with exactly these options.
#[doc(hidden)]
pub fn hardened_options() -> gix::open::Options {
    gix::open::Options::isolated()
        .filter_config_section(reject_repo_local)
        .config_overrides(["core.useReplaceRefs=false", "core.commitGraph=false"])
}

/// The error and its causes on one line. gix's top message alone, such as
/// "Repository configuration could not be loaded", hides the reason.
fn chain(e: &dyn std::error::Error) -> String {
    let mut text = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        text.push_str(": ");
        text.push_str(&c.to_string());
        cause = c.source();
    }
    text
}

/// Longest stretch of user or repository text that an error message repeats.
const SPEC_CHARS: usize = 200;
/// Longest cause chain from gix that an error message repeats.
const CAUSE_CHARS: usize = 1000;

/// At most `max` characters of `text`, with `...` if it was cut, and then
/// escaped: nothing from the repository or the command line reaches a message
/// unescaped (I3), and no message grows with its input.
fn shown(text: &str, max: usize) -> String {
    let mut clipped: String = text.chars().take(max).collect();
    if text.chars().nth(max).is_some() {
        clipped.push_str("...");
    }
    escape_text(clipped.as_bytes())
}

pub(crate) fn git_error(e: impl std::error::Error) -> Error {
    Error::Git(shown(&chain(&e), CAUSE_CHARS))
}

/// An error for a revision that cannot be used.
fn revision_error(spec: &str, why: &str) -> Error {
    Error::Usage(format!(
        "cannot use {} as a commit: {}",
        shown(spec, SPEC_CHARS),
        shown(why, CAUSE_CHARS / 2)
    ))
}

/// True if `path` exists, without following a symlink. A dangling symlink
/// counts, because git would still read the name.
fn exists(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(Error::Git(shown(
            &format!("cannot inspect {}: {e}", path.display()),
            CAUSE_CHARS,
        ))),
    }
}

/// Refuses a repository that we cannot read the same way on every gix version
/// or whose history depends on something outside it. `git_dir` is the common
/// git directory. Plain file checks: gix cannot be told to ignore alternates,
/// a shallow boundary makes the merge-base depend on clone depth, grafts
/// rewrite history, and reftable refs are not readable in this build.
fn refuse_unsupported(git_dir: &Path) -> Result<(), Error> {
    if exists(&git_dir.join("objects/info/alternates"))? {
        return Err(Error::Usage(
            "refusing a repository with objects/info/alternates: its objects live outside it, \
             so results would depend on other storage"
                .into(),
        ));
    }
    if exists(&git_dir.join("info/grafts"))? {
        return Err(Error::Usage(
            "refusing a repository with info/grafts: it rewrites history, and gix ignores it \
             today, so a gix upgrade could change results"
                .into(),
        ));
    }
    if exists(&git_dir.join("reftable"))? {
        return Err(Error::Usage(
            "refusing a repository that uses the reftable ref format: gix is built without it"
                .into(),
        ));
    }
    if exists(&git_dir.join("shallow"))? {
        return Err(Error::Usage(
            "refusing a shallow repository: the merge base would depend on clone depth. \
             Fetch the full history first"
                .into(),
        ));
    }
    Ok(())
}

/// The git directory of the usual layouts, found without gix: `path/.git` when
/// it is a directory, or `path` when it is a bare repository. A `.git` file (a
/// linked worktree) is left to the check on gix's own common dir.
fn guess_git_dir(path: &Path) -> Option<std::path::PathBuf> {
    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let bare = !exists(&dot_git).unwrap_or(true)
        && path.join("HEAD").is_file()
        && path.join("objects").is_dir();
    bare.then(|| path.to_path_buf())
}

/// True if `s` is a full lowercase object id of exactly `hex_len` hex digits,
/// where `hex_len` is `repo.object_hash().len_in_hex()` (40 for SHA-1, 64 for
/// SHA-256). Tying the length to the repository's hash keeps the answer the
/// same whichever hash kinds gix is built with (final review, f5). Nothing
/// else is passed to the revision parser, so a ref name, an option or
/// `HEAD~3` in a model is never resolved.
pub(crate) fn is_full_oid_hex(s: &str, hex_len: usize) -> bool {
    s.len() == hex_len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a path names in a commit's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// Nothing is there, or the path runs through something that is not a
    /// directory (a file, a symlink or a submodule in the middle of it).
    Missing,
    /// An entry is there and it is not a regular file: a directory, a symlink
    /// or a submodule. The text says which.
    NotAFile(&'static str),
    /// A regular file, by blob id.
    File(gix::ObjectId),
}

/// What a directory entry is, from its mode (M1.5a, R72).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file, executable or not.
    Blob,
    /// A symlink. Its target is never read.
    Link,
    /// A directory.
    Tree,
    /// A submodule: its commit is not in the object store.
    Commit,
}

/// The entries of one directory of a commit's tree, in tree order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirRead {
    /// At most `max_entries` of them: name bytes, kind, object id.
    pub entries: Vec<(Vec<u8>, EntryKind, gix::ObjectId)>,
    /// The directory has more entries than `max_entries`.
    pub truncated: bool,
}

/// The largest tree object the engine loads: 65,536 entries (the cap of one
/// directory) at a generous 255 bytes of name each. A tree over it is not read
/// (R72, review G1).
pub(crate) const MAX_TREE_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(test)]
thread_local! {
    /// How many tree objects `Repo` read for a directory listing, on this
    /// thread. A test reads it to prove that the governs pass reads each
    /// directory once.
    pub(crate) static TREE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The kind of a tree entry, from its mode (the stored bits can lie about
/// anything but the kind git reads from them).
fn entry_kind(mode: gix::objs::tree::EntryMode) -> EntryKind {
    use gix::objs::tree::EntryKind as Kind;
    match mode.kind() {
        Kind::Tree => EntryKind::Tree,
        Kind::Blob | Kind::BlobExecutable => EntryKind::Blob,
        Kind::Link => EntryKind::Link,
        Kind::Commit => EntryKind::Commit,
    }
}

/// A repository opened for reading only.
#[derive(Debug)]
pub struct Repo {
    repo: gix::Repository,
}

impl Repo {
    /// Opens the repository at `path` (a work tree or a git directory) with the
    /// hardened options. A repository with alternates or a shallow boundary is
    /// refused with `Error::Usage` before gix opens it. Nothing is discovered
    /// upward from `path`.
    pub fn open(path: &Path) -> Result<Repo, Error> {
        Self::open_with(path, hardened_options())
    }

    /// `open` with the trust level forced, as for a repository owned by
    /// another user. A second user cannot be made in a test. The options are
    /// still `hardened_options()`, so this only changes what gix does at that
    /// trust level (#45).
    ///
    /// Public (and hidden from docs) only for the integration tests. This is
    /// test support: production code must never call it, because it can lower
    /// the trust that `open` gives a repository.
    #[doc(hidden)]
    pub fn open_enforcing_trust(path: &Path, trust: gix::sec::Trust) -> Result<Repo, Error> {
        Self::open_with(path, hardened_options().with_enforced_trust(trust))
    }

    fn open_with(path: &Path, options: gix::open::Options) -> Result<Repo, Error> {
        if let Some(git_dir) = guess_git_dir(path) {
            refuse_unsupported(&git_dir)?;
        }
        let repo = gix::open_opts(path, options).map_err(git_error)?;
        // The authoritative check, for layouts the guess does not cover.
        refuse_unsupported(repo.common_dir())?;
        Ok(Repo { repo })
    }

    /// The length of a full object id in hex digits for this repository's hash.
    pub(crate) fn hex_len(&self) -> usize {
        self.repo.object_hash().len_in_hex()
    }

    /// The opened repository, for the engine's own readers.
    pub(crate) fn gix(&self) -> &gix::Repository {
        &self.repo
    }

    /// Resolves `spec` to a commit id, peeling annotated tags. A spec that
    /// starts with `-` is refused before gix sees it, so it can never be read
    /// as an option. A spec that is not one commit is a usage error.
    pub fn resolve_commit(&self, spec: &str) -> Result<gix::ObjectId, Error> {
        if spec.starts_with('-') {
            return Err(revision_error(spec, "a revision cannot start with '-'"));
        }
        let id = self
            .repo
            .rev_parse_single(spec)
            .map_err(|e| revision_error(spec, &chain(&e)))?;
        let commit = id
            .object()
            .and_then(|object| object.peel_to_commit())
            .map_err(|e| revision_error(spec, &chain(&e)))?;
        Ok(commit.id)
    }

    /// The merge base of two commits. Unrelated histories are a usage error.
    pub fn merge_base(&self, a: gix::ObjectId, b: gix::ObjectId) -> Result<gix::ObjectId, Error> {
        match self.repo.merge_base(a, b).map_err(git_error)? {
            Some(id) => Ok(id.detach()),
            None => Err(Error::Usage(
                "no merge base: the two commits have unrelated histories".into(),
            )),
        }
    }

    /// The oid and bytes of the regular file at `path` in `commit`'s tree, or
    /// `None` if nothing is there. `path` uses `/`; each part must match a name
    /// exactly, so `.`, `..`, empty parts and a trailing `/` find nothing.
    ///
    /// A directory, a symlink or a submodule at `path` is a usage error, not
    /// `None` and not a followed link: the caller asked for a file and one
    /// exists under that name.
    ///
    /// A blob over `max_bytes` is an `Error::Git`, decided from the object
    /// header before anything is read.
    pub fn read_at(
        &self,
        commit: gix::ObjectId,
        path: &str,
        max_bytes: u64,
    ) -> Result<Option<(gix::ObjectId, Vec<u8>)>, Error> {
        match self.find_file(commit, path)? {
            Found::Missing => Ok(None),
            Found::NotAFile(what) => Err(Error::Usage(format!(
                "{} is {what}, not a file",
                shown(path, SPEC_CHARS)
            ))),
            Found::File(id) => Ok(Some((id, self.read_blob_within(id, max_bytes)?))),
        }
    }

    /// What `path` names in `commit`'s tree, without reading the blob.
    ///
    /// A path that runs through a symlink, a submodule or a file is `Missing`.
    /// A directory entry on the way that names an object that is not a tree is
    /// an `Error::Git` (R34): the tree and the object disagree, which is not "no
    /// file". Nothing is followed (a symlink target is never read, a gitlink id is
    /// never looked up), so a caller that wants a fixed file treats such a path
    /// as "no file". `path` is split on `/`, and each part must match a name
    /// exactly (see `read_at`).
    pub fn find_file(&self, commit: gix::ObjectId, path: &str) -> Result<Found, Error> {
        let mut tree = self
            .repo
            .find_commit(commit)
            .map_err(git_error)?
            .tree()
            .map_err(git_error)?;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            let Some(entry) = tree.find_entry(part) else {
                return Ok(Found::Missing);
            };
            let mode = entry.mode();
            if parts.peek().is_some() {
                // Only a directory can be entered. Anything else ends the walk
                // before gix reads it: a gitlink's id is not in the object
                // store, and a symlink is never followed.
                if !mode.is_tree() {
                    return Ok(Found::Missing);
                }
                // The mode is data from the repository and can lie: a
                // directory entry may name a blob. Check the kind from the
                // header (no read), then convert with a fallible call. gix's
                // `into_tree` panics on a wrong kind, so it is never used.
                // A lie is an error and not "no file": a caller that reads
                // rules through this path (the config, I4) must not fall back
                // to built-in rules because the tree says one thing and the
                // object another (R34).
                let header = self
                    .repo
                    .find_header(entry.object_id())
                    .map_err(git_error)?;
                if header.kind() != gix::object::Kind::Tree {
                    return Err(Error::Git(shown(
                        &format!(
                            "a directory entry on the path {} names a {}, not a tree",
                            shown(part, SPEC_CHARS),
                            header.kind()
                        ),
                        CAUSE_CHARS,
                    )));
                }
                let next = entry
                    .object()
                    .map_err(git_error)?
                    .try_into_tree()
                    .map_err(git_error)?;
                tree = next;
            } else if mode.is_tree() {
                return Ok(Found::NotAFile("a directory"));
            } else if mode.is_link() {
                return Ok(Found::NotAFile("a symlink"));
            } else if !mode.is_blob() {
                // A submodule: its id is not in the object store.
                return Ok(Found::NotAFile("a submodule"));
            } else {
                return Ok(Found::File(entry.object_id()));
            }
        }
        Ok(Found::Missing)
    }

    /// The id of the root tree of `commit`.
    pub(crate) fn tree_id_of(&self, commit: gix::ObjectId) -> Result<gix::ObjectId, Error> {
        Ok(self
            .repo
            .find_commit(commit)
            .map_err(git_error)?
            .tree_id()
            .map_err(git_error)?
            .detach())
    }

    /// The size in bytes of tree `id` from its header, or `None` if the object
    /// is not a tree or its header cannot be read. The tree is not loaded.
    pub(crate) fn tree_size(&self, id: gix::ObjectId) -> Option<u64> {
        let header = self.repo.find_header(id).ok()?;
        (header.kind() == gix::object::Kind::Tree).then(|| header.size())
    }

    /// The bytes of tree `id`, or `None` if the object is not a tree, is over
    /// `MAX_TREE_BYTES` or its header cannot be read. The kind is read from the header first: an entry
    /// with a directory mode can name a blob (R34), and the object is never
    /// read as a tree then. An object that cannot be read after a good header is
    /// an `Error::Git`.
    fn try_load_tree(&self, id: gix::ObjectId) -> Result<Option<Vec<u8>>, Error> {
        // The size comes from the header, before the object is loaded, as for a
        // blob: a tree over `MAX_TREE_BYTES` is not loaded at all.
        match self.repo.find_header(id) {
            Ok(header)
                if header.kind() == gix::object::Kind::Tree && header.size() <= MAX_TREE_BYTES => {}
            _ => return Ok(None),
        }
        #[cfg(test)]
        TREE_READS.with(|c| c.set(c.get() + 1));
        Ok(Some(
            self.repo.find_object(id).map_err(git_error)?.detach().data,
        ))
    }

    /// `try_load_tree`, where an object that is not a tree is an `Error::Git`
    /// that names it (R34).
    fn load_tree(&self, id: gix::ObjectId) -> Result<Vec<u8>, Error> {
        self.try_load_tree(id)?.ok_or_else(|| {
            Error::Git(shown(
                &format!("object {id} is not a tree, or cannot be read"),
                CAUSE_CHARS,
            ))
        })
    }

    /// Whether `id` is a blob, from its header: false for any other kind and
    /// for an object that is not there. Never pass a gitlink's id.
    pub(crate) fn is_blob(&self, id: gix::ObjectId) -> bool {
        self.repo
            .find_header(id)
            .is_ok_and(|h| h.kind() == gix::object::Kind::Blob)
    }

    /// Calls `visit` with the name, kind and object id of each of the first
    /// `max` entries of tree `id`, in tree order, and returns `Some(more)`:
    /// whether there were more. `None` if `id` is not a tree (a lying entry,
    /// R34): nothing is visited. The tree is never trusted to be sorted. The
    /// entries are decoded one at a time and none is kept, so the work and the
    /// memory are bounded by `max` and not by the size of the tree. A tree that
    /// does not decode is an `Error::Git`.
    pub(crate) fn scan_tree(
        &self,
        id: gix::ObjectId,
        max: usize,
        mut visit: impl FnMut(&[u8], EntryKind, gix::ObjectId),
    ) -> Result<Option<bool>, Error> {
        let Some(data) = self.try_load_tree(id)? else {
            return Ok(None);
        };
        let mut entries = gix::objs::TreeRefIter::from_bytes(&data, self.repo.object_hash());
        let mut seen = 0usize;
        loop {
            let next = entries.next().transpose().map_err(git_error)?;
            let Some(entry) = next else {
                return Ok(Some(false));
            };
            if seen == max {
                return Ok(Some(true));
            }
            seen += 1;
            visit(entry.filename, entry_kind(entry.mode), entry.oid.to_owned());
        }
    }

    /// The entries of the directory `dir` (`/`-separated, empty for the root)
    /// of `commit`'s tree, in tree order: at most `max_entries`, and
    /// `truncated` if there were more. The scan stops at the cap, and so does
    /// the memory (`entries` never holds more than `max_entries`).
    ///
    /// A directory that is not there gives no entries: a missing name, a part
    /// that is empty, a file, a symlink or a submodule at the path or on the way
    /// to it. Nothing is followed. A directory entry that names an object that
    /// is not a tree is an `Error::Git` (R34), as for `find_file`. Each part
    /// must match a name exactly.
    pub fn read_dir_entries(
        &self,
        commit: gix::ObjectId,
        dir: &[u8],
        max_entries: usize,
    ) -> Result<DirRead, Error> {
        let none = DirRead {
            entries: Vec::new(),
            truncated: false,
        };
        let mut tree = self.tree_id_of(commit)?;
        if !dir.is_empty() {
            for part in dir.split(|&b| b == b'/') {
                let data = self.load_tree(tree)?;
                let found = gix::objs::TreeRefIter::from_bytes(&data, self.repo.object_hash())
                    .filter_map(Result::ok)
                    .find(|entry| entry.filename.as_ref() as &[u8] == part);
                match found {
                    Some(entry) if entry.mode.is_tree() => tree = entry.oid.to_owned(),
                    _ => return Ok(none),
                }
            }
        }
        let mut entries = Vec::with_capacity(max_entries.min(1024));
        let truncated = self
            .scan_tree(tree, max_entries, |name, kind, id| {
                entries.push((name.to_vec(), kind, id));
            })?
            .ok_or_else(|| {
                Error::Git(shown(
                    &format!("object {tree} is not a tree, or cannot be read"),
                    CAUSE_CHARS,
                ))
            })?;
        Ok(DirRead { entries, truncated })
    }

    /// The kind of object `id` (blob, tree, commit or tag), from its header:
    /// the object is not read. A missing object is an `Error::Git`. Never pass
    /// a gitlink's id.
    pub(crate) fn object_kind(&self, id: gix::ObjectId) -> Result<gix::object::Kind, Error> {
        Ok(self.repo.find_header(id).map_err(git_error)?.kind())
    }

    /// The size of blob `id` in bytes, from its header: the blob is not read.
    /// An object that is not a blob (a tree or a commit named by a lying
    /// entry) is an `Error::Git`. Never pass a gitlink's id.
    pub fn blob_size(&self, id: gix::ObjectId) -> Result<u64, Error> {
        let header = self.repo.find_header(id).map_err(git_error)?;
        if header.kind() != gix::object::Kind::Blob {
            return Err(Error::Git(shown(
                &format!("object {id} is a {}, not a blob", header.kind()),
                CAUSE_CHARS,
            )));
        }
        Ok(header.size())
    }

    /// The bytes of the blob named by `oid_hex` (full lowercase hex), if its
    /// size is at most `max_bytes`.
    ///
    /// This is an UNSCOPED read by object id: it reads any blob in the object
    /// store, not only blobs that belong to a diff. It is size-capped (the size
    /// comes from the object header before the blob is read), never runs
    /// anything and never follows a ref. The string is parsed as an object id
    /// and nothing else: it is never given to the revision parser, so a ref
    /// name, `HEAD:path` or an option-like string is a usage error. Callers
    /// must pass only ids that a model from `build_model` just produced, never
    /// text from user arguments. A malformed id (not as many lowercase hex digits as
    /// the repository's hash has, 40 for SHA-1) is `Error::Usage`; a blob that is absent, is not a
    /// blob (a tree, a commit) or is over the cap is `Error::Git`. Messages
    /// are escaped.
    ///
    /// Public (and hidden from docs) only for the CLI's `raw` view, like
    /// `reject_repo_local`.
    #[doc(hidden)]
    pub fn read_blob_capped(&self, oid_hex: &str, max_bytes: u64) -> Result<Vec<u8>, Error> {
        let id = self.parse_full_oid(oid_hex)?;
        self.read_blob_within(id, max_bytes)
    }

    /// The size in bytes of the blob named by `oid_hex`, from its header. The
    /// same id rules, and the same scope warning, as `read_blob_capped`.
    #[doc(hidden)]
    pub fn blob_size_by_hex(&self, oid_hex: &str) -> Result<u64, Error> {
        self.blob_size(self.parse_full_oid(oid_hex)?)
    }

    /// `oid_hex` as an object id, if it is a full lowercase id for this
    /// repository's hash. Anything else is `Error::Usage`.
    fn parse_full_oid(&self, oid_hex: &str) -> Result<gix::ObjectId, Error> {
        is_full_oid_hex(oid_hex, self.hex_len())
            .then(|| gix::ObjectId::from_hex(oid_hex.as_bytes()).ok())
            .flatten()
            .ok_or_else(|| {
                Error::Usage(format!(
                    "{} is not a full lowercase object id",
                    shown(oid_hex, SPEC_CHARS)
                ))
            })
    }

    /// The bytes of blob `id` if its header size is at most `max_bytes`.
    fn read_blob_within(&self, id: gix::ObjectId, max_bytes: u64) -> Result<Vec<u8>, Error> {
        let size = self.blob_size(id)?;
        if size > max_bytes {
            return Err(Error::Git(format!(
                "blob {id} is {size} bytes, over the cap of {max_bytes}"
            )));
        }
        self.read_blob(id)
    }

    /// The bytes of blob `id`. Check `blob_size` against a cap first when the
    /// size is not known to be small. The kind is checked before the object is
    /// read: a tree or a commit is an `Error::Git`, never file text. Never pass
    /// a gitlink's id.
    pub fn read_blob(&self, id: gix::ObjectId) -> Result<Vec<u8>, Error> {
        self.blob_size(id)?;
        Ok(self.repo.find_object(id).map_err(git_error)?.detach().data)
    }
}

#[cfg(test)]
mod tests {
    use super::is_full_oid_hex;

    #[test]
    fn the_length_must_equal_the_hash_length_of_the_repository() {
        let sha1 = "ab".repeat(20);
        let sha256 = "cd".repeat(32);
        assert!(is_full_oid_hex(&sha1, 40));
        assert!(is_full_oid_hex(&sha256, 64));
        // A SHA-256 id in a SHA-1 repository, and the reverse, is not an id.
        assert!(!is_full_oid_hex(&sha256, 40));
        assert!(!is_full_oid_hex(&sha1, 64));
        for len in [0, 39, 41, 63, 65] {
            assert!(!is_full_oid_hex(&"a".repeat(len), 40), "{len}");
        }
    }

    #[test]
    fn only_lowercase_hex_digits_count() {
        assert!(!is_full_oid_hex(&"AB".repeat(20), 40));
        assert!(!is_full_oid_hex(&format!("{}g", "a".repeat(39)), 40));
        assert!(!is_full_oid_hex(&format!("{} ", "a".repeat(39)), 40));
        assert!(!is_full_oid_hex(&format!("\n{}", "a".repeat(39)), 40));
    }
}
