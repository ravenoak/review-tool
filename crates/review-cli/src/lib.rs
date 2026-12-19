//! The command line of review-tool: `model`, `raw` and `check`.

mod exit;

pub use exit::exit_code;

/// Runs the command line and returns the exit code.
pub fn run() -> std::process::ExitCode {
    // Skeleton: the commands arrive in the commits that follow.
    std::process::ExitCode::from(2)
}
