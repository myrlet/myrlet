//! Standalone lightweight per-Task shim binary.

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match execution::shim::run_cli(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("myrlet-shim: {message}");
            ExitCode::FAILURE
        }
    }
}
