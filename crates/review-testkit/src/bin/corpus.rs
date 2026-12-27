//! `corpus`: checks the owner's real changes, on the owner's machine (ADR 0029).
//! STUB.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let home = std::env::var_os("HOME");
    let code = review_testkit::corpus::main_with(
        &args,
        home,
        &review_testkit::corpus::check_change,
        &mut std::io::stdout().lock(),
    );
    ExitCode::from(code)
}
