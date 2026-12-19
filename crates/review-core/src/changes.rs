//! File-level changes between two commits (stub, to be implemented).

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

/// One changed file. Paths are raw bytes: a name need not be UTF-8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub status: Status,
    pub old_path: Option<Vec<u8>>,
    pub new_path: Option<Vec<u8>>,
    pub old_mode: Option<u16>,
    pub new_mode: Option<u16>,
    pub old_oid: Option<gix::ObjectId>,
    pub new_oid: Option<gix::ObjectId>,
    pub similarity: Option<u16>,
}

/// Facts about the diff that are not a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffStats {
    pub rename_limit_exceeded: bool,
}

/// Stub: returns nothing.
pub fn file_changes(
    _repo: &Repo,
    _base: gix::ObjectId,
    _head: gix::ObjectId,
    _opts: &Options,
) -> Result<(Vec<FileChange>, DiffStats), Error> {
    Ok((Vec::new(), DiffStats::default()))
}
