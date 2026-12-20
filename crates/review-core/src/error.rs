//! The error type of `review-core`.

/// Why an operation failed. The CLI maps `Usage` and `Git` to exit code 2 and
/// `Conservation` to exit code 1.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The input cannot be used: a refused repository, a bad revision, no
    /// merge base.
    #[error("{0}")]
    Usage(String),
    /// Git data could not be opened or read.
    #[error("git: {0}")]
    Git(String),
    /// The model does not account for every change.
    #[error("conservation: {0}")]
    Conservation(String),
}
