//! The `review-tool` binary. All the work is in the library.

fn main() -> std::process::ExitCode {
    review_cli::run()
}
