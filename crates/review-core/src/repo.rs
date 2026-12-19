//! Hardened repository access (I2). Stub: the tests come first.

use std::path::Path;

use crate::Error;

/// Rejects every repo-local config section. Stub.
#[doc(hidden)]
pub fn reject_repo_local(_meta: &gix::config::file::Metadata) -> bool {
    true
}

/// The options `Repo::open` uses. Stub.
#[doc(hidden)]
pub fn hardened_options() -> gix::open::Options {
    gix::open::Options::isolated()
}

/// A repository opened for reading only. Stub.
#[derive(Debug)]
pub struct Repo {
    _repo: gix::Repository,
}

impl Repo {
    pub fn open(_path: &Path) -> Result<Repo, Error> {
        Err(Error::Git("not implemented".into()))
    }

    pub fn resolve_commit(&self, _spec: &str) -> Result<gix::ObjectId, Error> {
        Err(Error::Git("not implemented".into()))
    }

    pub fn merge_base(&self, _a: gix::ObjectId, _b: gix::ObjectId) -> Result<gix::ObjectId, Error> {
        Err(Error::Git("not implemented".into()))
    }

    pub fn read_at(
        &self,
        _commit: gix::ObjectId,
        _path: &str,
    ) -> Result<Option<(gix::ObjectId, Vec<u8>)>, Error> {
        Err(Error::Git("not implemented".into()))
    }
}
