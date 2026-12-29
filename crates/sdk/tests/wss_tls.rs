//! End-to-end proof of the mandatory verified-WSS path against a real in-process
//! TLS + WebSocket Hub stub whose certificate is generated with `openssl`: an
//! unknown chain fails closed, `hubCaFile` is honoured, and both a
//! hostname mismatch and an unusable CA bundle still fail closed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::{FutureExt, SinkExt, StreamExt};
use protocol::{
    TaskId, WorkerBinding, WorkerCredentials, WorkerHelloPayload, WorkerId, WorkerInventory,
    WorkerWireEnvelope, WorkerWireKind,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use worker_sdk::credentials;
use worker_sdk::reporting::ReportError;
use worker_sdk::session::HandshakeError;
use worker_sdk::setup::{HubEndpoint, SetupError};
use worker_sdk::tls::{build_http_client, build_tls_config, TlsError};
use worker_sdk::wss::{self, WssError};

const CREDENTIAL: &str = "tls-test-cred";
const CONNECT_PATH: &str = "/v1/worker/connect";
const TIMEOUT: Duration = Duration::from_secs(60);

struct Pki {
    cert: PathBuf,
    key: PathBuf,
}

#[tokio::test]
async fn wss_rejects_untrusted_cert_and_succeeds_with_custom_ca_bundle() {
    tokio::time::timeout(TIMEOUT, verify_wss_tls())
        .await
        .expect("the WSS TLS test timed out");
}

async fn verify_wss_tls() {
    let dir = tempfile::tempdir().expect("create the temporary PKI directory");
    let trusted = issue_cert(dir.path(), "trusted", "DNS:localhost,IP:127.0.0.1");
    let (hub_url, mut observed, _hub) = spawn_hub("127.0.0.1:0", &trusted).await;

    // The default Mozilla-roots client must reject the unknown chain.
    let default_tls = build_tls_config(None).expect("default TLS config");
    match wss::connect(&hub_url, CREDENTIAL, &default_tls).await {
        Err(WssError::Connect { .. }) => {}
        Err(error) => panic!("expected certificate verification to fail, got {error}"),
        Ok(_) => panic!("the untrusted test certificate must be rejected"),
    }

    // The same certificate is trusted once supplied as a CA bundle.
    let custom_tls =
        build_tls_config(Some(trusted.cert.as_path())).expect("trust the test certificate");
    let socket = wss::connect(&hub_url, CREDENTIAL, &custom_tls)
        .await
        .expect("a CA added through hubCaFile must be trusted");
    let limit = Some(protocol::MAX_WS_FRAME_BYTES);
    assert_eq!(socket.get_config().max_message_size, limit);
    assert_eq!(socket.get_config().max_frame_size, limit);
    let (mut sink, mut source) = socket.split();
    let hello = hello_envelope(WorkerId::new("0000000000000001").unwrap());
    wss::send(&mut sink, &hello)
        .await
        .expect("send worker.hello over the verified channel");
    let reply = wss::next(&mut source).await.expect("read the Hub reply");
    let reply = reply.expect("the Hub replies before closing");
    assert_eq!(reply.kind, WorkerWireKind::HubWelcome);
    assert_eq!(
        serde_json::from_value::<protocol::HubWelcomePayload>(reply.payload)
            .unwrap()
            .connection_id,
        "conn_tls_test"
    );
    assert_eq!(reply.worker_id, hello.worker_id);
    assert_eq!(
        observed.recv().await.expect("the Hub saw the upgrade"),
        WorkerWireKind::WorkerHello
    );

    // A bundle-trusted certificate issued for another name still fails.
    let wrong = issue_cert(dir.path(), "mismatched", "DNS:hub.invalid");
    let wrong_tls =
        build_tls_config(Some(wrong.cert.as_path())).expect("trust the mismatched certificate");
    let (wrong_url, _observed, _wrong_hub) = spawn_hub("127.0.0.1:0", &wrong).await;
    match wss::connect(&wrong_url, CREDENTIAL, &wrong_tls).await {
        Err(WssError::Connect { .. }) => {}
        Err(error) => panic!("expected an IP/hostname mismatch, got {error}"),
        Ok(_) => panic!("127.0.0.1 must not match a DNS-only certificate"),
    }

    // An unusable CA bundle fails closed before any network activity.
    let empty = dir.path().join("empty-ca.pem");
    std::fs::write(&empty, b"").expect("write the empty CA bundle");
    match build_tls_config(Some(empty.as_path())) {
        Err(TlsError::CaBundle { .. }) => {}
        Err(error) => panic!("expected an unusable CA bundle, got {error}"),
        Ok(_) => panic!("an empty CA bundle must not be trusted"),
    }
}

/// An IPv6 Hub URL is an IP literal; it must connect to that address and verify the
/// certificate against the same IP rather than feeding the bracketed host to DNS or rustls.
#[tokio::test]
async fn wss_connects_to_an_ipv6_loopback_literal() {
    tokio::time::timeout(TIMEOUT, verify_ipv6_wss())
        .await
        .expect("the IPv6 WSS test timed out");
}

async fn verify_ipv6_wss() {
    if TcpListener::bind("[::1]:0").await.is_err() {
        eprintln!("IPv6 loopback is unavailable; skipping the IPv6 WSS test");
        return;
    }
    let dir = tempfile::tempdir().expect("create the temporary PKI directory");
    let pki = issue_cert(dir.path(), "ipv6", "IP:::1");
    let (hub_url, mut observed, _hub) = spawn_hub("[::1]:0", &pki).await;
    let tls = build_tls_config(Some(pki.cert.as_path())).expect("trust the IPv6 certificate");
    let socket = wss::connect(&hub_url, CREDENTIAL, &tls)
        .await
        .expect("an IPv6 literal Hub must accept the verified connection");
    let (mut sink, mut source) = socket.split();
    let hello = hello_envelope(WorkerId::new("0000000000000002").unwrap());
    wss::send(&mut sink, &hello)
        .await
        .expect("send worker.hello over IPv6");
    let reply = wss::next(&mut source).await.expect("read the Hub reply");
    let reply = reply.expect("the Hub replies before closing");
    assert_eq!(reply.kind, WorkerWireKind::HubWelcome);
    assert_eq!(
        observed.recv().await.expect("the Hub saw the upgrade"),
        WorkerWireKind::WorkerHello
    );
}

fn hello_payload() -> WorkerHelloPayload {
    WorkerHelloPayload {
        inventory: WorkerInventory {
            slots: 1,
            capabilities: Vec::new(),
            executors: Vec::new(),
            os_family: None,
        },
        retained_task_ids: Vec::new(),
    }
}

fn binding_for(hub_url: &str, credentials: WorkerCredentials) -> WorkerBinding {
    WorkerBinding {
        hub_origin: protocol::canonical_origin(hub_url).expect("Hub origin"),
        credentials,
    }
}

#[tokio::test]
async fn origin_mismatch_rejects_before_connecting_to_the_target_hub() {
    tokio::time::timeout(TIMEOUT, async {
        let hub_b = TcpListener::bind("127.0.0.1:0").await.expect("bind Hub B");
        let hub_b_url = format!("http://{}", hub_b.local_addr().expect("Hub B address"));
        let binding = WorkerBinding {
            hub_origin: "https://hub-a.example".to_owned(),
            credentials: WorkerCredentials {
                worker_id: WorkerId::new("0000000000000004").unwrap(),
                credential: CREDENTIAL.to_owned(),
            },
        };

        assert!(matches!(
            HubEndpoint::new(&hub_b_url, binding, None),
            Err(SetupError::Origin)
        ));
        assert!(
            hub_b.accept().now_or_never().is_none(),
            "a mismatched origin must be rejected before contacting Hub B"
        );
    })
    .await
    .expect("the origin mismatch test timed out");
}

fn hello_envelope(worker_id: WorkerId) -> WorkerWireEnvelope<Value> {
    WorkerWireEnvelope {
        kind: WorkerWireKind::WorkerHello,
        message_id: "msg_worker_hello".to_owned(),
        worker_id,
        slot_id: None,
        sent_at_ms: 0,
        reply_to: None,
        payload: json!({}),
    }
}

/// The leaf is self-signed and marked `CA:FALSE`: rustls-webpki rejects a CA
/// certificate used as the end entity, while a self-signed leaf trusted directly
/// as the root is exactly what an operator CA bundle contains.
fn issue_cert(root: &Path, name: &str, san: &str) -> Pki {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).expect("create the certificate directory");
    let san = format!("subjectAltName={san}");
    openssl(
        &dir,
        &[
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
            "/CN=localhost",
            "-addext",
            san.as_str(),
            "-addext",
            "basicConstraints=critical,CA:FALSE",
        ],
    );
    Pki {
        cert: dir.join("cert.pem"),
        key: dir.join("key.pem"),
    }
}

fn openssl(dir: &Path, args: &[&str]) {
    let output = Command::new("openssl")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("openssl must be installed to run this test");
    assert!(
        output.status.success(),
        "openssl {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn server_config(cert: &Path, key: &Path) -> rustls::ServerConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let certificates = CertificateDer::pem_file_iter(cert)
        .expect("read the server certificate")
        .collect::<Result<Vec<_>, _>>()
        .expect("parse the server certificate");
    let key = PrivateKeyDer::from_pem_file(key).expect("read the server key");
    rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS 1.2/1.3 protocol versions")
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .expect("install the server certificate")
}

async fn spawn_hub(
    bind: &str,
    pki: &Pki,
) -> (String, UnboundedReceiver<WorkerWireKind>, JoinHandle<()>) {
    let acceptor = TlsAcceptor::from(Arc::new(server_config(&pki.cert, &pki.key)));
    let listener = TcpListener::bind(bind)
        .await
        .expect("bind the loopback listener");
    let addr = listener.local_addr().expect("read the loopback address");
    let (observed, receiver) = mpsc::unbounded_channel();
    let hub = tokio::spawn(async move {
        loop {
            let Ok((tcp, _peer)) = listener.accept().await else {
                continue;
            };
            let acceptor = acceptor.clone();
            let observed = observed.clone();
            tokio::spawn(async move {
                // A client that rejects our chain aborts the handshake here; the
                // listener keeps accepting so later cases can still connect.
                let Ok(tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(tls, Authorize).await
                else {
                    return;
                };
                serve(&mut socket, observed).await;
            });
        }
    });
    (format!("https://{addr}"), receiver, hub)
}

struct Authorize;

impl Callback for Authorize {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        let expected = format!("Bearer {CREDENTIAL}");
        let bearer = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok());
        if request.uri().path() == CONNECT_PATH && bearer == Some(expected.as_str()) {
            return Ok(response);
        }
        let mut denied = ErrorResponse::new(Some("wrong worker credential".into()));
        *denied.status_mut() = StatusCode::UNAUTHORIZED;
        Err(denied)
    }
}

async fn serve<S>(socket: &mut WebSocketStream<S>, observed: UnboundedSender<WorkerWireKind>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Some(Ok(Message::Text(text))) = socket.next().await else {
        return;
    };
    let Ok(request) = serde_json::from_str::<WorkerWireEnvelope<Value>>(&text) else {
        return;
    };
    let _ = observed.send(request.kind);
    if request.kind != WorkerWireKind::WorkerHello {
        return;
    }
    let reply = WorkerWireEnvelope {
        kind: WorkerWireKind::HubWelcome,
        message_id: "msg_hub_welcome".to_owned(),
        worker_id: request.worker_id.clone(),
        slot_id: None,
        sent_at_ms: 0,
        reply_to: Some(request.message_id),
        payload: json!({
            "workerId": request.worker_id,
            "connectionId": "conn_tls_test",
            "heartbeatIntervalMs": 5_000,
            "leaseTtlMs": 15_000,
        }),
    };
    let Ok(text) = serde_json::to_string(&reply) else {
        return;
    };
    if socket.send(Message::Text(text)).await.is_ok() {
        let _ = socket.close(None).await;
    }
}

/// The Hub HTTP client must share the WSS CA policy and must not follow redirects. A custom
/// `hubCaFile` is trusted for an HTTPS read, and a `302` is returned to the caller instead of
/// being followed to an unconfigured origin.
#[tokio::test]
async fn http_client_shares_the_wss_ca_and_refuses_redirects() {
    tokio::time::timeout(TIMEOUT, async {
        let dir = tempfile::tempdir().expect("create the temporary PKI directory");
        let pki = issue_cert(dir.path(), "http", "DNS:localhost,IP:127.0.0.1");
        let https_url = spawn_https(&pki).await;

        let client = build_http_client(Some(pki.cert.as_path()))
            .expect("the Hub HTTP client trusts the shared CA bundle");
        let response = client
            .get(format!("{https_url}/v1/ping"))
            .send()
            .await
            .expect("an HTTPS request with the hubCaFile certificate succeeds");
        assert_eq!(response.status(), 200);
        assert_eq!(
            response.text().await.expect("response body"),
            "ok",
            "the shared CA is used for Hub HTTP"
        );

        let redirect_url = spawn_redirect().await;
        let client = build_http_client(None).expect("default HTTP client");
        let response = client
            .get(format!("{redirect_url}/v1/redirect"))
            .send()
            .await
            .expect("a redirect is returned rather than followed into a failed connection");
        assert_eq!(
            response.status(),
            reqwest::StatusCode::FOUND,
            "the Worker never follows a Hub redirect"
        );
    })
    .await
    .expect("the HTTP policy test timed out");
}

/// Read one request and answer `200 ok` over verified TLS.
async fn spawn_https(pki: &Pki) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let acceptor = TlsAcceptor::from(Arc::new(server_config(&pki.cert, &pki.key)));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the HTTPS listener");
    let address = listener.local_addr().expect("HTTPS address");
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _peer)) = listener.accept().await else {
                continue;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut buffer = [0_u8; 1024];
                let _ = tls.read(&mut buffer).await;
                let _ = tls
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    )
                    .await;
                let _ = tls.shutdown().await;
            });
        }
    });
    format!("https://{address}")
}

/// Answer one plain-HTTP request with `302 Found` pointing at an unusable origin.
async fn spawn_redirect() -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the redirect listener");
    let address = listener.local_addr().expect("redirect address");
    tokio::spawn(async move {
        let Ok((mut stream, _peer)) = listener.accept().await else {
            return;
        };
        let mut buffer = [0_u8; 1024];
        let _ = stream.read(&mut buffer).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        let _ = stream.shutdown().await;
    });
    format!("http://{address}")
}

/// The safe public constructor validates the origin, binds credentials, and reuses the
/// verified TLS/no-redirect/no-proxy policy for both HTTP and WSS.
#[tokio::test]
async fn safe_endpoint_binds_origin_and_enforces_transport_policy() {
    tokio::time::timeout(TIMEOUT, async {
        let dir = tempfile::tempdir().expect("create the temporary PKI directory");
        let pki = issue_cert(dir.path(), "endpoint", "DNS:localhost,IP:127.0.0.1");
        let (hub_url, mut observed, _hub) = spawn_hub("127.0.0.1:0", &pki).await;
        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000003").unwrap(),
            credential: CREDENTIAL.to_owned(),
        };

        // The default roots reject the private test chain through the safe constructor.
        let untrusted = HubEndpoint::new(
            &hub_url,
            binding_for(&hub_url, credentials.clone()),
            None,
        )
        .expect("endpoint construction itself does not trust the chain");
        match untrusted
            .connect_and_register(hello_payload())
            .await
        {
            Err(HandshakeError::Transport(WssError::Connect { .. })) => {}
            Err(error) => panic!("expected certificate verification to fail, got {error}"),
            Ok(_) => panic!("the untrusted test certificate must be rejected"),
        }

        // The same endpoint trusts the supplied CA and registers over verified WSS.
        let trusted = HubEndpoint::new(
            &hub_url,
            binding_for(&hub_url, credentials.clone()),
            Some(pki.cert.as_path()),
        )
        .expect("build the CA-trusting endpoint");
        let registered = trusted
            .connect_and_register(hello_payload())
            .await
            .expect("the custom CA must be trusted");
        assert_eq!(registered.welcome.connection_id, "conn_tls_test");
        assert_eq!(
            observed.recv().await.expect("the Hub saw the upgrade"),
            WorkerWireKind::WorkerHello
        );

        // A stored credential bound to another origin is refused before any transport.
        let binding_dir = dir.path().join("worker");
        protocol::ensure_private_dir(&binding_dir).expect("create private binding directory");
        let binding_path = binding_dir.join("credentials.json");
        credentials::save_credentials(&binding_path, &credentials, "https://other.example")
            .expect("write the mismatched binding");
        let mismatch = HubEndpoint::from_credentials_file(
            &hub_url,
            &binding_path,
            Some(pki.cert.as_path()),
        );
        assert!(
            matches!(
                mismatch,
                Err(SetupError::Credentials(credentials::CredentialsError::Load(
                    protocol::CredentialsError::Origin
                )))
            ),
            "a credential bound to another origin must fail closed"
        );

        // A redirect is returned to the caller, never followed to an unconfigured origin.
        let redirect_url = spawn_redirect().await;
        let redirect = HubEndpoint::new(
            &redirect_url,
            binding_for(&redirect_url, credentials.clone()),
            None,
        )
        .expect("redirect target is a valid origin");
        let error = redirect
            .reporter()
            .get_task(&TaskId::new("BXEGG8W34WTZTRM8").unwrap())
            .await
            .expect_err("a 302 is not a successful Task read");
        assert!(
            matches!(error, ReportError::Response { status: 302, .. }),
            "the 302 must be surfaced, not followed: {error:?}"
        );

        // No environment proxy is consulted even when one is configured.
        let proxy = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the proxy listener");
        let proxy_addr = proxy.local_addr().expect("proxy address");
        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_hits_task = Arc::clone(&proxy_hits);
        let proxy_task = tokio::spawn(async move {
            while let Ok((mut stream, _peer)) = proxy.accept().await {
                proxy_hits_task.fetch_add(1, Ordering::SeqCst);
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buffer = [0_u8; 512];
                let _ = stream.read(&mut buffer).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        let closed = TcpListener::bind("127.0.0.1:0").await.expect("bind a temporary port");
        let closed_addr = closed.local_addr().expect("closed address");
        drop(closed);
        let proxy_value = format!("http://{proxy_addr}");
        let keys = ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"];
        let bypass = ["NO_PROXY", "no_proxy"];
        let saved: Vec<_> = keys
            .iter()
            .chain(bypass.iter())
            .map(|key| (*key, std::env::var_os(key)))
            .collect();
        for key in keys {
            std::env::set_var(key, &proxy_value);
        }
        for key in bypass {
            std::env::remove_var(key);
        }
        let direct_url = format!("http://{closed_addr}");
        let direct = HubEndpoint::new(
            &direct_url,
            binding_for(&direct_url, credentials),
            None,
        )
        .expect("closed loopback port is a valid origin");
        let error = direct
            .reporter()
            .get_task(&TaskId::new("BXEGG8W34WTZTRM8").unwrap())
            .await
            .expect_err("the closed direct target must fail");
        for (key, value) in saved {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
        proxy_task.abort();
        assert!(
            matches!(error, ReportError::Transport(_)),
            "the client must connect directly, not via the proxy: {error:?}"
        );
        assert_eq!(
            proxy_hits.load(Ordering::SeqCst),
            0,
            "the environment proxy must never receive the credential"
        );
    })
    .await
    .expect("the safe endpoint test timed out");
}
