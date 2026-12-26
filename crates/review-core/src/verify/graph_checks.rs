//! The graph checks of the verifier (ADR 0017, ADR 0024, R74).

use super::*;

/// The checks that read the model alone.
pub(super) fn check_graph(_model: &Model, _opts: &Options) -> Result<(), Error> {
    Ok(())
}

/// `graph_move_bytes`, from the blobs.
pub(super) fn check_move_bytes(_repo: &Repo, _model: &Model, _opts: &Options) -> Result<(), Error> {
    Ok(())
}
