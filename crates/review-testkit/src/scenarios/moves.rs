//! Scenarios for the `moved` change kind (ADR 0023, R64). Builders only: the
//! tests that use them live in `review-core`. Every name here is invented.

use crate::{RepoBuilder, Scenario};

/// A Rust function of three lines, named for its case.
fn rs_fn(name: &str, delta: u32) -> String {
    format!(
        "fn {name}(count: u32) -> u32 {{\n    let shifted = count + {delta};\n    shifted\n}}\n"
    )
}

/// The same, with a doc comment and an attribute above it.
fn rs_fn_documented(name: &str, delta: u32) -> String {
    format!(
        "/// Shifts a count for the {name} case.\n#[inline]\n{}",
        rs_fn(name, delta)
    )
}

/// Items are separated by one blank line, the way a formatter writes them.
fn join(items: &[&str]) -> String {
    items.join("\n")
}

/// Each case has its own files, so the expectations are independent. Function
/// names carry the case name, so no item text repeats across cases (the engine
/// asks that a moved item occurs exactly once on each side in the whole model).
///
/// Moved (both hunks of the pair are `moved`):
/// * `same/rs.rs`: four functions; `same_offset`, which has a `///` comment and
///   a `#[inline]` attribute, goes from the top to the bottom. Two hunks (a
///   removal and an insertion) in the one file.
/// * `cross/from.rs` to `cross/to.rs`: `cross_shift` leaves one Rust file and
///   arrives in another. Both files keep other content.
/// * `py/a.py` to `py/b.py`: a decorated function and a class, adjacent, move
///   from one Python file to another.
/// * `src/ctl_from.rs` to `src/ctl_to.rs`: the control of the `build.rs` case,
///   `ctl_shift` moves between two files in `src/`.
///
/// Not moved (every hunk is `edit`):
/// * `twin/a.rs`, `twin/b.rs`, `twin/c.rs`: the same function text, `twin_shift`,
///   leaves `a.rs` and `b.rs` and arrives in `c.rs`. The key occurs twice among
///   the removals.
/// * `build.rs` (tier `t0`) loses `build_shift`, which arrives in
///   `src/lib_moved.rs`. Both ends must be eligible.
/// * `notes/readme_moved.md`: a section moves inside a Markdown file. Markdown
///   is not parsed for items (comrak is deferred).
pub fn moved_items() -> Scenario {
    let mut repo = RepoBuilder::new();

    // Same file: the documented function is first at base, last at head.
    let (offset, scale, clamp, fold) = (
        rs_fn_documented("same_offset", 11),
        rs_fn("same_scale", 12),
        rs_fn("same_clamp", 13),
        rs_fn("same_fold", 14),
    );
    repo.write(
        "same/rs.rs",
        join(&[&offset, &scale, &clamp, &fold]).as_bytes(),
    );

    // Across Rust files.
    let (keep_from, keep_to, shift) = (
        rs_fn("cross_keep_from", 21),
        rs_fn("cross_keep_to", 22),
        rs_fn("cross_shift", 23),
    );
    repo.write("cross/from.rs", join(&[&keep_from, &shift]).as_bytes());
    repo.write("cross/to.rs", keep_to.as_bytes());

    // Across Python files: a decorated function and a class.
    let py_keep_a = "def py_keep_a(value):\n    text = str(value)\n    return text\n";
    let py_keep_b = "def py_keep_b(value):\n    text = repr(value)\n    return text\n";
    let py_moved = "@cached\ndef py_render(value):\n    text = str(value)\n    return text.strip()\n\n\nclass PyLedger:\n    def __init__(self):\n        self.rows = []\n";
    repo.write("py/a.py", format!("{py_keep_a}\n\n{py_moved}").as_bytes());
    repo.write("py/b.py", py_keep_b.as_bytes());

    // A twin: the same text leaves two files and arrives in a third.
    let (twin, keep_a, keep_b, keep_c) = (
        rs_fn("twin_shift", 31),
        rs_fn("twin_keep_a", 32),
        rs_fn("twin_keep_b", 33),
        rs_fn("twin_keep_c", 34),
    );
    repo.write("twin/a.rs", join(&[&keep_a, &twin]).as_bytes());
    repo.write("twin/b.rs", join(&[&keep_b, &twin]).as_bytes());
    repo.write("twin/c.rs", keep_c.as_bytes());

    // A t0 path, and a control in `src/`.
    let (build_keep, build_shift, lib_keep) = (
        rs_fn("build_keep", 41),
        rs_fn("build_shift", 42),
        rs_fn("lib_keep", 43),
    );
    let (ctl_keep_from, ctl_keep_to, ctl_shift) = (
        rs_fn("ctl_keep_from", 44),
        rs_fn("ctl_keep_to", 45),
        rs_fn("ctl_shift", 46),
    );
    repo.write("build.rs", join(&[&build_keep, &build_shift]).as_bytes());
    repo.write("src/lib_moved.rs", lib_keep.as_bytes());
    repo.write(
        "src/ctl_from.rs",
        join(&[&ctl_keep_from, &ctl_shift]).as_bytes(),
    );
    repo.write("src/ctl_to.rs", ctl_keep_to.as_bytes());

    // Markdown: the second section goes to the top.
    let intro = "# Notes\n\nThe intro paragraph of the notes file.\nIt has two lines.\n";
    let usage = "## Usage\n\nRun the notes tool with no arguments.\nIt prints a short list.\n";
    let limits = "## Limits\n\nThe notes tool reads one file at a time.\nIt never writes.\n";
    repo.write(
        "notes/readme_moved.md",
        format!("{intro}\n{usage}\n{limits}").as_bytes(),
    );
    let base = repo.commit("base");

    repo.write(
        "same/rs.rs",
        join(&[&scale, &clamp, &fold, &offset]).as_bytes(),
    );
    repo.write("cross/from.rs", keep_from.as_bytes());
    repo.write("cross/to.rs", join(&[&keep_to, &shift]).as_bytes());
    repo.write("py/a.py", py_keep_a.as_bytes());
    repo.write("py/b.py", format!("{py_keep_b}\n\n{py_moved}").as_bytes());
    repo.write("twin/a.rs", keep_a.as_bytes());
    repo.write("twin/b.rs", keep_b.as_bytes());
    repo.write("twin/c.rs", join(&[&keep_c, &twin]).as_bytes());
    repo.write("build.rs", build_keep.as_bytes());
    repo.write(
        "src/lib_moved.rs",
        join(&[&lib_keep, &build_shift]).as_bytes(),
    );
    repo.write("src/ctl_from.rs", ctl_keep_from.as_bytes());
    repo.write(
        "src/ctl_to.rs",
        join(&[&ctl_keep_to, &ctl_shift]).as_bytes(),
    );
    repo.write(
        "notes/readme_moved.md",
        format!("{intro}\n{limits}\n{usage}").as_bytes(),
    );
    let head = repo.commit("move items");
    Scenario { repo, base, head }
}
