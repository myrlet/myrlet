//! Hidden terminal input for the operator-chosen Web login passphrase.
//!
//! The passphrase is read twice from the controlling terminal with echo disabled, exists
//! only in this process's memory, and is never accepted from an argument, a Hub request, a
//! log line, or an environment variable. A missing terminal, an interrupted read, or a
//! mismatch returns an error before any Hub-local command is sent, so credential state is
//! untouched.

use std::io::{self, IsTerminal, Write};

/// Read and confirm a new passphrase, with terminal echo disabled for both reads.
pub(super) fn read_confirmed_password() -> Result<String, String> {
    if !io::stdin().is_terminal() {
        return Err(
            "a passphrase can only be read from an interactive terminal; run this command \
             directly on the Hub host (no pipe or redirected stdin)"
                .to_string(),
        );
    }
    let _echo =
        EchoOff::new().map_err(|error| format!("could not disable terminal echo: {error}"))?;
    let first = read_hidden("New Web login passphrase: ")?;
    let second = read_hidden("Repeat the passphrase: ")?;
    confirm(&first, &second)
}

/// Accept only a non-empty, exactly repeated passphrase.
fn confirm(first: &str, second: &str) -> Result<String, String> {
    if first != second {
        return Err("the passphrases do not match; the credential was not changed".to_string());
    }
    if first.is_empty() {
        return Err("the passphrase cannot be empty; the credential was not changed".to_string());
    }
    Ok(first.to_string())
}

/// Prompt on stderr, read one line, and return it without its line ending.
fn read_hidden(prompt: &str) -> Result<String, String> {
    let mut stderr = io::stderr();
    stderr
        .write_all(prompt.as_bytes())
        .and_then(|()| stderr.flush())
        .map_err(|error| format!("could not write the prompt: {error}"))?;
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("could not read the passphrase: {error}"))?;
    // The passphrase is not echoed by the terminal, so finish the prompt line explicitly.
    let _ = writeln!(io::stderr());
    if read == 0 {
        return Err(
            "input ended before a passphrase was entered; the credential was not \
                    changed"
                .to_string(),
        );
    }
    if line.ends_with('\n') {
        line.pop();
        if line.ends_with('\r') {
            line.pop();
        }
    }
    Ok(line)
}

/// Restore the terminal's original local-mode flags when dropped.
struct EchoOff {
    fd: libc::c_int,
    original_lflag: libc::tcflag_t,
}

impl EchoOff {
    fn new() -> io::Result<Self> {
        let fd = libc::STDIN_FILENO;
        // SAFETY: `termios` is plain-old-data, so an all-zero value is a valid initial value
        // that `tcgetattr` overwrites.
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: `tcgetattr` writes one `termios` into `term`, which is valid and aligned,
        // and `fd` is the process's standard input.
        if unsafe { libc::tcgetattr(fd, &mut term) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let original_lflag = term.c_lflag;
        term.c_lflag &= !libc::ECHO;
        // SAFETY: `term` is a fully initialized `termios` for the terminal at `fd`, and
        // `TCSAFLUSH` is a valid optional-actions value.
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &term) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, original_lflag })
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        // SAFETY: `termios` is plain-old-data, so an all-zero value is a valid initial value
        // that `tcgetattr` overwrites.
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        // SAFETY: read the current attributes for `fd`; `term` is valid and aligned.
        if unsafe { libc::tcgetattr(self.fd, &mut term) } == 0 {
            term.c_lflag = self.original_lflag;
            // SAFETY: `term` came from `tcgetattr` for this same descriptor and carries the
            // original local-mode flags; restoring them changes no other terminal state.
            unsafe {
                libc::tcsetattr(self.fd, libc::TCSAFLUSH, &term);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::confirm;

    #[test]
    fn only_an_exactly_repeated_nonempty_passphrase_is_accepted() {
        assert_eq!(
            confirm("correct horse battery", "correct horse battery").unwrap(),
            "correct horse battery"
        );
        assert!(confirm("one passphrase", "another passphrase")
            .unwrap_err()
            .contains("do not match"));
        assert!(confirm("", "").unwrap_err().contains("cannot be empty"));
        // Spaces are significant and are not trimmed.
        assert!(confirm(" trailing space ", "trailing space").is_err());
    }
}
