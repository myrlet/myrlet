//! Hub Local Root: the local-only Unix domain socket `$MYRLET_HOME/hub/admin.sock`.
//!
//! This is an operating-system capability, not a Myrlet credential. The socket is owned by
//! the Hub service identity, created `0600` only after `hub/hub.lock` is held, and every
//! connection's peer is verified through the platform's peer-credential mechanism. Only
//! the OS administrator identity (UID 0 on supported Unix-like hosts) is accepted; socket
//! mode is an additional filesystem boundary, not the authorization check. No mutation ever
//! bypasses the single writer, and no request is served over TCP or HTTP.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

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
    let handle = tokio::spawn(async move {
        if let Err(error) = serve_admin(listener, state).await {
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
    protocol::remove_stale_socket(path)?;
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok((path.to_path_buf(), listener))
}

/// Only one trusted peer may occupy the recovery socket at a time. Each I/O
/// phase gets an absolute deadline, including a client that trickles bytes.
async fn serve_admin(listener: UnixListener, state: HubState) -> std::io::Result<()> {
    let mut shutdown = state.shutdown_signal();
    while !*shutdown.borrow() {
        tokio::select! {
            _ = shutdown.changed()=>break,
            accepted=listener.accept()=>{
                let (stream,_)=match accepted {
                    Ok(peer)=>peer,
                    Err(error)=>{
                        tracing::warn!(%error,"local Root accept failed");
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        continue;
                    }
                };
                if !stream.peer_cred().is_ok_and(|peer|peer.uid()==0) {continue;}
                if let Err(error)=handle_connection(stream,&state).await {
                    tracing::warn!(%error,"hub-local admin request failed");
                }
            }
        }
    }
    Ok(())
}

const IO_BOUND: std::time::Duration = std::time::Duration::from_secs(3);

async fn handle_connection(mut stream: UnixStream, state: &HubState) -> std::io::Result<()> {
    let mut line = Vec::new();
    {
        // Drop the reader before writing so the buffered borrow of `stream` ends.
        let mut reader = BufReader::new(&mut stream).take(MAX_LOCAL_ADMIN_REPLY_BYTES as u64);
        tokio::time::timeout(IO_BOUND, reader.read_until(b'\n', &mut line)).await??;
    }
    let bytes = match std::str::from_utf8(&line)
        .ok()
        .filter(|line| line.ends_with('\n'))
        .and_then(|line| parse_local_admin_request(line).ok())
    {
        Some(command) => {
            let reply = run_command(state.clone(), command.clone()).await;
            reply_line(&reply, &command)?
        }
        None => reply_line(
            &LocalAdminReply::refused(
                &LocalAdminCommand::CredentialsList,
                "the local request could not be decoded",
            ),
            &LocalAdminCommand::CredentialsList,
        )?,
    };
    tokio::time::timeout(IO_BOUND, stream.write_all(&bytes)).await??;
    Ok(())
}

/// Encode one reply as a single line. A reply over the byte bound (for example a very long
/// credential list) becomes a short refusal instead of dropping the socket with no line,
/// which the CLI would report as an empty peer rejection.
fn reply_line(reply: &LocalAdminReply, command: &LocalAdminCommand) -> std::io::Result<Vec<u8>> {
    let encoded = match encode_local_admin_reply(reply) {
        Ok(bytes) => bytes,
        Err(error) => {
            tracing::warn!(
                operation = command.kind(),
                %error,
                "local Root reply could not be encoded within its bound"
            );
            encode_local_admin_reply(&LocalAdminReply::refused(
                command,
                "the local reply exceeded its size limit",
            ))
            .map_err(std::io::Error::other)?
        }
    };
    let mut bytes = encoded;
    bytes.push(b'\n');
    Ok(bytes)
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
        store::StoreError::NotFound => "no such credential".into(),
        store::StoreError::InvalidInput(message) => message.clone(),
        store::StoreError::WebAdminTokenNotProvisioned => {
            "no Web login credential exists yet; create one first".into()
        }
        store::StoreError::WebAdminCredentialExists => {
            "a Web login credential already exists; rotate it instead".into()
        }
        _ => "the operation could not be completed".into(),
    }
}

/// Remove the socket on clean shutdown; a failure is logged, never fatal.
pub fn remove_socket(home: &protocol::MyrletHome) {
    let path: PathBuf = home.hub_admin_socket();
    match protocol::remove_stale_socket(&path) {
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

    #[test]
    fn an_oversized_reply_is_a_short_refusal_instead_of_an_empty_close() {
        let command = LocalAdminCommand::CredentialsList;
        let reply = LocalAdminReply {
            message: "x".repeat(MAX_LOCAL_ADMIN_REPLY_BYTES + 1),
            ..LocalAdminReply::ok(&command, "")
        };
        let line = reply_line(&reply, &command).unwrap();
        assert!(line.ends_with(b"\n"));
        assert!(line.len() <= MAX_LOCAL_ADMIN_REPLY_BYTES + 1);
        let parsed: serde_json::Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
        assert_eq!(parsed["ok"], false);
        assert_eq!(parsed["operation"], "credentials_list");
        assert_eq!(
            parsed["message"], "the local reply exceeded its size limit",
            "the oversized body must not be copied into the refusal"
        );
    }

    #[tokio::test]
    async fn an_incomplete_request_releases_the_recovery_socket() {
        let home = tempfile::tempdir().unwrap();
        let config = crate::HubConfig::load(Some(home.path())).unwrap();
        let state = HubState::new(
            config,
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        let (mut peer, server) = UnixStream::pair().unwrap();
        peer.write_all(b"{").await.unwrap();
        let error = tokio::time::timeout(IO_BOUND * 2, handle_connection(server, &state))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(
            peer.read_u8().await.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }

    /// A Local Root socket rejects an unprivileged peer without reading a request.
    ///
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_non_root_peer_is_refused_before_any_request_is_read() {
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
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
        };
        let state = crate::state::HubState::new(
            config,
            std::sync::Arc::new(store::HubStore::open_in_memory().unwrap()),
        );
        let socket = home.path().join("hub/admin.sock");
        let handle = spawn_admin_socket(state.clone()).unwrap();
        let result = tokio::task::spawn_blocking(move || {
            protocol::send_local_admin(&socket, &LocalAdminCommand::CredentialsList)
        })
        .await
        .unwrap();
        assert!(result.is_err());
        state.begin_shutdown();
        handle.await.unwrap();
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
            archive_retention_days: None,
            webhooks: Vec::new(),
            mcp: Default::default(),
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
