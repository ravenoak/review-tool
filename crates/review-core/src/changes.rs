//! File-level changes between two commits (I1: nothing may be hidden).
//!
//! The tree diff and the rename tracker come from gix-diff. The rename tracker
//! needs a blob platform to read file contents, and a platform built the usual
//! way reads the index and `.gitattributes` and can name a clean/smudge or
//! textconv driver from repository config. That is repository-controlled code
//! (I2). Ours is built by hand with no attributes and no drivers, so no driver
//! can ever be selected (see `attribute_free_platform`).

use gix::prelude::ObjectIdExt;
use gix_diff::{
    Rewrites,
    blob::{Pipeline, Platform, pipeline, platform},
    tree_with_rewrites::{self, Change},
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
/// Directories never appear. gix also reports an inferred rename for a whole
/// directory: those entries are dropped, and the per-file renames stay. A
/// directory that becomes a file (or the reverse) shows as the deletion of one
/// and the addition of the other.
///
/// Copy detection is off: a copied file is an addition.
///
/// `opts.rename_percentage` must be a number from 0.0 to 1.0 and
/// `opts.rename_limit` must be above 0 (gix reads 0 as no limit): otherwise
/// `Error::Usage`.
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
    let (mut out, stats) = tree_changes(repo, base, head, Some(rewrites))?;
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
/// `diff_tree_to_tree` or `Tree::changes()`.
pub fn changed_paths(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
) -> Result<std::collections::BTreeSet<Vec<u8>>, Error> {
    let (changes, _) = tree_changes(repo, base, head, None)?;
    Ok(changes
        .into_iter()
        .flat_map(|c| [c.old_path, c.new_path])
        .flatten()
        .collect())
}

/// The tree diff behind `file_changes` and `changed_paths`, in gix's order.
fn tree_changes(
    repo: &Repo,
    base: gix::ObjectId,
    head: gix::ObjectId,
    rewrites: Option<Rewrites>,
) -> Result<(Vec<FileChange>, DiffStats), Error> {
    let repo = repo.gix();
    let lhs = base
        .attach(repo)
        .object()
        .and_then(|o| o.peel_to_tree())
        .map_err(git_error)?;
    let rhs = head
        .attach(repo)
        .object()
        .and_then(|o| o.peel_to_tree())
        .map_err(git_error)?;

    let mut platform = attribute_free_platform(repo.object_hash());
    let mut out = Vec::new();
    let outcome = gix_diff::tree_with_rewrites(
        gix::objs::TreeRefIter::from_bytes(&lhs.data, lhs.id.kind()),
        gix::objs::TreeRefIter::from_bytes(&rhs.data, rhs.id.kind()),
        &mut platform,
        &mut Default::default(),
        &repo.objects,
        |change| -> gix::Result<_> {
            if let Some(file_change) = file_change(change.into_owned())? {
                out.push(file_change);
            }
            Ok(std::ops::ControlFlow::Continue(()))
        },
        tree_with_rewrites::Options {
            location: Some(gix_diff::tree::recorder::Location::Path),
            rewrites,
        },
    )
    .map_err(git_error)?;

    let skipped = outcome
        .map(|o| o.num_similarity_checks_skipped_for_rename_tracking_due_to_limit)
        .unwrap_or(0);
    Ok((
        out,
        DiffStats {
            rename_limit_exceeded: skipped > 0,
            // A stub that fails closed until the search is bounded (R29).
            rename_search_skipped_over_cap: false,
            largest_rename_read: u64::MAX,
        },
    ))
}

/// The file change for one gix change, or `None` for a directory entry.
fn file_change(change: Change) -> gix::Result<Option<FileChange>> {
    let file_change = match change {
        Change::Addition {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                return Ok(None);
            }
            FileChange {
                status: Status::Added,
                old_path: None,
                new_path: Some(location.into()),
                old_mode: None,
                new_mode: Some(entry_mode.value()),
                old_oid: None,
                new_oid: Some(id),
                similarity: None,
            }
        }
        Change::Deletion {
            location,
            entry_mode,
            id,
            ..
        } => {
            if entry_mode.is_tree() {
                return Ok(None);
            }
            FileChange {
                status: Status::Deleted,
                old_path: Some(location.into()),
                new_path: None,
                old_mode: Some(entry_mode.value()),
                new_mode: None,
                old_oid: Some(id),
                new_oid: None,
                similarity: None,
            }
        }
        Change::Modification {
            location,
            previous_entry_mode,
            previous_id,
            entry_mode,
            id,
        } => {
            match (previous_entry_mode.is_tree(), entry_mode.is_tree()) {
                // A directory whose contents changed: its files are listed.
                (true, true) => return Ok(None),
                (false, false) => {}
                // gix reports a file turned into a directory (or back) as a
                // deletion and an addition. If that ever changes, stop: this
                // entry would otherwise be dropped silently.
                _ => {
                    return Err(gix::error::message(
                        "a change between a file and a directory was reported as a modification",
                    )
                    .into());
                }
            }
            let status = if class(previous_entry_mode) == class(entry_mode) {
                Status::Modified
            } else {
                Status::TypeChange
            };
            FileChange {
                status,
                old_path: Some(location.clone().into()),
                new_path: Some(location.into()),
                old_mode: Some(previous_entry_mode.value()),
                new_mode: Some(entry_mode.value()),
                old_oid: Some(previous_id),
                new_oid: Some(id),
                similarity: None,
            }
        }
        Change::Rewrite {
            source_location,
            source_entry_mode,
            source_id,
            similarity,
            entry_mode,
            id,
            location,
            copy,
            ..
        } => {
            // An inferred rename of a whole directory: the files are listed.
            if entry_mode.is_tree() || source_entry_mode.is_tree() {
                return Ok(None);
            }
            FileChange {
                status: if copy {
                    Status::Copied
                } else {
                    Status::Renamed
                },
                old_path: Some(source_location.into()),
                new_path: Some(location.into()),
                old_mode: Some(source_entry_mode.value()),
                new_mode: Some(entry_mode.value()),
                old_oid: Some(source_id),
                new_oid: Some(id),
                similarity: similarity.map(|s| s.score()),
            }
        }
    };
    Ok(Some(file_change))
}
