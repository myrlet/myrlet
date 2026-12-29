//! Local control-socket fixtures and Worker homes.
#![allow(unused_imports)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use protocol::{WorkerCredentials, WorkerId};
use serde_json::Value;

/// Run one command against a fixed home directory, so a Worker credential is available.
pub(crate) async fn run_with_home(
    args: &[&str],
    url: &str,
    admin_token: Option<&str>,
    home: &Path,
) -> (ExitCode, String, String) {
    let extras: Vec<(&str, &str)> = admin_token
        .map(|token| vec![("MYRLET_ADMIN_TOKEN", token)])
        .unwrap_or_default();
    run_with_home_env(args, url, home, &extras).await
}

fn home_env(url: &str, home: &Path, extras: &[(&str, &str)]) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("MYRLET_HUB_URL".to_string(), url.to_string());
    env.insert(
        "MYRLET_HOME".to_string(),
        home.to_string_lossy().into_owned(),
    );
    env.extend(
        extras
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string())),
    );
    env
}

/// Run one command against a fixed home and explicit extra environment variables.
pub(crate) async fn run_with_home_env(
    args: &[&str],
    url: &str,
    home: &Path,
    extras: &[(&str, &str)],
) -> (ExitCode, String, String) {
    run_with_env_map_stdin(args, &home_env(url, home, extras), None).await
}

/// Run one command against a fixed home with `stdin` supplied to the CLI.
pub(crate) async fn run_with_home_stdin(
    args: &[&str],
    url: &str,
    home: &Path,
    stdin: &str,
) -> (ExitCode, String, String) {
    run_with_env_map_stdin(args, &home_env(url, home, &[]), Some(stdin)).await
}

/// Run one command with an explicit environment map and no inherited process variables.
pub(crate) async fn run_with_env(
    args: &[&str],
    env: &[(&str, &str)],
) -> (ExitCode, String, String) {
    let env: HashMap<String, String> = env
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    run_with_env_map_stdin(args, &env, None).await
}

pub(crate) async fn run_with_env_map_stdin(
    args: &[&str],
    env: &HashMap<String, String>,
    stdin: Option<&str>,
) -> (ExitCode, String, String) {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = match stdin {
        Some(stdin) => {
            myrlet::run_with_io_with_stdin(
                &args,
                |k| env.get(k).cloned(),
                stdin,
                &mut stdout,
                &mut stderr,
            )
            .await
        }
        None => myrlet::run_with_io(&args, |k| env.get(k).cloned(), &mut stdout, &mut stderr).await,
    };
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

/// Serve exactly one control-socket request and answer with `reply`.
///
/// Returns the request line the CLI wrote, read without a Hub call, so a test can
/// assert the local wire shape the Worker decodes.
pub(crate) fn serve_one_local_request(
    home: &Path,
    reply: Value,
) -> (std::thread::JoinHandle<String>, std::path::PathBuf) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let path = home.join("worker/control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let request_path = path.clone();
    let handle = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut writer = stream;
        writer.write_all(format!("{reply}\n").as_bytes()).unwrap();
        line.trim().to_string()
    });
    (handle, request_path)
}

/// Serve exactly one Hub-local Root request over `hub/admin.sock` and answer with `reply`.
pub(crate) fn serve_one_local_admin_request(
    home: &Path,
    reply: Value,
) -> std::thread::JoinHandle<String> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let hub = home.join("hub");
    protocol::ensure_private_dir(&hub).unwrap();
    let listener = UnixListener::bind(hub.join("admin.sock")).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut line)
            .unwrap();
        stream.write_all(format!("{reply}\n").as_bytes()).unwrap();
        line.trim().to_string()
    })
}

/// Create a short private temp directory under `/tmp`.
///
/// A Unix socket path must stay under `SUN_LEN` (~104 bytes), so Worker homes are
/// deliberately short. `tempfile` creates directories with the default mode, so ask
/// for `0700` explicitly: the protocol rejects a permissive home rather than chmodding it.
pub(crate) fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    tempfile::Builder::new()
        .prefix("mrl-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .expect("short private temp home under /tmp")
}

/// Write a minimal paired Worker home under a short private temp path.
///
/// The returned `TempDir` removes the home when the test ends.
pub(crate) fn short_worker_home(credential: &str, hub: &str) -> tempfile::TempDir {
    let home = private_tempdir();
    let worker_dir = home.path().join("worker");
    protocol::ensure_private_dir(home.path()).unwrap();
    protocol::ensure_private_dir(&worker_dir).unwrap();
    save_credentials(&worker_dir.join("credentials.json"), credential, hub);
    home
}

/// Store a complete Worker credential through the protocol's private atomic writer.
pub(crate) fn save_credentials(path: &Path, credential: &str, hub: &str) {
    let credentials = WorkerCredentials {
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        credential: credential.into(),
    };
    let bytes = serde_json::to_vec(&protocol::WorkerBinding {
        hub_origin: protocol::canonical_origin(hub).unwrap(),
        credentials,
    })
    .unwrap();
    protocol::write_private_file_atomic(path, &bytes).unwrap();
}
