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

use myrlet_protocol::{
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
    let reply = match runtime.block_on(run_command(state.clone(), command.clone())) {
        Ok(reply) => reply,
        Err(message) => LocalAdminReply::refused(&command, message),
    };
    write_reply(&mut writer, &reply)
}

async fn run_command(
    state: HubState,
    command: LocalAdminCommand,
) -> Result<LocalAdminReply, String> {
    match state.store.run_local_admin(command, now_ms()).await {
        Ok((reply, events)) => {
            state.publish_events(events);
            Ok(reply)
        }
        Err(error) => Ok(LocalAdminReply::refused(
            &LocalAdminCommand::DeviceRequestsList,
            safe_message(&error),
        )),
    }
}

/// Map a store failure to the fixed safe text Local Root can show an operator.
fn safe_message(error: &myrlet_store::StoreError) -> String {
    match error {
        myrlet_store::StoreError::NotFound => "no such pending request or credential".into(),
        myrlet_store::StoreError::WebAdminTokenNotProvisioned => {
            "no Web login credential exists yet; create one first".into()
        }
        myrlet_store::StoreError::WebAdminCredentialExists => {
            "a Web login credential already exists; rotate it instead".into()
        }
        myrlet_store::StoreError::RateLimited => "rate limited; retry later".into(),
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
pub fn remove_socket(home: &myrlet_protocol::MyrletHome) {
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
    use myrlet_protocol::MyrletHome;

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
        myrlet_protocol::ensure_private_dir(&home.path().join("hub")).unwrap();
        let config = crate::config::HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        let state = crate::state::HubState::new(
            config,
            std::sync::Arc::new(myrlet_store::HubStore::open_in_memory().unwrap()),
            "hub_test".to_string(),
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
            match myrlet_protocol::send_local_admin(
                &socket,
                &myrlet_protocol::LocalAdminCommand::DeviceRequestsList,
            ) {
                Err(myrlet_protocol::LocalAdminChannelError::Connect { .. }) => {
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
}
