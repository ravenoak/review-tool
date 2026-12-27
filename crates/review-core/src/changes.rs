//! File-level changes between two commits (I1: nothing may be hidden).
//!
//! The tree diff and the rename tracker come from gix-diff. The tracker is
//! driven here and fed only blobs within the size cap (see `tree_changes`).
//! The rename tracker needs a blob platform to read file contents, and a platform built the usual
//! way reads the index and `.gitattributes` and can name a clean/smudge or
//! textconv driver from repository config. That is repository-controlled code
//! (I2). Ours is built by hand with no attributes and no drivers, so no driver
//! can ever be selected (see `attribute_free_platform`).

use std::collections::BTreeMap;

use gix::prelude::ObjectIdExt;
use gix_diff::{
    Rewrites,
    blob::{Pipeline, Platform, pipeline, platform},
    rewrites::{Tracker, tracker},
    tree::visit,
};
use gix_worktree::stack::{
    State,
    state::{Attributes, attributes},
};

use crate::repo::git_error;
use crate::{Error, Options, Repo};

/// How a path changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Added,
    Deleted,
    Modified,
    Renamed,
    Copied,
    TypeChange,
}

/// One changed file. Paths are raw bytes: a name need not be UTF-8, and nothing
/// here decodes or escapes one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub status: Status,
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    /// Git file modes such as `0o100644`, `0o100755`, `0o120000`, `0o160000`.
    pub old_mode: Option<u16>,
    pub new_mode: Option<u16>,
    /// A gitlink (mode `0o160000`) names a commit that is not in this
    /// repository's object store. Never read an object by one of these.
    pub old_oid: Option<gix::ObjectId>,
    pub new_oid: Option<gix::ObjectId>,
    /// Git's score, 0 to 60000, for a rename that is not exact. `None` for an
    /// exact rename and for every other status.
    pub similarity: Option<u16>,
}

/// Facts about the diff that are not a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    /// Rename detection skipped at least one similarity check because there
    /// were more candidates than `Options::rename_limit` allows. Exact renames
    /// and fuzzy renames between files that keep their basename are paired
    /// before the limit applies, so they are still found. Other fuzzy renames
    /// may be reported as a deletion plus an addition.
    pub rename_limit_exceeded: bool,
    /// The rename search left out at least one blob that is over
    /// `Options::max_blob_bytes` (R29): a big added file and a deleted file, or
    /// the reverse, that may be one rename that was not looked for. Such a
    /// file is a plain addition or deletion, and `too_large` in the model. An
    /// exact rename of a big blob (same id on both sides) is still found, with
    /// no read, and does not set this.
    pub rename_search_skipped_over_cap: bool,
    /// The size in bytes of the biggest blob the rename search read. Never
    /// above `Options::max_blob_bytes` (R29); 0 when it read none.
    pub largest_rename_read: u64,
}

/// A blob platform that cannot see any attribute and has no driver.
///
/// * The attribute stack has no global patterns, no `info/attributes` and no
///   id mappings, so no `.gitattributes` blob is ever looked up.
/// * The driver list is empty, so no textconv or external diff command exists.
/// * `Mode::ToGit` uses blobs as stored. The filter pipeline gets default options.
///   gix-filter and gix-command run a program only when an attribute selects a
///   driver, and none can be selected.
///
/// The root path is never touched: the attribute source is `IdMapping`, and the
/// mapping list is empty.
fn attribute_free_platform(object_hash: gix::hash::Kind) -> Platform {
    let attrs = Attributes::new(
        Default::default(),
        None,
        attributes::Source::IdMapping,
        Default::default(),
    );
    let stack = gix_worktree::Stack::new(
        "",
        State::AttributesStack(attrs),
        gix_worktree::glob::pattern::Case::Sensitive,
        Vec::new(),
        Vec::new(),
    );
    Platform::new(
        platform::Options {
            algorithm: None,
            skip_internal_diff_if_external_is_configured: false,
        },
        Pipeline::new(
            pipeline::WorktreeRoots::default(),
            gix_filter::Pipeline::new(Default::default(), object_hash, Default::default()),
            Vec::new(),
            pipeline::Options::default(),
        ),
        pipeline::Mode::ToGit,
        stack,
    )
}

/// The kind of a raw tree entry mode, the way git and gix read it: from the
/// type bits, so `120755` is a symlink and `160001` a submodule. Any type that
/// is not a file, a symlink or a directory is a gitlink, as in
/// `gix::objs::tree::EntryMode::kind`. The one place the engine and the
/// verifier decide what a mode is (final review, m2): never compare a mode
/// with `0o120000` or `0o160000` by equality.
pub(crate) fn mode_kind(mode: u16) -> gix::objs::tree::EntryKind {
    use gix::objs::tree::EntryKind;
    match gix::objs::tree::EntryMode::try_from(u32::from(mode)) {
        Ok(mode) => mode.kind(),
        // Not a mode git writes: `kind` treats every unknown type as a gitlink.
        Err(_) => EntryKind::Commit,
    }
}

/// Regular file (either mode), symlink, submodule or directory. A change of
/// class is a type change.
fn class(mode: gix::objs::tree::EntryMode) -> u8 {
    use gix::objs::tree::EntryKind::{Blob, BlobExecutable, Commit, Link, Tree};
    match mode.kind() {
        Blob | BlobExecutable => 0,
        Link => 1,
        Commit => 2,
        Tree => 3,
    }
}

/// Whether a tree entry lies about its object (R34): a directory mode whose
/// object is not a tree, or a file mode or symlink mode whose object is not a
/// blob. The mode is the tree's claim, and the kind comes from the object
/// header, so nothing is read. The mode is read by its type bits alone, like the
/// tree walk reads it (`EntryMode::is_tree`): 040755 is a directory and 100664 a
/// file, whatever the permission bits. A gitlink, or a type that is none of
/// the three, never lies: its id is not in the object store and is not looked
/// up. An object that is missing is an `Error::Git`:
/// that is a corrupt store, not a lying entry. The one place the engine and the
/// verifier decide it.
pub(crate) fn entry_lies(repo: &Repo, mode: u16, oid: gix::ObjectId) -> Result<bool, Error> {
    use gix::object::Kind;
    let wanted = match mode & 0o170000 {
        0o040000 => Kind::Tree,
        0o100000 | 0o120000 => Kind::Blob,
        _ => return Ok(false),
    };
    Ok(repo.object_kind(oid)? != wanted)
}

/// The object store for the tree walk. The walk reads only trees, and it enters
/// every entry with a directory mode, whatever the entry names. For an object
/// that is not a tree it gets an empty tree instead, so a directory-mode entry
/// that names a blob is a directory with nothing in it, and the walk goes on
/// (R34). The entry itself is reported by `tree_changes` as a file that lies.
/// A missing object is still an error.
struct LenientTrees<'a, T> {
    inner: &'a T,
    hash: gix::hash::Kind,
}

impl<T: gix::objs::Find + gix::objs::FindHeader> gix::objs::Find for LenientTrees<'_, T> {
    fn try_find<'b>(
        &self,
        id: &gix::oid,
        buffer: &'b mut Vec<u8>,
    ) -> gix::Result<Option<gix::objs::Data<'b>>> {
        match self.inner.try_header(id)? {
            Some(header) if header.kind != gix::object::Kind::Tree => {
                buffer.clear();
                Ok(Some(gix::objs::Data::new(
                    buffer,
                    gix::object::Kind::Tree,
                    self.hash,
                )))
            }
            _ => self.inner.try_find(id, buffer),
        }
    }
}

/// Refuses options that gix would read in an unintended way: NaN or a value
/// outside 0.0..=1.0 makes unrelated files match, and a limit of 0 means
/// unlimited.
pub(crate) fn validate(opts: &Options) -> Result<(), Error> {
    if !(0.0..=1.0).contains(&opts.rename_percentage) {
        return Err(Error::Usage(format!(
            "rename_percentage must be a number from 0.0 to 1.0, got {}",
            opts.rename_percentage
        )));
    }
    if opts.rename_limit == 0 {
        return Err(Error::Usage(
            "rename_limit must be above 0: gix reads 0 as no limit".into(),
        ));
    }
    if opts.max_total_diff_bytes == 0 {
        return Err(Error::Usage(
            "max_total_diff_bytes must be above 0: a model needs some bytes to diff".into(),
        ));
    }
    if opts.max_total_diff_lines == 0 {
        return Err(Error::Usage(
            "max_total_diff_lines must be above 0: a model needs some lines to diff".into(),
        ));
    }
    if opts.max_tree_depth == 0 {
        return Err(Error::Usage(
            "max_tree_depth must be above 0: a limit of 0 would refuse every change".into(),
        ));
    }
    if opts.max_glob_work == 0 {
        return Err(Error::Usage(
            "max_glob_work must be above 0: a budget of 0 would trip on the first file".into(),
        ));
    }
    if opts.max_total_parse_bytes == 0 {
        return Err(Error::Usage(
            "max_total_parse_bytes must be above 0: a budget of 0 would trip on the first file"
                .into(),
        ));
    }
    if opts.max_changed_files == 0 {
        return Err(Error::Usage(
            "max_changed_files must be above 0: a limit of 0 would refuse every change".into(),
        ));
    }
    Ok(())
}

/// The path to sort by, and to show.
fn sort_key(c: &FileChange) -> &[u8] {
    c.new_path
        .as_deref()
        .or(c.old_path.as_deref())
        .unwrap_or_default()
}

/// The file-level changes from `base` to `head`, sorted by path bytes, and the
/// diff stats. `base` and `head` are commit ids (a tree id works too); this is
/// a plain two-tree diff, so pass the merge base as `base` for a review range.
///
/// Directories never appear, and no whole-directory rename is inferred: only
/// the per-file renames are reported. A directory that becomes a file (or the
/// reverse) shows as the deletion of one and the addition of the other.
///
/// The rename search reads no blob over `opts.max_blob_bytes` (R29). Such a
/// blob is a plain addition or deletion, except that an addition and a
/// deletion with the same blob id are an exact rename, found without a read.
/// `DiffStats` says if the search skipped a blob for this reason.
///
/// Copy detection is off: a copied file is an addition.
///
/// `opts.rename_percentage` must be a number from 0.0 to 1.0 and
/// `opts.rename_limit` must be above 0 (gix reads 0 as no limit): otherwise
/// `Error::Usage`. So must `opts.max_changed_files`, and a change that lists
/// more entries than it is refused with `Error::Usage` as soon as the walk
/// passes it, before any list is built (R35).
///
/// Never calls `diff_resource_cache`, `diff_tree_to_tree` or `Tree::changes()`,
/// which read the index and `.gitattributes`.
pub fn file_changes(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
    opts: &Options,
) -> Result<(Vec<FileChange>, DiffStats), Error> {
    validate(opts)?;
    let rewrites = Rewrites {
        copies: None,
        percentage: Some(opts.rename_percentage),
        limit: opts.rename_limit,
        track_empty: false,
    };
    let search = RenameSearch {
        rewrites,
        max_blob_bytes: opts.max_blob_bytes,
    };
    let (mut out, stats) = tree_changes(
        repo,
        base,
        head,
        Some(search),
        opts.max_changed_files,
        opts.max_tree_depth,
    )?;
    out.sort_by(|a, b| {
        sort_key(a)
            .cmp(sort_key(b))
            .then_with(|| a.old_path.cmp(&b.old_path))
    });
    Ok((out, stats))
}

/// The paths that differ between `base` and `head`, old and new, with rename
/// tracking off: a rename is the deletion of one path and the addition of
/// another, and both are named. A plain two-tree diff, so pass the merge base
/// as `base` for a review range. Directories never appear, as in
/// [`file_changes`], which is the same diff with renames found.
///
/// This is the independent list that tree completeness checks the model's
/// file units against (ADR 0009): it does not depend on the rename tracker.
/// It uses the same hardened platform, and never calls `diff_resource_cache`,
/// `diff_tree_to_tree` or `Tree::changes()`. The same `opts.max_changed_files`
/// bound applies, counted by the same walk, so the engine and the verifier
/// refuse the same changes (R35).
pub fn changed_paths(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
    opts: &Options,
) -> Result<std::collections::BTreeSet<Vec<u8>>, Error> {
    Ok(changed_sides(repo, base, head, opts)?.into_keys().collect())
}

/// One side of a changed path: the mode and the object the tree names.
pub(crate) type Side = (u16, gix::ObjectId);

/// The old and new side of each changed path.
pub(crate) type Sides = BTreeMap<Vec<u8>, (Option<Side>, Option<Side>)>;

/// The old and new mode and object of each path that `changed_paths` lists:
/// from the same plain two-tree diff with rename tracking off, so a renamed
/// file's old path has only an old side and its new path only a new one. The
/// independent source of modes and ids for the verifier (ADR 0017).
pub(crate) fn changed_sides(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
    opts: &Options,
) -> Result<Sides, Error> {
    validate(opts)?;
    let (changes, _) = tree_changes(
        repo,
        base,
        head,
        None,
        opts.max_changed_files,
        opts.max_tree_depth,
    )?;
    let mut sides = Sides::new();
    for c in changes {
        if let Some(path) = c.old_path {
            sides.entry(path).or_default().0 = c.old_mode.zip(c.old_oid);
        }
        if let Some(path) = c.new_path {
            sides.entry(path).or_default().1 = c.new_mode.zip(c.new_oid);
        }
    }
    Ok(sides)
}

/// `Tracker::try_push_change` may refuse a change and give it back. For an
/// addition or a deletion of a non-tree entry, gix 0.71 never does: it refuses
/// only a modification (when copies are off) and a tree entry, and neither is
/// pushed here. If a later gix does, the change would be dropped without a
/// word, so stop with an error instead (I1: nothing may be hidden). No test can
/// reach this arm with gix 0.71.
fn refuse_if_not_kept<T>(refused: Option<T>) -> Result<(), Error> {
    match refused {
        None => Ok(()),
        // No path in the message: a path is repository bytes, and decoding it
        // here would be lossy.
        Some(_) => Err(git_error(std::io::Error::other(
            "the rename tracker refused an addition or a deletion",
        ))),
    }
}

/// What the rename search needs besides the rewrite options: the cap above
/// which a blob is never read by it (R29).
#[derive(Clone, Copy)]
struct RenameSearch {
    rewrites: Rewrites,
    max_blob_bytes: u64,
}

/// A directory-mode entry that lies about its object, with the sides it is on
/// (R34). A file at the same path on the other side is added to it.
#[derive(Default)]
struct Lying {
    old: Option<(gix::objs::tree::EntryMode, gix::ObjectId)>,
    new: Option<(gix::objs::tree::EntryMode, gix::ObjectId)>,
}

/// A backstop for the walk (R34). The walk enters a directory entry by its type
/// bits, and `lying` was built from the same entries by the object kind. A
/// directory entry that is not in `lying` must name a tree. If it does not, the
/// two disagree and the entry would be dropped without a word, so stop with an
/// error instead (I1, P4).
fn real_trees_or_listed(
    repo: &Repo,
    lying: &BTreeMap<gix::bstr::BString, Lying>,
    path: &gix::bstr::BString,
    oids: &[gix::ObjectId],
) -> Result<(), Error> {
    if lying.contains_key(path) {
        return Ok(());
    }
    for oid in oids {
        if repo.object_kind(*oid)? != gix::object::Kind::Tree {
            return Err(git_error(gix::error::message(
                "a directory entry does not name a tree and was not listed",
            )));
        }
    }
    Ok(())
}

/// An object store that remembers the size of the biggest blob read through it.
struct Metered<'a, T> {
    inner: &'a T,
    largest: std::cell::Cell<u64>,
}

impl<T: gix::objs::Find> gix::objs::Find for Metered<'_, T> {
    fn try_find<'b>(
        &self,
        id: &gix::oid,
        buffer: &'b mut Vec<u8>,
    ) -> gix::Result<Option<gix::objs::Data<'b>>> {
        let found = self.inner.try_find(id, buffer)?;
        if let Some(data) = &found
            && data.kind == gix::object::Kind::Blob
        {
            self.largest
                .set(self.largest.get().max(data.data.len() as u64));
        }
        Ok(found)
    }
}

impl<T: gix::objs::FindHeader> gix::objs::FindHeader for Metered<'_, T> {
    fn try_header(&self, id: &gix::oid) -> gix::Result<Option<gix::objs::Header>> {
        self.inner.try_header(id)
    }
}

/// A blob over `max_blob_bytes` that the rename search does not read.
struct Big {
    path: gix::bstr::BString,
    mode: gix::objs::tree::EntryMode,
    oid: gix::ObjectId,
}

fn file_name(path: &[u8]) -> &[u8] {
    path.iter()
        .rposition(|b| *b == b'/')
        .map_or(path, |i| &path[i + 1..])
}

/// Pairs big deletions with big additions that hold the very same blob, with
/// no read: the same id is the same bytes, so this is an exact rename and
/// needs no size or content (R29). One to one, destinations in path order,
/// and a source with the same file name wins, like the tracker's exact pass.
/// Every `Big` is a blob mode (`over_cap`), so there is no class check: the
/// same blob id with two blob modes is a rename, with or without a chmod.
/// Returns the renames and the additions and deletions left over.
fn pair_big_exact(adds: Vec<Big>, dels: Vec<Big>) -> (Vec<FileChange>, Vec<Big>, Vec<Big>) {
    let mut adds = adds;
    adds.sort_by(|a, b| a.path.cmp(&b.path));
    let mut dels: Vec<Option<Big>> = {
        let mut d = dels;
        d.sort_by(|a, b| a.path.cmp(&b.path));
        d.into_iter().map(Some).collect()
    };
    let mut renames = Vec::new();
    let mut unpaired = Vec::new();
    for add in adds {
        let mut best: Option<(usize, bool)> = None;
        for (i, del) in dels.iter().enumerate() {
            let Some(del) = del else { continue };
            if del.oid != add.oid {
                continue;
            }
            let same_name = file_name(&del.path) == file_name(&add.path);
            if best.is_none_or(|(_, best_same)| same_name && !best_same) {
                best = Some((i, same_name));
            }
        }
        match best.and_then(|(i, _)| dels[i].take()) {
            Some(del) => renames.push(FileChange {
                status: Status::Renamed,
                old_path: Some(del.path.into()),
                new_path: Some(add.path.into()),
                old_mode: Some(del.mode.value()),
                new_mode: Some(add.mode.value()),
                old_oid: Some(del.oid),
                new_oid: Some(add.oid),
                similarity: None,
            }),
            None => unpaired.push(add),
        }
    }
    (renames, unpaired, dels.into_iter().flatten().collect())
}

/// The refusal of R35. Counts only: no path, so nothing from the repository
/// reaches the text. It gives the limit and not the size of the change: the walk
/// stops when it passes the limit, so the size is not known.
fn too_many_changed_files(limit: usize) -> Error {
    Error::Usage(format!(
        "more than the limit of {limit} changed entries (files, and directories touched, added or removed); use git diff for a change this size"
    ))
}

/// The refusal of R38 for a long path: the limit, and no path.
fn too_long() -> Error {
    Error::Usage(format!(
        "a path is longer than {MAX_PATH_BYTES} bytes; use git diff for a change this size"
    ))
}

/// The refusal of R38, with the limit and no path.
fn too_deep(limit: usize) -> Error {
    Error::Usage(format!(
        "a path is nested more than the limit of {limit} directories; use git diff for a change this size"
    ))
}

/// The longest path, in bytes, that the walk lists (R38). It is the longest path
/// the platforms we support allow: `PATH_MAX` is 4096 on Linux and 1024 on
/// macOS. Longer than that is no tree a checkout can hold, and each queued tree
/// holds a copy of its path, so without it long names at depth would defeat the
/// bound on entries and levels.
pub(crate) const MAX_PATH_BYTES: usize = 4096;

/// The tree walk's visitor: the recorder, behind three bounds that stop the walk
/// (R35, R38).
///
/// * Entries. Every change the walk lists counts, and so does every tree it
///   queues, which is every change of a directory: files in every status,
///   directories added, removed or touched (a modification of a directory by a
///   directory, real or lying). A file changed under three directories is four
///   entries. The trees count because each queued tree holds a copy of its
///   path: counting only files would let many disjoint deep chains grow the
///   queue by files times depth. A rename is not yet paired here, so it counts as
///   its deletion and its addition. A lying directory entry (R34) becomes a unit.
///   The change that passes `limit` is not recorded, so the records never number
///   more than `limit`, and the queue never holds more than one tree over it.
/// * Depth: see below.
/// * Path bytes: a listed entry (or a queued tree) whose path is longer than
///   `MAX_PATH_BYTES` stops the walk. The path is read from the recorder in
///   `visit`, where the walk has pushed the entry's name, so it has copied at
///   most one name past the bound. An unchanged entry is pushed and never
///   listed, and its name is no reason to refuse.
///
/// A modification of a real directory (both objects proved to be trees, read
/// from the object header as `entry_lies` does, and an unreadable header does
/// not excuse it) is counted but not recorded: it is no unit and holds no file,
/// and the recorder stores a full path for each change it is given, so a chain
/// of D nested directories would keep D paths for one changed file (R38). Its
/// children are listed and counted. The walk's own path bookkeeping goes
/// through the other methods and is not affected.
///
/// The depth is the number of directories above the entries of the tree being
/// listed, counted as the walk queues and dequeues trees (the walk is breadth
/// first and calls `push_back_tracked_path_component` once for each tree it
/// will list and `pop_front_tracked_path_and_set_current` once as it starts it,
/// in the same order). The first change listed in a tree deeper than
/// `max_depth` stops the walk. gix gives no hook that can stop it earlier: the
/// path methods return nothing, so the stop comes at the next `visit`, which is
/// the first entry of the too-deep tree.
struct Bounded<'a> {
    repo: &'a Repo,
    recorder: gix_diff::tree::Recorder,
    limit: usize,
    seen: usize,
    over: bool,
    max_depth: usize,
    /// The most trees queued at once, for the tests (R38).
    #[cfg(test)]
    peak_queued: usize,
    /// The directories above the tree being listed.
    level: usize,
    /// The level of each tree that is queued, in queue order.
    queued: std::collections::VecDeque<usize>,
    too_deep: bool,
    too_long: bool,
}

impl Bounded<'_> {
    /// A modification of a directory by a directory that holds only trees.
    fn is_real_directory_change(&self, change: &visit::Change) -> bool {
        let visit::Change::Modification {
            previous_entry_mode,
            previous_oid,
            entry_mode,
            oid,
        } = change
        else {
            return false;
        };
        previous_entry_mode.is_tree()
            && entry_mode.is_tree()
            && [(*previous_entry_mode, *previous_oid), (*entry_mode, *oid)]
                .into_iter()
                .all(|(mode, oid)| matches!(entry_lies(self.repo, mode.value(), oid), Ok(false)))
    }
}

impl gix_diff::tree::Visit for Bounded<'_> {
    fn pop_front_tracked_path_and_set_current(&mut self) {
        self.level = self.queued.pop_front().unwrap_or(self.level);
        self.recorder.pop_front_tracked_path_and_set_current();
    }

    fn push_back_tracked_path_component(&mut self, component: &gix::bstr::BStr) {
        self.queued.push_back(self.level.saturating_add(1));
        #[cfg(test)]
        {
            self.peak_queued = self.peak_queued.max(self.queued.len());
        }
        self.recorder.push_back_tracked_path_component(component);
    }

    fn push_path_component(&mut self, component: &gix::bstr::BStr) {
        self.recorder.push_path_component(component);
    }

    fn pop_path_component(&mut self) {
        self.recorder.pop_path_component();
    }

    fn visit(&mut self, change: visit::Change) -> visit::Action {
        if self.level > self.max_depth {
            self.too_deep = true;
            return std::ops::ControlFlow::Break(());
        }
        // The path of the entry, as the walk has built it. Read here and not
        // as it is pushed: an unchanged entry with a long name is pushed and
        // never listed, and is no reason to refuse the change.
        if self.recorder.path().len() > MAX_PATH_BYTES {
            self.too_long = true;
            return std::ops::ControlFlow::Break(());
        }
        self.seen = self.seen.saturating_add(1);
        if self.seen > self.limit {
            self.over = true;
            return std::ops::ControlFlow::Break(());
        }
        if self.is_real_directory_change(&change) {
            return std::ops::ControlFlow::Continue(());
        }
        self.recorder.visit(change)
    }
}

#[cfg(test)]
thread_local! {
    /// How many records the last tree walk on this thread had kept when it
    /// ended. A test uses it to show that the walk stops at the limit and does
    /// not collect the whole diff first (R35).
    pub(crate) static RECORDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The most trees the last walk on this thread had queued at once. Each
    /// holds a copy of its path, so it is the live memory of the walk (R38).
    pub(crate) static PEAK_QUEUED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The tree diff behind `file_changes` and `changed_paths`.
///
/// gix's own `tree_with_rewrites` is not used for the rename search. It reads
/// every candidate blob whatever its size: the blob pipeline skips the size
/// threshold when it is scoring renames
/// (gix-diff-0.71.0/src/blob/pipeline.rs:407-413), and
/// `Tracker::estimate_similarity` calls `similarity_signature` for any pair
/// whose sizes are close (src/rewrites/tracker.rs:569-625). So a 400 MiB file renamed
/// with an edit was read in full before `analyze` could look at the cap (R29).
///
/// Instead this records the plain tree diff (`gix_diff::tree` with a
/// `Recorder`) and drives `gix_diff::rewrites::Tracker`, the same tracker
/// `tree_with_rewrites` uses, over the additions and deletions:
///
/// * a blob over `max_blob_bytes` by its header (`find_header`, no read) never
///   enters the tracker, so it is never read. It is a plain addition or
///   deletion, unless an addition and a deletion hold the same blob id, which
///   `pair_big_exact` pairs as an exact rename with no read;
/// * everything else goes to the tracker, with the same options as before
///   (similarity, limit, no copies, empty files not tracked) and the same
///   attribute-free blob platform.
///
/// Directory entries are dropped, as before: `tree_with_rewrites` inferred
/// directory renames on top of the file renames and `file_change` threw them
/// away. The object store passed to the tracker is a `Metered` wrapper that
/// reports the biggest blob read, so the bound is observable.
fn tree_changes(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
    search: Option<RenameSearch>,
    max_entries: usize,
    max_depth: usize,
) -> Result<(Vec<FileChange>, DiffStats), Error> {
    use gix_diff::tree::recorder::Change as Rec;
    let git = repo.gix();
    let lhs = base
        .attach(git)
        .object()
        .and_then(|o| o.peel_to_tree())
        .map_err(git_error)?;
    let rhs = head
        .attach(git)
        .object()
        .and_then(|o| o.peel_to_tree())
        .map_err(git_error)?;

    let mut walk = Bounded {
        repo,
        recorder: gix_diff::tree::Recorder::default()
            .track_location(Some(gix_diff::tree::recorder::Location::Path)),
        limit: max_entries,
        seen: 0,
        over: false,
        max_depth,
        #[cfg(test)]
        peak_queued: 0,
        level: 0,
        queued: std::collections::VecDeque::new(),
        too_deep: false,
        too_long: false,
    };
    let walked = gix_diff::tree(
        gix::objs::TreeRefIter::from_bytes(&lhs.data, lhs.id.kind()),
        gix::objs::TreeRefIter::from_bytes(&rhs.data, rhs.id.kind()),
        gix_diff::tree::State::default(),
        &LenientTrees {
            inner: &git.objects,
            hash: git.object_hash(),
        },
        &mut walk,
    );
    #[cfg(test)]
    {
        RECORDED.with(|c| c.set(walk.recorder.records.len()));
        PEAK_QUEUED.with(|c| c.set(walk.peak_queued));
    }
    if walk.over {
        return Err(too_many_changed_files(max_entries));
    }
    if walk.too_deep {
        return Err(too_deep(max_depth));
    }
    if walk.too_long {
        return Err(too_long());
    }
    walked.map_err(git_error)?;
    let recorder = walk.recorder;

    let mut out = Vec::new();
    let mut stats = DiffStats::default();
    let mut tracker = search.map(|s| Tracker::<visit::Change>::new(s.rewrites));
    let (mut big_adds, mut big_dels) = (Vec::new(), Vec::new());
    let (mut blob_adds, mut blob_dels) = (0usize, 0usize);
    // Whether a blob is over the cap, by its header. Only a blob is looked up:
    // a gitlink's id is not in the object store, and the tracker never reads
    // a symlink.
    let over_cap = |mode: gix::objs::tree::EntryMode, oid: gix::ObjectId| -> Result<bool, Error> {
        let Some(search) = search else {
            return Ok(false);
        };
        if !mode.is_blob() {
            return Ok(false);
        }
        let size = git.find_header(oid).map_err(git_error)?.size();
        Ok(size > search.max_blob_bytes)
    };
    // Whether a tree entry lies about its object (R34).
    let lies =
        |mode: gix::objs::tree::EntryMode, oid: gix::ObjectId| entry_lies(repo, mode.value(), oid);
    // The directory entries that lie about their object, by path, with the
    // sides each has (R34). The walk shows a directory entry only as a change
    // of the directory, and reads the object it names as an empty tree, so these
    // are found here and become file units of their own. A file at the same path
    // on the other side joins the unit in the loop below.
    let mut lying: BTreeMap<gix::bstr::BString, Lying> = BTreeMap::new();
    for record in &recorder.records {
        let (path, old, new) = match record {
            Rec::Addition {
                entry_mode,
                oid,
                path,
                ..
            } if entry_mode.is_tree() => (path, None, Some((*entry_mode, *oid))),
            Rec::Deletion {
                entry_mode,
                oid,
                path,
                ..
            } if entry_mode.is_tree() => (path, Some((*entry_mode, *oid)), None),
            Rec::Modification {
                previous_entry_mode,
                previous_oid,
                entry_mode,
                oid,
                path,
            } if previous_entry_mode.is_tree() && entry_mode.is_tree() => (
                path,
                Some((*previous_entry_mode, *previous_oid)),
                Some((*entry_mode, *oid)),
            ),
            _ => continue,
        };
        let mut lie = false;
        for (mode, oid) in old.into_iter().chain(new) {
            lie |= lies(mode, oid)?;
        }
        if lie {
            let entry = lying.entry(path.clone()).or_default();
            entry.old = entry.old.or(old);
            entry.new = entry.new.or(new);
        }
    }
    for record in recorder.records {
        match record {
            Rec::Modification {
                previous_entry_mode,
                previous_oid,
                entry_mode,
                oid,
                path,
            } => match (previous_entry_mode.is_tree(), entry_mode.is_tree()) {
                // A directory whose contents changed: its files are listed. One
                // that lies about either side is a unit of its own, built from
                // `lying` (R34).
                (true, true) => {
                    real_trees_or_listed(repo, &lying, &path, &[previous_oid, oid])?;
                }
                (false, false) => {
                    let status = if class(previous_entry_mode) == class(entry_mode) {
                        Status::Modified
                    } else {
                        Status::TypeChange
                    };
                    out.push(FileChange {
                        status,
                        old_path: Some(path.clone().into()),
                        new_path: Some(path.into()),
                        old_mode: Some(previous_entry_mode.value()),
                        new_mode: Some(entry_mode.value()),
                        old_oid: Some(previous_oid),
                        new_oid: Some(oid),
                        similarity: None,
                    });
                }
                // gix reports a file turned into a directory (or back) as a
                // deletion and an addition. If that ever changes, stop: this
                // entry would otherwise be dropped silently.
                _ => {
                    return Err(git_error(gix::error::message(
                        "a change between a file and a directory was reported as a modification",
                    )));
                }
            },
            Rec::Addition {
                entry_mode,
                oid,
                path,
                ..
            } => {
                // A real directory is not listed: its files are. One that lies
                // is a unit of its own, built from `lying` (R34).
                if entry_mode.is_tree() {
                    real_trees_or_listed(repo, &lying, &path, &[oid])?;
                    continue;
                }
                // The other side of a lying directory entry at this path: one
                // change with both sides, never a second one at the same path,
                // and never paired by the rename search (R34).
                if let Some(l) = lying.get_mut(&path)
                    && l.new.is_none()
                {
                    l.new = Some((entry_mode, oid));
                    continue;
                }
                let Some(tracker) = tracker.as_mut() else {
                    out.push(added(path, entry_mode, oid));
                    continue;
                };
                // An entry that lies never enters the rename search, which
                // would read the object as a blob (R34).
                if lies(entry_mode, oid)? {
                    out.push(added(path, entry_mode, oid));
                    continue;
                }
                blob_adds += usize::from(entry_mode.is_blob());
                if over_cap(entry_mode, oid)? {
                    big_adds.push(Big {
                        path,
                        mode: entry_mode,
                        oid,
                    });
                } else {
                    let change = visit::Change::Addition {
                        entry_mode,
                        oid,
                        relation: None,
                    };
                    refuse_if_not_kept(tracker.try_push_change(change, path.as_ref()))?;
                }
            }
            Rec::Deletion {
                entry_mode,
                oid,
                path,
                ..
            } => {
                if entry_mode.is_tree() {
                    real_trees_or_listed(repo, &lying, &path, &[oid])?;
                    continue;
                }
                if let Some(l) = lying.get_mut(&path)
                    && l.old.is_none()
                {
                    l.old = Some((entry_mode, oid));
                    continue;
                }
                let Some(tracker) = tracker.as_mut() else {
                    out.push(deleted(path, entry_mode, oid));
                    continue;
                };
                if lies(entry_mode, oid)? {
                    out.push(deleted(path, entry_mode, oid));
                    continue;
                }
                blob_dels += usize::from(entry_mode.is_blob());
                if over_cap(entry_mode, oid)? {
                    big_dels.push(Big {
                        path,
                        mode: entry_mode,
                        oid,
                    });
                } else {
                    let change = visit::Change::Deletion {
                        entry_mode,
                        oid,
                        relation: None,
                    };
                    refuse_if_not_kept(tracker.try_push_change(change, path.as_ref()))?;
                }
            }
        }
    }

    // One unit per lying entry, with both sides if the path has both (a file on
    // the other side, a directory that was a directory before).
    for (path, l) in lying {
        out.push(match (l.old, l.new) {
            (Some(old), Some(new)) => {
                let status = if class(old.0) == class(new.0) {
                    Status::Modified
                } else {
                    Status::TypeChange
                };
                FileChange {
                    status,
                    old_path: Some(path.clone().into()),
                    new_path: Some(path.into()),
                    old_mode: Some(old.0.value()),
                    new_mode: Some(new.0.value()),
                    old_oid: Some(old.1),
                    new_oid: Some(new.1),
                    similarity: None,
                }
            }
            (Some(old), None) => deleted(path, old.0, old.1),
            (None, Some(new)) => added(path, new.0, new.1),
            (None, None) => continue,
        });
    }

    if let (Some(mut tracker), Some(_)) = (tracker, search) {
        // `over_cap` is true only for a blob mode (100644, 100755 or any other
        // mode with the regular-file type bits), so every `Big` is one and a
        // pair never crosses classes: there is no class check in the pairing.
        debug_assert!(
            big_adds.iter().chain(&big_dels).all(|b| b.mode.is_blob()),
            "a big entry that is not a blob"
        );
        let (renames, big_adds, big_dels) = pair_big_exact(big_adds, big_dels);
        out.extend(renames);
        // A big file with a possible partner that the search did not look at.
        stats.rename_search_skipped_over_cap =
            (!big_adds.is_empty() && blob_dels > 0) || (!big_dels.is_empty() && blob_adds > 0);
        out.extend(big_adds.into_iter().map(|b| added(b.path, b.mode, b.oid)));
        out.extend(big_dels.into_iter().map(|b| deleted(b.path, b.mode, b.oid)));

        let mut platform = attribute_free_platform(git.object_hash());
        let metered = Metered {
            inner: &git.objects,
            largest: std::cell::Cell::new(0),
        };
        let outcome = tracker
            .emit(
                |dest, source| {
                    let path: Vec<u8> = dest.location.to_vec();
                    out.push(match source {
                        Some(src) => FileChange {
                            status: match src.kind {
                                tracker::visit::SourceKind::Rename => Status::Renamed,
                                tracker::visit::SourceKind::Copy => Status::Copied,
                            },
                            old_path: Some(src.location.to_vec()),
                            new_path: Some(path),
                            old_mode: Some(src.entry_mode.value()),
                            new_mode: Some(dest.change.entry_mode().value()),
                            old_oid: Some(src.change.oid().to_owned()),
                            new_oid: Some(dest.change.oid().to_owned()),
                            similarity: src.similarity.map(|s| s.score()),
                        },
                        None => match dest.change {
                            visit::Change::Addition {
                                entry_mode, oid, ..
                            } => added(path.into(), entry_mode, oid),
                            visit::Change::Deletion {
                                entry_mode, oid, ..
                            } => deleted(path.into(), entry_mode, oid),
                            // `try_push_change` never keeps a modification.
                            visit::Change::Modification { .. } => {
                                return std::ops::ControlFlow::Continue(());
                            }
                        },
                    });
                    std::ops::ControlFlow::Continue(())
                },
                &mut platform,
                &metered,
                |_| Ok::<(), std::convert::Infallible>(()),
                tracker::Context::default(),
            )
            .map_err(git_error)?;
        stats.rename_limit_exceeded =
            outcome.num_similarity_checks_skipped_for_rename_tracking_due_to_limit > 0;
        stats.largest_rename_read = metered.largest.get();
    }
    Ok((out, stats))
}

fn added(
    path: gix::bstr::BString,
    mode: gix::objs::tree::EntryMode,
    oid: gix::ObjectId,
) -> FileChange {
    FileChange {
        status: Status::Added,
        old_path: None,
        new_path: Some(path.into()),
        old_mode: None,
        new_mode: Some(mode.value()),
        old_oid: None,
        new_oid: Some(oid),
        similarity: None,
    }
}

fn deleted(
    path: gix::bstr::BString,
    mode: gix::objs::tree::EntryMode,
    oid: gix::ObjectId,
) -> FileChange {
    FileChange {
        status: Status::Deleted,
        old_path: Some(path.into()),
        new_path: None,
        old_mode: Some(mode.value()),
        new_mode: None,
        old_oid: Some(oid),
        new_oid: None,
        similarity: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_testkit::RepoBuilder;

    /// R35: the walk stops when the count passes the limit. It does not collect
    /// the whole diff and count it after, which would hold the memory the limit
    /// is there to bound.
    #[test]
    fn the_walk_stops_at_the_limit_and_does_not_collect_the_diff() {
        let mut repo = RepoBuilder::new();
        repo.write("keep.txt", b"keep\n");
        let base = repo.commit("base");
        for i in 0..40 {
            repo.write(format!("d/f{i:02}.txt"), b"x\n");
        }
        let head = repo.commit("head");
        let open = Repo::open(repo.path()).unwrap();
        let (base, head) = (
            open.resolve_commit(&base).unwrap(),
            open.resolve_commit(&head).unwrap(),
        );
        RECORDED.with(|c| c.set(0));
        let opts = Options {
            max_changed_files: 5,
            ..Options::default()
        };
        assert!(matches!(
            changed_sides(&open, base, head, &opts),
            Err(Error::Usage(_))
        ));
        let kept = RECORDED.with(std::cell::Cell::get);
        assert!(kept <= 5, "{kept} records kept for a limit of 5");
    }

    /// R38: a chain of directories with one changed file at the bottom is one
    /// entry. The walk must not keep a record, and a path, for each level: the
    /// records are within the limit however deep the chain is.
    #[test]
    fn a_deep_chain_with_one_changed_file_keeps_one_record_and_not_one_per_level() {
        // About 3 s on a laptop, nearly all of it git writing 2000 trees twice.
        // 2000 is as deep as a path of 1-byte names can go in 4096 bytes.
        let kept = review_testkit::with_timeout(
            std::time::Duration::from_secs(90),
            "a chain of 2000 directories",
            || {
                let s = review_testkit::deep_chain(2000);
                let open = Repo::open(s.repo.path()).unwrap();
                let (base, head) = (
                    open.resolve_commit(&s.base).unwrap(),
                    open.resolve_commit(&s.head).unwrap(),
                );
                // 2000 directories and one file are 2001 entries (R38).
                let opts = Options {
                    max_changed_files: 5000,
                    max_tree_depth: 10_000,
                    ..Options::default()
                };
                RECORDED.with(|c| c.set(0));
                let sides = changed_sides(&open, base, head, &opts).expect("one changed file");
                assert_eq!(sides.len(), 1);
                RECORDED.with(std::cell::Cell::get)
            },
        );
        assert!(kept <= 1, "{kept} records kept for one changed file");
    }

    /// R38: the trees a walk has queued at once are bounded by the limit, and not
    /// by the files times the depth. Each queued tree holds a copy of its path,
    /// and a real directory change used to be uncounted, so many disjoint deep
    /// chains grew the queue without a bound.
    #[test]
    fn many_disjoint_deep_chains_queue_no_more_trees_than_the_limit() {
        let s = review_testkit::deep_chains(200, 50);
        let open = Repo::open(s.repo.path()).unwrap();
        let (base, head) = (
            open.resolve_commit(&s.base).unwrap(),
            open.resolve_commit(&s.head).unwrap(),
        );
        let opts = Options {
            max_changed_files: 100,
            ..Options::default()
        };
        RECORDED.with(|c| c.set(0));
        PEAK_QUEUED.with(|c| c.set(0));
        assert!(matches!(
            changed_sides(&open, base, head, &opts),
            Err(Error::Usage(_))
        ));
        let (kept, queued) = (
            RECORDED.with(std::cell::Cell::get),
            PEAK_QUEUED.with(std::cell::Cell::get),
        );
        assert!(kept <= 100, "{kept} records kept for a limit of 100");
        assert!(queued <= 101, "{queued} trees queued for a limit of 100");
    }

    /// R38: the walk stops at the depth limit, and keeps nothing for the levels.
    #[test]
    fn the_walk_stops_at_the_depth_limit() {
        let s = review_testkit::deep_chain(200);
        let open = Repo::open(s.repo.path()).unwrap();
        let (base, head) = (
            open.resolve_commit(&s.base).unwrap(),
            open.resolve_commit(&s.head).unwrap(),
        );
        let opts = Options {
            max_tree_depth: 20,
            ..Options::default()
        };
        RECORDED.with(|c| c.set(0));
        assert!(matches!(
            changed_sides(&open, base, head, &opts),
            Err(Error::Usage(m)) if m.contains("nested more than the limit of 20 directories")
        ));
        let kept = RECORDED.with(std::cell::Cell::get);
        assert!(kept <= 1, "{kept} records kept");
    }

    /// R35, F1: the same directory written `40000` in one commit and `040000` in
    /// the other, many times over. Whatever gix makes of the spelling, it must
    /// not make records or units of them: the subtree is the same object.
    #[test]
    fn a_wide_root_of_directories_that_differ_only_in_the_mode_spelling_makes_no_units() {
        let s = review_testkit::mode_spellings(50);
        let open = Repo::open(s.repo.path()).unwrap();
        let (base, head) = (
            open.resolve_commit(&s.base).unwrap(),
            open.resolve_commit(&s.head).unwrap(),
        );
        let opts = Options {
            max_changed_files: 3,
            ..Options::default()
        };
        RECORDED.with(|c| c.set(0));
        let result = changed_sides(&open, base, head, &opts);
        let kept = RECORDED.with(std::cell::Cell::get);
        assert!(kept <= 3, "{kept} records kept for a limit of 3");
        match result {
            Ok(sides) => assert!(sides.is_empty(), "{} units from one directory", sides.len()),
            Err(Error::Git(_)) => {}
            Err(other) => panic!("a refusal of the count, not of the tree: {other}"),
        }
    }

    /// R35, from the review of the first count: a directory-mode entry that
    /// names a blob and changes between the two commits is listed as a
    /// modification of a directory by a directory, and it becomes a file unit of
    /// its own (R34). It must count, or a hostile head carries any number of
    /// them past the limit. The bound is on what the walk keeps, not only on
    /// the error: the records never number more than the limit.
    #[test]
    fn lying_directory_modifications_count_and_do_not_pile_up() {
        let s = review_testkit::lying_dir_modifications(40);
        let open = Repo::open(s.repo.path()).unwrap();
        let (base, head) = (
            open.resolve_commit(&s.base).unwrap(),
            open.resolve_commit(&s.head).unwrap(),
        );
        let limit = 5;
        let opts = Options {
            max_changed_files: limit,
            ..Options::default()
        };
        RECORDED.with(|c| c.set(0));
        assert!(matches!(
            changed_sides(&open, base, head, &opts),
            Err(Error::Usage(_))
        ));
        let kept = RECORDED.with(std::cell::Cell::get);
        assert!(kept <= limit, "{kept} records kept for a limit of {limit}");
        // At the limit they are all there: each is one unit.
        let at = Options {
            max_changed_files: 40,
            ..Options::default()
        };
        assert_eq!(file_changes(&open, base, head, &at).unwrap().0.len(), 40);
    }
}
