//! Shell completion script generation (`clap_complete`).

use std::io::Write;

use clap_complete::Shell;

use crate::args::CompletionShell;
use crate::CliError;

pub(super) fn execute<W: Write>(
    shell: CompletionShell,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if json {
        return Err(CliError::Usage(
            "completions writes a shell script to stdout and does not support --json".to_string(),
        ));
    }
    let shell = match shell {
        CompletionShell::Bash => Shell::Bash,
        CompletionShell::Zsh => Shell::Zsh,
        CompletionShell::Fish => Shell::Fish,
    };
    let mut command = crate::args::command();
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut command, "myrlet", &mut script);
    if let Err(error) = stdout.write_all(&script) {
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(CliError::Runtime(error.to_string()));
        }
    }
    Ok(())
}
