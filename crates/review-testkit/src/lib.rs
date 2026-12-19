//! Dev-only fixture builder: synthetic git repositories for tests.
//!
//! This stub only lets the tests compile. The implementation follows in the
//! next commit.

// This crate builds fixtures by running git. No other crate may do that.
#![allow(clippy::disallowed_methods)]

use std::path::Path;

/// A repository in a temporary directory.
pub struct RepoBuilder {
    dir: tempfile::TempDir,
}

impl RepoBuilder {
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn write(&mut self, _rel: impl AsRef<Path>, _bytes: &[u8]) {}

    pub fn symlink(&mut self, _rel: impl AsRef<Path>, _target: &str) {}

    pub fn remove(&mut self, _rel: impl AsRef<Path>) {}

    pub fn chmod_x(&mut self, _rel: impl AsRef<Path>) {}

    pub fn git(&mut self, _args: &[&str]) -> String {
        String::new()
    }

    pub fn commit(&mut self, _msg: &str) -> String {
        String::new()
    }

    pub fn branch(&mut self, _name: &str) {}

    pub fn checkout(&mut self, _name: &str) {}
}

impl Default for RepoBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// A repository plus the two revisions a test compares.
pub struct Scenario {
    pub repo: RepoBuilder,
    pub base: String,
    pub head: String,
}

/// Every scenario that `Repo::open` accepts, by name.
pub fn openable_scenarios() -> Vec<(&'static str, Scenario)> {
    Vec::new()
}

/// Oracle: `git diff --name-status --no-renames`, sorted.
pub fn git_name_status(_repo: &Path, _base: &str, _head: &str) -> Vec<String> {
    Vec::new()
}
