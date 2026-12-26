//! `governs` edges: the docs of the rules tree that govern a hunk (ADR 0024,
//! R72).

use super::ModelFile;
use super::ModelHunk;
use super::graph::{Edge, Node};
use crate::{Error, Repo, RuleSet};

/// Most docs that govern one hunk (R72).
pub(crate) const MAX_DOCS_PER_HUNK: usize = 8;
/// Most entries of one directory that the pass reads (R72).
pub(crate) const MAX_DIR_ENTRIES: usize = 65_536;

const _: () = assert!(MAX_DOCS_PER_HUNK > 0 && MAX_DIR_ENTRIES > 0);

/// What the pass found.
pub(crate) struct Governs {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// `graph.incomplete` codes: `dir_entries`, `docs_per_hunk`.
    pub incomplete: Vec<&'static str>,
}

/// STUB (M1.5a Task 26 RED): finds nothing.
pub(crate) fn governs(
    _repo: &Repo,
    _rules_commit: gix::ObjectId,
    _rules: &RuleSet,
    _paths: &[(Option<&[u8]>, Option<&[u8]>)],
    _files: &[ModelFile],
    _hunks: &[ModelHunk],
) -> Result<Governs, Error> {
    Ok(Governs {
        nodes: Vec::new(),
        edges: Vec::new(),
        incomplete: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use crate::repo::TREE_READS;
    use crate::{Options, build_model};
    use review_testkit::{Scenario, TreeEnt, tree_scenario};

    const RULES: TreeEnt = TreeEnt::File(b"rules\n");

    /// `d/d/.../f.txt` with 1,024 directories above it, changed at head, plus
    /// `g.txt` in the directory at depth 500. `docs` names the depths that hold
    /// an `AGENTS.md` (0 is the root).
    fn deep(docs: impl Iterator<Item = usize>) -> Scenario {
        let at = |depth: usize, name: &str| format!("{}{name}", "d/".repeat(depth)).into_bytes();
        let doc_paths: Vec<Vec<u8>> = docs.map(|d| at(d, "AGENTS.md")).collect();
        let (f, g) = (at(1024, "f.txt"), at(500, "g.txt"));
        let mut base: Vec<(&[u8], TreeEnt)> =
            doc_paths.iter().map(|p| (p.as_slice(), RULES)).collect();
        base.push((&f, TreeEnt::File(b"one\n")));
        base.push((&g, TreeEnt::File(b"one\n")));
        tree_scenario(
            &base,
            &[
                (&f, Some(TreeEnt::File(b"one\ntwo\n"))),
                (&g, Some(TreeEnt::File(b"one\ntwo\n"))),
            ],
        )
    }

    fn reads_of(s: &Scenario) -> (usize, crate::Model) {
        TREE_READS.with(|c| c.set(0));
        let m = build_model(s.repo.path(), &s.base, &s.head, None, &Options::default())
            .unwrap_or_else(|e| panic!("build_model: {e}"));
        (TREE_READS.with(|c| c.get()), m)
    }

    #[test]
    fn a_1024_deep_path_reads_each_directory_once() {
        // A doc at every level: the nearest eight govern each hunk.
        let s = deep(0..=1024);
        let (reads, m) = reads_of(&s);
        assert!(reads <= 1025, "{reads} tree reads");
        assert_eq!(reads, 1025, "every directory exists, and each is read once");
        assert_eq!(m.edges.len(), 16, "eight docs for each of the two hunks");
        assert_eq!(m.nodes.len(), 16, "the two hunks share no doc");
        assert_eq!(m.graph.incomplete, vec!["docs_per_hunk".to_owned()]);
    }

    #[test]
    fn a_1024_deep_path_with_only_a_root_doc_reads_each_directory_once() {
        let s = deep(std::iter::once(0));
        let (reads, m) = reads_of(&s);
        assert_eq!(reads, 1025);
        assert_eq!(m.edges.len(), 2);
        assert_eq!(m.nodes.len(), 1);
        assert!(m.graph.incomplete.is_empty());
    }

    #[test]
    fn a_directory_missing_from_the_rules_tree_is_not_read() {
        // The rules tree has the root only, and the diff adds a deep path.
        let at = |depth: usize| format!("{}f.txt", "d/".repeat(depth)).into_bytes();
        let f = at(40);
        let s = tree_scenario(
            &[(b"AGENTS.md", RULES)],
            &[(&f, Some(TreeEnt::File(b"one\n")))],
        );
        let (reads, m) = reads_of(&s);
        assert_eq!(reads, 1, "only the root exists at base");
        assert_eq!(m.edges.len(), 1, "the root doc governs the new file");
    }
}
