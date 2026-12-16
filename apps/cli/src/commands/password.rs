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

/// Read one secret line from standard input. On a TTY, terminal echo is disabled and the prompt is written to stderr; a pipe/redirect is read once without any prompt.
pub(super) fn read_secret_line(prompt: &str) -> Result<String, String> {
    if io::stdin().is_terminal() {
        let _echo =
            EchoOff::new().map_err(|error| format!("could not disable terminal echo: {error}"))?;
        return read_hidden(prompt);
    }
    let mut line = String::new();
    let read = io::stdin()
        .read_line(&mut line)
        .map_err(|error| format!("could not read the secret: {error}"))?;
    if read == 0 {
        return Err("no credential was provided on standard input".to_string());
    }
    let trimmed = line.trim().to_string();
    if trimmed.is_empty() {
        return Err("no credential was provided on standard input".to_string());
    }
    Ok(trimmed)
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

/// Restore the terminal's original local-mode flags on drop or on SIGINT/SIGTERM.
///
/// The default SIGINT/SIGTERM action terminates the process without running destructors,
/// so a Ctrl+C during a passphrase prompt would leave the terminal with `ECHO` disabled.
/// While echo is off, a signal handler restores the saved local-mode flags and then
/// re-raises the signal with the default disposition so exit status is unchanged.
struct EchoOff {
    fd: libc::c_int,
    original_lflag: libc::tcflag_t,
    previous: [libc::sigaction; RESTORED_SIGNALS.len()],
}

/// Signals that would terminate the process while echo is disabled.
const RESTORED_SIGNALS: [libc::c_int; 2] = [libc::SIGINT, libc::SIGTERM];

/// Set while `ECHO` is disabled; the signal handler restores the terminal only then.
static ECHO_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Standard input descriptor whose local-mode flags were saved.
static ECHO_FD: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(libc::STDIN_FILENO);
/// The local-mode flags to restore.
static ORIGINAL_LFLAG: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Signal handler: restore echo, then terminate by the same signal with its default action.
extern "C" fn restore_echo_and_reraise(signal: libc::c_int) {
    if ECHO_DISABLED.swap(false, std::sync::atomic::Ordering::SeqCst) {
        restore_echo();
    }
    // SAFETY: only async-signal-safe libc calls run here. Resetting the disposition and
    // re-raising preserves the shell-visible "terminated by SIGINT/SIGTERM" status.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, std::ptr::null_mut());
        libc::raise(signal);
    }
}

/// Restore the saved local-mode flags without touching any other terminal state.
fn restore_echo() {
    let fd = ECHO_FD.load(std::sync::atomic::Ordering::SeqCst);
    let original_lflag = ORIGINAL_LFLAG.load(std::sync::atomic::Ordering::SeqCst) as libc::tcflag_t;
    restore_echo_flags(fd, original_lflag);
}

/// Restore `fd`'s local-mode flags to `original_lflag`.
fn restore_echo_flags(fd: libc::c_int, original_lflag: libc::tcflag_t) {
    // SAFETY: `term` is plain-old-data overwritten by `tcgetattr`; the saved descriptor
    // and flags came from the same terminal.
    unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut term) == 0 {
            term.c_lflag = original_lflag;
            libc::tcsetattr(fd, libc::TCSANOW, &term);
        }
    }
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
        ECHO_FD.store(fd, std::sync::atomic::Ordering::SeqCst);
        ORIGINAL_LFLAG.store(original_lflag as usize, std::sync::atomic::Ordering::SeqCst);

        let mut previous: [libc::sigaction; RESTORED_SIGNALS.len()] =
            // SAFETY: `sigaction` is plain-old-data; each slot is filled by the call below.
            unsafe { std::mem::zeroed() };
        for (installed, signal) in RESTORED_SIGNALS.into_iter().enumerate() {
            // SAFETY: `action` is fully initialized below and `previous[installed]` points
            // at one writable `sigaction`.
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = restore_echo_and_reraise as *const () as libc::sighandler_t;
            action.sa_flags = 0;
            // SAFETY: `action.sa_mask` is valid and `sigemptyset` initializes it.
            unsafe {
                libc::sigemptyset(&mut action.sa_mask);
            }
            // SAFETY: `signal` is one of the constants in `RESTORED_SIGNALS`.
            if unsafe { libc::sigaction(signal, &action, &mut previous[installed]) } != 0 {
                let error = io::Error::last_os_error();
                // Undo the handlers installed before the failure.
                for (index, installed_signal) in RESTORED_SIGNALS[..installed].iter().enumerate() {
                    // SAFETY: `previous[index]` was filled by a successful `sigaction`.
                    unsafe {
                        libc::sigaction(*installed_signal, &previous[index], std::ptr::null_mut());
                    }
                }
                return Err(error);
            }
        }

        // Mark echo as disabled before the terminal changes, so a signal in the tiny window
        // below still restores the original flags (a harmless no-op if echo is still on).
        ECHO_DISABLED.store(true, std::sync::atomic::Ordering::SeqCst);
        term.c_lflag &= !libc::ECHO;
        // SAFETY: `term` is a fully initialized `termios` for the terminal at `fd`, and
        // `TCSAFLUSH` is a valid optional-actions value.
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &term) } != 0 {
            let error = io::Error::last_os_error();
            ECHO_DISABLED.store(false, std::sync::atomic::Ordering::SeqCst);
            for (index, signal) in RESTORED_SIGNALS.iter().enumerate() {
                // SAFETY: `previous[index]` was filled by a successful `sigaction`.
                unsafe {
                    libc::sigaction(*signal, &previous[index], std::ptr::null_mut());
                }
            }
            return Err(error);
        }
        Ok(Self {
            fd,
            original_lflag,
            previous,
        })
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        // Test-only, debug builds: hold the cleanup window open so a PTY test can deliver
        // a signal exactly while cleanup is starting.
        #[cfg(debug_assertions)]
        if let Some(ms) = std::env::var("MYRLET_TEST_PASSWORD_CLEANUP_PAUSE_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
        // Restore echo *before* disarming the signal path. A SIGINT/SIGTERM in this window
        // then either sees the handler still armed and restores again (a harmless no-op),
        // or arrives after the terminal is already back to its original flags. Clearing the
        // flag first would let a racing signal skip restoration and exit with echo off.
        restore_echo_flags(self.fd, self.original_lflag);
        ECHO_DISABLED.store(false, std::sync::atomic::Ordering::SeqCst);
        for (index, signal) in RESTORED_SIGNALS.iter().enumerate() {
            // SAFETY: `previous[index]` was filled by a successful `sigaction` in `new`.
            unsafe {
                libc::sigaction(*signal, &self.previous[index], std::ptr::null_mut());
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
