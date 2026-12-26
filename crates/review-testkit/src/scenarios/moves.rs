//! Scenarios for the `moved` change kind (ADR 0023, R64). Builders only: the
//! tests that use them live in `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// STUB (RED): one edit, no moves. The real content follows in the next commit.
pub fn moved_items() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write("stub.txt", b"one\n");
    let base = repo.commit("base");
    repo.write("stub.txt", b"two\n");
    let head = repo.commit("stub");
    Scenario { repo, base, head }
}
