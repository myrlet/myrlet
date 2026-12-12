//! Hub Local Root: the local-only Unix domain socket `$MYRLET_HOME/hub/admin.sock`.
//!
//! This is an operating-system capability, not a Myrlet credential. The socket is owned by
//! the Hub service identity, created `0600` only after `hub/hub.lock` is held, and every
//! connection's peer is verified through the platform's peer-credential mechanism. Only
//! the OS administrator identity (UID 0 on supported Unix-like hosts) is accepted; socket
//! mode is an additional filesystem boundary, not the authorization check. No mutation ever
//! bypasses the single writer, and no request is served over TCP or HTTP.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use protocol::{
    encode_local_admin_reply, parse_local_admin_request, LocalAdminCommand, LocalAdminReply,
    MAX_LOCAL_ADMIN_REPLY_BYTES,
};

use crate::state::{now_ms, HubState};

/// Start the Local Root accept loop, returning its task handle and the bound socket path.
///
/// The caller must already hold `hub/hub.lock`; a stale socket is unlinked only then.
pub fn spawn_admin_socket(state: HubState) -> Result<tokio::task::JoinHandle<()>, std::io::Error> {
    let (path, listener) = bind_admin_socket(&state.config.home.hub_admin_socket())?;
    tracing::info!(socket = %path.display(), "hub-local admin socket listening");
    let handle = tokio::task::spawn_blocking(move || {
        if let Err(error) = serve_admin(listener, state) {
            tracing::error!(%error, "hub-local admin socket stopped");
        }
    });
    Ok(handle)
}

/// Remove any stale socket, bind it, and restrict it to the service identity.
///
/// The caller must already hold `hub/hub.lock`; a non-socket entry at the path is refused
/// rather than replaced.
fn bind_admin_socket(path: &Path) -> Result<(PathBuf, UnixListener), std::io::Error> {
    remove_stale_socket(path)?;
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((path.to_path_buf(), listener))
}

/// Unlink a leftover socket after the instance lock is held; a non-socket entry is refused.
fn remove_stale_socket(path: &Path) -> Result<(), std::io::Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => std::fs::remove_file(path),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{path:?} exists and is not a socket; refusing to replace it"),
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Accept local Root connections until the Hub begins its shutdown drain.
///
/// A nonblocking listener lets the loop observe the drain and exit, so a local operator tool
/// can never keep the process alive past it. Each verified connection runs one request
/// through the single writer; an unauthorized peer is dropped without a reply.
fn serve_admin(listener: UnixListener, state: HubState) -> std::io::Result<()> {
    listener.set_nonblocking(true)?;
    loop {
        if state.is_shutting_down() {
            return Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                if !peer_is_root(&stream) {
                    // Deny without reading a request: an unauthorized peer learns nothing.
                    drop(stream);
                    continue;
                }
                if let Err(error) = handle_connection(stream, &state) {
                    tracing::warn!(%error, "hub-local admin request failed");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

/// Whether the connecting process runs as the OS administrator identity.
fn peer_is_root(stream: &std::os::unix::net::UnixStream) -> bool {
    match peer_uid(stream) {
        Some(uid) => uid == 0,
        None => false,
    }
}

/// The connecting peer's effective UID, via the platform's peer-credential mechanism.
fn peer_uid(stream: &std::os::unix::net::UnixStream) -> Option<u32> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;
        let mut credentials = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: getsockopt writes a `ucred` into `credentials` and reports its length in
        // `length`; both pointers are valid for the call and the fd belongs to `stream`.
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut credentials as *mut libc::ucred as *mut libc::c_void,
                &mut length,
            )
        };
        (result == 0).then_some(credentials.uid)
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        use std::os::fd::AsRawFd;
        let mut uid: libc::uid_t = 0;
        let mut gid: libc::gid_t = 0;
        // SAFETY: getpeereid writes the peer's uid and gid through the given pointers; both
        // are valid for the call and the fd belongs to `stream`.
        let result = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
        (result == 0).then_some(uid)
    }
}

/// Serve exactly one request line and one bounded reply line per verified connection.
fn handle_connection(
    stream: std::os::unix::net::UnixStream,
    state: &HubState,
) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    // Bound one request line so a hostile local writer cannot grow memory unbounded.
    (&mut reader)
        .take(MAX_LOCAL_ADMIN_REPLY_BYTES as u64)
        .read_until(b'\n', &mut line)?;
    let line = String::from_utf8_lossy(&line);
    let command = match parse_local_admin_request(&line) {
        Ok(command) => command,
        Err(_) => {
            let reply = LocalAdminReply::refused(
                &LocalAdminCommand::DeviceRequestsList,
                "the local request could not be decoded",
            );
            return write_reply(&mut writer, &reply);
        }
    };
    // One writer transaction per request: run it on the store's bridge.
    let runtime = tokio::runtime::Handle::current();
    let reply = runtime.block_on(run_command(state.clone(), command));
    write_reply(&mut writer, &reply)
}

/// Run one Local Root command, mapping any store failure to a refused reply that names the
/// operation and logs the cause for the Hub operator.
async fn run_command(state: HubState, command: LocalAdminCommand) -> LocalAdminReply {
    match state.store.run_local_admin(command.clone(), now_ms()).await {
        Ok((reply, events)) => {
            state.publish_events(events);
            reply
        }
        Err(error) => {
            // Log the stable operation label, never the command value: `WebPasswordCreate`
            // and `WebPasswordRotate` carry PBKDF2 verifier material, which must not reach a
            // log sink. The label is the same vocabulary `--json` already exposes.
            tracing::warn!(
                %error,
                operation = command.kind(),
                "local Root command failed"
            );
            LocalAdminReply::refused(&command, safe_message(&error))
        }
    }
}

/// Map a store failure to the fixed safe text Local Root can show an operator.
fn safe_message(error: &store::StoreError) -> String {
    match error {
        store::StoreError::NotFound => "no such pending request or credential".into(),
        store::StoreError::WebAdminTokenNotProvisioned => {
            "no Web login credential exists yet; create one first".into()
        }
        store::StoreError::WebAdminCredentialExists => {
            "a Web login credential already exists; rotate it instead".into()
        }
        store::StoreError::RateLimited => "rate limited; retry later".into(),
        _ => "the operation could not be completed".into(),
    }
}

fn write_reply(
    writer: &mut std::os::unix::net::UnixStream,
    reply: &LocalAdminReply,
) -> std::io::Result<()> {
    let bytes = encode_local_admin_reply(reply).map_err(std::io::Error::other)?;
    writer.write_all(&bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Remove the socket on clean shutdown; a failure is logged, never fatal.
pub fn remove_socket(home: &protocol::MyrletHome) {
    let path: PathBuf = home.hub_admin_socket();
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(%error, socket = %path.display(), "could not remove admin socket")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::MyrletHome;

    /// A Local Root socket rejects an unprivileged peer without reading a request.
    ///
    /// The suite runs as the invoking user, so this is the real refusal path; as root the
    /// peer would be accepted and the check is not meaningful. The accept loop runs on a
    /// dedicated thread, independent of any async runtime, so this test needs no runtime.
    #[test]
    fn a_non_root_peer_is_refused_before_any_request_is_read() {
        // SAFETY: geteuid takes no arguments and only reads the process credential.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        protocol::ensure_private_dir(&home.path().join("hub")).unwrap();
        let config = crate::config::HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        let state = crate::state::HubState::new(
            config,
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        let socket = home.path().join("hub/admin.sock");
        let (address, listener) = bind_admin_socket(&socket).unwrap();
        let serving = state.clone();
        // A plain OS thread, so this test never needs (or blocks) a Tokio worker.
        let handle = std::thread::spawn(move || {
            let _ = serve_admin(listener, serving);
        });
        let _ = address;

        // An unauthorized peer is dropped without a reply. Whether that surfaces as a
        // connect failure, a reset, or an empty read is platform- and timing-dependent, so
        // any channel error is a refusal; only a successful reply would mean the guard let
        // an unprivileged peer through.
        let mut accepted = None;
        for _ in 0..200 {
            match protocol::send_local_admin(
                &socket,
                &protocol::LocalAdminCommand::DeviceRequestsList,
            ) {
                Err(protocol::LocalAdminChannelError::Connect { .. }) => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => break,
                Ok(reply) => {
                    accepted = Some(reply);
                    break;
                }
            }
        }
        assert!(
            accepted.is_none(),
            "an unprivileged peer must be refused, not served: {accepted:?}"
        );
        state.begin_shutdown();
        handle.join().expect("the local socket thread exits");
    }

    /// A failed passphrase command is logged by its operation label, never by its `Debug`
    /// value: the derived PBKDF2 verifier must not reach any log sink.
    #[tokio::test]
    async fn a_failed_passphrase_command_logs_the_label_and_never_the_verifier() {
        use std::sync::{Arc, Mutex};

        /// A `tracing` writer that keeps everything a log sink would have written.
        #[derive(Clone, Default)]
        struct Capture(Arc<Mutex<Vec<u8>>>);

        struct Sink(Arc<Mutex<Vec<u8>>>);

        impl std::io::Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::WARN)
            .with_writer(move || Sink(Arc::clone(&writer.0)))
            .finish();
        // `with_default` scopes the subscriber to this test's task; no global install.
        let _guard = tracing::subscriber::set_default(subscriber);

        let home = tempfile::tempdir().unwrap();
        protocol::ensure_private_dir(&home.path().join("hub")).unwrap();
        let config = crate::config::HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        let state = crate::state::HubState::new(
            config,
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        let created_verifier = protocol::hash_password("first passphrase").unwrap();
        let (created, _) = state
            .store
            .run_local_admin(
                LocalAdminCommand::WebPasswordCreate {
                    verifier: created_verifier.clone(),
                },
                now_ms(),
            )
            .await
            .unwrap();
        assert!(created.ok);
        // A second create-only attempt now fails: a Web login credential already exists.
        // Rotating to the *same* encoded verifier is accepted, so a fresh one is used.
        let rejected_verifier = protocol::hash_password("second passphrase").unwrap();
        let failing = LocalAdminCommand::WebPasswordCreate {
            verifier: rejected_verifier.clone(),
        };
        let reply = run_command(state, failing).await;
        assert!(!reply.ok);
        assert_eq!(reply.operation, "web_password_create");

        let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        // The label of the rejected operation is what the log carries.
        assert!(
            logged.contains("web_password_create"),
            "the failure is logged with its operation label: {logged}"
        );
        // Neither the rejected command's verifier (the one the logging path actually saw)
        // nor the earlier accepted one may reach a log sink.
        assert!(
            !logged.contains(&rejected_verifier),
            "the log must not disclose the rejected command's verifier: {logged}"
        );
        assert!(
            !logged.contains(&created_verifier),
            "the log must not disclose any verifier material: {logged}"
        );
    }
}
