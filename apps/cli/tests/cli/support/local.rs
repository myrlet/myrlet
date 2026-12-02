//! Local control-socket fixtures and Worker homes.
#![allow(unused_imports)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use myrlet_protocol::{WorkerCredentials, WorkerId};
use serde_json::Value;

/// Run one command against a fixed home directory, so a Worker credential is available.
pub(crate) async fn run_with_home(
    args: &[&str],
    url: &str,
    admin_token: Option<&str>,
    home: &Path,
) -> (ExitCode, String, String) {
    let mut env = HashMap::new();
    env.insert("MYRLET_HUB_URL".to_string(), url.to_string());
    env.insert(
        "MYRLET_HOME".to_string(),
        home.to_string_lossy().into_owned(),
    );
    env.extend(admin_token.map(|t| ("MYRLET_ADMIN_TOKEN".to_string(), t.to_string())));
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code =
        myrlet_cli::run_with_io(&args, |k| env.get(k).cloned(), &mut stdout, &mut stderr).await;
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

/// Write a minimal paired Worker home under a short private temp path.
///
/// A Unix socket path must stay under `SUN_LEN` (~104 bytes), so this home is
/// deliberately short. The returned `TempDir` removes the home when the test ends.
pub(crate) fn short_worker_home(credential: &str) -> tempfile::TempDir {
    let home = tempfile::Builder::new()
        .prefix("mrl-")
        .tempdir_in("/tmp")
        .expect("short temp home under /tmp");
    let worker_dir = home.path().join("worker");
    myrlet_protocol::ensure_private_dir(home.path()).unwrap();
    myrlet_protocol::ensure_private_dir(&worker_dir).unwrap();
    save_credentials(&worker_dir.join("credentials.json"), credential);
    home
}

/// Store a complete Worker credential through the protocol's private atomic writer.
pub(crate) fn save_credentials(path: &Path, credential: &str) {
    let credentials = WorkerCredentials {
        hub_id: "hub_test".into(),
        worker_id: WorkerId::new("wkr_000000000000"),
        credential: credential.into(),
    };
    let bytes = serde_json::to_vec(&credentials).unwrap();
    myrlet_protocol::write_private_file_atomic(path, &bytes).unwrap();
}
