//! Tests for the line diff and for hunk identity.
//!
//! The reconstruction tests are the engine of I1: applying the hunks to the old
//! bytes must give the new bytes exactly. The fingerprint tests pin what a
//! reviewed mark is allowed to survive (ADR 0013).

use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence, TestRunner};
use review_core::{
    LineHunk, apply_hunks, assign_ids, diff_lines, empty_hunk_file_identity, file_fingerprints,
    hunk_fingerprint, hunk_id, line_file_identity, split_lines, validate_hunks,
};
use review_testkit::with_timeout;
use std::time::Duration;

/// Seeds of failing proptest cases are saved here and replayed first on every
/// run (#27). Commit the file when a failure adds a line to it. The path is
/// fixed at build time, so it does not depend on the directory of the run.
const REGRESSIONS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/proptest-regressions/linediff.txt"
);

// --- Reconstruction -------------------------------------------------------

fn check_valid(old: &[u8], new: &[u8], hunks: &[LineHunk]) {
    let (old_lines, new_lines) = (split_lines(old).len(), split_lines(new).len());
    let (mut old_end, mut new_end) = (0, 0);
    for h in hunks {
        assert!(h.old_len + h.new_len > 0, "empty hunk {h:?}");
        assert!(
            h.old_start >= old_end,
            "unsorted or overlapping in old: {hunks:?}"
        );
        assert!(
            h.new_start >= new_end,
            "unsorted or overlapping in new: {hunks:?}"
        );
        old_end = h.old_start + h.old_len;
        new_end = h.new_start + h.new_len;
        assert!(old_end <= old_lines, "out of range in old: {hunks:?}");
        assert!(new_end <= new_lines, "out of range in new: {hunks:?}");
    }
}

/// The same hunks read from the new text to the old one.
fn swapped(hunks: &[LineHunk]) -> Vec<LineHunk> {
    hunks
        .iter()
        .map(|h| LineHunk {
            old_start: h.new_start,
            old_len: h.new_len,
            new_start: h.old_start,
            new_len: h.old_len,
        })
        .collect()
}

fn assert_reconstructs(old: &[u8], new: &[u8]) -> Vec<LineHunk> {
    let hunks = diff_lines(old, new);
    check_valid(old, new, &hunks);
    assert_eq!(apply_hunks(old, new, &hunks), new, "hunks: {hunks:?}");
    // And back: the swapped hunks applied to the new text give the old one.
    assert_eq!(
        apply_hunks(new, old, &swapped(&hunks)),
        old,
        "inverse of hunks: {hunks:?}"
    );
    hunks
}

#[test]
fn simple_edit() {
    let hunks = assert_reconstructs(b"a\nb\nc\n", b"a\nB\nc\n");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1
        }]
    );
}

#[test]
fn crlf_to_lf() {
    let hunks = assert_reconstructs(b"a\r\nb\r\n", b"a\nb\n");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 0,
            old_len: 2,
            new_start: 0,
            new_len: 2
        }]
    );
}

#[test]
fn final_newline_added() {
    let hunks = assert_reconstructs(b"a\nb", b"a\nb\n");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1
        }]
    );
}

#[test]
fn final_newline_removed() {
    let hunks = assert_reconstructs(b"a\nb\n", b"a\nb");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1
        }]
    );
}

#[test]
fn empty_to_content() {
    let hunks = assert_reconstructs(b"", b"a\nb\n");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 0,
            old_len: 0,
            new_start: 0,
            new_len: 2
        }]
    );
}

#[test]
fn content_to_empty() {
    let hunks = assert_reconstructs(b"a\nb\n", b"");
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 0,
            old_len: 2,
            new_start: 0,
            new_len: 0
        }]
    );
}

#[test]
fn identical_has_no_hunks() {
    assert_eq!(assert_reconstructs(b"a\nb\nc", b"a\nb\nc"), vec![]);
    assert_eq!(assert_reconstructs(b"", b""), vec![]);
}

#[test]
fn non_utf8_bytes() {
    let old = b"ok\n\xff\xfe\x00\nend\n";
    let new = b"ok\n\xff\xfe\x01\nend\n";
    let hunks = assert_reconstructs(old, new);
    assert_eq!(
        hunks,
        vec![LineHunk {
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1
        }]
    );
}

#[test]
fn ten_thousand_lines() {
    // Measured: the whole test takes under 0.3 s in a debug build. The 10 s
    // limit makes a quadratic diff fail the test instead of stalling the run.
    let hunks = with_timeout(Duration::from_secs(10), "ten_thousand_lines", || {
        let old: String = (0..10_000).map(|i| format!("line {i}\n")).collect();
        let new: String = (0..10_000)
            .map(|i| {
                if i % 997 == 0 {
                    format!("edited {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect();
        assert_reconstructs(old.as_bytes(), new.as_bytes())
    });
    // Edits at lines 0, 997, ..., 9970: eleven of them.
    assert_eq!(hunks.len(), 11);
}

const POOL: &[&[u8]] = &[
    b"a\n", b"b\n", b"x\n", b"\xff\n", b"\r\n", b"\0\n", b"ab\n", b"a\r\n", b"\n",
];

/// Text made of lines from a small pool, so lines repeat and the diff has real
/// choices to make, plus an optional last line without a terminator.
fn text(lines: &[usize], tail: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = lines
        .iter()
        .flat_map(|&i| POOL[i % POOL.len()].to_vec())
        .collect();
    out.extend_from_slice(tail);
    out
}

fn tail() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(proptest::sample::select(b"ab x\xff\r\0".to_vec()), 0..3)
}

/// An old text and a new text. Half the time the new one is an edit of the old
/// one (insert, delete or replace lines), half the time it is unrelated.
fn pair() -> impl Strategy<Value = (Vec<u8>, Vec<u8>)> {
    (
        prop::collection::vec(0usize..POOL.len(), 0..40),
        prop::collection::vec(
            (any::<proptest::sample::Index>(), 0u8..3, 0usize..POOL.len()),
            0..12,
        ),
        prop::collection::vec(0usize..POOL.len(), 0..40),
        any::<bool>(),
        tail(),
        tail(),
    )
        .prop_map(|(old_lines, edits, other, unrelated, tail_old, tail_new)| {
            let mut new_lines = if unrelated { other } else { old_lines.clone() };
            if !unrelated {
                for (at, op, line) in edits {
                    let len = new_lines.len();
                    match op {
                        0 if len > 0 => {
                            new_lines.remove(at.index(len));
                        }
                        1 => new_lines.insert(at.index(len + 1), line),
                        _ if len > 0 => new_lines[at.index(len)] = line,
                        _ => {}
                    }
                }
            }
            (text(&old_lines, &tail_old), text(&new_lines, &tail_new))
        })
}

#[test]
fn reconstruction() {
    const CASES: u32 = 512;
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
        ..Config::default()
    });
    let run = std::cell::Cell::new(0u32);
    let with_hunks = std::cell::Cell::new(0u32);
    runner
        .run(&pair(), |(old, new)| {
            run.set(run.get() + 1);
            let hunks = diff_lines(&old, &new);
            check_valid(&old, &new, &hunks);
            if !hunks.is_empty() {
                with_hunks.set(with_hunks.get() + 1);
            }
            prop_assert_eq!(apply_hunks(&old, &new, &hunks), new.clone());
            // The way back, as `check_conservation` checks it.
            prop_assert_eq!(apply_hunks(&new, &old, &swapped(&hunks)), old.clone());
            Ok(())
        })
        .unwrap();
    println!(
        "reconstruction: {} cases run, {} with hunks",
        run.get(),
        with_hunks.get()
    );
    assert!(run.get() >= CASES, "{} cases ran", run.get());
    // The generator must produce real diffs, not only identical inputs.
    assert!(
        with_hunks.get() > CASES / 2,
        "too few cases with hunks: {}",
        with_hunks.get()
    );
}

#[test]
fn apply_hunks_never_panics_on_bad_hunks() {
    let (old, new) = (b"a\nb\nc\n", b"a\nB\nc\n");
    let bad = [
        vec![LineHunk {
            old_start: 99,
            old_len: 5,
            new_start: 99,
            new_len: 5,
        }],
        vec![LineHunk {
            old_start: usize::MAX,
            old_len: usize::MAX,
            new_start: usize::MAX,
            new_len: usize::MAX,
        }],
        vec![
            LineHunk {
                old_start: 2,
                old_len: 1,
                new_start: 2,
                new_len: 1,
            },
            LineHunk {
                old_start: 0,
                old_len: 1,
                new_start: 0,
                new_len: 1,
            },
        ],
        vec![
            LineHunk {
                old_start: 0,
                old_len: 3,
                new_start: 0,
                new_len: 3,
            },
            LineHunk {
                old_start: 1,
                old_len: 1,
                new_start: 1,
                new_len: 1,
            },
        ],
    ];
    for hunks in &bad {
        let _ = apply_hunks(old, new, hunks);
    }
}

// --- Fingerprints ---------------------------------------------------------

const P: Option<&[u8]> = Some(b"src/f.txt");

fn lines(items: &[&str]) -> Vec<u8> {
    items
        .iter()
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        .into_bytes()
}

/// The fingerprint of the only hunk between two texts.
fn fp_of(old: &[u8], new: &[u8]) -> String {
    fp_with(old, new, P, P)
}

fn fp_with(old: &[u8], new: &[u8], op: Option<&[u8]>, np: Option<&[u8]>) -> String {
    let hunks = diff_lines(old, new);
    assert_eq!(hunks.len(), 1, "expected one hunk, got {hunks:?}");
    hunk_fingerprint(old, new, &hunks[0], op, np, &[])
}

/// Ten numbered lines `l1..l10`. `a` replaces line 5 in the new text only.
/// `touch` changes one line in both texts, leaving the hunk where it is.
fn ten(touch: Option<usize>, a: &str) -> (Vec<u8>, Vec<u8>) {
    let mut old: Vec<String> = (1..=10).map(|i| format!("l{i}")).collect();
    if let Some(i) = touch {
        old[i - 1] = "changed".into();
    }
    let mut new = old.clone();
    old[4] = "old5".into();
    new[4] = a.into();
    let join = |v: &[String]| {
        v.iter()
            .map(|l| format!("{l}\n"))
            .collect::<String>()
            .into_bytes()
    };
    (join(&old), join(&new))
}

#[test]
fn fingerprint_has_no_line_numbers() {
    let build = |filler: usize| {
        let mut before: Vec<String> = (0..filler).map(|i| format!("filler{i}")).collect();
        before.extend(["c1", "c2", "c3", "old", "d1", "d2", "d3", "tail"].map(String::from));
        let old = lines(&before.iter().map(String::as_str).collect::<Vec<_>>());
        before[filler + 3] = "new".into();
        let new = lines(&before.iter().map(String::as_str).collect::<Vec<_>>());
        (old, new)
    };
    let ((old_a, new_a), (old_b, new_b)) = (build(0), build(87));
    let (ha, hb) = (diff_lines(&old_a, &new_a), diff_lines(&old_b, &new_b));
    assert_eq!((ha[0].old_start, hb[0].old_start), (3, 90));
    assert_eq!(fp_of(&old_a, &new_a), fp_of(&old_b, &new_b));
}

#[test]
fn moved_hunk_changes_fingerprint() {
    let old = lines(&["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]);
    let after_c = lines(&["a", "b", "c", "ADDED", "d", "e", "f", "g", "h", "i", "j"]);
    let after_h = lines(&["a", "b", "c", "d", "e", "f", "g", "h", "ADDED", "i", "j"]);
    assert_ne!(fp_of(&old, &after_c), fp_of(&old, &after_h));
}

#[test]
fn context_is_three_lines() {
    let base = fp_of(&ten(None, "new5").0, &ten(None, "new5").1);
    let fp = |touch: usize| {
        let (old, new) = ten(Some(touch), "new5");
        fp_of(&old, &new)
    };
    // Line 5 is the hunk. Before it, l4, l3, l2 are context and l1 is the 4th.
    assert_eq!(fp(1), base, "4th line before must not matter");
    assert_ne!(fp(2), base, "3rd line before must matter");
    // After it, l6, l7, l8 are context and l9 is the 4th.
    assert_eq!(fp(9), base, "4th line after must not matter");
    assert_ne!(fp(8), base, "3rd line after must matter");
    assert_ne!(fp(4), base);
    assert_ne!(fp(6), base);
}

#[test]
fn context_is_shorter_at_file_edges() {
    // The hunk is the first line: no lines before it, three after.
    let old = lines(&["x", "c1", "c2", "c3", "c4"]);
    let new = lines(&["y", "c1", "c2", "c3", "c4"]);
    let hunks = diff_lines(&old, &new);
    assert_eq!(hunks.len(), 1);
    let base = hunk_fingerprint(&old, &new, &hunks[0], P, P, &[]);
    let old2 = lines(&["x", "c1", "c2", "c3", "other"]);
    let new2 = lines(&["y", "c1", "c2", "c3", "other"]);
    assert_eq!(
        base,
        hunk_fingerprint(&old2, &new2, &diff_lines(&old2, &new2)[0], P, P, &[])
    );
}

#[test]
fn no_normalization() {
    let old = lines(&["a", "b", "c", "old", "d", "e", "f"]);
    let with = |added: &str| {
        let mut new = lines(&["a", "b", "c"]);
        new.extend_from_slice(added.as_bytes());
        new.extend_from_slice(&lines(&["d", "e", "f"]));
        new
    };
    let base = fp_of(&old, &with("new\n"));
    let space = fp_of(&old, &with("new \n"));
    let cr = fp_of(&old, &with("new\r\n"));
    let zwsp = fp_of(&old, &with("new\u{200B}\n"));
    let all = [&base, &space, &cr, &zwsp];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn fingerprint_depends_on_path() {
    let (old, new) = ten(None, "new5");
    let base = fp_with(&old, &new, P, P);
    let other_new = fp_with(&old, &new, P, Some(b"src/g.txt"));
    let other_old = fp_with(&old, &new, Some(b"src/g.txt"), P);
    let absent_old = fp_with(&old, &new, None, P);
    let absent_new = fp_with(&old, &new, P, None);
    let all = [&base, &other_new, &other_old, &absent_old, &absent_new];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

#[test]
fn ordinal_separates_equal_hunks() {
    let block = |mid: &'static str| ["p1", "p2", "p3", mid, "s1", "s2", "s3"];
    let old = lines(&[block("X"), block("X")].concat());
    let new = lines(&[block("Y"), block("Y")].concat());
    let hunks = diff_lines(&old, &new);
    assert_eq!(hunks.len(), 2);
    let fps: Vec<String> = hunks
        .iter()
        .map(|h| hunk_fingerprint(&old, &new, h, P, P, &[]))
        .collect();
    assert_eq!(fps[0], fps[1]);
    let ids = assign_ids(&fps);
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    // Two hunks share the fingerprint, so the group size is 2.
    assert_eq!(ids[0], hunk_id(&fps[0], 0, 2));
    assert_eq!(ids[1], hunk_id(&fps[0], 1, 2));
}

#[test]
fn assign_ids_counts_per_fingerprint() {
    let f = |s: &str| s.to_string();
    let fps = [f("a"), f("b"), f("a"), f("a"), f("b")];
    assert_eq!(
        assign_ids(&fps),
        vec![
            hunk_id("a", 0, 3),
            hunk_id("b", 0, 2),
            hunk_id("a", 1, 3),
            hunk_id("a", 2, 3),
            hunk_id("b", 1, 2)
        ]
    );
    assert_eq!(assign_ids(&[]), Vec::<String>::new());
}

fn fps(names: &str) -> Vec<String> {
    names.chars().map(|c| c.to_string()).collect()
}

#[test]
fn ids_are_distinct_within_a_group() {
    let ids = assign_ids(&fps("AAAAA"));
    let distinct: std::collections::BTreeSet<&String> = ids.iter().collect();
    assert_eq!(distinct.len(), 5);
}

#[test]
fn adding_an_identical_hunk_changes_all_ids_in_the_group() {
    // An id-keyed mark made for two identical hunks must not land on one of
    // three: every id in the group has to change when the count does.
    let two = assign_ids(&fps("AA"));
    let three = assign_ids(&fps("AAA"));
    for old in &two {
        assert!(
            !three.contains(old),
            "id {old} survived a new identical hunk"
        );
    }
}

#[test]
fn ids_of_other_fingerprints_do_not_change() {
    let before = assign_ids(&fps("BAA"));
    let after = assign_ids(&fps("BAAA"));
    assert_eq!(before[0], after[0], "B before the group");
    let before = assign_ids(&fps("AAB"));
    let after = assign_ids(&fps("AAAB"));
    assert_eq!(before[2], after[3], "B after the group");
    let before = assign_ids(&fps("ABA"));
    let after = assign_ids(&fps("ABAA"));
    assert_eq!(before[1], after[1], "B between the group");
}

#[test]
fn file_identity_changes_fingerprint() {
    let (old, new) = ten(None, "new5");
    let h = diff_lines(&old, &new)[0];
    let none = hunk_fingerprint(&old, &new, &h, P, P, &[]);
    let one = hunk_fingerprint(&old, &new, &h, P, P, b"100644:100644:aa:bb");
    let two = hunk_fingerprint(&old, &new, &h, P, P, b"100644:100755:aa:bb");
    assert_ne!(none, one);
    assert_ne!(one, two);
}

#[test]
fn zero_line_hunk_fingerprints_differ_by_identity() {
    // A binary file changed to different content: no line hunk, same paths and
    // modes, different oids. The fingerprints must differ, so that a reviewed
    // mark never carries over to different content.
    let zero = LineHunk {
        old_start: 0,
        old_len: 0,
        new_start: 0,
        new_len: 0,
    };
    let (old, new) = (b"\0\x01\x02", b"\0\x01\x03");
    let a = hunk_fingerprint(old, new, &zero, P, P, b"100644:100644:aaaa:bbbb");
    let b = hunk_fingerprint(old, new, &zero, P, P, b"100644:100644:aaaa:cccc");
    assert_ne!(a, b);
    assert_eq!(
        a,
        hunk_fingerprint(old, new, &zero, P, P, b"100644:100644:aaaa:bbbb")
    );
}

#[test]
fn fingerprint_never_panics_on_bad_hunks() {
    let max = usize::MAX;
    let bad = LineHunk {
        old_start: max,
        old_len: max,
        new_start: max,
        new_len: max,
    };
    let _ = hunk_fingerprint(b"a\n", b"b\n", &bad, P, P, &[]);
    let far = LineHunk {
        old_start: 50,
        old_len: 1,
        new_start: 50,
        new_len: 1,
    };
    let _ = hunk_fingerprint(b"a\n", b"b\n", &far, None, None, &[]);
}

// --- Injective layout (R21) ----------------------------------------------
//
// With bare NUL separators each pair below hashed the same input. Every pair
// has the same bytes in the same order, cut at different places.

fn fp_hand(
    old: &[u8],
    new: &[u8],
    h: (usize, usize, usize, usize),
    op: Option<&[u8]>,
    np: Option<&[u8]>,
) -> String {
    let h = LineHunk {
        old_start: h.0,
        old_len: h.1,
        new_start: h.2,
        new_len: h.3,
    };
    hunk_fingerprint(old, new, &h, op, np, &[])
}

#[test]
fn a_nul_moved_from_added_to_removed_changes_the_fingerprint() {
    // removed `a\n`, added `\0b\n`   against   removed `a\n\0`, added `b\n`.
    let p = fp_hand(b"a\n", b"\0b\n", (0, 1, 0, 1), P, P);
    let q = fp_hand(b"a\n\0", b"b\n", (0, 2, 0, 1), P, P);
    assert_ne!(p, q);
}

#[test]
fn a_line_moved_between_added_block_and_after_context_changes_the_fingerprint() {
    // The bytes `x\n`, `\0` and `y\n` follow the removed line in both, cut
    // differently: added `x\n` with context `\0y\n`, or added `x\n\0` with
    // context `y\n`.
    let s = fp_hand(b"r\n\0y\n", b"x\n", (0, 1, 0, 1), P, P);
    let t = fp_hand(b"r\ny\n", b"x\n\0", (0, 1, 0, 2), P, P);
    assert_ne!(s, t);
}

#[test]
fn a_byte_moved_between_old_path_and_new_path_changes_the_fingerprint() {
    let (old, new) = (b"a\n", b"b\n");
    let h = (0, 1, 0, 1);
    let one = fp_hand(old, new, h, Some(b"a\0b"), Some(b"c"));
    let two = fp_hand(old, new, h, Some(b"a"), Some(b"b\0c"));
    assert_ne!(one, two);
    let three = fp_hand(old, new, h, Some(b"ab"), Some(b"c"));
    let four = fp_hand(old, new, h, Some(b"a"), Some(b"bc"));
    assert_ne!(three, four);
}

#[test]
fn an_absent_path_differs_from_an_empty_path() {
    let (old, new) = (b"a\n", b"b\n");
    let h = (0, 1, 0, 1);
    let empty: Option<&[u8]> = Some(b"");
    assert_ne!(
        fp_hand(old, new, h, None, P),
        fp_hand(old, new, h, empty, P)
    );
    assert_ne!(
        fp_hand(old, new, h, P, None),
        fp_hand(old, new, h, P, empty)
    );
    assert_ne!(
        fp_hand(old, new, h, None, None),
        fp_hand(old, new, h, empty, empty)
    );
}

#[test]
fn hunk_id_fields_do_not_run_together() {
    let fp = KAT_FP;
    assert_ne!(hunk_id(fp, 1, 2), hunk_id(fp, 2, 1));
    assert_ne!(hunk_id(fp, 11, 1), hunk_id(fp, 1, 11));
    assert_ne!(hunk_id("ab", 1, 1), hunk_id("a", 1, 1));
}

// --- File identity (R22) ---------------------------------------------------

/// A file with edits at lines 2, 20 and 40 of 50.
fn three_hunk_file() -> (Vec<u8>, Vec<u8>, Vec<LineHunk>) {
    let old: Vec<String> = (0..50).map(|i| format!("line {i}")).collect();
    let mut new = old.clone();
    for i in [2, 20, 40] {
        new[i] = format!("edited {i}");
    }
    let join = |v: &[String]| {
        v.iter()
            .map(|l| format!("{l}\n"))
            .collect::<String>()
            .into_bytes()
    };
    let (old, new) = (join(&old), join(&new));
    let hunks = diff_lines(&old, &new);
    assert_eq!(hunks.len(), 3);
    (old, new, hunks)
}

#[test]
fn chmod_changes_every_line_hunk_fingerprint() {
    let (old, new, hunks) = three_hunk_file();
    let plain = line_file_identity(Some(0o100644), Some(0o100644));
    let exec = line_file_identity(Some(0o100644), Some(0o100755));
    let before = file_fingerprints(&old, &new, &hunks, P, P, &plain);
    let after = file_fingerprints(&old, &new, &hunks, P, P, &exec);
    assert_eq!(before.len(), 3);
    assert_eq!(after.len(), 3);
    for (a, b) in before.iter().zip(&after) {
        assert_ne!(a, b);
    }
}

#[test]
fn line_hunk_identity_excludes_oids() {
    // The line-hunk helper has no oid parameter: an oid changes when any other
    // hunk of the file changes, which would end hunk-level carry-over.
    assert_eq!(
        line_file_identity(Some(0o100644), Some(0o100755)),
        b"100644:100755"
    );
    assert_eq!(line_file_identity(None, Some(0o100644)), b":100644");
    assert_eq!(line_file_identity(Some(0o100644), None), b"100644:");
    assert_eq!(line_file_identity(None, None), b":");
    // The zero-line helper adds the oids, length-framed (#13): the modes text
    // with a u64 length, then per oid a presence byte, a u64 length and the text.
    let framed = |modes: &str, oids: [Option<&str>; 2]| {
        let mut want = (modes.len() as u64).to_le_bytes().to_vec();
        want.extend_from_slice(modes.as_bytes());
        for oid in oids {
            match oid {
                None => want.push(0),
                Some(o) => {
                    want.push(1);
                    want.extend_from_slice(&(o.len() as u64).to_le_bytes());
                    want.extend_from_slice(o.as_bytes());
                }
            }
        }
        want
    };
    assert_eq!(
        empty_hunk_file_identity(Some(0o100644), Some(0o100755), Some("aa"), Some("bb")),
        framed("100644:100755", [Some("aa"), Some("bb")])
    );
    assert_eq!(
        empty_hunk_file_identity(None, Some(0o120000), None, Some("bb")),
        framed(":120000", [None, Some("bb")])
    );
    assert_eq!(
        empty_hunk_file_identity(None, None, None, None),
        framed(":", [None, None])
    );
    // Two different oid strings give different zero-line identities.
    assert_ne!(
        empty_hunk_file_identity(Some(0o100644), Some(0o100644), Some("aa"), Some("bb")),
        empty_hunk_file_identity(Some(0o100644), Some(0o100644), Some("aa"), Some("cc"))
    );
}

/// Issue #13: the zero-line identity joined its parts with colons, so a missing
/// oid equalled an empty one and a colon inside an oid moved a boundary. The
/// parts are length-framed now, as in the fingerprint (R21).
#[test]
fn empty_hunk_identity_is_injective_over_any_text() {
    let m = Some(0o100644);
    let id = |a: Option<&str>, b: Option<&str>| empty_hunk_file_identity(m, m, a, b);
    // Absent differs from empty, on either side.
    assert_ne!(id(None, Some("x")), id(Some(""), Some("x")));
    assert_ne!(id(Some("x"), None), id(Some("x"), Some("")));
    assert_ne!(id(None, None), id(Some(""), Some("")));
    // A colon inside an oid does not move the boundary between the two oids.
    assert_ne!(id(Some("a:b"), Some("c")), id(Some("a"), Some("b:c")));
    assert_ne!(id(Some("a"), Some("b:c")), id(Some("a:b"), Some("c")));
    assert_ne!(id(Some("a:"), Some("b")), id(Some("a"), Some(":b")));
    // Text that looks like the old layout does not collide with a real one.
    assert_ne!(id(Some("aa"), Some("bb")), id(Some("aa:bb"), None));
    // Same inputs, same bytes.
    assert_eq!(id(Some("aa"), None), id(Some("aa"), None));
    // The mode part still tells modes apart.
    assert_ne!(
        empty_hunk_file_identity(Some(0o100644), None, Some("a"), Some("b")),
        empty_hunk_file_identity(None, Some(0o100644), Some("a"), Some("b"))
    );
}

// --- Carry-over inside one file (#15) -------------------------------------
//
// A reviewed mark is the fingerprint of a hunk. When the file changes again,
// every hunk that was not touched must keep its fingerprint, or the mark is
// lost for no reason. These tests change a file the way a later push does and
// look for the old fingerprints in the new list.

/// `n` numbered lines, with `edits` of them changed and `inserts` lines put in
/// after the given 0-based positions.
fn numbered(n: usize, edits: &[usize], inserts: &[(usize, &str)]) -> Vec<u8> {
    let mut out = String::new();
    for i in 0..n {
        if edits.contains(&i) {
            out.push_str(&format!("edited {i}\n"));
        } else {
            out.push_str(&format!("line {i}\n"));
        }
        for (after, text) in inserts {
            if *after == i {
                out.push_str(&format!("{text}\n"));
            }
        }
    }
    out.into_bytes()
}

fn fingerprints_of(old: &[u8], new: &[u8]) -> Vec<String> {
    let hunks = diff_lines(old, new);
    let id = line_file_identity(Some(0o100644), Some(0o100644));
    file_fingerprints(old, new, &hunks, P, P, &id)
}

#[test]
fn an_earlier_hunk_added_in_the_new_version_keeps_the_fingerprints_of_the_others() {
    // Same base. The head first edits lines 20 and 40, then also inserts two
    // lines near the top, so both hunks move down by two lines in the new blob.
    let old = numbered(60, &[], &[]);
    let first = numbered(60, &[20, 40], &[]);
    let second = numbered(60, &[20, 40], &[(5, "added a"), (5, "added b")]);
    let (before, after) = (
        fingerprints_of(&old, &first),
        fingerprints_of(&old, &second),
    );
    assert_eq!(before.len(), 2);
    assert_eq!(after.len(), 3, "the insertion is a third hunk");
    for fp in &before {
        assert!(after.contains(fp), "{fp} was lost from {after:?}");
    }
    // The new hunk is a new fingerprint, so a mark on it cannot exist yet.
    let fresh: Vec<&String> = after.iter().filter(|f| !before.contains(f)).collect();
    assert_eq!(fresh.len(), 1);
    // The ids of the untouched hunks carry over too.
    let (ids_before, ids_after) = (assign_ids(&before), assign_ids(&after));
    for id in &ids_before {
        assert!(ids_after.contains(id), "{id} was lost");
    }
}

#[test]
fn an_earlier_line_added_to_the_base_keeps_the_fingerprints_of_the_others() {
    // The base moves: a line is added near the top of both blobs, as after a
    // rebase onto a newer base. The edits stay as they were, so both hunks
    // move down by one line in the old blob and in the new one.
    let (old, new) = (numbered(60, &[], &[]), numbered(60, &[20, 40], &[]));
    let ins = [(5, "added upstream")];
    let (old_up, new_up) = (numbered(60, &[], &ins), numbered(60, &[20, 40], &ins));
    let before = fingerprints_of(&old, &new);
    let after = fingerprints_of(&old_up, &new_up);
    assert_eq!(before.len(), 2);
    assert_eq!(
        after, before,
        "a line above the hunks changed a fingerprint"
    );
}

#[test]
fn a_changed_hunk_loses_its_fingerprint_and_the_untouched_one_keeps_it() {
    // The control for the two tests above: carry-over is not "everything is
    // equal". Editing line 20 differently gives a new fingerprint for that hunk
    // only.
    let old = numbered(60, &[], &[]);
    let first = numbered(60, &[20, 40], &[]);
    let second: Vec<u8> = String::from_utf8(numbered(60, &[40], &[]))
        .unwrap()
        .replace("line 20\n", "rewritten 20\n")
        .into_bytes();
    let (before, after) = (
        fingerprints_of(&old, &first),
        fingerprints_of(&old, &second),
    );
    assert_eq!((before.len(), after.len()), (2, 2));
    assert_ne!(before[0], after[0], "the edited hunk kept its fingerprint");
    assert_eq!(
        before[1], after[1],
        "the untouched hunk lost its fingerprint"
    );
}

// --- One pass per file (R23) ---------------------------------------------------

#[test]
fn file_fingerprints_equals_mapping_hunk_fingerprint() {
    let (old, new, hunks) = three_hunk_file();
    let id = line_file_identity(Some(0o100644), Some(0o100644));
    let each: Vec<String> = hunks
        .iter()
        .map(|h| hunk_fingerprint(&old, &new, h, P, P, &id))
        .collect();
    assert_eq!(file_fingerprints(&old, &new, &hunks, P, P, &id), each);
    // Bad hunks give the same answer through both, and do not panic.
    let bad = [
        LineHunk {
            old_start: usize::MAX,
            old_len: usize::MAX,
            new_start: 7,
            new_len: usize::MAX,
        },
        LineHunk {
            old_start: 49,
            old_len: 9,
            new_start: 90,
            new_len: 1,
        },
    ];
    let each: Vec<String> = bad
        .iter()
        .map(|h| hunk_fingerprint(&old, &new, h, None, None, &[]))
        .collect();
    assert_eq!(file_fingerprints(&old, &new, &bad, None, None, &[]), each);
    assert_eq!(
        file_fingerprints(&old, &new, &[], P, P, &[]),
        Vec::<String>::new()
    );
}

#[test]
fn file_fingerprints_scale() {
    // 200,000 lines, 20,000 single-line hunks. A per-hunk re-split of the file
    // is quadratic and takes minutes here. Measured: 0.22 s in a debug build,
    // so the 10 s limit is about 45 times that.
    const LINES: usize = 200_000;
    let (fps, elapsed) = with_timeout(Duration::from_secs(10), "file_fingerprints_scale", || {
        let old: String = (0..LINES).map(|i| format!("line {i}\n")).collect();
        let new: String = (0..LINES)
            .map(|i| {
                if i % 10 == 5 {
                    format!("edited {i}\n")
                } else {
                    format!("line {i}\n")
                }
            })
            .collect();
        let hunks: Vec<LineHunk> = (0..LINES / 10)
            .map(|k| LineHunk {
                old_start: k * 10 + 5,
                old_len: 1,
                new_start: k * 10 + 5,
                new_len: 1,
            })
            .collect();
        assert_eq!(hunks.len(), 20_000);
        let started = std::time::Instant::now();
        let fps = file_fingerprints(old.as_bytes(), new.as_bytes(), &hunks, P, P, &[]);
        (fps, started.elapsed())
    });
    println!("file_fingerprints_scale: 20000 hunks in {elapsed:?}");
    assert_eq!(fps.len(), 20_000);
    assert!(fps.iter().all(|f| f.len() == 64));
}

// --- Known answers --------------------------------------------------------
//
// Hex values come from an independent implementation of the documented layout
// (Python hashlib), not from this crate, so the byte layout cannot drift
// without these tests failing.

const KAT_OLD: &[u8] = b"l1\nl2\nl3\nl4\nl5\nl6\nl7\n";
const KAT_NEW: &[u8] = b"l1\nl2\nl3\nXX\nl5\nl6\nl7\n";
const KAT_FP: &str = "285e17d2fd2d0e1a4b2aad38d08d4fa2efd3673aeab6bb443f9f54fe56ade8c6";

#[test]
fn known_answer_fingerprint() {
    let h = LineHunk {
        old_start: 3,
        old_len: 1,
        new_start: 3,
        new_len: 1,
    };
    assert_eq!(diff_lines(KAT_OLD, KAT_NEW), vec![h]);
    let fp = hunk_fingerprint(
        KAT_OLD,
        KAT_NEW,
        &h,
        Some(b"src/a.txt"),
        Some(b"src/b.txt"),
        b"",
    );
    assert_eq!(fp, KAT_FP);
}

#[test]
fn known_answer_fingerprint_with_identity() {
    let h = LineHunk {
        old_start: 3,
        old_len: 1,
        new_start: 3,
        new_len: 1,
    };
    let fp = hunk_fingerprint(
        KAT_OLD,
        KAT_NEW,
        &h,
        Some(b"src/a.txt"),
        Some(b"src/b.txt"),
        b"100644:100755:aa:bb",
    );
    assert_eq!(
        fp,
        "d502e0736497eea955e8a9f7ec1b9d79c4aaa0fa2b206cab276ea67b3c81e084"
    );
}

#[test]
fn known_answer_fingerprint_at_file_start_without_paths() {
    // One line of context before, an unterminated last line after.
    let h = LineHunk {
        old_start: 1,
        old_len: 1,
        new_start: 1,
        new_len: 1,
    };
    let fp = hunk_fingerprint(b"p\nq\nr", b"p\nZ\nr", &h, None, None, b"");
    assert_eq!(
        fp,
        "410c1fd9c51e09d4581d5543e208b0e115550bceb04beb557827e8c2bcb9ae1c"
    );
}

#[test]
fn known_answer_zero_line_hunk() {
    let zero = LineHunk {
        old_start: 0,
        old_len: 0,
        new_start: 0,
        new_len: 0,
    };
    let fp = hunk_fingerprint(
        b"\0\x01",
        b"\0\x02",
        &zero,
        Some(b"bin"),
        Some(b"bin"),
        b"100644:100644:aa:bb",
    );
    assert_eq!(
        fp,
        "c00294613d5ed1fa7048c61f5e62e5fb49e3cf2e834ea9824ba198ca827e0f29"
    );
}

#[test]
fn known_answer_hunk_id() {
    assert_eq!(
        hunk_id(KAT_FP, 0, 1),
        "da1b104612672e5c53ba5f15932636959f271dfb9523400c00b1fb9090f4c69e"
    );
    assert_eq!(
        hunk_id(KAT_FP, 2, 3),
        "203ef1ed7a629d64565511aff75ee7b5bb086e65cabece9d5632594d31f2f8dd"
    );
}

// --- Validation of untrusted hunks (R24) ------------------------------------

fn lh(old_start: usize, old_len: usize, new_start: usize, new_len: usize) -> LineHunk {
    LineHunk {
        old_start,
        old_len,
        new_start,
        new_len,
    }
}

/// The index and kind of the first problem, if any.
fn problem(
    old_lines: usize,
    new_lines: usize,
    hunks: &[LineHunk],
) -> Option<(usize, review_core::HunkProblem)> {
    validate_hunks(old_lines, new_lines, hunks)
        .err()
        .map(|e| (e.index, e.problem))
}

#[test]
fn validate_accepts_what_diff_lines_makes() {
    const CASES: u32 = 512;
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
        ..Config::default()
    });
    let run = std::cell::Cell::new(0u32);
    runner
        .run(&pair(), |(old, new)| {
            run.set(run.get() + 1);
            let hunks = diff_lines(&old, &new);
            let (o, n) = (split_lines(&old).len(), split_lines(&new).len());
            prop_assert_eq!(validate_hunks(o, n, &hunks), Ok(()));
            // The swapped hunks describe the way back, and are as valid.
            let back: Vec<LineHunk> = hunks
                .iter()
                .map(|h| lh(h.new_start, h.new_len, h.old_start, h.old_len))
                .collect();
            prop_assert_eq!(validate_hunks(n, o, &back), Ok(()));
            Ok(())
        })
        .unwrap();
    println!("validate_hunks accepts diff_lines: {} cases run", run.get());
    assert!(run.get() >= CASES, "{} cases ran", run.get());
}

#[test]
fn validate_no_hunks_means_equal_line_counts() {
    assert_eq!(validate_hunks(0, 0, &[]), Ok(()));
    assert_eq!(validate_hunks(7, 7, &[]), Ok(()));
    assert_eq!(
        problem(3, 4, &[]),
        Some((0, review_core::HunkProblem::Tail))
    );
}

#[test]
fn validate_range_boundaries() {
    use review_core::HunkProblem::{Range, Shift};
    // A hunk may end exactly at the last line, and not one line later.
    assert_eq!(problem(5, 5, &[lh(4, 1, 4, 1)]), None);
    assert_eq!(problem(5, 5, &[lh(5, 1, 5, 1)]), Some((0, Range)));
    assert_eq!(problem(5, 5, &[lh(4, 2, 4, 2)]), Some((0, Range)));
    assert_eq!(problem(5, 5, &[lh(3, 2, 3, 2)]), None);
    // An insertion may sit at the end of the text, and not past it.
    assert_eq!(problem(3, 4, &[lh(3, 0, 3, 1)]), None);
    assert_eq!(problem(3, 4, &[lh(4, 0, 4, 1)]), Some((0, Range)));
    // The new side has its own bound.
    assert_eq!(problem(4, 3, &[lh(0, 1, 3, 1)]), Some((0, Range)));
    assert_eq!(problem(3, 3, &[lh(0, 0, 3, 1)]), Some((0, Range)));
    assert_eq!(problem(3, 4, &[lh(0, 0, 3, 1)]), Some((0, Shift)));
    assert_eq!(problem(3, 3, &[lh(0, 1, 0, 4)]), Some((0, Range)));
}

#[test]
fn validate_rejects_a_hunk_with_no_lines() {
    use review_core::HunkProblem::Empty;
    assert_eq!(problem(3, 3, &[lh(1, 0, 1, 0)]), Some((0, Empty)));
    // The zero-line hunk of the model is not a line hunk (R3).
    assert_eq!(problem(3, 3, &[lh(0, 0, 0, 0)]), Some((0, Empty)));
}

#[test]
fn validate_rejects_overlap_unsorted_and_repeated_hunks() {
    use review_core::HunkProblem::Overlap;
    assert_eq!(
        problem(5, 5, &[lh(1, 2, 1, 2), lh(2, 1, 2, 1)]),
        Some((1, Overlap))
    );
    // Unsorted.
    assert_eq!(
        problem(5, 5, &[lh(3, 1, 3, 1), lh(1, 1, 1, 1)]),
        Some((1, Overlap))
    );
    // Overlap on the new side only.
    assert_eq!(
        problem(5, 6, &[lh(0, 1, 0, 2), lh(2, 1, 1, 1)]),
        Some((1, Overlap))
    );
    // Repeated, a replacement and an insertion.
    assert_eq!(problem(5, 5, &[lh(1, 1, 1, 1); 3]), Some((1, Overlap)));
    assert_eq!(problem(3, 5, &[lh(1, 0, 1, 1); 2]), Some((1, Overlap)));
}

#[test]
fn validate_gap_check_has_the_right_sign() {
    use review_core::HunkProblem::Shift;
    // A deletion moves the new side back, an insertion moves it forward, and
    // the next hunk's starts must say so. These lists are valid: the gap
    // between the hunks is 2 lines on both sides. (A check that adds the
    // earlier shift where it should subtract it rejects them.)
    assert_eq!(problem(5, 5, &[lh(0, 2, 0, 0), lh(4, 0, 2, 2)]), None);
    assert_eq!(problem(5, 5, &[lh(0, 0, 0, 2), lh(2, 2, 4, 0)]), None);
    // The second hunk's new start moved the other way: the gap is 2 lines on
    // the old side and 4 on the new side (a Shift), or the new side starts
    // inside the first hunk (an Overlap).
    assert_eq!(
        problem(7, 7, &[lh(0, 2, 0, 0), lh(4, 0, 4, 2)]),
        Some((1, Shift))
    );
    assert_eq!(
        problem(7, 7, &[lh(0, 0, 0, 2), lh(2, 2, 0, 0)]),
        Some((1, review_core::HunkProblem::Overlap))
    );
}

#[test]
fn validate_rejects_an_inconsistent_gap_and_tail() {
    use review_core::HunkProblem::{Shift, Tail};
    // Two unchanged lines between the hunks on the old side, three on the new.
    assert_eq!(
        problem(5, 6, &[lh(0, 1, 0, 1), lh(3, 1, 4, 1)]),
        Some((1, Shift))
    );
    assert_eq!(
        problem(5, 5, &[lh(0, 1, 0, 1), lh(3, 1, 4, 1)]),
        Some((1, Shift))
    );
    // The shift of an earlier hunk counts: a pure insertion moves the new side by one.
    assert_eq!(problem(5, 6, &[lh(1, 0, 1, 1), lh(3, 1, 4, 1)]), None);
    assert_eq!(
        problem(5, 6, &[lh(1, 0, 1, 1), lh(3, 1, 3, 1)]),
        Some((1, Shift))
    );
    // Lines after the last hunk must match in count.
    assert_eq!(problem(5, 6, &[lh(0, 1, 0, 1)]), Some((1, Tail)));
    assert_eq!(problem(5, 6, &[lh(0, 1, 0, 2)]), None);
}

#[test]
fn validate_never_overflows_on_extreme_values() {
    use review_core::HunkProblem::Range;
    let max = usize::MAX;
    // Each of these ends past the end of a 10-line text, or overflows.
    for h in [
        lh(max, 1, max, 1),
        lh(max, max, max, max),
        lh(0, max, 0, max),
        lh(1, max, 1, 1),
        lh(0, 1, max, 1),
        lh(max - 1, 2, max - 1, 2),
    ] {
        assert_eq!(problem(10, 10, &[h]), Some((0, Range)), "{h:?}");
        // Against the largest possible text: no panic, whatever the answer.
        let _ = validate_hunks(max, max, &[h]);
    }
    // The largest legal count is accepted, and the next one is not.
    assert_eq!(problem(max, max, &[lh(max - 1, 1, max - 1, 1)]), None);
    assert_eq!(problem(max, max, &[lh(max, 1, max, 1)]), Some((0, Range)));
    assert_eq!(problem(max, max, &[lh(1, max, 1, max)]), Some((0, Range)));
    // Lengths that add up past usize::MAX across hunks are caught too.
    assert!(validate_hunks(max, max, &[lh(0, max, 0, max), lh(max, 1, max, 1)]).is_err());
    let half = max / 2 + 1;
    assert!(validate_hunks(max, max, &[lh(0, half, 0, 1), lh(half, half, 1, 1)]).is_err());
}

fn small_or_extreme() -> impl Strategy<Value = usize> {
    prop_oneof![
        8 => 0usize..7,
        1 => Just(usize::MAX),
        1 => Just(usize::MAX - 1),
        1 => Just(usize::MAX / 2),
    ]
}

fn any_hunk() -> impl Strategy<Value = LineHunk> {
    (
        small_or_extreme(),
        small_or_extreme(),
        small_or_extreme(),
        small_or_extreme(),
    )
        .prop_map(|(old_start, old_len, new_start, new_len)| LineHunk {
            old_start,
            old_len,
            new_start,
            new_len,
        })
}

#[test]
fn validate_never_panics_and_what_it_accepts_is_well_formed() {
    const CASES: u32 = 4096;
    let mut runner = TestRunner::new(Config {
        cases: CASES,
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(REGRESSIONS))),
        ..Config::default()
    });
    let run = std::cell::Cell::new(0u32);
    let accepted = std::cell::Cell::new(0u32);
    let strategy = (
        small_or_extreme(),
        small_or_extreme(),
        prop::collection::vec(any_hunk(), 0..5),
    );
    runner
        .run(&strategy, |(old_lines, new_lines, hunks)| {
            run.set(run.get() + 1);
            if validate_hunks(old_lines, new_lines, &hunks).is_ok() {
                accepted.set(accepted.get() + 1);
                let (mut old_end, mut new_end) = (0usize, 0usize);
                for h in &hunks {
                    prop_assert!(h.old_len > 0 || h.new_len > 0, "empty {h:?}");
                    prop_assert!(
                        h.old_start >= old_end && h.new_start >= new_end,
                        "{hunks:?}"
                    );
                    // The unchanged stretch has the same length on both sides.
                    prop_assert_eq!(h.old_start - old_end, h.new_start - new_end);
                    old_end = h.old_start.checked_add(h.old_len).expect("overflow");
                    new_end = h.new_start.checked_add(h.new_len).expect("overflow");
                    prop_assert!(old_end <= old_lines && new_end <= new_lines, "{hunks:?}");
                }
                prop_assert_eq!(old_lines - old_end, new_lines - new_end);
            }
            Ok(())
        })
        .unwrap();
    println!(
        "validate_hunks property: {} cases run, {} accepted",
        run.get(),
        accepted.get()
    );
    assert!(run.get() >= CASES, "{} cases ran", run.get());
    // The generator must reach the accepting branch, or the property is empty.
    assert!(accepted.get() > 50, "only {} accepted", accepted.get());
}
