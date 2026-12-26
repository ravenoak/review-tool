//! Mechanical groups and their deviants (ADR 0023, R65 and R66).
//!
//! RED stub: `meta` has zero digests and false flags, and `groups` finds none.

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
    /// Index of the hunk's file in the model.
    pub file: u32,
}

/// One mechanical group and the hunks that deviate from it (indexes into the
/// slice given to `groups`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Group {
    pub removed: [u8; 32],
    pub added: [u8; 32],
    pub members: Vec<usize>,
    pub deviants: Vec<usize>,
    pub files: u32,
    pub confidence_milli: u16,
}

/// The facts of one hunk, from one pass over each side.
pub(crate) fn meta(
    removed: &[u8],
    removed_lines: usize,
    added: &[u8],
    added_lines: usize,
    file: u32,
) -> Meta {
    let _ = (removed, removed_lines, added, added_lines);
    Meta {
        removed: [0; 32],
        added: [0; 32],
        content: 0,
        ws_equal: false,
        punct_only: false,
        file,
    }
}

/// The mechanical groups of a model. `None` is a hunk that is not eligible.
pub(crate) fn groups(metas: &[Option<Meta>]) -> Vec<Group> {
    let _ = metas;
    Vec::new()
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
            ("[1, 2];", "[1,2];", 11, true, false),
        ];
        for (r, a, content, ws, punct) in cases {
            let m = mk(r, a, 0);
            assert_eq!(m.content, content, "content of {r:?} {a:?}");
            assert_eq!(m.ws_equal, ws, "ws_equal of {r:?} {a:?}");
            assert_eq!(m.punct_only, punct, "punct_only of {r:?} {a:?}");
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
        assert_eq!(g[0].confidence_milli, 1000);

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
}
