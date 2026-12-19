//! Caps and thresholds for one analysis.

/// Limits that keep an analysis bounded, with their defaults. Task 6 adds
/// `Serialize`, because the analyzer version hashes the serialized options.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// Largest blob, in bytes, that gets a line diff.
    pub max_blob_bytes: u64,
    /// Most line hunks in one model.
    pub max_hunks: usize,
    /// Smallest similarity, 0.0 to 1.0, that makes a rename. Git's default is 0.5.
    pub rename_percentage: f32,
    /// Rename detection compares at most this many deleted files with this many
    /// added files. Past that it stops, and the model says so.
    pub rename_limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_blob_bytes: 1024 * 1024,
            max_hunks: 5_000,
            rename_percentage: 0.5,
            rename_limit: 1_000,
        }
    }
}
