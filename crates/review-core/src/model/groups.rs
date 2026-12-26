//! Mechanical groups and their deviants (ADR 0023, R65 and R66).
//!
//! A hunk's key (K1) is the pair of digests of its removed and added text. Each
//! digest is a SHA-256 over (line count, byte length, bytes), so the key has no
//! path and no context. A group is every eligible hunk with one key. It counts
//! as mechanical only if it passes the gate: at least 3 members, at least 16
//! non-whitespace bytes per hunk, the two sides not equal after dropping ASCII
//! whitespace, and not only punctuation. A hunk in no group that has the
//! removed digest of a group is a deviant of the largest such group. If that
//! removed side has fewer than `MIN_DEVIANT_REMOVED_CONTENT` non-whitespace
//! bytes or is only punctuation (a blank line, `});`, `x = 1;`), unrelated hunks
//! share it, so the hunk goes to `weak_deviants`, a low-priority bucket, and not
//! to `deviants`. It is never dropped (P4). A group with an empty removed side
//! (a pure insertion) has neither: every insertion shares that side (F3 and G5
//! of the M1.4 reviews, and the security review that added `weak_deviants`). A
//! group of pure deletions keeps its deviants.
//!
//! `meta` reads each side once. `groups` sorts the hunks by key, so the work is
//! `O(n log n)` in the number of hunks, with no comparison between texts.

use std::collections::BTreeMap;

use sha2::{Digest, Sha256};

/// The smallest mechanical group.
const MIN_MEMBERS: usize = 3;
/// The fewest non-whitespace bytes in one hunk (removed and added together).
const MIN_CONTENT: u32 = 16;
/// The fewest non-whitespace bytes in the removed side of a group whose
/// deviants are not weak. Review finding G5 added this guard. 8 is uncalibrated
/// (issue #83).
const MIN_DEVIANT_REMOVED_CONTENT: u32 = 8;
/// How much of a side is hashed and counted at a time.
const CHUNK: usize = 8192;

/// What the group pass needs to know about one hunk (R65).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Meta {
    /// SHA-256 over (line count, byte length, bytes) of the removed side.
    pub removed: [u8; 32],
    /// The same for the added side.
    pub added: [u8; 32],
    /// Non-whitespace bytes of the removed and the added side together.
    pub content: u32,
    /// The two sides are equal after dropping ASCII whitespace.
    pub ws_equal: bool,
    /// Every non-whitespace byte of both sides is one of `{}()[];,`.
    pub punct_only: bool,
    /// Non-whitespace bytes of the removed side alone.
    pub removed_content: u32,
    /// Every non-whitespace byte of the removed side is one of `{}()[];,`
    /// (true for an empty side).
    pub removed_punct_only: bool,
    /// Index of the hunk's file in the model.
    pub file: u32,
}

/// One mechanical group and the hunks that deviate from it (indexes into the
/// slice given to `groups`, ascending).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    pub removed: [u8; 32],
    pub added: [u8; 32],
    pub members: Vec<usize>,
    pub deviants: Vec<usize>,
    /// Hunks with the removed side of the group and another added side, when that
    /// removed side is tiny, blank or only punctuation (ascending). Not in
    /// `deviants`.
    pub weak_deviants: Vec<usize>,
    /// The number of distinct files among the members.
    pub files: u32,
    pub confidence_milli: u16,
}

/// ASCII whitespace as R63 to R65 mean it.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn is_punct(b: u8) -> bool {
    matches!(b, b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b',')
}

/// The bytes of a side that are not ASCII whitespace.
fn non_space(s: &[u8]) -> impl Iterator<Item = u8> + '_ {
    s.iter().copied().filter(|&b| !is_space(b))
}

/// One side: its digest, its non-whitespace byte count, and whether all of
/// those bytes are punctuation.
fn scan(bytes: &[u8], lines: usize) -> ([u8; 32], usize, bool) {
    let mut h = Sha256::new();
    h.update(u64::try_from(lines).unwrap_or(u64::MAX).to_le_bytes());
    h.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
    let (mut content, mut punct_only) = (0usize, true);
    for chunk in bytes.chunks(CHUNK) {
        h.update(chunk);
        for &b in chunk {
            if !is_space(b) {
                content = content.saturating_add(1);
                punct_only &= is_punct(b);
            }
        }
    }
    (h.finalize().into(), content, punct_only)
}

/// The facts of one hunk, from one pass over each side. The sides are equal
/// after dropping whitespace only if they hold the same number of other bytes,
/// which is checked before the bytes are compared.
pub(crate) fn meta(
    removed: &[u8],
    removed_lines: usize,
    added: &[u8],
    added_lines: usize,
    file: u32,
) -> Meta {
    let (removed_digest, rc, rp) = scan(removed, removed_lines);
    let (added_digest, ac, ap) = scan(added, added_lines);
    Meta {
        removed: removed_digest,
        added: added_digest,
        content: u32::try_from(rc.saturating_add(ac)).unwrap_or(u32::MAX),
        ws_equal: rc == ac && non_space(removed).eq(non_space(added)),
        punct_only: rp && ap,
        removed_content: u32::try_from(rc).unwrap_or(u32::MAX),
        removed_punct_only: rp,
        file,
    }
}

/// `size_pts * content_pts * (4 + file_pts) * 1000 / 392` (R65). The largest
/// value is 7 * 8 * 7 * 1000 / 392 = 1000.
fn confidence(members: usize, content: u32, files: u32) -> u16 {
    let size_pts = u64::try_from(members.min(8).saturating_sub(1)).unwrap_or(0);
    let content_pts = u64::from((content / 8).min(8));
    let file_pts = u64::from(files.min(4).saturating_sub(1));
    let milli = size_pts * content_pts * (4 + file_pts) * 1000 / 392;
    u16::try_from(milli.min(1000)).unwrap_or(1000)
}

/// The mechanical groups of a model, sorted by (removed, added), with their
/// deviants. `None` is a hunk that is not eligible or has no lines.
pub(crate) fn groups(metas: &[Option<Meta>]) -> Vec<Group> {
    let mut order: Vec<(&Meta, usize)> = metas
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.as_ref().map(|m| (m, i)))
        .collect();
    order.sort_unstable_by(|(a, i), (b, j)| {
        (&a.removed, &a.added, i).cmp(&(&b.removed, &b.added, j))
    });

    let mut out: Vec<Group> = Vec::new();
    let mut in_group = vec![false; metas.len()];
    for run in order.chunk_by(|(a, _), (b, _)| a.removed == b.removed && a.added == b.added) {
        let first = run[0].0;
        if run.len() < MIN_MEMBERS
            || first.content < MIN_CONTENT
            || first.ws_equal
            || first.punct_only
        {
            continue;
        }
        let mut files: Vec<u32> = run.iter().map(|(m, _)| m.file).collect();
        files.sort_unstable();
        files.dedup();
        let files = u32::try_from(files.len()).unwrap_or(u32::MAX);
        let members: Vec<usize> = run.iter().map(|&(_, i)| i).collect();
        for &i in &members {
            in_group[i] = true;
        }
        out.push(Group {
            removed: first.removed,
            added: first.added,
            members,
            deviants: Vec::new(),
            weak_deviants: Vec::new(),
            files,
            confidence_milli: confidence(run.len(), first.content, files),
        });
    }

    // The owner of a removed digest is its largest group. `out` is sorted by
    // key, and only a strictly larger group replaces an owner, so a tie keeps
    // the smaller key. A group whose removed side is empty (a pure insertion)
    // owns nothing: every insertion shares that side, so they would all deviate.
    let empty = scan(&[], 0).0;
    let mut owner: BTreeMap<[u8; 32], usize> = BTreeMap::new();
    for (g, group) in out.iter().enumerate() {
        if group.removed == empty {
            continue;
        }
        let better = owner
            .get(&group.removed)
            .is_none_or(|&o| group.members.len() > out[o].members.len());
        if better {
            owner.insert(group.removed, g);
        }
    }
    // A tiny, blank or punctuation-only removed side is shared by unrelated
    // hunks too, so its deviants go to the low-priority bucket instead of being
    // dropped (P4). Every member of a group has the same removed side, so the
    // first member says which bucket.
    let weak: Vec<bool> = out
        .iter()
        .map(|group| {
            group
                .members
                .first()
                .and_then(|&i| metas[i].as_ref())
                .is_none_or(|first| {
                    first.removed_content < MIN_DEVIANT_REMOVED_CONTENT || first.removed_punct_only
                })
        })
        .collect();
    for (i, m) in metas.iter().enumerate() {
        let Some(m) = m else { continue };
        if in_group[i] {
            continue;
        }
        if let Some(&g) = owner.get(&m.removed) {
            if weak[g] {
                out[g].weak_deviants.push(i);
            } else {
                out[g].deviants.push(i);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn lines_of(s: &str) -> usize {
        s.lines().count()
    }

    fn mk(removed: &str, added: &str, file: u32) -> Meta {
        meta(
            removed.as_bytes(),
            lines_of(removed),
            added.as_bytes(),
            lines_of(added),
            file,
        )
    }

    fn id(i: usize) -> u32 {
        u32::try_from(i).unwrap_or(u32::MAX)
    }

    /// `n` hunks with one text pair, each in its own file.
    fn many(n: usize, removed: &str, added: &str) -> Vec<Option<Meta>> {
        (0..n).map(|i| Some(mk(removed, added, id(i)))).collect()
    }

    /// A group of three that passes the gate, as a positive control.
    fn control() -> Vec<Option<Meta>> {
        many(3, "let value = compute(1);\n", "let value = compute(2);\n")
    }

    fn fake(content: u32, file: u32) -> Option<Meta> {
        Some(Meta {
            removed: [1; 32],
            added: [2; 32],
            content,
            ws_equal: false,
            punct_only: false,
            removed_content: 100,
            removed_punct_only: false,
            file,
        })
    }

    const HEADER: &str =
        "// SPDX-FileCopyrightText: 2026 Example Authors\n// SPDX-License-Identifier: MPL-2.0\n";

    #[test]
    fn a_license_header_added_to_forty_files_is_one_group() {
        let metas: Vec<_> = (0..40).map(|i| Some(mk("", HEADER, i))).collect();
        assert_eq!(metas[0].as_ref().map(|m| m.content), Some(76));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, (0..40).collect::<Vec<usize>>());
        assert!(g[0].deviants.is_empty());
        assert_eq!(g[0].files, 40);
        assert_eq!(g[0].confidence_milli, 1000);
    }

    #[test]
    fn a_version_bump_is_a_group_and_not_noise() {
        // `0.3.1` to `0.3.2` is one character. An edit-distance noise rule
        // would drop this group, and it is the kind of edit a reviewer wants
        // to see once.
        let metas: Vec<_> = (0..12)
            .map(|i| Some(mk("version = \"0.3.1\"\n", "version = \"0.3.2\"\n", i)))
            .collect();
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members.len(), 12);
        assert_eq!(g[0].files, 12);
        // c is 30 here (the spike counted 28); both give content_pts 3.
        assert_eq!(g[0].confidence_milli, 375);
    }

    #[test]
    fn two_hunks_are_not_a_group() {
        let two = many(2, "let value = compute(1);\n", "let value = compute(2);\n");
        assert!(groups(&two).is_empty());
        // The same text three times is a group.
        assert_eq!(groups(&control()).len(), 1);
    }

    #[test]
    fn blank_and_brace_only_edits_are_not_groups() {
        assert!(groups(&many(100, "", "\n")).is_empty());
        assert!(groups(&many(60, "}\n", "")).is_empty());
        assert!(groups(&many(60, "    }\n", "")).is_empty());
        // A positive control, so this test cannot pass on a pass that finds nothing.
        assert_eq!(groups(&control()).len(), 1);
    }

    #[test]
    fn a_whitespace_only_text_change_is_not_a_group() {
        // Byte level: the two sides are equal once ASCII whitespace is dropped.
        let removed = "alpha  beta  gamma  delta  epsilon\n";
        let added = "alpha beta gamma delta epsilon\n";
        assert!(groups(&many(12, removed, added)).is_empty());
        // One letter changed: the same shape is a group.
        let changed = "alpha beta gamma delta epsilom\n";
        assert_eq!(groups(&many(12, removed, changed)).len(), 1);
    }

    #[test]
    fn fewer_than_sixteen_bytes_is_not_a_group() {
        assert!(groups(&many(30, "x = 1\n", "x = 2\n")).is_empty());
        // 8 + 7 = 15 bytes: no. 8 + 8 = 16: yes.
        assert!(groups(&many(5, "abcdefgh\n", "abcdefg\n")).is_empty());
        assert_eq!(groups(&many(5, "abcdefgh\n", "abcdefgi\n")).len(), 1);
    }

    #[test]
    fn a_deviant_has_the_removed_side_of_a_group_and_another_added_side() {
        let r = "let value = compute(1);\n";
        let a = "let value = compute(2);\n";
        let mut metas = many(4, r, a);
        metas.push(None);
        metas.push(Some(mk(r, "let value = compute(3);\n", 9)));
        // Another removed side with the same added side is not a deviant.
        metas.push(Some(mk("let other = compute(1);\n", a, 10)));
        metas.push(None);
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1, 2, 3]);
        assert_eq!(g[0].deviants, vec![5]);
    }

    /// A pure insertion has no removed side to deviate from: every insertion
    /// shares the digest of the empty side, so without a guard each unrelated
    /// insertion would be a deviant of the largest header group (F3 of the M1.4
    /// review). An empty removed side shares nothing, so it has no weak deviants
    /// either.
    #[test]
    fn a_pure_insertion_group_owns_no_deviants_and_no_weak_ones() {
        let mut metas: Vec<_> = (0..3).map(|i| Some(mk("", HEADER, i))).collect();
        metas.push(Some(mk("", "fn unrelated() {}\n", 3)));
        metas.push(Some(mk("", "fn another() {}\n", 4)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1, 2]);
        assert!(g[0].deviants.is_empty(), "{:?}", g[0].deviants);
        assert!(g[0].weak_deviants.is_empty(), "{:?}", g[0].weak_deviants);
    }

    /// The case of the security review: a one-line removed side that is too small
    /// to own deviants still relates the hunks that replace it. They are weak
    /// deviants, so the relation is kept and ranks below a real deviant.
    #[test]
    fn a_hunk_that_replaces_the_same_short_line_differently_is_a_weak_deviant() {
        let added = "let value = compute(2);\n";
        let mut metas = many(3, "x = 1;\n", added);
        metas.push(Some(mk("x = 1;\n", "y = compute(7, 8, 9);\n", 3)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1, 2]);
        assert!(g[0].deviants.is_empty(), "{:?}", g[0].deviants);
        assert_eq!(g[0].weak_deviants, vec![3]);
    }

    /// G5 of the M1.4 re-review. A removed side of one blank line is the same
    /// text in every hunk that replaces a blank line, so each such hunk is a
    /// deviant of the group that adds a header. The security review changed this
    /// contract on purpose: they are kept as weak deviants, not dropped (P4).
    #[test]
    fn a_blank_line_group_keeps_its_deviants_as_weak() {
        let mut metas = many(3, "\n", HEADER);
        metas.push(Some(mk("\n", "fn unrelated() {}\n", 3)));
        metas.push(Some(mk("\n", "fn another() {}\n", 4)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1, 2]);
        assert!(g[0].deviants.is_empty(), "{:?}", g[0].deviants);
        assert_eq!(g[0].weak_deviants, vec![3, 4]);
    }

    /// A removed side that is only punctuation is as common as a blank line, even
    /// when it is long enough. Its deviants are weak. The control has the same
    /// length and real text, and its deviant is a plain one.
    #[test]
    fn a_punctuation_only_removed_side_keeps_its_deviants_as_weak() {
        let added = "let value = compute(2);\n";
        let other = "let value = compute(3);\n";
        let punct = "}}}}}}}}));\n";
        assert_eq!(mk(punct, added, 0).content, 11 + 20);
        let mut metas = many(3, punct, added);
        metas.push(Some(mk(punct, other, 3)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert!(g[0].deviants.is_empty(), "{:?}", g[0].deviants);
        assert_eq!(g[0].weak_deviants, vec![3]);
        // The control: 11 bytes of text instead of punctuation.
        let text = "abcdefghijk\n";
        let mut metas = many(3, text, added);
        metas.push(Some(mk(text, other, 3)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].deviants, vec![3]);
        assert!(g[0].weak_deviants.is_empty(), "{:?}", g[0].weak_deviants);
    }

    /// The least removed content that owns deviants is 8 non-whitespace bytes
    /// (uncalibrated, issue #83). Below it the deviants are weak. The added side
    /// is long enough for the gate.
    #[test]
    fn a_removed_side_of_eight_content_bytes_owns_deviants_and_seven_does_not() {
        let added = "let value = compute(2);\n";
        let other = "let value = compute(3);\n";
        for (removed, owns) in [
            ("abcdefgh\n", true),
            ("abcdefg\n", false),
            ("  abcd efgh  \n", true),
            ("  abc d efg  \n", false),
        ] {
            let mut metas = many(3, removed, added);
            metas.push(Some(mk(removed, other, 3)));
            let g = groups(&metas);
            assert_eq!(g.len(), 1, "{removed:?}");
            let (strong, weak): (Vec<usize>, Vec<usize>) = if owns {
                (vec![3], vec![])
            } else {
                (vec![], vec![3])
            };
            assert_eq!(g[0].deviants, strong, "{removed:?}");
            assert_eq!(g[0].weak_deviants, weak, "{removed:?}");
        }
    }

    /// A hunk is a deviant or a weak deviant of one group, never both and never
    /// of two. Two groups with different removed sides, one of each kind, plus
    /// strays that fit neither.
    #[test]
    fn a_hunk_is_in_at_most_one_bucket() {
        let strong = "let value = compute(1);\n";
        let a = "let value = compute(2);\n";
        let mut metas = many(3, strong, a);
        metas.extend(many(3, "x = 1;\n", a));
        metas.extend(many(3, "x = 1;\n", "let value = compute(5);\n"));
        metas.push(Some(mk(strong, "let value = compute(3);\n", 20))); // 9
        metas.push(Some(mk("x = 1;\n", "let value = compute(6);\n", 21))); // 10
        metas.push(Some(mk("x = 2;\n", a, 22))); // 11: fits neither
        metas.push(None);
        let g = groups(&metas);
        assert_eq!(g.len(), 3);
        let mut seen: Vec<usize> = Vec::new();
        for x in &g {
            seen.extend(&x.members);
            seen.extend(&x.deviants);
            seen.extend(&x.weak_deviants);
        }
        let total = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), total, "a hunk is in two places: {g:?}");
        let deviants: Vec<usize> = g.iter().flat_map(|x| x.deviants.clone()).collect();
        let weak: Vec<usize> = g.iter().flat_map(|x| x.weak_deviants.clone()).collect();
        assert_eq!(deviants, vec![9]);
        assert_eq!(weak, vec![10]);
        assert!(!seen.contains(&11));
    }

    /// A pure deletion group still owns its deviants: same removed text, other
    /// added text, and an empty added side is another added text.
    #[test]
    fn a_pure_deletion_group_keeps_its_deviants() {
        let r = "let value = compute(1);\n";
        let mut metas = many(3, r, "");
        // The same removed text, added text that is not empty.
        metas.push(Some(mk(r, "let value = compute(2);\n", 3)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].deviants, vec![3]);
        // The reverse: a group that adds text, and a hunk that only deletes.
        let mut metas = many(3, r, "let value = compute(2);\n");
        metas.push(Some(mk(r, "", 3)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].deviants, vec![3]);
    }

    #[test]
    fn two_small_hunks_with_the_removed_side_of_a_group_are_its_deviants() {
        let r = "let value = compute(1);\n";
        let mut metas = many(3, r, "let value = compute(2);\n");
        // Two hunks share (r, other): too few for a group, so both deviate.
        metas.push(Some(mk(r, "let value = compute(7);\n", 3)));
        metas.push(Some(mk(r, "let value = compute(7);\n", 4)));
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].deviants, vec![3, 4]);
    }

    #[test]
    fn a_hunk_in_a_group_is_not_a_deviant_of_another() {
        let r = "let value = compute(1);\n";
        let mut metas = many(3, r, "let value = compute(2);\n");
        metas.extend(many(3, r, "let value = compute(3);\n"));
        metas.push(Some(mk(r, "let value = compute(4);\n", 6)));
        let g = groups(&metas);
        assert_eq!(g.len(), 2);
        let deviants: Vec<usize> = g.iter().flat_map(|x| x.deviants.clone()).collect();
        assert_eq!(deviants, vec![6]);
        for x in &g {
            for d in &x.deviants {
                assert!(g.iter().all(|y| !y.members.contains(d)));
            }
        }
    }

    #[test]
    fn the_largest_group_owns_the_deviant_and_ties_go_to_the_smaller_key() {
        let r = "let value = compute(1);\n";
        let a1 = "let value = compute(2);\n";
        let a2 = "let value = compute(3);\n";
        let key = |a: &str| mk(r, a, 0).added;
        let owner = |n1: usize, n2: usize| -> [u8; 32] {
            let mut metas = many(n1, r, a1);
            metas.extend(many(n2, r, a2));
            let stray = metas.len();
            metas.push(Some(mk(r, "let value = compute(4);\n", 99)));
            let g = groups(&metas);
            assert_eq!(g.len(), 2);
            let owners: Vec<&Group> = g.iter().filter(|x| !x.deviants.is_empty()).collect();
            assert_eq!(owners.len(), 1);
            assert_eq!(owners[0].deviants, vec![stray]);
            owners[0].added
        };
        // The larger group owns it, whichever has the smaller key.
        assert_eq!(owner(4, 3), key(a1));
        assert_eq!(owner(3, 4), key(a2));
        // A tie goes to the smaller key.
        assert_eq!(owner(3, 3), key(a1).min(key(a2)));
        assert_eq!(owner(5, 5), key(a1).min(key(a2)));
    }

    #[test]
    fn confidence_matches_the_formula() {
        // (members, content, files, expected)
        let cases = [
            (40, 76, 40, 1000),
            (12, 28, 12, 375),
            (32, 97, 1, 571),
            (10, 28, 10, 375),
            (8, 64, 4, 1000),
            (3, 16, 1, 40),
            // The caps: n at 8, c / 8 at 8, files at 4.
            (9, 64, 5, 1000),
            (100, 100_000, 100, 1000),
        ];
        for (n, c, f, want) in cases {
            let metas: Vec<_> = (0..n).map(|i| fake(c, id(i % f))).collect();
            let g = groups(&metas);
            assert_eq!(g.len(), 1, "n={n} c={c} f={f}");
            assert_eq!(g[0].files, id(f), "files for n={n} c={c} f={f}");
            assert_eq!(g[0].confidence_milli, want, "n={n} c={c} f={f}");
        }
    }

    #[test]
    fn the_key_has_no_path_and_no_context() {
        let r = "let value = compute(1);\n";
        let a = "let value = compute(2);\n";
        // Same bytes, different files: one group.
        let metas = vec![
            Some(mk(r, a, 7)),
            Some(mk(r, a, 3)),
            Some(mk(r, a, 7)),
            Some(mk(r, a, 9)),
        ];
        let g = groups(&metas);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, vec![0, 1, 2, 3]);
        assert_eq!(g[0].files, 3);
        // The digests are a function of the lines and bytes of each side only.
        let (x, y) = (mk(r, a, 1), mk(r, a, 2));
        assert_eq!((x.removed, x.added), (y.removed, y.added));
        assert_ne!(x.removed, x.added);
        assert_ne!(x.removed, [0; 32]);
    }

    #[test]
    fn meta_predicates() {
        // (removed, added, content, ws_equal, punct_only)
        let cases: [(&str, &str, u32, bool, bool); 14] = [
            ("", "", 0, true, true),
            ("\n\n", "  \t\r\n", 0, true, true),
            ("}\n", "", 1, false, true),
            ("{ }\n", "( );\n", 5, false, true),
            ("a  b\n", "a b\n", 4, true, false),
            ("a\t b\r\n", "ab", 4, true, false),
            ("ab", "a b", 4, true, false),
            ("a", "ab", 3, false, false),
            ("b a", "a b", 4, false, false),
            ("} x", "}", 3, false, false),
            // U+00A0 is two non-whitespace bytes here.
            ("a\u{a0}b", "ab", 6, false, false),
            // Vertical tab and form feed are not whitespace here.
            ("a\x0bb", "ab", 5, false, false),
            ("a\x0cb", "a b", 5, false, false),
            ("[1, 2];", "[1,2];", 12, true, false),
        ];
        for (r, a, content, ws, punct) in cases {
            let m = mk(r, a, 0);
            assert_eq!(m.content, content, "content of {r:?} {a:?}");
            assert_eq!(m.ws_equal, ws, "ws_equal of {r:?} {a:?}");
            assert_eq!(m.punct_only, punct, "punct_only of {r:?} {a:?}");
        }
    }

    /// The guard of G5 reads the removed side alone, and its size is pinned (R66).
    #[test]
    fn the_deviant_guard_reads_the_removed_side_alone() {
        assert_eq!(MIN_DEVIANT_REMOVED_CONTENT, 8);
        // (removed, added, removed_content, removed_punct_only)
        let cases: [(&str, &str, u32, bool); 6] = [
            ("", "let x = 1;\n", 0, true),
            ("\n", "let x = 1;\n", 0, true),
            ("});\n", "let x = 1;\n", 3, true),
            ("  a b  \n", "}\n", 2, false),
            ("abcdefgh\n", "", 8, false),
            ("}}}}}}}}}\n", "x\n", 9, true),
        ];
        for (r, a, content, punct) in cases {
            let m = mk(r, a, 0);
            assert_eq!(m.removed_content, content, "removed_content of {r:?}");
            assert_eq!(m.removed_punct_only, punct, "removed_punct_only of {r:?}");
        }
    }

    /// SHA-256 over the layout R65 names: line count, byte length, bytes.
    fn framed(lines: u64, bytes: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(lines.to_le_bytes());
        h.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_le_bytes());
        h.update(bytes);
        h.finalize().into()
    }

    #[test]
    fn the_digest_frames_count_and_length() {
        // The exact layout, for both sides.
        let m = meta(b"ab\ncd\n", 2, b"xyz", 1, 0);
        assert_eq!(m.removed, framed(2, b"ab\ncd\n"));
        assert_eq!(m.added, framed(1, b"xyz"));
        // Empty is framed too: it is not the hash of nothing.
        let e = meta(b"", 0, b"", 0, 0);
        assert_eq!(e.removed, framed(0, b""));
        assert_ne!(e.removed, <[u8; 32]>::from(Sha256::digest(b"")));
        // The same bytes with another line count give another digest.
        let (one, two) = (meta(b"a\nb", 1, b"", 0, 0), meta(b"a\nb", 2, b"", 0, 0));
        assert_ne!(one.removed, two.removed);
        // A side's bytes are not read as the other side's: swapping changes the pair.
        let (ab, ba) = (mk("p\n", "q\n", 0), mk("q\n", "p\n", 0));
        assert_eq!(ab.removed, ba.added);
        assert_eq!(ab.added, ba.removed);
        assert_ne!(ab.removed, ab.added);
    }

    #[test]
    fn five_thousand_identical_and_five_thousand_distinct_keys_group_in_bounded_work() {
        let r = "let value = compute(1);\n";
        let a = "let value = compute(2);\n";
        // One key: one group with every member.
        let same: Vec<_> = (0..5000).map(|i| Some(mk(r, a, id(i % 7)))).collect();
        let g = groups(&same);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, (0..5000).collect::<Vec<usize>>());
        assert!(g[0].deviants.is_empty());
        assert_eq!(g[0].files, 7);
        // n 8, c 40 (5 points), files 7 (cap 4): 7 * 5 * 7 * 1000 / 392.
        assert_eq!(g[0].confidence_milli, 625);

        // Distinct keys: no group, and no deviant, since there is no group.
        let distinct: Vec<_> = (0..5000)
            .map(|i| {
                Some(mk(
                    &format!("removed line number {i}\n"),
                    &format!("added line number {i}\n"),
                    id(i),
                ))
            })
            .collect();
        assert!(groups(&distinct).is_empty());

        // One group of 2,500 and 2,500 deviants, interleaved.
        let mixed: Vec<_> = (0..5000)
            .map(|i| {
                let added = if i % 2 == 0 {
                    a.to_string()
                } else {
                    format!("let value = compute({i});\n")
                };
                Some(mk(r, &added, id(i)))
            })
            .collect();
        let g = groups(&mixed);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].members, (0..5000).step_by(2).collect::<Vec<usize>>());
        assert_eq!(g[0].deviants, (1..5000).step_by(2).collect::<Vec<usize>>());
    }

    #[test]
    fn groups_are_deterministic_under_input_shuffle() {
        let r1 = "let value = compute(1);\n";
        let r2 = "let other = compute(1);\n";
        let mut metas = many(4, r1, "let value = compute(2);\n");
        metas.extend(many(3, r1, "let value = compute(3);\n"));
        metas.push(None);
        metas.extend(many(2, r1, "let value = compute(4);\n"));
        metas.extend(many(5, r2, "let other = compute(2);\n"));
        metas.push(None);
        metas.push(Some(mk(r2, "let other = compute(9);\n", 77)));
        let n = metas.len();
        // A fixed permutation: reverse, then rotate by 5.
        let perm: Vec<usize> = (0..n).map(|j| (n - 1 - j + 5) % n).collect();
        let mut shuffled = vec![None; n];
        for (j, m) in metas.iter().enumerate() {
            shuffled[perm[j]] = m.clone();
        }
        let mut inverse = vec![0; n];
        for (j, &p) in perm.iter().enumerate() {
            inverse[p] = j;
        }
        let back = |v: &[usize]| -> Vec<usize> {
            let mut w: Vec<usize> = v.iter().map(|&k| inverse[k]).collect();
            w.sort_unstable();
            w
        };
        let a = groups(&metas);
        let b = groups(&shuffled);
        assert_eq!(a.len(), 3);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.removed, x.added), (y.removed, y.added));
            assert_eq!(x.members, back(&y.members));
            assert_eq!(x.deviants, back(&y.deviants));
            assert_eq!((x.files, x.confidence_milli), (y.files, y.confidence_milli));
        }
        assert!(a.iter().any(|x| !x.deviants.is_empty()));
        for w in b.windows(2) {
            assert!((w[0].removed, w[0].added) < (w[1].removed, w[1].added));
        }
        for x in &b {
            assert!(x.members.windows(2).all(|p| p[0] < p[1]));
            assert!(x.deviants.windows(2).all(|p| p[0] < p[1]));
        }
    }

    #[test]
    fn weak_deviants_are_sorted_and_stable_under_shuffle() {
        let r = "x = 1;\n";
        let mut metas = many(3, r, "let value = compute(2);\n");
        metas.push(None);
        for i in 0..6u32 {
            metas.push(Some(mk(
                r,
                &format!("let value = compute({});\n", i + 10),
                50 + i,
            )));
            metas.push(None);
        }
        metas.extend(many(
            3,
            "let other = compute(1);\n",
            "let other = compute(2);\n",
        ));
        metas.push(Some(mk(
            "let other = compute(1);\n",
            "let other = compute(9);\n",
            70,
        )));
        let n = metas.len();
        let perm: Vec<usize> = (0..n).map(|j| (n - 1 - j + 5) % n).collect();
        let mut shuffled = vec![None; n];
        for (j, m) in metas.iter().enumerate() {
            shuffled[perm[j]] = m.clone();
        }
        let mut inverse = vec![0; n];
        for (j, &p) in perm.iter().enumerate() {
            inverse[p] = j;
        }
        let back = |v: &[usize]| -> Vec<usize> {
            let mut w: Vec<usize> = v.iter().map(|&k| inverse[k]).collect();
            w.sort_unstable();
            w
        };
        let a = groups(&metas);
        let b = groups(&shuffled);
        assert_eq!(a.len(), 2);
        assert_eq!(a.len(), b.len());
        assert_eq!(a.iter().map(|x| x.weak_deviants.len()).sum::<usize>(), 6);
        assert_eq!(a.iter().map(|x| x.deviants.len()).sum::<usize>(), 1);
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.removed, x.added), (y.removed, y.added));
            assert_eq!(x.weak_deviants, back(&y.weak_deviants));
            assert_eq!(x.deviants, back(&y.deviants));
        }
        for x in a.iter().chain(&b) {
            assert!(x.weak_deviants.windows(2).all(|p| p[0] < p[1]));
        }
    }
}
