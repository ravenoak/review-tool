//! The labels `moved`, `whitespace_only` and `mechanical`, and the relations
//! behind them (ADR 0023, R61 to R67).
//!
//! `eligible` and `kind_allowed` are the one definition that the engine and the
//! verifier share. `label` is the post-pass: it takes what the engine proved per
//! hunk (`Input`) and sets the kinds in the order `whitespace_only`, `moved`,
//! `mechanical`. It never changes a hunk that is not `edit`, and it never reads
//! a tier or a flag itself: eligibility arrives as a fact.

use super::changed::FileChanged;
use super::groups::{Meta, groups};
use super::language::{Language, language_for_path};
use super::moves::{Candidate, pair_moves};
use crate::Tier;
use crate::model::{ChangeKind, ContentKind, Flag, ModelFile, ModelHunk};
use crate::verify::unhex;

/// R61: may a hunk with line changes carry one of the three kinds? Its tier is
/// not `t0`, it has no flag, and its file has no mode change (both modes
/// present and different).
pub(crate) fn eligible(tier: Tier, flags: &[Flag], file: &ModelFile) -> bool {
    let mode_change = matches!((&file.old_mode, &file.new_mode), (Some(a), Some(b)) if a != b);
    tier != Tier::T0 && flags.is_empty() && !mode_change
}

/// The language of a file by the path R57 uses: the new path, else the old one.
/// A path that is not valid hex has none (the verifier refuses it elsewhere).
fn language_of(file: &ModelFile) -> Option<Language> {
    let hex = file
        .new_path_bytes_hex
        .as_deref()
        .or(file.old_path_bytes_hex.as_deref())?;
    language_for_path(&unhex(hex)?)
}

/// Is `kind` allowed on hunk `h` of `file` (R67)? For `moved`,
/// `whitespace_only` and `mechanical`: the hunk has lines, is eligible, and the
/// language of the file (by the path R57 picks: the new path, else the old one)
/// allows it. `moved` and `whitespace_only` are byte proofs from a parse, so
/// they also need a file the engine parses: the hunk's content kind is not
/// `generated` or `lockfile` (R57), and `unproven` is false. `unproven` means
/// the file has a note in `not_analyzed` that stops the proofs (any reason but
/// `rename_limit_exceeded`, which keeps them). `mechanical` is a text match, and
/// the engine groups any text file. `edit` and `renamed` are not decided here:
/// the verifier compares them with `change_kind_of`.
pub(crate) fn kind_allowed(
    kind: ChangeKind,
    h: &ModelHunk,
    file: &ModelFile,
    zero_line: bool,
    unproven: bool,
) -> bool {
    let parsed = !unproven
        && !matches!(
            h.content_kind,
            ContentKind::Generated | ContentKind::Lockfile
        );
    let language_ok = match kind {
        ChangeKind::Edit | ChangeKind::Renamed => return true,
        ChangeKind::WhitespaceOnly => parsed && language_of(file) == Some(Language::Rust),
        ChangeKind::Moved => parsed && language_of(file).is_some(),
        ChangeKind::Mechanical => true,
    };
    language_ok && !zero_line && eligible(h.tier, &h.flags, file)
}

/// A hunk by position: the file index and the index into `Model.hunks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HunkRef {
    pub file: u32,
    pub hunk: u32,
}

/// A removal and the insertion it moved to (R64).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MovePair {
    pub from: HunkRef,
    pub to: HunkRef,
    pub bytes: u32,
}

/// A mechanical group and the hunks that deviate from it (R65, R66).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EditGroup {
    pub key: ([u8; 32], [u8; 32]),
    pub members: Vec<HunkRef>,
    pub deviants: Vec<HunkRef>,
    /// Deviants of a group whose removed side is tiny, blank or only punctuation.
    pub weak_deviants: Vec<HunkRef>,
    pub files: u32,
    pub content_bytes: u32,
    pub confidence_milli: u16,
}

/// What the engine keeps for the M1.5 edges. Not serialized. `moves` is sorted
/// by `from.hunk`, `groups` by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Relations {
    pub moves: Vec<MovePair>,
    pub groups: Vec<EditGroup>,
    /// The changed symbols of each file that has any, in file order (R76). Read
    /// by the node and `defines` stage (R77).
    pub changed: Vec<FileChanged>,
}

/// What the engine proved about one hunk, one entry per hunk of the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Input {
    /// `eligible(tier, flags, file)` for this hunk (R61).
    pub eligible: bool,
    /// The hunk has line changes.
    pub has_lines: bool,
    /// R63 holds for this hunk.
    pub ws: bool,
    /// R64: the hunk is a move candidate. Ineligible hunks have one too.
    pub cand: Option<Candidate>,
    /// R65: the group facts of this hunk.
    pub meta: Option<Meta>,
}

/// Set the three kinds and `confidence_milli` (R61 to R66). `inputs` has one
/// entry per hunk. If the lengths differ nothing changes and the relations are
/// empty.
pub(crate) fn label(hunks: &mut [ModelHunk], inputs: &[Input]) -> Relations {
    if hunks.len() != inputs.len() {
        return Relations::default();
    }
    // Only a hunk that is still `edit` may take a label: `renamed` and every
    // label already set stay as they are. `open[i]` says hunk `i` may be labeled.
    let open = |hunks: &[ModelHunk], i: usize| {
        inputs[i].has_lines && inputs[i].eligible && hunks[i].change_kind == ChangeKind::Edit
    };
    // The file index of each hunk, taken first so that the loops may assign.
    let files: Vec<u32> = hunks
        .iter()
        .map(|h| u32::try_from(h.file).unwrap_or(u32::MAX))
        .collect();
    let at = |i: usize| HunkRef {
        file: files[i],
        hunk: u32::try_from(i).unwrap_or(u32::MAX),
    };

    // (a) whitespace_only.
    for i in 0..hunks.len() {
        if inputs[i].ws && open(hunks, i) {
            hunks[i].change_kind = ChangeKind::WhitespaceOnly;
        }
    }

    // (b) moved. Every candidate counts for ambiguity, eligible or not.
    let cands: Vec<Option<Candidate>> = inputs.iter().map(|x| x.cand.clone()).collect();
    let mut moves = Vec::new();
    for (from, to) in pair_moves(&cands) {
        if open(hunks, from) && open(hunks, to) {
            hunks[from].change_kind = ChangeKind::Moved;
            hunks[to].change_kind = ChangeKind::Moved;
            let bytes = cands[from].as_ref().map_or(0, |c| c.bytes);
            moves.push(MovePair {
                from: at(from),
                to: at(to),
                bytes,
            });
        }
    }
    moves.sort_unstable_by_key(|m| m.from.hunk);

    // (c) mechanical, over the hunks that are still `edit`.
    let metas: Vec<Option<Meta>> = (0..hunks.len())
        .map(|i| {
            let m = inputs[i].meta.as_ref();
            m.filter(|_| open(hunks, i)).cloned()
        })
        .collect();
    let mut out = Vec::new();
    for g in groups(&metas) {
        for &i in &g.members {
            hunks[i].change_kind = ChangeKind::Mechanical;
            hunks[i].confidence_milli = Some(g.confidence_milli);
        }
        let content_bytes = g
            .members
            .first()
            .and_then(|&i| metas[i].as_ref())
            .map_or(0, |m| m.content);
        out.push(EditGroup {
            key: (g.removed, g.added),
            members: g.members.iter().map(|&i| at(i)).collect(),
            deviants: g.deviants.iter().map(|&i| at(i)).collect(),
            weak_deviants: g.weak_deviants.iter().map(|&i| at(i)).collect(),
            files: g.files,
            content_bytes,
            confidence_milli: g.confidence_milli,
        });
    }
    Relations {
        moves,
        groups: out,
        changed: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ContentKind;
    use crate::model::groups::meta;
    use crate::model::language::Language;
    use crate::model::moves::Side;

    // ---- builders ----

    fn file_with_modes(old: Option<&str>, new: Option<&str>) -> ModelFile {
        ModelFile {
            status: "modified".to_owned(),
            old_path: Some("a.rs".to_owned()),
            new_path: Some("a.rs".to_owned()),
            old_path_bytes_hex: Some("612e7273".to_owned()),
            new_path_bytes_hex: Some("612e7273".to_owned()),
            old_mode: old.map(str::to_owned),
            new_mode: new.map(str::to_owned),
            old_oid: None,
            new_oid: None,
            similarity_percent: None,
            test_links: None,
        }
    }

    fn plain_file() -> ModelFile {
        file_with_modes(Some("100644"), Some("100644"))
    }

    /// A hunk with lines, tier `t2`, no flags, kind `edit`. `id` is its tag.
    fn hunk(i: usize, file: usize) -> ModelHunk {
        ModelHunk {
            id: format!("h{i:02}"),
            fingerprint: String::new(),
            file,
            old_start: 1,
            old_len: 1,
            new_start: 1,
            new_len: 1,
            change_kind: ChangeKind::Edit,
            content_kind: ContentKind::Code,
            tier: Tier::T2,
            flags: Vec::new(),
            confidence_milli: None,
        }
    }

    fn zero_hunk(i: usize, file: usize, kind: ChangeKind) -> ModelHunk {
        ModelHunk {
            old_start: 0,
            old_len: 0,
            new_start: 0,
            new_len: 0,
            change_kind: kind,
            ..hunk(i, file)
        }
    }

    /// An eligible hunk with lines and nothing proved.
    fn plain() -> Input {
        Input {
            eligible: true,
            has_lines: true,
            ws: false,
            cand: None,
            meta: None,
        }
    }

    fn ws() -> Input {
        Input {
            ws: true,
            ..plain()
        }
    }

    fn cand(side: Side, k: u8) -> Option<Candidate> {
        Some(Candidate {
            side,
            lang: Language::Rust,
            key: [k; 32],
            bytes: 100 + u32::from(k),
        })
    }

    fn with_cand(side: Side, k: u8) -> Input {
        Input {
            cand: cand(side, k),
            ..plain()
        }
    }

    /// The group meta of a hunk in file `file`: the same text for every `n`.
    fn group_meta(file: u32) -> Option<Meta> {
        Some(meta(
            b"let value = compute(1);\n",
            1,
            b"let value = compute(2);\n",
            1,
            file,
        ))
    }

    fn other_meta(file: u32) -> Option<Meta> {
        Some(meta(
            b"let value = compute(1);\n",
            1,
            b"let value = compute(3);\n",
            1,
            file,
        ))
    }

    fn member(file: u32) -> Input {
        Input {
            meta: group_meta(file),
            ..plain()
        }
    }

    fn hunks_of(n: usize) -> Vec<ModelHunk> {
        (0..n).map(|i| hunk(i, i)).collect()
    }

    fn kinds(hunks: &[ModelHunk]) -> Vec<ChangeKind> {
        hunks.iter().map(|h| h.change_kind).collect()
    }

    fn r(file: usize, hunk: usize) -> HunkRef {
        HunkRef {
            file: u32::try_from(file).unwrap(),
            hunk: u32::try_from(hunk).unwrap(),
        }
    }

    use ChangeKind::{Edit, Mechanical, Moved, Renamed, WhitespaceOnly};
    use Side::{Added, Removed};

    // ---- eligibility ----

    #[test]
    fn eligible_table() {
        let plain = plain_file();
        // Every tier but t0, with no flag and no mode change.
        assert!(!eligible(Tier::T0, &[], &plain), "t0");
        for tier in [Tier::T1, Tier::T2, Tier::T3] {
            assert!(eligible(tier, &[], &plain), "{tier:?}");
        }
        // Any flag.
        for flag in [Flag::Bidi, Flag::ZeroWidth, Flag::RulesChanged] {
            assert!(!eligible(Tier::T2, &[flag], &plain), "{flag:?}");
        }
        // A mode change: both present and different.
        let chmod = file_with_modes(Some("100644"), Some("100755"));
        assert!(!eligible(Tier::T2, &[], &chmod), "mode change");
        let type_change = file_with_modes(Some("100644"), Some("120000"));
        assert!(!eligible(Tier::T2, &[], &type_change), "type change");
        // An added or a deleted file has one mode: no change.
        assert!(eligible(
            Tier::T2,
            &[],
            &file_with_modes(None, Some("100755"))
        ));
        assert!(eligible(
            Tier::T2,
            &[],
            &file_with_modes(Some("100755"), None)
        ));
        assert!(eligible(Tier::T2, &[], &file_with_modes(None, None)));
        // Equal modes.
        assert!(eligible(
            Tier::T2,
            &[],
            &file_with_modes(Some("100755"), Some("100755"))
        ));
    }

    // ---- kind_allowed ----

    fn named(path: &str) -> ModelFile {
        let hex: String = path.bytes().map(|b| format!("{b:02x}")).collect();
        ModelFile {
            old_path: Some(path.to_owned()),
            new_path: Some(path.to_owned()),
            old_path_bytes_hex: Some(hex.clone()),
            new_path_bytes_hex: Some(hex),
            ..plain_file()
        }
    }

    #[test]
    fn kind_allowed_follows_the_language_and_eligibility() {
        let h = hunk(0, 0);
        // (path, whitespace_only, moved, mechanical)
        let table = [
            ("a.rs", true, true, true),
            ("a.py", false, true, true),
            ("a.go", false, false, true),
            ("a.txt", false, false, true),
            ("Makefile", false, false, true),
        ];
        for (path, want_ws, want_moved, want_mech) in table {
            let f = named(path);
            assert_eq!(
                kind_allowed(WhitespaceOnly, &h, &f, false, false),
                want_ws,
                "{path}"
            );
            assert_eq!(
                kind_allowed(Moved, &h, &f, false, false),
                want_moved,
                "{path}"
            );
            assert_eq!(
                kind_allowed(Mechanical, &h, &f, false, false),
                want_mech,
                "{path}"
            );
            // A zero-line hunk takes none of them.
            for kind in [WhitespaceOnly, Moved, Mechanical] {
                assert!(
                    !kind_allowed(kind, &h, &f, true, false),
                    "{path} {kind:?} zero"
                );
            }
            // `edit` and `renamed` are the verifier's, by `change_kind_of`.
            for kind in [Edit, Renamed] {
                assert!(kind_allowed(kind, &h, &f, false, false), "{path} {kind:?}");
            }
        }
        // The path is the new path, else the old one (R57).
        let mut deleted = named("a.rs");
        deleted.new_path = None;
        deleted.new_path_bytes_hex = None;
        assert!(kind_allowed(WhitespaceOnly, &h, &deleted, false, false));
        let mut renamed = named("a.rs");
        renamed.new_path = Some("b.py".to_owned());
        renamed.new_path_bytes_hex = Some("622e7079".to_owned());
        assert!(
            !kind_allowed(WhitespaceOnly, &h, &renamed, false, false),
            "new path wins"
        );
        assert!(kind_allowed(Moved, &h, &renamed, false, false));
        // Ineligible hunks: t0, a flag, a mode change.
        let mut t0 = hunk(0, 0);
        t0.tier = Tier::T0;
        let mut flagged = hunk(0, 0);
        flagged.flags = vec![Flag::Bidi];
        let rs = named("a.rs");
        let chmod = ModelFile {
            new_mode: Some("100755".to_owned()),
            ..named("a.rs")
        };
        for kind in [WhitespaceOnly, Moved, Mechanical] {
            assert!(!kind_allowed(kind, &t0, &rs, false, false), "t0 {kind:?}");
            assert!(
                !kind_allowed(kind, &flagged, &rs, false, false),
                "flag {kind:?}"
            );
            assert!(
                !kind_allowed(kind, &h, &chmod, false, false),
                "mode {kind:?}"
            );
        }
    }

    /// F6: `whitespace_only` and `moved` are byte proofs of a parse. A generated
    /// or lockfile hunk, and a file with a stopping note, take neither. `mechanical`
    /// takes any of them.
    #[test]
    fn kind_allowed_refuses_a_proof_where_the_engine_makes_none() {
        use crate::model::ContentKind;
        let rs = named("a.rs");
        let plain = hunk(0, 0);
        for kind in [WhitespaceOnly, Moved, Mechanical] {
            assert!(kind_allowed(kind, &plain, &rs, false, false), "{kind:?}");
        }
        for content in [ContentKind::Generated, ContentKind::Lockfile] {
            let mut h = hunk(0, 0);
            h.content_kind = content;
            assert!(
                !kind_allowed(WhitespaceOnly, &h, &rs, false, false),
                "{content:?}"
            );
            assert!(!kind_allowed(Moved, &h, &rs, false, false), "{content:?}");
            assert!(
                kind_allowed(Mechanical, &h, &rs, false, false),
                "{content:?}"
            );
        }
        assert!(!kind_allowed(WhitespaceOnly, &plain, &rs, false, true));
        assert!(!kind_allowed(Moved, &plain, &rs, false, true));
        assert!(kind_allowed(Mechanical, &plain, &rs, false, true));
    }

    // ---- label ----

    #[test]
    fn label_precedence_is_ws_then_moved_then_mechanical() {
        let mut hunks = hunks_of(7);
        let inputs = vec![
            // 0: whitespace_only, and the removal half of a pair with 1.
            Input {
                cand: cand(Removed, 1),
                ..ws()
            },
            // 1: its partner. 0 is already labeled, so 1 is not moved, and it
            // falls through to the group.
            Input {
                cand: cand(Added, 1),
                ..member(1)
            },
            // 2 and 3: a moved pair. 2 also has the group meta: moved outranks
            // mechanical.
            Input {
                cand: cand(Removed, 2),
                ..member(2)
            },
            with_cand(Added, 2),
            // 4, 5, 6: the rest of the group.
            member(4),
            member(5),
            member(6),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(
            kinds(&hunks),
            [
                WhitespaceOnly,
                Mechanical,
                Moved,
                Moved,
                Mechanical,
                Mechanical,
                Mechanical
            ]
        );
        assert_eq!(
            rel.moves,
            [MovePair {
                from: r(2, 2),
                to: r(3, 3),
                bytes: 102
            }]
        );
        assert_eq!(rel.groups.len(), 1);
        assert_eq!(rel.groups[0].members, [r(1, 1), r(4, 4), r(5, 5), r(6, 6)]);
        // The group has four members, so every member shows the same number.
        let conf = rel.groups[0].confidence_milli;
        assert!(conf > 0);
        for i in [1, 4, 5, 6] {
            assert_eq!(hunks[i].confidence_milli, Some(conf), "hunk {i}");
        }
        for i in [0, 2, 3] {
            assert_eq!(hunks[i].confidence_milli, None, "hunk {i}");
        }
    }

    #[test]
    fn label_never_touches_renamed_or_zero_line_hunks() {
        let mut hunks = vec![
            zero_hunk(0, 0, Renamed),
            zero_hunk(1, 1, Edit),
            // Adversarial: a renamed hunk that claims lines and every proof.
            hunk(2, 2),
            hunk(3, 3),
            hunk(4, 4),
        ];
        hunks[2].change_kind = Renamed;
        let zero = |i: Input| Input {
            has_lines: false,
            ..i
        };
        let inputs = vec![
            zero(ws()),
            // A zero-line hunk with every proof, and a pair partner.
            zero(Input {
                cand: cand(Removed, 7),
                ..member(1)
            }),
            Input {
                cand: cand(Added, 7),
                ..ws()
            },
            // Two more group members: with the zero-line hunk 1 there are
            // three metas, and the group must not form.
            member(3),
            member(4),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(kinds(&hunks), [Renamed, Edit, Renamed, Edit, Edit]);
        assert!(rel.moves.is_empty(), "{:?}", rel.moves);
        assert!(rel.groups.is_empty(), "{:?}", rel.groups);
        assert!(hunks.iter().all(|h| h.confidence_milli.is_none()));
        // A positive control: the same inputs on plain hunks do label.
        let mut ok = hunks_of(5);
        label(&mut ok, &[ws(), ws(), ws(), member(3), member(4)]);
        assert_eq!(kinds(&ok)[..3], [WhitespaceOnly; 3]);
    }

    #[test]
    fn an_ineligible_hunk_is_never_labeled() {
        let mut hunks = hunks_of(4);
        hunks[0].tier = Tier::T0;
        let off = |i: Input| Input {
            eligible: false,
            ..i
        };
        let inputs = vec![
            off(ws()),
            off(Input {
                cand: cand(Removed, 3),
                ..member(1)
            }),
            // An eligible insertion of the same key: no label on either end.
            with_cand(Added, 3),
            // Two metas, one ineligible: no group.
            member(3),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(kinds(&hunks), [Edit; 4]);
        assert!(rel.moves.is_empty());
        assert!(rel.groups.is_empty());
        // A positive control: the same hunks, all eligible, are labeled.
        let mut ok = hunks_of(4);
        let inputs = vec![
            ws(),
            Input {
                cand: cand(Removed, 3),
                ..plain()
            },
            with_cand(Added, 3),
            member(3),
        ];
        label(&mut ok, &inputs);
        assert_eq!(kinds(&ok), [WhitespaceOnly, Moved, Moved, Edit]);
    }

    #[test]
    fn an_ineligible_hunk_gets_no_label_but_still_counts_for_move_ambiguity() {
        // A t0 removal and an eligible insertion of one key: no pair.
        let mut hunks = hunks_of(2);
        hunks[0].tier = Tier::T0;
        let inputs = vec![
            Input {
                eligible: false,
                ..with_cand(Removed, 5)
            },
            with_cand(Added, 5),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(kinds(&hunks), [Edit, Edit]);
        assert!(rel.moves.is_empty());

        // Two removals of one key, one of them ineligible, and one insertion:
        // the key is not unique among removals, so nothing is moved. Counting
        // only eligible hunks would pair the eligible removal.
        let mut hunks = hunks_of(3);
        hunks[0].tier = Tier::T0;
        let inputs = vec![
            Input {
                eligible: false,
                ..with_cand(Removed, 5)
            },
            with_cand(Removed, 5),
            with_cand(Added, 5),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(kinds(&hunks), [Edit; 3]);
        assert!(rel.moves.is_empty());

        // The control: without the ineligible twin the pair is moved.
        let mut hunks = hunks_of(2);
        let rel = label(&mut hunks, &[with_cand(Removed, 5), with_cand(Added, 5)]);
        assert_eq!(kinds(&hunks), [Moved, Moved]);
        assert_eq!(rel.moves.len(), 1);
    }

    #[test]
    fn a_move_needs_both_ends_eligible() {
        let pair = |a: Input, b: Input| {
            let mut hunks = hunks_of(2);
            let rel = label(&mut hunks, &[a, b]);
            (kinds(&hunks), rel.moves.len())
        };
        let from = || with_cand(Removed, 9);
        let to = || with_cand(Added, 9);
        let off = |i: Input| Input {
            eligible: false,
            ..i
        };
        assert_eq!(pair(from(), to()), (vec![Moved, Moved], 1));
        assert_eq!(pair(off(from()), to()), (vec![Edit, Edit], 0));
        assert_eq!(pair(from(), off(to())), (vec![Edit, Edit], 0));
        assert_eq!(pair(off(from()), off(to())), (vec![Edit, Edit], 0));
    }

    #[test]
    fn mechanical_members_get_a_confidence_and_deviants_stay_edit_and_are_listed() {
        let mut hunks = hunks_of(6);
        let inputs = vec![
            member(0),
            member(1),
            plain(),
            // A deviant: the removed side of the group, another added side.
            Input {
                meta: other_meta(3),
                ..plain()
            },
            member(4),
            plain(),
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(
            kinds(&hunks),
            [Mechanical, Mechanical, Edit, Edit, Mechanical, Edit]
        );
        assert_eq!(rel.groups.len(), 1);
        let g = &rel.groups[0];
        let m = group_meta(0).unwrap();
        assert_eq!(g.key, (m.removed, m.added));
        assert_eq!(g.members, [r(0, 0), r(1, 1), r(4, 4)]);
        assert_eq!(g.deviants, [r(3, 3)]);
        assert_eq!(g.files, 3);
        assert_eq!(g.content_bytes, m.content);
        assert!(g.confidence_milli > 0 && g.confidence_milli <= 1000);
        for i in [0, 1, 4] {
            assert_eq!(hunks[i].confidence_milli, Some(g.confidence_milli), "{i}");
        }
        for i in [2, 3, 5] {
            assert_eq!(hunks[i].confidence_milli, None, "{i}");
        }
    }

    /// `Relations` keeps both buckets: a deviant of a group with a real removed
    /// side, and a weak deviant of a group with a tiny one.
    #[test]
    fn relations_carry_weak_deviants() {
        let short = |added: &[u8], file: u32| Input {
            meta: Some(meta(b"x = 1;\n", 1, added, 1, file)),
            ..plain()
        };
        let long = b"let value = compute(2);\n";
        let mut hunks = hunks_of(8);
        let inputs = vec![
            short(long, 0),
            short(long, 1),
            short(long, 2),
            short(b"let value = compute(9);\n", 3), // weak deviant
            member(4),
            member(5),
            member(6),
            Input {
                meta: other_meta(7),
                ..plain()
            }, // deviant
        ];
        let rel = label(&mut hunks, &inputs);
        assert_eq!(rel.groups.len(), 2);
        let weak: Vec<_> = rel
            .groups
            .iter()
            .filter(|g| !g.weak_deviants.is_empty())
            .collect();
        assert_eq!(weak.len(), 1);
        assert_eq!(weak[0].members, [r(0, 0), r(1, 1), r(2, 2)]);
        assert_eq!(weak[0].weak_deviants, [r(3, 3)]);
        assert!(weak[0].deviants.is_empty());
        let strong: Vec<_> = rel
            .groups
            .iter()
            .filter(|g| !g.deviants.is_empty())
            .collect();
        assert_eq!(strong.len(), 1);
        assert_eq!(strong[0].deviants, [r(7, 7)]);
        assert!(strong[0].weak_deviants.is_empty());
        // Both stay `edit` with no confidence.
        assert_eq!(hunks[3].change_kind, Edit);
        assert_eq!(hunks[3].confidence_milli, None);
    }

    #[test]
    fn hunks_labeled_ws_or_moved_are_not_grouped() {
        // Three hunks with one meta, one of them whitespace_only: two are left.
        let mut hunks = hunks_of(3);
        let rel = label(
            &mut hunks,
            &[
                Input {
                    ws: true,
                    ..member(0)
                },
                member(1),
                member(2),
            ],
        );
        assert_eq!(kinds(&hunks), [WhitespaceOnly, Edit, Edit]);
        assert!(rel.groups.is_empty());

        // Four with one meta, one of them moved (with its partner): a group of
        // the other three, and the moved hunk is neither member nor deviant.
        let mut hunks = hunks_of(5);
        let rel = label(
            &mut hunks,
            &[
                Input {
                    cand: cand(Removed, 4),
                    ..member(0)
                },
                member(1),
                member(2),
                member(3),
                with_cand(Added, 4),
            ],
        );
        assert_eq!(
            kinds(&hunks),
            [Moved, Mechanical, Mechanical, Mechanical, Moved]
        );
        assert_eq!(rel.groups.len(), 1);
        assert_eq!(rel.groups[0].members, [r(1, 1), r(2, 2), r(3, 3)]);
        assert!(rel.groups[0].deviants.is_empty());
        assert_eq!(hunks[0].confidence_milli, None);
    }

    #[test]
    fn label_with_mismatched_lengths_changes_nothing() {
        for (hunks_n, inputs_n) in [(3, 2), (2, 3), (3, 0), (0, 3)] {
            let mut hunks = hunks_of(hunks_n);
            let before = hunks.clone();
            let inputs: Vec<Input> = (0..inputs_n).map(|_| ws()).collect();
            let rel = label(&mut hunks, &inputs);
            assert_eq!(hunks, before, "{hunks_n} {inputs_n}");
            assert_eq!(rel, Relations::default());
        }
        // The control: equal lengths label.
        let mut hunks = hunks_of(2);
        label(&mut hunks, &[ws(), ws()]);
        assert_eq!(kinds(&hunks), [WhitespaceOnly; 2]);
        // And empty input is fine.
        assert_eq!(label(&mut [], &[]), Relations::default());
    }

    /// The scenario of the shuffle test, as (tag, input) pairs in model order.
    fn scenario() -> Vec<(usize, Input)> {
        let mut v = vec![
            ws(),                  // 0
            with_cand(Removed, 1), // 1
            with_cand(Added, 1),   // 2
            member(3),             // 3
            member(4),             // 4
            member(5),             // 5
            member(6),             // 6
            Input {
                meta: other_meta(7),
                ..plain()
            }, // 7 deviant
            with_cand(Added, 2),   // 8
            with_cand(Removed, 2), // 9
            plain(),               // 10
        ];
        // A second group with another text, so that the keys have an order.
        for f in 11..14u32 {
            v.push(Input {
                meta: Some(meta(b"use a::b;\n", 1, b"use a::c;\n", 1, f)),
                ..plain()
            });
        }
        v.into_iter().enumerate().collect()
    }

    /// Everything `label` decides, by tag (`id`) and not by index.
    type Summary = (
        Vec<(String, ChangeKind, Option<u16>)>,
        Vec<(String, String, u32)>,
        Vec<(
            ([u8; 32], [u8; 32]),
            Vec<String>,
            Vec<String>,
            u32,
            u32,
            u16,
        )>,
    );

    fn run(order: &[usize]) -> (Summary, Relations) {
        let all = scenario();
        let mut hunks: Vec<ModelHunk> = order.iter().map(|&t| hunk(t, t)).collect();
        let inputs: Vec<Input> = order.iter().map(|&t| all[t].1.clone()).collect();
        let rel = label(&mut hunks, &inputs);
        let id = |h: HunkRef| hunks[h.hunk as usize].id.clone();
        let mut by_tag: Vec<_> = hunks
            .iter()
            .map(|h| (h.id.clone(), h.change_kind, h.confidence_milli))
            .collect();
        by_tag.sort();
        let mut moves: Vec<_> = rel
            .moves
            .iter()
            .map(|m| (id(m.from), id(m.to), m.bytes))
            .collect();
        moves.sort();
        let mut groups: Vec<_> = rel
            .groups
            .iter()
            .map(|g| {
                let mut members: Vec<_> = g.members.iter().map(|&h| id(h)).collect();
                members.sort();
                let mut deviants: Vec<_> = g.deviants.iter().map(|&h| id(h)).collect();
                deviants.sort();
                (
                    g.key,
                    members,
                    deviants,
                    g.files,
                    g.content_bytes,
                    g.confidence_milli,
                )
            })
            .collect();
        groups.sort();
        ((by_tag, moves, groups), rel)
    }

    #[test]
    fn relations_are_sorted_and_stable_under_shuffle() {
        let n = scenario().len();
        let natural: Vec<usize> = (0..n).collect();
        let (want, rel) = run(&natural);
        // The scenario does what it should, so the comparison below means something.
        assert_eq!(rel.moves.len(), 2, "{:?}", rel.moves);
        assert_eq!(rel.groups.len(), 2, "{:?}", rel.groups);
        assert_eq!(
            rel.groups[0].deviants.len() + rel.groups[1].deviants.len(),
            1
        );
        let kinds_by_tag: Vec<ChangeKind> = want.0.iter().map(|t| t.1).collect();
        assert_eq!(kinds_by_tag.iter().filter(|k| **k == Moved).count(), 4);
        assert_eq!(kinds_by_tag.iter().filter(|k| **k == Mechanical).count(), 7);
        assert_eq!(
            kinds_by_tag
                .iter()
                .filter(|k| **k == WhitespaceOnly)
                .count(),
            1
        );

        // A reversal, a rotation, and a fixed stride permutation (n = 14, 5 is coprime).
        let reversed: Vec<usize> = (0..n).rev().collect();
        let rotated: Vec<usize> = (0..n).map(|i| (i + 5) % n).collect();
        let strided: Vec<usize> = (0..n).map(|i| (i * 5) % n).collect();
        for order in [reversed, rotated, strided] {
            let (got, rel) = run(&order);
            assert_eq!(got, want, "{order:?}");
            // Sorted by from.hunk and by key, members and deviants ascending.
            assert!(
                rel.moves
                    .windows(2)
                    .all(|w| w[0].from.hunk < w[1].from.hunk)
            );
            assert!(rel.groups.windows(2).all(|w| w[0].key < w[1].key));
            for g in &rel.groups {
                assert!(g.members.windows(2).all(|w| w[0].hunk < w[1].hunk));
                assert!(g.deviants.windows(2).all(|w| w[0].hunk < w[1].hunk));
            }
        }
        assert!(rel.groups.windows(2).all(|w| w[0].key < w[1].key));
    }
}
