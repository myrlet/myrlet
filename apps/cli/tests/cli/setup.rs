//! Worker-local setup commands: offline validation, pairing, and credential import.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use protocol::{ensure_private_dir, write_private_file_atomic, InstanceLock, MyrletHome};
use protocol::{load_worker_credentials, WorkerCredentials, WorkerId};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;

use crate::support::private_tempdir;

const CREDENTIAL: &str = "pair-bearer-secret";
const IMPORTED: &str = "imported-bearer-secret";

fn worker_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = private_tempdir();
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn config_file(home: &MyrletHome, text: &str) {
    write_private_file_atomic(&home.worker_config(), text.as_bytes()).expect("worker.yaml");
}

fn credentials(worker_id: &str, credential: &str) -> WorkerCredentials {
    WorkerCredentials {
        worker_id: WorkerId::new(worker_id).unwrap(),
        credential: credential.into(),
    }
}

fn run_cli(home: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    run_cli_env(home, args, stdin, &[])
}

fn run_cli_env(
    home: &Path,
    args: &[&str],
    stdin: Option<&str>,
    extra_env: &[(&str, &str)],
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_myrlet"));
    command
        .args(args)
        .env("MYRLET_HOME", home)
        .env_remove("MYRLET_HUB_URL")
        .env_remove("MYRLET_ADMIN_TOKEN")
        .env_remove("MYRLET_HUB_CA_FILE");
    for (key, value) in extra_env {
        command.env(key, value);
    }
    if stdin.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("run myrlet");
    if let Some(stdin) = stdin {
        child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes())
            .expect("write stdin");
    }
    child.wait_with_output().expect("wait for myrlet")
}

fn text(output: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn check_config_is_offline_read_only_and_never_locks() {
    let (directory, home) = worker_home();
    config_file(&home, "hub: http://127.0.0.1:4140\nslots: 0\n");
    let lock = InstanceLock::acquire(&home.worker_lock()).expect("hold worker lock");

    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains("Worker config OK"), "{stdout}");
    assert!(
        !home.worker_credentials().exists(),
        "validation read credentials"
    );

    let output = run_cli(directory.path(), &["--json", "check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    let receipt: Value = serde_json::from_str(&stdout).expect("check config json");
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["slots"], 0);

    config_file(
        &home,
        "hub: http://127.0.0.1:4140\nslots: 0\nunknownKey: true\n",
    );
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success(), "invalid YAML must fail");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("not valid YAML"), "{stderr}");
    drop(lock);
}

#[test]
fn check_config_preflights_each_executor_executable() {
    let (directory, home) = worker_home();
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).expect("bin dir");
    let agent = bin.join("dsh");
    std::fs::write(&agent, "#!/bin/sh\n").expect("agent");
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o700)).expect("exec mode");
    let plain = bin.join("plain");
    std::fs::write(&plain, "text").expect("plain");
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).expect("mode");
    let missing = bin.join("missing");

    let yaml = |path: &Path, name: &str| {
        format!(
            "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: acp\n    name: {name}\n    path: {}\n    args: [\"--profile\", \"acp\"]\n",
            path.display()
        )
    };

    config_file(&home, &yaml(&agent, "dsh"));
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains("Worker config OK"), "{stdout}");

    config_file(&home, &yaml(&missing, "dsh"));
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success());
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("does not exist"), "{stderr}");

    config_file(&home, &yaml(&plain, "dsh"));
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success());
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("not executable"), "{stderr}");

    config_file(&home, &yaml(&bin, "dsh"));
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success());
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("not a regular executable file"), "{stderr}");

    // Two named ACP instances are validated independently.
    let second = bin.join("opencode");
    std::fs::write(&second, "#!/bin/sh\n").expect("second agent");
    std::fs::set_permissions(&second, std::fs::Permissions::from_mode(0o700))
        .expect("second exec mode");
    let multi = format!(
        "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: acp\n    name: dsh\n    path: {}\n    args: [\"--profile\", \"acp\"]\n  - kind: acp\n    name: opencode\n    path: {}\n    args: [\"acp\"]\n",
        agent.display(),
        second.display()
    );
    config_file(&home, &multi);
    let output = run_cli(directory.path(), &["check", "config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains("Worker config OK"), "{stdout}");
}

#[test]
fn worker_credential_import_supports_file_and_stdin_without_leaking_secrets() {
    let (directory, home) = worker_home();
    let original = credentials("0000000000000000", "sentinel-bearer-secret");
    let original_bytes = serde_json::to_vec(&original).expect("serialize");
    write_private_file_atomic(&home.worker_credentials(), &original_bytes)
        .expect("seed credentials");

    let imported = credentials("0000000000000001", IMPORTED);
    let import_path = home.worker_dir().join("import.json");
    write_private_file_atomic(
        &import_path,
        &serde_json::to_vec(&imported).expect("serialize"),
    )
    .expect("import file");

    let lock = InstanceLock::acquire(&home.worker_lock()).expect("hold worker lock");
    let output = run_cli(
        directory.path(),
        &["import", "worker", "--file", import_path.to_str().unwrap()],
        None,
    );
    let (stdout, stderr) = text(&output);
    assert!(
        !output.status.success(),
        "a running Worker must refuse import"
    );
    assert!(stderr.contains("already held"), "{stderr}");
    assert!(!stdout.contains(IMPORTED) && !stderr.contains(IMPORTED));
    assert_eq!(
        std::fs::read(home.worker_credentials()).expect("unchanged credential"),
        original_bytes
    );

    let output = run_cli(
        directory.path(),
        &["pair", "--hub-url", "http://127.0.0.1:1"],
        Some("one-time-code\n"),
    );
    let (stdout, stderr) = text(&output);
    assert!(
        !output.status.success(),
        "a running Worker must refuse pairing"
    );
    assert!(stderr.contains("already held"), "{stderr}");
    assert!(!stdout.contains("one-time-code") && !stderr.contains("one-time-code"));
    drop(lock);

    let output = run_cli(
        directory.path(),
        &["import", "worker", "--file", import_path.to_str().unwrap()],
        None,
    );
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains(imported.worker_id.as_str()), "{stdout}");
    assert!(!stdout.contains(IMPORTED) && !stderr.contains(IMPORTED));
    assert_eq!(
        load_worker_credentials(&home.worker_credentials(), "http://127.0.0.1:4140")
            .expect("stored import"),
        imported
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.worker_credentials())
            .expect("credential metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    let stdin_credentials = credentials("0000000000000002", "stdin-bearer-secret");
    let stdin_json = serde_json::to_string(&stdin_credentials).expect("serialize");
    let output = run_cli(
        directory.path(),
        &["import", "worker", "--stdin"],
        Some(&stdin_json),
    );
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stdout.contains(stdin_credentials.worker_id.as_str()),
        "{stdout}"
    );
    assert!(!stdout.contains("stdin-bearer-secret") && !stderr.contains("stdin-bearer-secret"));
    assert_eq!(
        load_worker_credentials(&home.worker_credentials(), "http://127.0.0.1:4140")
            .expect("stored stdin import"),
        stdin_credentials
    );

    let before = std::fs::read(home.worker_credentials()).expect("read before malformed");
    let output = run_cli(
        directory.path(),
        &["import", "worker", "--stdin"],
        Some("{\"workerId\":\"0000000000000000\"}"),
    );
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success(), "malformed credential must fail");
    assert!(stderr.contains("invalid credential document"), "{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(
        std::fs::read(home.worker_credentials()).expect("read after malformed"),
        before
    );

    for args in [
        vec!["import", "worker"],
        vec!["import", "worker", "--file", "x", "--stdin"],
        vec!["import", "other", "--file", "x"],
    ] {
        let output = run_cli(directory.path(), &args, None);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn oversized_worker_stdin_is_rejected_before_parsing_or_pairing() {
    let (directory, home) = worker_home();
    let oversized = "x".repeat(protocol::MAX_REQUEST_BODY_BYTES + 1);

    let output = run_cli(
        directory.path(),
        &["--json", "import", "worker", "--stdin"],
        Some(&oversized),
    );
    assert_eq!(output.status.code(), Some(1));
    let (stdout, stderr) = text(&output);
    assert!(stdout.is_empty(), "{stdout}");
    let error: Value = serde_json::from_str(stderr.trim()).expect("structured error");
    let message = error["error"]["message"].as_str().expect("error message");
    assert!(
        message.contains("exceeds the 2097152-byte limit"),
        "{message}"
    );
    assert!(
        !message.to_ascii_lowercase().contains("utf-8")
            && !message.contains("invalid credential document"),
        "the byte cap must run before UTF-8 decoding or JSON parsing: {message}"
    );

    let output = run_cli(
        directory.path(),
        &[
            "--json",
            "pair",
            "--hub-url",
            "http://127.0.0.1:0",
            "--worker-id",
            "0000000000000000",
        ],
        Some(&oversized),
    );
    assert_eq!(output.status.code(), Some(1));
    let (stdout, stderr) = text(&output);
    assert!(stdout.is_empty(), "{stdout}");
    let error: Value = serde_json::from_str(stderr.trim()).expect("structured error");
    let message = error["error"]["message"].as_str().expect("error message");
    assert!(
        message.contains("exceeds the 2097152-byte limit"),
        "{message}"
    );
    assert!(
        !home.worker_credentials().exists(),
        "oversized stdin must fail before pairing writes credentials"
    );
}

async fn start_pair_hub() -> (
    String,
    oneshot::Receiver<Value>,
    tokio::task::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind Hub");
    let address = listener.local_addr().expect("Hub address");
    let (sender, receiver) = oneshot::channel();
    let state = Arc::new(Mutex::new(Some(sender)));
    let app = Router::new()
        .route("/v1/worker/pair", post(pair_handler))
        .with_state(state);
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve pair Hub");
    });
    (format!("http://{address}"), receiver, handle)
}

async fn pair_handler(
    State(sender): State<Arc<Mutex<Option<oneshot::Sender<Value>>>>>,
    Json(request): Json<Value>,
) -> Json<Value> {
    if let Some(sender) = sender.lock().expect("pair state").take() {
        let _ = sender.send(request);
    }
    Json(json!({
        "workerId": "0000000000000000",
        "credential": CREDENTIAL,
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_without_config_uses_hub_url_and_stdin_only() {
    let (directory, home) = worker_home();
    let (url, configured, server) = start_pair_hub().await;
    let output = run_cli(
        directory.path(),
        &["pair", "--hub-url", &url, "--worker-id", "0000000000000000"],
        Some("one-time-code\n"),
    );
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains("0000000000000000"), "{stdout}");
    assert!(!stdout.contains("one-time-code"), "{stdout}");
    assert!(!stdout.contains(CREDENTIAL) && !stderr.contains(CREDENTIAL));
    // The loopback plaintext Hub is the documented local setup and must not warn.
    assert!(!stderr.contains("plaintext"), "{stderr}");

    let request = tokio::time::timeout(Duration::from_secs(5), configured)
        .await
        .expect("pair request")
        .expect("pair body");
    assert_eq!(request["enrollmentCode"], "one-time-code");
    assert_eq!(request["workerId"], "0000000000000000");
    let stored =
        load_worker_credentials(&home.worker_credentials(), &url).expect("paired credential");
    assert_eq!(stored.credential, CREDENTIAL);
    server.abort();
}

#[test]
fn failed_pairing_does_not_disclose_the_hub_base_path() {
    let (directory, _home) = worker_home();
    let output = run_cli(
        directory.path(),
        &[
            "--json",
            "pair",
            "--hub-url",
            "http://127.0.0.1:0/private-prefix",
        ],
        Some("one-time-code\n"),
    );
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success());
    let error: Value = serde_json::from_str(stderr.trim()).unwrap();
    assert_eq!(error["error"]["code"], "RuntimeError");
    assert!(stderr.contains("pairing"));
    assert!(!stderr.contains("private-prefix"));
    assert!(stdout.is_empty());
}

/// A non-loopback plaintext HTTP Hub is warned about on `stderr` before the code is sent,
/// while `--json` stdout stays one valid result object and no secret is printed.
#[test]
fn pair_warns_before_sending_a_code_to_a_plaintext_non_loopback_hub() {
    let (directory, _home) = worker_home();
    // Nothing listens on port 1, so pairing fails after the warning was already written.
    let output = run_cli(
        directory.path(),
        &[
            "--json",
            "pair",
            "--hub-url",
            "http://192.0.2.10:4140",
            "--worker-id",
            "0000000000000000",
        ],
        Some("one-time-code\n"),
    );
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success(), "no Hub is listening");
    let warning = stderr
        .lines()
        .find(|line| line.contains("plaintext HTTP outside loopback"));
    assert!(
        warning.is_some(),
        "the plaintext warning must be visible: {stderr}"
    );
    // It precedes the structured error object that `--json` writes to stderr on failure.
    let warning_index = stderr.find("plaintext HTTP outside loopback").unwrap();
    let error_index = stderr.find("\"error\"").expect("a structured error");
    assert!(
        warning_index < error_index,
        "the warning comes before the failure: {stderr}"
    );
    assert!(
        serde_json::from_str::<Value>(&stdout).is_err() && stdout.trim().is_empty(),
        "stdout remains empty under --json: {stdout:?}"
    );
    // The structured error contract is preserved: one JSON object on the last line.
    let error: Value = serde_json::from_str(stderr.lines().last().unwrap())
        .expect("the trailing structured error is valid JSON");
    assert_eq!(error["error"]["code"], "RuntimeError");
    assert!(
        !stdout.contains("one-time-code")
            && !stderr.contains("one-time-code")
            && !stdout.contains(CREDENTIAL)
            && !stderr.contains(CREDENTIAL),
        "the code and credential are never printed"
    );
}

/// A non-loopback plaintext Hub warns in the human (non-JSON) path too.
#[test]
fn human_pair_warns_for_a_plaintext_non_loopback_hub() {
    let (directory, _home) = worker_home();
    let output = run_cli(
        directory.path(),
        &["pair", "--hub-url", "http://192.0.2.10:4140"],
        Some("one-time-code\n"),
    );
    let (_stdout, stderr) = text(&output);
    assert!(!output.status.success(), "no Hub is listening");
    assert!(
        stderr.contains("plaintext HTTP outside loopback"),
        "the warning must be visible: {stderr}"
    );
    assert!(!stderr.contains("one-time-code"), "{stderr}");
}

/// An HTTPS Hub never warns, even when it is not loopback.
#[test]
fn an_https_hub_is_never_warned_about_plaintext() {
    let (directory, _home) = worker_home();
    // Nothing listens on port 1, so the request fails after transport setup.
    let output = run_cli(
        directory.path(),
        &["pair", "--hub-url", "https://192.0.2.10:4140"],
        Some("one-time-code\n"),
    );
    let (_stdout, stderr) = text(&output);
    assert!(!output.status.success(), "no Hub is listening");
    assert!(
        !stderr.contains("plaintext"),
        "an HTTPS Hub must never warn: {stderr}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_with_existing_config_uses_its_hub_and_private_ca() {
    let (directory, home) = worker_home();
    let cert = directory.path().join("cert.pem");
    let key = directory.path().join("key.pem");
    let generated = Command::new("openssl")
        .current_dir(directory.path())
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            "key.pem",
            "-out",
            "cert.pem",
            "-days",
            "1",
            "-subj",
            "/CN=127.0.0.1",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-addext",
            "basicConstraints=critical,CA:FALSE",
        ])
        .output()
        .expect("openssl");
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("TLS versions")
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_file(&cert).expect("certificate")],
        PrivateKeyDer::from_pem_file(&key).expect("private key"),
    )
    .expect("TLS server config");
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("TLS listener");
    let address = listener.local_addr().expect("TLS address");
    let (sender, receiver) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("TLS connection");
        let mut tls = acceptor.accept(tcp).await.expect("TLS accept");
        let request = read_request(&mut tls).await;
        let body = request
            .split_once("\r\n\r\n")
            .map(|(_, body)| body)
            .unwrap_or_default();
        let body: Value = serde_json::from_str(body).expect("pair request JSON");
        sender.send(body).expect("report request");
        let response = "{\"workerId\":\"0000000000000000\",\"credential\":\"pair-bearer-secret\"}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        );
        tls.write_all(response.as_bytes())
            .await
            .expect("write response");
        tls.shutdown().await.expect("close TLS");
    });

    config_file(
        &home,
        &format!(
            "hub: https://{address}\nhubCaFile: {}\nslots: 0\n",
            cert.display()
        ),
    );
    let output = run_cli(directory.path(), &["pair"], Some("private-ca-code\n"));
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(!stdout.contains("private-ca-code"), "{stdout}");
    assert!(!stdout.contains(CREDENTIAL) && !stderr.contains(CREDENTIAL));
    let request = tokio::time::timeout(Duration::from_secs(5), receiver)
        .await
        .expect("pair request")
        .expect("pair body");
    assert_eq!(request["enrollmentCode"], "private-ca-code");
    assert!(request["workerId"].is_null(), "{request}");
    server.await.expect("TLS pair server");
}

async fn read_request(
    stream: &mut tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
) -> String {
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.expect("read request");
        if read == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..read]);
        if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request[..end]);
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            if request.len() >= end + 4 + length {
                break;
            }
        }
    }
    String::from_utf8(request).expect("UTF-8 request")
}

fn file_mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777
}

#[test]
fn show_worker_config_prints_validated_yaml_and_json_without_credentials() {
    let (directory, home) = worker_home();
    config_file(
        &home,
        "hub: http://127.0.0.1:4140\nhubCaFile: /etc/myrlet/ca.pem\nshutdownTimeoutMs: 12345\nslots: 1\ncapabilities: [docker]\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"true\"]\n    models: [shell]\n",
    );

    let output = run_cli(directory.path(), &["show", "worker-config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stdout.contains("hub: http://127.0.0.1:4140"), "{stdout}");
    assert!(stdout.contains("hubCaFile: /etc/myrlet/ca.pem"), "{stdout}");
    assert!(stdout.contains("shutdownTimeoutMs: 12345"), "{stdout}");
    assert!(stdout.contains("slots: 1"), "{stdout}");
    assert!(stdout.contains("kind: process"), "{stdout}");
    assert!(stdout.contains("args:"), "{stdout}");
    assert!(!stdout.contains("null"), "{stdout}");
    assert!(!home.worker_credentials().exists());

    let output = run_cli(directory.path(), &["--json", "show", "worker-config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    let config: Value = serde_json::from_str(&stdout).expect("show worker-config json");
    assert_eq!(config["hub"], "http://127.0.0.1:4140");
    assert_eq!(config["hubCaFile"], "/etc/myrlet/ca.pem");
    assert_eq!(config["shutdownTimeoutMs"], 12345);
    assert_eq!(config["slots"], 1);
    assert_eq!(config["capabilities"], json!(["docker"]));
    assert_eq!(config["executors"][0]["kind"], "process");
    assert_eq!(config["executors"][0]["path"], "/bin/sh");
    assert_eq!(config["executors"][0]["args"], json!(["-c", "true"]));
    assert_eq!(config["executors"][0]["models"], json!(["shell"]));

    config_file(
        &home,
        "hub: http://127.0.0.1:4140\nslots: 0\nunknownKey: true\n",
    );
    let output = run_cli(directory.path(), &["show", "worker-config"], None);
    let (stdout, stderr) = text(&output);
    assert!(!output.status.success(), "invalid worker.yaml must fail");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("not valid YAML"), "{stderr}");
}

#[test]
fn update_worker_config_edits_inventory_atomically_and_preserves_connection_fields() {
    let (directory, home) = worker_home();
    config_file(
        &home,
        "hub: https://hub.example.test\nhubCaFile: /etc/myrlet/ca.pem\nshutdownTimeoutMs: 12000\nslots: 0\ncapabilities: [docker]\nexecutors: []\n",
    );
    let bin = directory.path().join("bin");
    std::fs::create_dir(&bin).expect("bin dir");
    let acp = bin.join("acp");
    std::fs::write(&acp, "#!/bin/sh\n").expect("fake acp");
    std::fs::set_permissions(&acp, std::fs::Permissions::from_mode(0o700)).expect("acp exec");
    let path_with_bin = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let output = run_cli_env(
        directory.path(),
        &[
            "--json",
            "update",
            "worker-config",
            "--slots",
            "2",
            "--add-capability",
            "gpu",
            "--remove-capability",
            "docker",
            "--add-executor",
            "process",
            "--add-executor",
            "acp:dsh",
            "--set-executor-models",
            "process= shell-a , shell-b ",
            "--set-executor-models",
            "dsh=deepseek-chat",
        ],
        None,
        &[("PATH", &path_with_bin)],
    );
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    let receipt: Value = serde_json::from_str(&stdout).expect("update receipt");
    assert_eq!(receipt["ok"], true);
    assert_eq!(receipt["slots"], 2);
    assert_eq!(receipt["capabilities"], json!(["gpu"]));
    assert_eq!(receipt["hub"], "https://hub.example.test");
    assert_eq!(file_mode(&home.worker_config()), 0o600);
    let entries: Vec<_> = std::fs::read_dir(home.worker_dir())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("worker.yaml")]);

    let output = run_cli(directory.path(), &["--json", "show", "worker-config"], None);
    let (stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    let config: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(config["hub"], "https://hub.example.test");
    assert_eq!(config["hubCaFile"], "/etc/myrlet/ca.pem");
    assert_eq!(config["shutdownTimeoutMs"], 12000);
    assert_eq!(config["slots"], 2);
    assert_eq!(config["capabilities"], json!(["gpu"]));
    assert_eq!(config["executors"][0]["kind"], "process");
    assert_eq!(
        config["executors"][0]["models"],
        json!(["shell-a", "shell-b"])
    );
    assert_eq!(config["executors"][1]["kind"], "acp");
    assert_eq!(config["executors"][1]["name"], "dsh");
    assert_eq!(config["executors"][1]["models"], json!(["deepseek-chat"]));

    // Full capability replacement and Executor removal through an ACP alias.
    let output = run_cli_env(
        directory.path(),
        &[
            "update",
            "worker-config",
            "--capability",
            "docker",
            "--capability",
            "homelab-net",
            "--remove-executor",
            "dsh",
        ],
        None,
        &[("PATH", &path_with_bin)],
    );
    let (_stdout, stderr) = text(&output);
    assert!(output.status.success(), "{stderr}");
    let config = execution::WorkerConfig::load(&home.worker_config()).unwrap();
    assert_eq!(config.capabilities, ["docker", "homelab-net"]);
    assert_eq!(config.executors.len(), 1);
    assert_eq!(config.executors[0].kind.as_str(), "process");
    assert_eq!(config.hub, "https://hub.example.test");
    assert_eq!(config.hub_ca_file, Some("/etc/myrlet/ca.pem".into()));
    assert_eq!(config.shutdown_timeout_ms, Some(12000));
}

#[test]
fn update_worker_config_rejects_invalid_input_and_keeps_the_original_file() {
    let (directory, home) = worker_home();
    config_file(
        &home,
        "hub: http://127.0.0.1:4140\nslots: 1\ncapabilities: [docker]\nexecutors:\n  - kind: process\n    path: /bin/sh\n    models: [shell]\n",
    );
    let before = std::fs::read(home.worker_config()).expect("original bytes");

    let missing = run_cli(
        directory.path(),
        &["update", "worker-config", "--set-executor-models", "--json"],
        None,
    );
    assert!(!missing.status.success());
    assert!(text(&missing).1.contains("a value is required"));

    for args in [
        vec!["update", "worker-config"],
        vec!["update", "worker-config", "--slots", "300"],
        vec!["update", "worker-config", "--add-capability", "Bad_Name"],
        vec![
            "update",
            "worker-config",
            "--capability",
            "docker",
            "--add-capability",
            "gpu",
        ],
        vec![
            "update",
            "worker-config",
            "--set-executor-models",
            "claude=x",
        ],
        vec![
            "update",
            "worker-config",
            "--set-executor-models",
            "process",
        ],
        vec!["update", "worker-config", "--add-executor", "process"],
        vec!["update", "worker-config", "--remove-executor", "claude"],
        vec!["update", "worker-config", "--remove-capability", "missing"],
        vec![
            "update",
            "worker-config",
            "--set-executor-models",
            "process=shell,shell",
        ],
        vec![
            "update",
            "worker-config",
            "--slots",
            "2",
            "--add-capability",
            "gpu",
            "--remove-capability",
            "docker",
            "--remove-executor",
            "process",
        ],
    ] {
        let output = run_cli(directory.path(), &args, None);
        let (stdout, stderr) = text(&output);
        assert!(!output.status.success(), "{args:?} must fail: {stdout}");
        assert!(stdout.is_empty(), "{args:?}: {stdout}");
        assert_eq!(
            std::fs::read(home.worker_config()).expect("unchanged bytes"),
            before,
            "{args:?} changed worker.yaml despite failure: {stderr}"
        );
        assert_eq!(file_mode(&home.worker_config()), 0o600, "{args:?}");
    }
    assert!(!home.worker_credentials().exists());
}

#[test]
fn update_worker_config_uses_the_same_executable_preflight_as_check_config() {
    let (directory, home) = worker_home();
    config_file(
        &home,
        "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: process\n    path: /definitely/missing/executable\n",
    );
    let before = std::fs::read(home.worker_config()).expect("original bytes");
    let output = run_cli(directory.path(), &["check", "config"], None);
    assert!(!output.status.success(), "check config must fail");
    let (_stdout, stderr) = text(&output);
    assert!(stderr.contains("does not exist"), "{stderr}");

    let output = run_cli(
        directory.path(),
        &["update", "worker-config", "--slots", "2"],
        None,
    );
    let (stdout, stderr) = text(&output);
    assert!(
        !output.status.success(),
        "update must run the same preflight"
    );
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains("does not exist"), "{stderr}");
    assert_eq!(
        std::fs::read(home.worker_config()).expect("unchanged bytes"),
        before
    );
}
