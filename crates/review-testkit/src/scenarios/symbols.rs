//! Scenario for changed symbols and `defines` and `uses` edges inside changed
//! files (M1.5b, R75 to R78). Builders only: the tests that use it live in
//! `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// `src/lib.rs` before the change.
const LIB_BASE: &str = "\
//! A small pantry ledger. The names are invented.

mod shelf;

pub fn scale(count: u32) -> u32 {
    count * 2
}

pub fn retire(count: u32) -> u32 {
    count + 1
}

pub fn old_total(rows: &[u32]) -> u32 {
    rows.iter().sum()
}

#[inline]
pub fn plain(count: u32) -> u32 {
    count
}

pub fn report(rows: &[u32]) -> u32 {
    let first = scale(rows[0]);
    first + old_total(rows)
}

pub fn stale(rows: &[u32]) -> u32 {
    old_total(rows) + 1
}
";

/// `src/lib.rs` after it: `scale` has a new body, `retire` is gone,
/// `old_total` is renamed `grand_total` (and `report` calls the new name),
/// and the attribute of `plain` changes. `stale` still calls the old name.
const LIB_HEAD: &str = "\
//! A small pantry ledger. The names are invented.

mod shelf;

pub fn scale(count: u32) -> u32 {
    count * 3
}

pub fn grand_total(rows: &[u32]) -> u32 {
    rows.iter().sum()
}

#[inline(always)]
pub fn plain(count: u32) -> u32 {
    count
}

pub fn report(rows: &[u32]) -> u32 {
    let first = scale(rows[0]);
    first + grand_total(rows)
}

pub fn stale(rows: &[u32]) -> u32 {
    old_total(rows) + 1
}
";

/// `src/shelf.rs` before the change.
const SHELF_BASE: &str = "\
pub struct Shelf {
    rows: Vec<u32>,
}

impl Shelf {
    pub fn bump(&mut self, by: u32) {
        self.rows.push(by);
    }
}

pub fn audit(shelf: &mut Shelf) {
    shelf.bump(1);
}

pub fn shadow(rows: &[u32]) -> u32 {
    let scale = rows.len() as u32;
    scale + 1
}
";

/// `src/shelf.rs` after it: the method `bump` has a new body.
const SHELF_HEAD: &str = "\
pub struct Shelf {
    rows: Vec<u32>,
}

impl Shelf {
    pub fn bump(&mut self, by: u32) {
        self.rows.push(by + 1);
    }
}

pub fn audit(shelf: &mut Shelf) {
    shelf.bump(1);
}

pub fn shadow(rows: &[u32]) -> u32 {
    let scale = rows.len() as u32;
    scale + 1
}
";

/// A small Rust crate with two changed files. `Cargo.toml` is the same in both
/// commits.
///
/// In `src/lib.rs`:
/// * `scale` is modified (a body edit). `report` calls it as a plain name.
/// * `retire` is removed.
/// * `old_total` is renamed `grand_total`: one removed symbol, one added one.
///   `report` changes to call the new name, and `stale` still calls the old
///   one, so its use points at the removed symbol.
/// * `plain` changes only in its attribute, a decoration of the function.
///
/// In `src/shelf.rs`:
/// * The method `bump` is modified. `audit` calls it as a method, so the use
///   is inferred at most.
/// * `shadow` binds a local named `scale` and then reads it. The binding gives
///   no edge, and the read may be taken for a use of `scale`, so it is
///   inferred at most.
pub fn symbols() -> Scenario {
    let mut repo = RepoBuilder::new();
    repo.write(
        "Cargo.toml",
        b"[package]\nname = \"pantry-ledger\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    repo.write("src/lib.rs", LIB_BASE.as_bytes());
    repo.write("src/shelf.rs", SHELF_BASE.as_bytes());
    let base = repo.commit("base");
    repo.write("src/lib.rs", LIB_HEAD.as_bytes());
    repo.write("src/shelf.rs", SHELF_HEAD.as_bytes());
    let head = repo.commit("head");
    Scenario { repo, base, head }
}
