//! PTY regression: an interrupted passphrase prompt must restore terminal echo.
//!
//! The default SIGINT action terminates the process without running destructors, so the
//! hidden-input guard cannot rely on `Drop` alone. This test attaches the real CLI binary
//! to a pseudo-terminal, starts a passphrase prompt, sends SIGINT mid-read, and inspects
//! the terminal's `ECHO` flag afterwards.

#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::support::{private_tempdir, serve_one_local_admin_request};

/// One master/slave pseudo-terminal pair.
struct Pty {
    master: File,
    slave: File,
}

impl Pty {
    fn open() -> Self {
        // SAFETY: every descriptor and pointer below is checked before use.
        unsafe {
            let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(
                master >= 0,
                "posix_openpt: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(
                libc::grantpt(master),
                0,
                "grantpt: {}",
                std::io::Error::last_os_error()
            );
            assert_eq!(
                libc::unlockpt(master),
                0,
                "unlockpt: {}",
                std::io::Error::last_os_error()
            );
            let mut name = [0 as libc::c_char; 128];
            assert_eq!(
                libc::ptsname_r(master, name.as_mut_ptr(), name.len()),
                0,
                "ptsname_r: {}",
                std::io::Error::last_os_error()
            );
            let slave = libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
            assert!(
                slave >= 0,
                "open slave pty: {}",
                std::io::Error::last_os_error()
            );
            Self {
                master: File::from_raw_fd(master),
                slave: File::from_raw_fd(slave),
            }
        }
    }

    fn fd(&self) -> libc::c_int {
        self.master.as_raw_fd()
    }

    fn echo_enabled(&self) -> bool {
        // SAFETY: `term` is plain-old-data overwritten by `tcgetattr`.
        unsafe {
            let mut term: libc::termios = std::mem::zeroed();
            assert_eq!(
                libc::tcgetattr(self.fd(), &mut term),
                0,
                "tcgetattr: {}",
                std::io::Error::last_os_error()
            );
            term.c_lflag & libc::ECHO != 0
        }
    }

    /// Run the real CLI with this pty as its controlling terminal.
    fn spawn_cli(&self, home: &std::path::Path) -> Child {
        self.spawn_cli_args(home, &["create", "password", "--local"])
    }

    /// Run the real CLI with additional environment variables (test-only hooks).
    fn spawn_cli_with_env(&self, home: &std::path::Path, envs: &[(&str, &str)]) -> Child {
        self.spawn_cli_args_env(home, &["create", "password", "--local"], envs)
    }

    /// Run the real CLI with these arguments and this pty as its controlling terminal.
    fn spawn_cli_args(&self, home: &std::path::Path, args: &[&str]) -> Child {
        self.spawn_cli_args_env(home, args, &[])
    }

    fn spawn_cli_args_env(
        &self,
        home: &std::path::Path,
        args: &[&str],
        envs: &[(&str, &str)],
    ) -> Child {
        let stdin = self.slave.try_clone().unwrap();
        let stdout = self.slave.try_clone().unwrap();
        let stderr = self.slave.try_clone().unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_myrlet"));
        command
            .args(args)
            .env("MYRLET_HOME", home)
            .env("MYRLET_HUB_URL", "http://127.0.0.1:1")
            .stdin(Stdio::from(stdin))
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        for (key, value) in envs {
            command.env(key, value);
        }
        // SAFETY: `setsid` and `ioctl` are async-signal-safe and run after fork, before exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        command.spawn().expect("spawn myrlet")
    }

    /// Read until `needle` appears, failing after `timeout`.
    fn read_until(&mut self, needle: &str, timeout: Duration) -> String {
        let fd = self.fd();
        // SAFETY: `fd` is the master side of this pty.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        let mut seen = Vec::new();
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let mut buffer = [0u8; 256];
            match self.master.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    seen.extend_from_slice(&buffer[..read]);
                    if String::from_utf8_lossy(&seen).contains(needle) {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
        let text = String::from_utf8_lossy(&seen).into_owned();
        assert!(text.contains(needle), "prompt not seen; got {text:?}");
        // SAFETY: restore blocking mode for the writes below.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
        text
    }

    /// Drain the pty after the child exits, including any output buffered by the terminal.
    fn read_to_end(&mut self, timeout: Duration) -> String {
        let fd = self.fd();
        // SAFETY: `fd` is the master side of this pty.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        let mut seen = Vec::new();
        let deadline = Instant::now() + timeout;
        loop {
            let mut buffer = [0u8; 256];
            match self.master.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => seen.extend_from_slice(&buffer[..read]),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                // Linux reports EIO after the slave closes once buffered output is drained.
                Err(_) => break,
            }
        }
        // SAFETY: restore blocking mode for any later reads.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
        String::from_utf8_lossy(&seen).into_owned()
    }
}

/// Wait for the child to exit, killing it only if the signal handler never terminated it.
fn wait_for_exit(child: &mut Child, timeout: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().expect("wait for myrlet") {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the process did not terminate after SIGINT");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn sigint_during_a_hidden_read_restores_terminal_echo() {
    let home = tempfile::tempdir().expect("temporary MYRLET_HOME");
    let preflight = serve_one_local_admin_request(
        home.path(),
        serde_json::json!({
            "operation": "credentials_list",
            "ok": true,
            "message": "ok",
            "webCredentialExists": false,
        }),
    );
    let mut pty = Pty::open();
    assert!(pty.echo_enabled(), "a fresh pty echoes by default");

    let mut child = pty.spawn_cli(home.path());
    pty.read_until("New Web login passphrase:", Duration::from_secs(10));

    // Leave a partial passphrase unsubmitted, then interrupt the blocking read. Terminal
    // echo stays off for the read but must be restored by the signal handler.
    pty.master.write_all(b"partial-secret").expect("write");
    pty.master.flush().expect("flush");
    assert!(!pty.echo_enabled(), "echo is disabled while reading");

    // SAFETY: `child.id()` is this child's process ID.
    let sent = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    assert_eq!(sent, 0);

    let status = wait_for_exit(&mut child, Duration::from_secs(10));
    assert_eq!(
        status.signal(),
        Some(libc::SIGINT),
        "the default SIGINT action must still terminate the process"
    );
    assert!(
        pty.echo_enabled(),
        "SIGINT left the terminal with ECHO disabled"
    );
    let request: serde_json::Value = serde_json::from_str(&preflight.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "credentials_list");
}

/// An invalid create/rotate must fail from the preflight and never read a passphrase.
#[test]
fn invalid_password_operations_fail_before_prompting() {
    let cases = [
        (
            &["create", "password", "--local"][..],
            true,
            "myrlet rotate password --local",
        ),
        (
            &["rotate", "password", "--local"][..],
            false,
            "myrlet create password --local",
        ),
    ];
    for (args, web_credential_exists, expected_command) in cases {
        let home = private_tempdir();
        let server = serve_one_local_admin_request(
            home.path(),
            serde_json::json!({
                "operation": "credentials_list",
                "ok": true,
                "message": "ok",
                "webCredentialExists": web_credential_exists,
            }),
        );
        let mut pty = Pty::open();
        let mut child = pty.spawn_cli_args(home.path(), args);
        let status = wait_for_exit(&mut child, Duration::from_secs(10));
        let text = pty.read_to_end(Duration::from_secs(1));

        assert_eq!(status.code(), Some(1), "{args:?}: {text}");
        assert!(text.contains(expected_command), "{args:?}: {text}");
        assert!(
            !text.contains("New Web login passphrase:"),
            "{args:?} prompted for a passphrase: {text}"
        );
        assert!(
            !text.contains("Repeat the passphrase:"),
            "{args:?} prompted for a passphrase: {text}"
        );

        let request: serde_json::Value = serde_json::from_str(&server.join().unwrap()).unwrap();
        assert_eq!(request["operation"], "credentials_list", "{args:?}");
    }
}

/// A signal delivered while cleanup is starting must still leave echo restored.
///
/// The debug-only cleanup hook holds the start of `Drop` for long enough to deliver the
/// signal deterministically inside the cleanup transition rather than during the read.
#[test]
#[cfg(debug_assertions)]
fn sigint_during_cleanup_restores_terminal_echo() {
    let home = tempfile::tempdir().expect("temporary MYRLET_HOME");
    let preflight = serve_one_local_admin_request(
        home.path(),
        serde_json::json!({
            "operation": "credentials_list",
            "ok": true,
            "message": "ok",
            "webCredentialExists": false,
        }),
    );
    let mut pty = Pty::open();
    assert!(pty.echo_enabled(), "a fresh pty echoes by default");

    let mut child = pty.spawn_cli_with_env(
        home.path(),
        &[("MYRLET_TEST_PASSWORD_CLEANUP_PAUSE_MS", "1500")],
    );
    pty.read_until("New Web login passphrase:", Duration::from_secs(10));
    pty.master
        .write_all(b"correct horse battery\n")
        .expect("write");
    pty.master.flush().expect("flush");
    pty.read_until("Repeat the passphrase:", Duration::from_secs(10));
    pty.master
        .write_all(b"correct horse battery\n")
        .expect("write");
    pty.master.flush().expect("flush");

    // The cleanup hook is now holding `Drop` open with echo still disabled. Interrupt at
    // the start of the transition, then verify the handler restored the original flags.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !pty.echo_enabled(),
        "cleanup started before echo was restored"
    );

    // SAFETY: `child.id()` is this child's process ID.
    let sent = unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
    assert_eq!(sent, 0);

    let status = wait_for_exit(&mut child, Duration::from_secs(10));
    assert_eq!(
        status.signal(),
        Some(libc::SIGINT),
        "SIGINT during cleanup must still terminate the process"
    );
    assert!(
        pty.echo_enabled(),
        "SIGINT during cleanup left the terminal with ECHO disabled"
    );
    let request: serde_json::Value = serde_json::from_str(&preflight.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "credentials_list");
}
