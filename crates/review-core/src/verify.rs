//! The verifier for I1: everything shown adds up to the raw diff.

use std::path::Path;

use crate::{Error, Model, Options};

#[cfg(test)]
thread_local! {
    /// How many times `check_conservation` called `apply_hunks` on this thread.
    pub(crate) static APPLY_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// STUB: accepts every model.
pub fn check_conservation(_repo_path: &Path, _model: &Model, _opts: &Options) -> Result<(), Error> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build_model;
    use crate::model::ModelHunk;
    use review_testkit::RepoBuilder;

    fn big_file_repo() -> (RepoBuilder, String, String) {
        let mut repo = RepoBuilder::new();
        let text = |edit: Option<usize>| -> Vec<u8> {
            (0..3000)
                .map(|i| match edit {
                    Some(e) if e == i => format!("EDITED {i}\n"),
                    _ => format!("line {i}\n"),
                })
                .collect::<String>()
                .into_bytes()
        };
        repo.write("big.txt", &text(None));
        let base = repo.commit("base");
        repo.write("big.txt", &text(Some(1500)));
        let head = repo.commit("head");
        (repo, base, head)
    }

    fn calls() -> usize {
        APPLY_CALLS.with(std::cell::Cell::get)
    }

    #[test]
    fn a_valid_model_reconstructs_both_ways() {
        let (repo, base, head) = big_file_repo();
        let opts = Options::default();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        APPLY_CALLS.with(|c| c.set(0));
        check_conservation(repo.path(), &model, &opts).unwrap();
        // The seam is live: forward and inverse, once for the one text file.
        assert_eq!(calls(), 2);
    }

    #[test]
    fn tampered_hunks_never_reach_apply_hunks() {
        let (repo, base, head) = big_file_repo();
        let opts = Options::default();
        let model = build_model(repo.path(), &base, &head, None, &opts).unwrap();
        let original = model.hunks[0].clone();
        let tampered: Vec<(&str, Vec<ModelHunk>)> = vec![
            (
                "repeated",
                (0..1000)
                    .map(|i| ModelHunk {
                        id: format!("{i:064x}"),
                        ..original.clone()
                    })
                    .collect(),
            ),
            (
                "inflated",
                vec![ModelHunk {
                    new_len: 10_000_000,
                    ..original.clone()
                }],
            ),
            (
                "extreme",
                vec![ModelHunk {
                    old_start: usize::MAX,
                    old_len: usize::MAX,
                    new_start: usize::MAX,
                    new_len: usize::MAX,
                    ..original.clone()
                }],
            ),
        ];
        for (name, hunks) in tampered {
            let mut m = model.clone();
            m.hunks = hunks;
            APPLY_CALLS.with(|c| c.set(0));
            let result = check_conservation(repo.path(), &m, &opts);
            assert!(
                matches!(&result, Err(Error::Conservation(_))),
                "{name}: {result:?}"
            );
            assert_eq!(calls(), 0, "{name}: apply_hunks ran on tampered hunks");
        }
    }
}
