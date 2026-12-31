//! The review model: what `build_model` returns and the CLI prints.

use serde::Serialize;

use crate::Tier;

pub use cohorts::{Cohort, cohort_id, cohorts_of};
pub use content::ContentKind;

/// The schema version of the model JSON. 1 from M1.7, when the shape was frozen
/// by ADR 0012. 2 from M3.1, which adds the node kind `clause`, the edge kind
/// `in_clause` and a reason (M3.2 adds the edge kind `clause_matches`), and stays
/// unstable until the M3.5 freeze. The
/// printed JSON Schema pins this number with a `const`.
pub const SCHEMA_VERSION: u32 = 2;

/// The revisions the model is a function of, as full lowercase hex ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Revisions {
    pub base: String,
    pub head: String,
    /// The left side of the diff: the merge base of `base` and `head`.
    pub merge_base: String,
}

/// Where the rules came from (ADR 0010, R41).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Rules {
    /// True if the caller named the rules commit, false if it defaulted to `base`.
    pub explicit: bool,
    /// The rule-source commit ids, without repeats, in this order: the rules
    /// commit, the merge base, and the `base` commit when `explicit` is true.
    /// The first gives the full rule set and the others add `t0` globs only.
    pub oids: Vec<String>,
}

/// The config file in the rules commit (ADR 0020).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Config {
    /// `"rules"` if the rules commit has the file (whether `--rules` was explicit
    /// or defaulted to `base`), else `"builtin"`.
    pub source: String,
    pub path: String,
    pub oid: Option<String>,
    /// Why the config was not used although the rules commit has one. Only
    /// `too_large` today: the config blob is over `max_blob_bytes`, and
    /// `source` is then `"builtin"`. Absent from the JSON otherwise (R26).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Reason")]
    pub reason: Option<Reason>,
    /// Why the config at the rules commit is not applied although it exists
    /// (R42): one of the codes of `ConfigError` (`parse_error`,
    /// `unknown_version`, `unknown_key`, `invalid_glob`, `negated_glob`,
    /// `too_many_globs`), or `glob_work_exceeded` (R44). For a config code,
    /// `source` is then `"builtin"` and `oid` still names the file. For
    /// `glob_work_exceeded` the source is unchanged (`"rules"` if the config
    /// was applied): its globs classified the files before the budget ran out,
    /// and every later file is `t0`. Absent when there is no error; `too_large`
    /// stays in `reason` (R26).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub error: Option<String>,
}

/// One changed file. Paths are `escape_text` of the raw bytes, so the JSON is
/// valid text whatever the name holds. The `_bytes_hex` fields carry the exact
/// bytes (lowercase hex), for tools that must open the file or compare raw
/// names: the escaped form is for people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ModelFile {
    /// `added`, `deleted`, `modified`, `renamed`, `copied` or `type_change`.
    pub status: String,
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub old_path_bytes_hex: Option<String>,
    pub new_path_bytes_hex: Option<String>,
    /// Git file modes in octal, such as `"100644"`.
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    pub old_oid: Option<String>,
    pub new_oid: Option<String>,
    /// 100 for an exact rename, the whole-number similarity for a fuzzy one,
    /// absent for every other status.
    pub similarity_percent: Option<u32>,
    /// Which tiers of the test-links stage ran for this file, and what they
    /// could not do (R83). It is not line coverage. Only a Rust or Python
    /// source file has it. Absent from the JSON otherwise, so every
    /// other entry is byte-identical to before.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "graph::TestLinks")]
    pub test_links: Option<graph::TestLinks>,
}

/// What kind of change a hunk is (ADR 0011, ADR 0023). `edit` and `renamed` come
/// from the file's own fields (`change_kind_of`). `moved`, `whitespace_only` and
/// `mechanical` are labels on an eligible hunk with lines (R61 to R65): a
/// statement about bytes, proved by the engine and checked again by the
/// recompute. A kind never hides a hunk, and nothing collapses in M1 (P4).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Edit,
    Renamed,
    /// A pure removal and a pure insertion of the same whole definitions (R64).
    Moved,
    /// Rust only: the tokens on both sides are equal (R63).
    WhitespaceOnly,
    /// One of at least three hunks with the same removed and added text (R65).
    Mechanical,
}

#[cfg(test)]
impl ChangeKind {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[ChangeKind] = &[
        ChangeKind::Edit,
        ChangeKind::Renamed,
        ChangeKind::Moved,
        ChangeKind::WhitespaceOnly,
        ChangeKind::Mechanical,
    ];
}

/// The change kind of a hunk of `file`, from the file's own fields (ADR 0011).
/// Shared by the engine and the verifier, so both read the same fields.
///
/// `renamed` is a hunk with no lines (`zero_line`) of a file that is a 100
/// percent rename with an unchanged mode: the two blob ids are the same and the
/// two modes are the same. Every other hunk is `edit`: a rename with edits (its
/// hunks have lines), a rename that changes the mode, a fuzzy rename's zero-line
/// hunk (the ids differ), a copy, a type change, a symlink (R52: its relative
/// target means something else after a move) and any hunk of a file that is not
/// a rename.
pub(crate) fn change_kind_of(file: &ModelFile, zero_line: bool) -> ChangeKind {
    // Equal blob ids make the content equal; the modes are compared as the
    // model states them, and a missing side is no rename.
    // R52: a symlink's target is a relative path and means something else after
    // a move, so an exact rename of a symlink is an edit.
    let exact = file.status == "renamed"
        && file.old_mode.as_deref() != Some("120000")
        && file.old_oid.is_some()
        && file.old_oid == file.new_oid
        && file.old_mode.is_some()
        && file.old_mode == file.new_mode;
    if zero_line && exact {
        ChangeKind::Renamed
    } else {
        ChangeKind::Edit
    }
}

/// One hunk. Line numbers are 0-based offsets and counts. A hunk with no lines
/// is all zeros (a pure rename, a mode change, a file that is not analyzed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct ModelHunk {
    pub id: String,
    pub fingerprint: String,
    /// Index into `files`.
    pub file: usize,
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub change_kind: ChangeKind,
    pub content_kind: ContentKind,
    /// The tier of the file the hunk belongs to (R40, R43, R44): the higher
    /// tier of its old and new path, computed once per file.
    pub tier: Tier,
    /// Attention flags (`bidi`, `claims_generated`, `config_error`, `control`,
    /// `lockfile_new_source`, `rules_changed`, `zero_width`), sorted by name and
    /// without repeats. They only add attention (P4).
    pub flags: Vec<Flag>,
    /// 0 to 1000, on `mechanical` hunks only (R65). Absent from the JSON
    /// otherwise, so a model without that kind has the same output as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(with = "u16")]
    pub confidence_milli: Option<u16>,
}

/// Why a file is not fully analyzed.
///
/// A file listed in `not_analyzed` has exactly one zero-line hunk, with six
/// exceptions (R27, R59): `NonUtf8`, `RenameLimitExceeded`,
/// `UnsupportedLanguage`, `ParseError`, `ParseBudgetExceeded` and
/// `ClauseBudgetExceeded` are notes, not degradations. A file with any of them
/// keeps its line hunks (a file that changed has them, and one that did not has
/// the zero-line hunk). So "listed" does not mean "one zero-line hunk". None of
/// the six excuses a file that has no line hunks.
///
/// `max_hunks` bounds line hunks only. Zero-line hunks are one per file that
/// has no line hunks, and are not counted against it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Binary,
    Submodule,
    Symlink,
    TooLarge,
    LfsPointer,
    /// The text has a byte that is not UTF-8. It still gets its line hunks.
    NonUtf8,
    /// The rename search was cut short, so this added or deleted file may be
    /// half of a rename that was not found. It keeps its line hunks.
    RenameLimitExceeded,
    HunkCapExceeded,
    /// The total bytes the line diff may read in one model were spent
    /// (`Options::max_total_diff_bytes`). Like `HunkCapExceeded`: the file
    /// degrades to one zero-line unit.
    DiffBudgetExceeded,
    /// A tree entry in the diff lies about its object (R34): a file mode that
    /// names a tree (or any object that is not a blob), or a directory mode
    /// that names a blob. The object is never read. The file degrades to one
    /// zero-line unit and the rest of the model is built.
    BadObject,
    /// The total lines the line diffs may read in one model were spent
    /// (`Options::max_total_diff_lines`, R36). Like `DiffBudgetExceeded`: the
    /// file degrades to one zero-line unit. The byte budget is checked first.
    DiffWorkExceeded,
    /// A file of content kind `code` or `test` with line hunks, valid UTF-8 and
    /// no grammar (R58). A note: the file keeps its line hunks (R59).
    UnsupportedLanguage,
    /// A Python or Rust file whose old or new side does not parse (R55): the
    /// grammar found an error, or its recovery rule stopped the parse. A note:
    /// the file keeps its line hunks (R59).
    ParseError,
    /// The parse of a Python or Rust file was cut off by a bound (R54, R56): the
    /// bytes served, the callbacks, a side over the 1 MiB parse cap, or
    /// `Options::max_total_parse_bytes`. A changed governance Markdown file gets
    /// it too (M3.1): a side over 512 KiB, a parse cut by its work bound, or
    /// `Options::max_total_parse_bytes`. A note: the file keeps its line hunks
    /// (R59).
    ParseBudgetExceeded,
    /// A changed governance Markdown file whose clauses passed a bound (M3.1):
    /// more than 20,000 clauses or 50,000 sentences on a side, or a sum of
    /// clause lengths over four times the text. A note: the file keeps its line
    /// hunks and has no clause nodes. A side the Markdown parser refuses (over
    /// 512 KiB, or cut by its work bound) is `ParseBudgetExceeded`.
    ClauseBudgetExceeded,
}

#[cfg(test)]
impl Reason {
    /// Every variant, for the schema tests (Task 46). `schema::tests` checks
    /// the list against the schema, so a variant added and not listed fails.
    pub(crate) const ALL: &[Reason] = &[
        Reason::Binary,
        Reason::Submodule,
        Reason::Symlink,
        Reason::TooLarge,
        Reason::LfsPointer,
        Reason::NonUtf8,
        Reason::RenameLimitExceeded,
        Reason::HunkCapExceeded,
        Reason::DiffBudgetExceeded,
        Reason::BadObject,
        Reason::DiffWorkExceeded,
        Reason::UnsupportedLanguage,
        Reason::ParseError,
        Reason::ParseBudgetExceeded,
        Reason::ClauseBudgetExceeded,
    ];
}

/// One file that is not fully analyzed, and why. The fields serialize in the
/// order they are declared here: `file`, `path`, `path_bytes_hex`, `reason`.
/// The list is sorted by the raw path bytes, then by reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct NotAnalyzed {
    /// Index into `files`: the join key. The escaped `path` is for people.
    pub file: usize,
    /// `escape_text` of the path that names the file: the new path, else the
    /// old one.
    pub path: String,
    /// The exact bytes of that path, lowercase hex. It equals the file's
    /// `new_path_bytes_hex`, else its `old_path_bytes_hex`.
    pub path_bytes_hex: String,
    pub reason: Reason,
}

/// The review model: a pure function of the two commits, the rules commit and
/// the analyzer version (ADR 0012).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct Model {
    #[schemars(extend("const" = SCHEMA_VERSION))]
    pub schema_version: u32,
    pub analyzer_version: String,
    pub revisions: Revisions,
    pub rules: Rules,
    pub config: Config,
    /// Sorted by path bytes.
    pub files: Vec<ModelFile>,
    /// Sorted by (file, old_start). Every file has at least one.
    pub hunks: Vec<ModelHunk>,
    /// The cohorts (R88 to R90): every hunk is in exactly one, and the list is in
    /// the order of R89. Always present.
    pub cohorts: Vec<Cohort>,
    /// The nodes that are not hunks (R68), sorted by (kind, id). Empty when
    /// nothing relates.
    pub nodes: Vec<graph::Node>,
    /// The edges (R68, R69), sorted by (kind rank, from, to).
    pub edges: Vec<graph::Edge>,
    /// What the graph did not finish (R73).
    pub graph: graph::Graph,
    pub not_analyzed: Vec<NotAnalyzed>,
}

impl Model {
    /// Pretty JSON with a trailing newline. Fields come out in the order they
    /// are declared, and no map is used, so the text is the same on every run.
    pub fn to_json(&self) -> String {
        // The model holds strings, numbers and booleans only, so this cannot fail.
        let mut json = serde_json::to_string_pretty(self).expect("the model serializes as JSON");
        json.push('\n');
        json
    }
}

/// The config file in the rules commit (ADR 0007).
pub const CONFIG_PATH: &str = ".review-tool/config.toml";

mod builder;
pub(crate) mod changed;
pub(crate) mod classify;
pub(crate) mod clause_match;
pub(crate) mod clause_stage;
pub(crate) mod clauses;
pub(crate) mod content;
pub(crate) mod test_links;
pub(crate) mod test_links_imports;
// `module_components` and `import_reaches` state the rule of tier 2 on lists of
// components. The stage applies it to paths (`module_last`, `path_reach`),
// and a test holds the two to the same answer.
mod cohorts;
mod facts;
pub(crate) mod flags;
pub(crate) mod governs;
pub mod graph;
mod groups;
pub(crate) mod items;
pub(crate) mod kinds;
pub(crate) mod language;
// Consumed by `wording` (Task 56) and the clause stage (Task 57).
#[allow(dead_code)]
pub(crate) mod lexicon;
pub(crate) mod markdown;
mod moves;
mod not_analyzed;
pub(crate) mod rules;
pub(crate) mod sentences;
mod symbols;
#[allow(dead_code)]
pub(crate) mod test_links_rules;
pub(crate) mod unchanged;
pub(crate) mod uses;
mod version;
// Consumed by the clause stage (Task 57).
pub(crate) mod whitespace;
#[allow(dead_code)]
pub(crate) mod wording;

pub use builder::build_model;
#[cfg(test)]
pub(crate) use builder::build_model_with_lock_cap;
pub use classify::Flag;
pub(crate) use not_analyzed::{is_binary, is_lfs_pointer};
pub use version::analyzer_version;

#[cfg(test)]
mod tests {
    use super::*;

    fn file(status: &str, same_oid: bool, same_mode: bool) -> ModelFile {
        ModelFile {
            status: status.to_owned(),
            old_path: Some("a".to_owned()),
            new_path: Some("b".to_owned()),
            old_path_bytes_hex: Some("61".to_owned()),
            new_path_bytes_hex: Some("62".to_owned()),
            old_mode: Some("100644".to_owned()),
            new_mode: Some(if same_mode { "100644" } else { "100755" }.to_owned()),
            old_oid: Some("1".repeat(40)),
            new_oid: Some(if same_oid { "1" } else { "2" }.repeat(40)),
            similarity_percent: None,
            test_links: None,
        }
    }

    #[test]
    fn a_file_without_test_links_has_unchanged_json() {
        // The JSON of an entry before M1.5c: ten keys, and no `test_links`.
        let f = file("modified", true, true);
        assert!(f.test_links.is_none());
        assert_eq!(
            serde_json::to_string(&f).expect("json"),
            concat!(
                r#"{"status":"modified","old_path":"a","new_path":"b","#,
                r#""old_path_bytes_hex":"61","new_path_bytes_hex":"62","#,
                r#""old_mode":"100644","new_mode":"100644","#,
                r#""old_oid":"1111111111111111111111111111111111111111","#,
                r#""new_oid":"1111111111111111111111111111111111111111","#,
                r#""similarity_percent":null}"#
            )
        );
    }

    #[test]
    fn the_test_links_json_has_the_r83_fields() {
        let mut f = file("modified", true, true);
        f.test_links = Some(graph::TestLinks {
            checked: vec!["in_file".to_owned(), "name".to_owned()],
            incomplete: vec!["import_unsupported".to_owned()],
            links: 2,
        });
        let json = serde_json::to_string(&f).expect("json");
        // After `similarity_percent`, in the order checked, incomplete, links.
        // The old key name, `coverage`, is gone (R94): it read as line coverage.
        assert!(!json.contains(r#""coverage""#), "{json}");
        assert!(
            json.ends_with(
                r#""similarity_percent":null,"test_links":{"checked":["in_file","name"],"incomplete":["import_unsupported"],"links":2}}"#
            ),
            "{json}"
        );
        // A tier that ran with nothing to say: empty lists are kept.
        f.test_links = Some(graph::TestLinks {
            checked: vec!["import".to_owned(), "name".to_owned()],
            incomplete: Vec::new(),
            links: 0,
        });
        let json = serde_json::to_string(&f).expect("json");
        assert!(
            json.ends_with(
                r#""test_links":{"checked":["import","name"],"incomplete":[],"links":0}}"#
            ),
            "{json}"
        );
    }

    /// The closed sets of R83 are sorted and have no repeats, and the stage and
    /// the verifier read the same lists.
    #[test]
    fn the_test_links_sets_are_closed_and_sorted() {
        let sorted = |v: &[&str]| v.windows(2).all(|w| w[0] < w[1]);
        assert!(sorted(&graph::TEST_LINKS_CHECKED));
        assert!(sorted(&graph::TEST_LINKS_INCOMPLETE));
        assert_eq!(graph::TEST_LINKS_CHECKED, ["import", "in_file", "name"]);
        assert_eq!(
            graph::TEST_LINKS_INCOMPLETE,
            [
                "bad_object",
                "dir_entries",
                "import_unsupported",
                "imports_truncated",
                "read_bytes",
                "read_files",
                "test_ranges_truncated",
                "tests_truncated",
            ]
        );
    }

    #[test]
    fn only_an_exact_rename_without_lines_and_with_one_mode_is_renamed() {
        use ChangeKind::{Edit, Renamed};
        // (status, same oid, same mode, zero-line hunk) and the kind.
        let table = [
            ("renamed", true, true, true, Renamed),
            ("renamed", true, true, false, Edit),
            ("renamed", true, false, true, Edit),
            ("renamed", false, true, true, Edit),
            ("renamed", false, true, false, Edit),
            // A copy is never a rename, though its ids and modes are equal.
            ("copied", true, true, true, Edit),
            ("modified", true, true, true, Edit),
            ("added", true, true, true, Edit),
            ("type_change", true, true, true, Edit),
        ];
        for (status, oid, mode, zero, want) in table {
            let f = file(status, oid, mode);
            assert_eq!(
                change_kind_of(&f, zero),
                want,
                "{status} {oid} {mode} {zero}"
            );
        }
        // R52: the exact rename of a symlink is an edit, because a relative
        // target means something else after the move. A gitlink (160000) and a
        // file (100644, 100755) are renamed as before.
        for (mode, want) in [
            ("120000", Edit),
            ("160000", Renamed),
            ("100755", Renamed),
            ("100644", Renamed),
        ] {
            let mut f = file("renamed", true, true);
            f.old_mode = Some(mode.to_owned());
            f.new_mode = Some(mode.to_owned());
            assert_eq!(change_kind_of(&f, true), want, "mode {mode}");
        }
        // No ids at all (a deleted side) is not a rename of equal blobs.
        let mut f = file("renamed", true, true);
        f.old_oid = None;
        f.new_oid = None;
        assert_eq!(change_kind_of(&f, true), Edit);
    }
}
