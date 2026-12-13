//! Actual CLI HTTPS with a private trust root, without disabling verification.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

use crate::support::{short_worker_home, task_list};

#[tokio::test]
async fn cli_https_requires_the_correct_private_ca_and_hostname() {
    tokio::time::timeout(Duration::from_secs(60), verify_cli_https())
        .await
        .expect("CLI HTTPS test timed out");
}

async fn verify_cli_https() {
    let dir = tempfile::tempdir().unwrap();
    let ca = dir.path().join("cert.pem");
    let key = dir.path().join("key.pem");
    let generated = Command::new("openssl")
        .current_dir(dir.path())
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
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from_pem_file(&ca).unwrap()],
        PrivateKeyDer::from_pem_file(&key).unwrap(),
    )
    .unwrap();
    let acceptor = TlsAcceptor::from(std::sync::Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            let Ok(mut tls) = acceptor.accept(tcp).await else {
                continue;
            };
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 8192 {
                let Ok(n) = tls.read(&mut chunk).await else {
                    break;
                };
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
            }
            let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
            let authorized = request.starts_with("get /v1/tasks")
                && request
                    .lines()
                    .any(|line| line == "authorization: bearer worker-bearer");
            let (status, body) = if authorized {
                ("200 OK", task_list().to_string())
            } else {
                ("401 Unauthorized", "{}".to_owned())
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = tls.write_all(response.as_bytes()).await;
            let _ = tls.shutdown().await;
        }
    });
    let url = format!("https://{addr}");
    let home = short_worker_home("worker-bearer", &url);
    let rejected = run_cli(&url, home.path(), None).await;
    assert!(!rejected.status.success(), "unknown root must fail");
    let accepted = run_cli(&url, home.path(), Some(&ca)).await;
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    assert!(String::from_utf8_lossy(&accepted.stdout).contains("Verify the build"));

    let wrong_name = format!("https://localhost:{}", addr.port());
    let rejected = run_cli(&wrong_name, home.path(), Some(&ca)).await;
    assert!(!rejected.status.success(), "hostname mismatch must fail");
    let empty = dir.path().join("empty.pem");
    std::fs::write(&empty, b"").unwrap();
    let rejected = run_cli(&url, home.path(), Some(&empty)).await;
    assert!(!rejected.status.success(), "empty CA must fail");
    server.abort();
}

async fn run_cli(url: &str, home: &Path, ca: Option<&Path>) -> std::process::Output {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_myrlet"));
    command
        .args(["--json", "list", "tasks"])
        .env("MYRLET_HOME", home)
        .env("MYRLET_HUB_URL", url)
        .env_remove("MYRLET_ADMIN_TOKEN")
        .env_remove("MYRLET_HUB_CA_FILE")
        .env("NO_PROXY", "localhost,127.0.0.1")
        .kill_on_drop(true);
    if let Some(ca) = ca {
        command.env("MYRLET_HUB_CA_FILE", ca);
    }
    command.output().await.expect("run CLI")
}
