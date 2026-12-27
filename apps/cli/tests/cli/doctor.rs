//! `myrlet doctor` read-only diagnostics: auth, Hub probe, clock, config, and permissions.

use std::os::unix::fs::PermissionsExt;

use axum::http::{header, HeaderMap, HeaderValue};
use protocol::{
    ensure_private_dir, save_admin_credentials, write_private_file_atomic, AdminCredentials,
    MyrletHome,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::support::*;

#[derive(Clone, Copy)]
enum StatsReply {
    Ok,
    Forbidden,
    ForbiddenMissingTier,
    ForbiddenUnexpectedTier,
    Unauthorized,
}

#[derive(Clone)]
enum OAuthMetadataReply {
    Disabled,
    Status(u16),
    Raw { status: u16, body: String },
    Healthy,
    UnreachableIssuer,
}

#[derive(Clone)]
enum DiscoveryReply {
    Healthy,
    Status(u16),
    Raw { status: u16, body: String },
    MissingJwksUri,
    MissingTrailingSlash,
    InvalidJwksUri,
}

#[derive(Clone)]
struct StubConfig {
    health_status: u16,
    date: Option<String>,
    stats_reply: StatsReply,
    oauth: OAuthMetadataReply,
    discovery: DiscoveryReply,
}

impl StubConfig {
    fn healthy(date: Option<String>, stats_reply: StatsReply) -> Self {
        Self {
            health_status: 200,
            date,
            stats_reply,
            oauth: OAuthMetadataReply::Disabled,
            discovery: DiscoveryReply::Healthy,
        }
    }

    fn with_oauth(mut self, oauth: OAuthMetadataReply) -> Self {
        self.oauth = oauth;
        self
    }

    fn with_discovery(mut self, discovery: DiscoveryReply) -> Self {
        self.discovery = discovery;
        self
    }
}

#[derive(Clone, Debug)]
struct SeenRequest {
    path: String,
    authorization: Option<String>,
}

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<SeenRequest>>>);

impl Seen {
    fn record(&self, path: &str, headers: &HeaderMap) {
        self.0.lock().unwrap().push(SeenRequest {
            path: path.to_string(),
            authorization: headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string),
        });
    }

    fn requests(&self) -> Vec<SeenRequest> {
        self.0.lock().unwrap().clone()
    }

    fn stats_authorizations(&self) -> Vec<Option<String>> {
        self.requests()
            .into_iter()
            .filter(|request| request.path == "/v1/stats")
            .map(|request| request.authorization)
            .collect()
    }
}

#[derive(Clone)]
struct Stub {
    config: StubConfig,
    seen: Seen,
    base_url: String,
    unreachable_issuer: String,
}

async fn start_stub(config: StubConfig) -> (String, Seen) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let base_url = format!("http://{address}");
    let stub = Stub {
        config,
        seen: Seen::default(),
        base_url: base_url.clone(),
        unreachable_issuer: "http://127.0.0.1:1".to_string(),
    };
    let app = Router::new()
        .route("/v1/health", get(health))
        .route("/v1/stats", get(stats))
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource),
        )
        .route("/idp/.well-known/openid-configuration", get(oidc_discovery))
        .with_state(stub.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base_url, stub.seen)
}

/// A bare HTTP server that answers `/v1/health` without a `Date` header, which axum's
/// response layer would otherwise add automatically.
async fn start_bare_health() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0u8; 1024];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let head = std::str::from_utf8(&request[..read]).unwrap_or("");
            let path = head
                .lines()
                .next()
                .and_then(|line| line.split_whitespace().nth(1))
                .unwrap_or("");
            let response = if path == "/v1/health" {
                let body = r#"{"status":"ok"}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    .to_string()
            };
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    format!("http://{address}")
}

async fn health(State(stub): State<Stub>, headers: HeaderMap) -> Response {
    stub.seen.record("/v1/health", &headers);
    let mut response = if stub.config.health_status == 200 {
        Json(json!({ "status": "ok" })).into_response()
    } else {
        (
            StatusCode::from_u16(stub.config.health_status).unwrap(),
            Json(json!({ "error": "Unavailable", "message": "not serving" })),
        )
            .into_response()
    };
    if let Some(date) = &stub.config.date {
        response
            .headers_mut()
            .insert(header::DATE, HeaderValue::from_str(date).unwrap());
    }
    response
}

async fn stats(State(stub): State<Stub>, headers: HeaderMap) -> Response {
    stub.seen.record("/v1/stats", &headers);
    match stub.config.stats_reply {
        StatsReply::Ok => Json(stats_value()).into_response(),
        StatsReply::Forbidden => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Forbidden",
                "message": "owner tier required",
                "requiredTier": "owner",
                "currentTier": "worker"
            })),
        )
            .into_response(),
        StatsReply::ForbiddenMissingTier => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Forbidden",
                "message": "owner tier required",
                "requiredTier": "owner"
            })),
        )
            .into_response(),
        StatsReply::ForbiddenUnexpectedTier => (
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Forbidden",
                "message": "owner tier required",
                "requiredTier": "owner",
                "currentTier": "unknown"
            })),
        )
            .into_response(),
        StatsReply::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "Unauthorized", "message": "unknown credential" })),
        )
            .into_response(),
    }
}

fn raw_json_response(status: u16, body: &str) -> Response {
    let mut response = body.to_string().into_response();
    *response.status_mut() = StatusCode::from_u16(status).unwrap();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

async fn protected_resource(State(stub): State<Stub>, headers: HeaderMap) -> Response {
    stub.seen
        .record("/.well-known/oauth-protected-resource", &headers);
    match &stub.config.oauth {
        OAuthMetadataReply::Disabled => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "NotFound", "message": "not found" })),
        )
            .into_response(),
        OAuthMetadataReply::Status(status) => (
            StatusCode::from_u16(*status).unwrap(),
            Json(json!({ "error": "Unavailable", "message": "metadata unavailable" })),
        )
            .into_response(),
        OAuthMetadataReply::Raw { status, body } => raw_json_response(*status, body),
        OAuthMetadataReply::Healthy => Json(json!({
            "resource": stub.base_url,
            "authorization_servers": [format!("{}/idp/", stub.base_url)],
            "bearer_methods_supported": ["header"],
        }))
        .into_response(),
        OAuthMetadataReply::UnreachableIssuer => Json(json!({
            "authorization_servers": [stub.unreachable_issuer],
        }))
        .into_response(),
    }
}

async fn oidc_discovery(State(stub): State<Stub>, headers: HeaderMap) -> Response {
    stub.seen
        .record("/idp/.well-known/openid-configuration", &headers);
    match &stub.config.discovery {
        DiscoveryReply::Healthy => Json(json!({
            "issuer": format!("{}/idp/", stub.base_url),
            "jwks_uri": format!("{}/idp/jwks.json", stub.base_url),
        }))
        .into_response(),
        DiscoveryReply::Status(status) => (
            StatusCode::from_u16(*status).unwrap(),
            Json(json!({ "error": "Unavailable", "message": "discovery unavailable" })),
        )
            .into_response(),
        DiscoveryReply::Raw { status, body } => raw_json_response(*status, body),
        DiscoveryReply::MissingTrailingSlash => Json(json!({
            "issuer": format!("{}/idp", stub.base_url),
            "jwks_uri": format!("{}/idp/jwks.json", stub.base_url),
        }))
        .into_response(),
        DiscoveryReply::MissingJwksUri => Json(json!({
            "issuer": format!("{}/idp/", stub.base_url),
        }))
        .into_response(),
        DiscoveryReply::InvalidJwksUri => Json(json!({
            "issuer": format!("{}/idp/", stub.base_url),
            "jwks_uri": "not-a-url",
        }))
        .into_response(),
    }
}

struct TestHome {
    _dir: tempfile::TempDir,
    home: MyrletHome,
}

impl TestHome {
    fn new() -> Self {
        let dir = private_tempdir();
        let home = MyrletHome::resolve(Some(dir.path())).unwrap();
        ensure_private_dir(&home.worker_dir()).unwrap();
        ensure_private_dir(&home.worker_tasks_dir()).unwrap();
        Self { _dir: dir, home }
    }

    fn path(&self) -> &Path {
        self._dir.path()
    }

    fn worker_credential(&self, credential: &str, hub_url: &str) {
        save_credentials(&self.home.worker_credentials(), credential, hub_url);
    }

    fn admin_credential(&self, credential_id: &str, token: &str, hub_url: &str) {
        let credentials = AdminCredentials {
            hub_origin: protocol::canonical_origin(hub_url).unwrap(),
            credential_id: credential_id.to_string(),
            tier: Some(protocol::ApiCredentialTier::Admin),
            token: token.to_string(),
        };
        save_admin_credentials(&self.home.admin_credentials(), &credentials).unwrap();
    }

    fn worker_config(&self, yaml: &str) {
        write_private_file_atomic(&self.home.worker_config(), yaml.as_bytes()).unwrap();
    }

    fn executable(&self, name: &str, mode: u32) -> PathBuf {
        let bin_dir = self.path().join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let path = bin_dir.join(name);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    fn data_file(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn hub_database(&self, bytes: &[u8]) -> PathBuf {
        let hub_dir = self.path().join("hub");
        ensure_private_dir(&hub_dir).unwrap();
        let path = self.home.hub_database();
        std::fs::write(&path, bytes).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    fn sparse_wal(&self, len: u64) -> PathBuf {
        let path = self.path().join("hub/hub.sqlite-wal");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.set_len(len).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path
    }

    fn set_mode(&self, relative: &str, mode: u32) {
        let path = if relative.is_empty() {
            self.path().to_path_buf()
        } else {
            self.path().join(relative)
        };
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

fn acp_config(path: &Path) -> String {
    format!(
        "hub: http://127.0.0.1:4140\nslots: 1\nexecutors:\n  - kind: acp\n    name: test-acp\n    path: {}\n    args: [\"acp\"]\n",
        path.display()
    )
}

fn parse_json(out: &str) -> Value {
    serde_json::from_str(out).unwrap_or_else(|error| panic!("not JSON ({error}): {out}"))
}

fn check<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == id)
        .unwrap_or_else(|| panic!("missing check {id}: {report}"))
}

fn assert_no_secret(outputs: &[&str], secrets: &[&str]) {
    for secret in secrets {
        for output in outputs {
            assert!(!output.contains(secret), "leaked {secret:?} in: {output}");
        }
    }
}

/// Current UTC time as an IMF-fixdate value; the parser ignores the weekday token.
fn http_date_now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let remainder = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let weekdays = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let weekday = weekdays[days.rem_euclid(7) as usize];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{weekday}, {day:02} {} {year:04} {:02}:{:02}:{:02} GMT",
        months[(month - 1) as usize],
        remainder / 3_600,
        (remainder % 3_600) / 60,
        remainder % 60
    )
}

/// Convert days since 1970-01-01 to a proleptic Gregorian date.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[tokio::test]
async fn doctor_json_reports_every_check_and_never_echoes_secrets() {
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");

    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    assert_eq!(report["hubUrl"], url);
    let ids: Vec<&str> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "auth",
            "hub",
            "clock",
            "worker-config",
            "home-permissions",
            "local-data",
            "remote-mcp-oauth",
        ]
    );
    for check_id in ["auth", "hub", "clock", "worker-config", "home-permissions"] {
        assert_eq!(check(&report, check_id)["status"], "ok", "{check_id}");
    }
    assert_eq!(check(&report, "local-data")["status"], "skipped");
    let remote_mcp = check(&report, "remote-mcp-oauth");
    assert_eq!(remote_mcp["status"], "skipped", "{remote_mcp}");
    assert_eq!(
        remote_mcp["detail"],
        "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"
    );
    assert_eq!(
        remote_mcp["data"]["protectedResourceStatus"], 404,
        "{remote_mcp}"
    );

    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["hubOrigin"], url);
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["workerId"], "0000000000000000");
    assert_eq!(auth["data"]["permissionTier"], "worker");
    assert_eq!(auth["data"]["valid"], true);
    assert!(auth["data"].get("credentialId").is_none(), "{auth}");

    let hub = check(&report, "hub");
    assert!(hub["data"]["latencyMs"].as_u64().is_some(), "{hub}");
    let clock = check(&report, "clock");
    assert!(clock["data"]["skewMs"].as_i64().is_some(), "{clock}");
    assert_eq!(clock["data"]["toleranceMs"], 60_000);

    let config = check(&report, "worker-config");
    assert_eq!(config["data"]["present"], true);
    let executors = config["data"]["executors"].as_array().unwrap();
    assert_eq!(executors.len(), 1, "{config}");
    assert_eq!(executors[0]["kind"], "acp");
    assert_eq!(executors[0]["name"], "test-acp");
    assert_eq!(executors[0]["executable"], executor.display().to_string());
    assert_eq!(executors[0]["status"], "ok");

    let permissions = check(&report, "home-permissions");
    let entries = permissions["data"]["entries"].as_array().unwrap();
    assert!(entries.len() >= 5, "{permissions}");
    for entry in entries {
        assert_eq!(entry["status"], "ok", "{entry}");
        assert!(entry["expectedMode"].is_string(), "{entry}");
    }
    let root = entries
        .iter()
        .find(|entry| entry["path"] == home.path().display().to_string())
        .unwrap();
    assert_eq!(root["mode"], "0700");
    let worker_credentials = entries
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .unwrap()
                .ends_with("worker/credentials.json")
        })
        .unwrap();
    assert_eq!(worker_credentials["mode"], "0600");

    let requests = seen.requests();
    let health_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/v1/health")
        .collect();
    assert_eq!(health_requests.len(), 1);
    assert_eq!(health_requests[0].authorization, None);
    assert_eq!(
        seen.stats_authorizations(),
        [Some("Bearer worker-bearer-secret".to_string())]
    );

    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_human_output_is_a_compact_checklist_without_secrets() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("myrlet doctor"), "{out}");
    assert!(out.contains(&format!("Hub: {url}")), "{out}");
    for check_id in ["auth", "hub", "clock", "worker-config", "home-permissions"] {
        assert!(
            out.contains(&format!("[OK] {check_id}")),
            "{check_id}: {out}"
        );
    }
    assert!(
        out.contains("[SKIP] local-data"),
        "local-data should skip cleanly without data: {out}"
    );
    assert!(
        out.contains("[SKIP] remote-mcp-oauth")
            && out.contains("Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"),
        "{out}"
    );
    assert!(
        out.contains("Status: ok (5 ok, 0 warn, 0 fail, 2 skipped)"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_warns_on_clock_skew_and_a_missing_date_header() {
    let (skewed_url, _) = start_stub(StubConfig::healthy(
        Some("Sun, 06 Nov 1994 08:49:37 GMT".to_string()),
        StatsReply::Ok,
    ))
    .await;
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&skewed_url),
        Some("admin-secret"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let clock = check(&report, "clock");
    assert_eq!(clock["status"], "warn");
    assert!(
        clock["data"]["skewMs"].as_i64().unwrap() > 60_000,
        "{clock}"
    );
    assert_eq!(clock["data"]["toleranceMs"], 60_000);

    let no_date_url = start_bare_health().await;
    let (code, out, err) = run(&["--json", "doctor"], Some(&no_date_url), None).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let clock = check(&report, "clock");
    assert_eq!(clock["status"], "warn");
    assert!(clock["data"].get("skewMs").is_none(), "{clock}");
    assert!(clock["detail"].as_str().unwrap().contains("Date header"));
    assert_eq!(report["status"], "warn");
}

#[tokio::test]
async fn doctor_validates_admin_token_admin_file_and_owner_tier() {
    let (url, seen) = start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;

    // An explicit Admin override needs no MYRLET_HOME.
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&url),
        Some("admin-secret-token"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    // This Hub serves stats but no credential list. Stats alone cannot prove admin tier.
    assert_eq!(report["status"], "warn", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn");
    assert_eq!(auth["data"]["source"], "MYRLET_ADMIN_TOKEN");
    assert_eq!(auth["data"]["credentialKind"], "admin");
    assert!(auth["data"].get("permissionTier").is_none());
    assert_eq!(auth["data"]["valid"], true);
    assert!(auth["data"].get("credentialId").is_none(), "{auth}");
    assert_no_secret(&[&out, &err], &["admin-secret-token"]);

    // A stored root-level Admin credential takes precedence over the Worker credential.
    let home = TestHome::new();
    home.worker_credential("worker-fallback-secret", &url);
    home.admin_credential(
        "adm_0123456789abcdef0123456789abcdef",
        "admin-file-secret",
        &url,
    );
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "credentials.json");
    assert_eq!(
        auth["data"]["credentialId"],
        "adm_0123456789abcdef0123456789abcdef"
    );
    assert_eq!(auth["data"]["permissionTier"], "admin");
    assert_eq!(auth["data"]["valid"], true);
    assert_eq!(
        seen.stats_authorizations().last(),
        Some(&Some("Bearer admin-file-secret".to_string()))
    );
    assert_no_secret(
        &[&out, &err],
        &["worker-fallback-secret", "admin-file-secret"],
    );

    // A Worker credential that passes the Owner-gated stats probe reports owner tier.
    let (owner_url, owner_seen) =
        start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;
    let owner_home = TestHome::new();
    owner_home.worker_credential("worker-owner-secret", &owner_url);
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &owner_url,
        owner_home.path(),
        &[("MYRLET_CREDENTIAL_MODE", "worker")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["permissionTier"], "owner");
    assert_eq!(auth["data"]["valid"], true);
    assert_eq!(
        owner_seen.stats_authorizations(),
        [Some("Bearer worker-owner-secret".to_string())]
    );
    assert_no_secret(&[&out, &err], &["worker-owner-secret"]);
}

#[tokio::test]
async fn doctor_reports_a_scoped_readonly_credential_tier() {
    let (url, _seen) = start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;
    let home = TestHome::new();
    protocol::save_admin_credentials(
        &home.home.admin_credentials(),
        &AdminCredentials {
            hub_origin: protocol::canonical_origin(&url).unwrap(),
            credential_id: "adm_ro_doctor".to_string(),
            tier: Some(protocol::ApiCredentialTier::Readonly),
            token: "readonly-secret-token".to_string(),
        },
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["permissionTier"], "readonly", "{auth}");
    assert_eq!(auth["data"]["valid"], true, "{auth}");
    assert!(!out.contains("readonly-secret-token"));
}

#[tokio::test]
async fn doctor_fails_closed_on_revoked_or_missing_worker_credentials() {
    // Worker mode never falls back to MYRLET_ADMIN_TOKEN.
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Unauthorized,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("revoked-worker-secret", &url);
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &url,
        home.path(),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_ADMIN_TOKEN", "ignored-admin-secret"),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "fail");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["valid"], false);
    assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
    assert_eq!(
        seen.stats_authorizations(),
        [Some("Bearer revoked-worker-secret".to_string())]
    );
    assert_no_secret(
        &[&out, &err],
        &["revoked-worker-secret", "ignored-admin-secret"],
    );

    // A missing Worker credential fails before any authenticated probe.
    let (missing_url, missing_seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Unauthorized,
    ))
    .await;
    let missing_home = TestHome::new();
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &missing_url,
        missing_home.path(),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_ADMIN_TOKEN", "ignored-admin-secret"),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "fail");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert!(auth["data"].get("valid").is_none(), "{auth}");
    assert!(missing_seen.stats_authorizations().is_empty());
    let permissions = check(&report, "home-permissions");
    assert!(
        permissions["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| {
                !entry["path"]
                    .as_str()
                    .unwrap()
                    .ends_with("credentials.json")
            }),
        "missing credential file must be omitted: {permissions}"
    );
    assert_no_secret(
        &[&out, &err],
        &["revoked-worker-secret", "ignored-admin-secret"],
    );
}

#[tokio::test]
async fn doctor_requires_confirmed_worker_tier_for_forbidden_responses() {
    for reply in [
        StatsReply::ForbiddenMissingTier,
        StatsReply::ForbiddenUnexpectedTier,
    ] {
        let (url, _) = start_stub(StubConfig::healthy(Some(http_date_now()), reply)).await;
        let home = TestHome::new();
        home.worker_credential("worker-unconfirmed-secret", &url);
        let (code, out, err) = run_with_home_env(
            &["--json", "doctor"],
            &url,
            home.path(),
            &[("MYRLET_CREDENTIAL_MODE", "worker")],
        )
        .await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        let report = parse_json(&out);
        let auth = check(&report, "auth");
        assert_eq!(auth["status"], "warn", "{auth}");
        assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
        assert!(auth["data"].get("valid").is_none(), "{auth}");
        assert_no_secret(&[&out, &err], &["worker-unconfirmed-secret"]);
    }

    // An Admin credential receiving 403 is not mislabeled as a Worker credential.
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&url),
        Some("admin-forbidden-secret"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn", "{auth}");
    assert_eq!(auth["data"]["credentialKind"], "admin");
    assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
    assert!(auth["data"].get("valid").is_none(), "{auth}");
    assert_no_secret(&[&out, &err], &["admin-forbidden-secret"]);
}

#[tokio::test]
async fn doctor_skips_absent_worker_config_and_surfaces_config_failures() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);

    // No worker.yaml is not a failure for a CLI-only home.
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "skipped");
    assert_eq!(config["data"]["present"], false);
    assert!(config["data"]["executors"].as_array().unwrap().is_empty());

    // Invalid YAML fails the worker-config check.
    home.worker_config("hub: [unterminated\n");
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail");
    assert_eq!(config["data"]["present"], true);
    assert!(config["data"]["executors"].as_array().unwrap().is_empty());
    assert!(!config["detail"].as_str().unwrap().is_empty());

    // A valid config with a non-executable Executor fails that Executor and the check.
    let non_executable = home.executable("acp-nonexec", 0o644);
    home.worker_config(&acp_config(&non_executable));
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail");
    let executors = config["data"]["executors"].as_array().unwrap();
    assert_eq!(executors.len(), 1, "{config}");
    assert_eq!(executors[0]["status"], "fail");
    assert_eq!(
        executors[0]["executable"],
        non_executable.display().to_string()
    );
    assert!(
        executors[0]["detail"]
            .as_str()
            .unwrap()
            .contains("not executable"),
        "{config}"
    );
}

#[tokio::test]
async fn doctor_checks_home_permissions_and_warns_on_a_shared_root() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    // A shared/sticky operator-supplied root warns, but does not fail the report.
    home.set_mode("", 0o755);
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "warn");
    let root = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == home.path().display().to_string())
        .unwrap();
    assert_eq!(root["status"], "warn");
    assert_eq!(root["mode"], "0755");

    // A permissive managed directory fails closed.
    home.set_mode("", 0o700);
    home.set_mode("worker/tasks", 0o755);
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail");
    let tasks = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"].as_str().unwrap().ends_with("worker/tasks"))
        .unwrap();
    assert_eq!(tasks["status"], "fail");
    assert_eq!(tasks["mode"], "0755");

    // A permissive credential file fails both permissions and credential loading,
    // and the file's secret is never echoed.
    home.set_mode("worker/tasks", 0o700);
    home.set_mode("worker/credentials.json", 0o644);
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    assert_eq!(check(&report, "auth")["status"], "fail");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail");
    let credentials = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .unwrap()
                .ends_with("worker/credentials.json")
        })
        .unwrap();
    assert_eq!(credentials["status"], "fail");
    assert_eq!(credentials["mode"], "0644");
    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_reports_non_not_found_metadata_errors() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    // Replacing the `worker` directory with a regular file makes managed paths below it
    // fail with ENOTDIR, which must be reported rather than treated as absent.
    std::fs::remove_dir_all(home.path().join("worker")).unwrap();
    std::fs::write(home.path().join("worker"), b"not a directory").unwrap();

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail", "{permissions}");
    let entries = permissions["data"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|entry| {
            entry["path"].as_str().unwrap().ends_with("worker/tasks")
                && entry["status"] == "fail"
                && entry["detail"]
                    .as_str()
                    .unwrap()
                    .contains("could not inspect")
        }),
        "ENOTDIR must surface in the checklist: {permissions}"
    );
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail", "{config}");
    assert!(
        config["detail"]
            .as_str()
            .unwrap()
            .contains("could not inspect"),
        "{config}"
    );
}

#[tokio::test]
async fn doctor_without_home_or_credentials_still_reports_hub_and_skips_local_checks() {
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let (code, out, err) = run(&["--json", "doctor"], Some(&url), None).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    assert_eq!(check(&report, "hub")["status"], "ok");
    assert_eq!(check(&report, "clock")["status"], "ok");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn");
    assert_eq!(auth["data"]["source"], "none");
    assert_eq!(check(&report, "worker-config")["status"], "skipped");
    assert_eq!(check(&report, "home-permissions")["status"], "skipped");
    assert_eq!(check(&report, "local-data")["status"], "skipped");
    assert_eq!(check(&report, "remote-mcp-oauth")["status"], "skipped");
    assert!(seen.stats_authorizations().is_empty());

    // A malformed Hub URL fails the Hub and auth checks without aborting local checks.
    let home = TestHome::new();
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        "http://ignored",
        home.path(),
        &[("MYRLET_HUB_URL", "not-a-hub-url")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    assert_eq!(check(&report, "hub")["status"], "fail");
    assert_eq!(check(&report, "clock")["status"], "skipped");
    assert_eq!(check(&report, "auth")["status"], "fail");
    assert_eq!(check(&report, "remote-mcp-oauth")["status"], "skipped");
    assert!(report.get("hubUrl").is_none(), "{report}");
    assert_eq!(check(&report, "home-permissions")["status"], "ok");
}

#[tokio::test]
async fn doctor_reports_local_data_and_warns_on_large_sqlite_wal() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-local-secret", &url);
    home.data_file("worker/tasks/0000000000000000/events.jsonl", b"0123456789");

    // Worker data is reported even when no local Hub database exists.
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    // Low free space can independently warn on the runner; only check the WAL signal here.
    let local = check(&report, "local-data");
    assert_eq!(local["data"]["path"], home.path().display().to_string());
    assert_eq!(local["data"]["workerDataBytes"], 10);
    assert!(local["data"].get("hubDataBytes").is_none(), "{local}");
    assert_eq!(local["data"]["dataBytes"], 10);
    assert!(local["data"].get("databaseBytes").is_none(), "{local}");
    assert!(local["data"].get("walBytes").is_none(), "{local}");
    assert!(local["data"].get("walThresholdBytes").is_none(), "{local}");
    let free = local["data"]["freeDiskBytes"].as_u64().unwrap();
    let total = local["data"]["totalDiskBytes"].as_u64().unwrap();
    assert!(free <= total, "{local}");
    let detail = local["detail"].as_str().unwrap();
    assert!(detail.contains("no local Hub database"), "{local}");
    assert!(detail.contains("SQLite/WAL size was skipped"), "{local}");

    // An oversized WAL warns without making the overall doctor report unhealthy.
    let database = home.hub_database(b"SQLite format 3\0test");
    let database_bytes = std::fs::metadata(&database).unwrap().len();
    let wal_bytes = 64 * 1024 * 1024 + 1;
    let wal = home.sparse_wal(wal_bytes);
    assert_eq!(std::fs::metadata(&wal).unwrap().len(), wal_bytes);

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let local = check(&report, "local-data");
    assert_eq!(local["status"], "warn", "{local}");
    assert_eq!(local["data"]["databaseBytes"], database_bytes);
    assert_eq!(local["data"]["walBytes"], wal_bytes);
    assert_eq!(local["data"]["walThresholdBytes"], 64 * 1024 * 1024);
    assert!(
        local["data"]["hubDataBytes"].as_u64().unwrap() >= database_bytes + wal_bytes,
        "{local}"
    );
    assert!(
        local["data"]["dataBytes"].as_u64().unwrap() >= database_bytes + wal_bytes + 10,
        "{local}"
    );
    let detail = local["detail"].as_str().unwrap();
    assert!(
        detail.contains("SQLite WAL exceeds 64 MiB threshold"),
        "{local}"
    );
    assert!(detail.contains("hub.sqlite is"), "{local}");
    assert_no_secret(&[&out, &err], &["worker-local-secret"]);

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[WARN] local-data"), "{out}");
    assert!(out.contains("SQLite WAL exceeds 64 MiB threshold"), "{out}");
    assert_no_secret(&[&out, &err], &["worker-local-secret"]);
}

#[tokio::test]
async fn doctor_reports_remote_mcp_disabled_and_healthy_in_text_and_json() {
    // A 404 means OAuth metadata is unavailable and is reported as a clean skip.
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-mcp-secret", &url);
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let remote = check(&report, "remote-mcp-oauth");
    assert_eq!(remote["status"], "skipped", "{remote}");
    assert_eq!(
        remote["detail"],
        "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"
    );
    assert_eq!(remote["data"]["protectedResourceStatus"], 404);
    assert!(remote["data"].get("issuer").is_none(), "{remote}");
    assert!(remote["data"].get("jwksUri").is_none(), "{remote}");

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(
        out.contains("[SKIP] remote-mcp-oauth")
            && out.contains("Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-mcp-secret"]);
    let metadata_requests: Vec<_> = seen
        .requests()
        .into_iter()
        .filter(|request| request.path == "/.well-known/oauth-protected-resource")
        .collect();
    assert_eq!(metadata_requests.len(), 2, "{metadata_requests:?}");
    assert!(metadata_requests
        .iter()
        .all(|request| request.authorization.is_none()));

    // Healthy metadata advertises an issuer whose OIDC discovery supplies jwks_uri.
    let (healthy_url, healthy_seen) = start_stub(
        StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
            .with_oauth(OAuthMetadataReply::Healthy),
    )
    .await;
    let healthy_home = TestHome::new();
    healthy_home.worker_credential("worker-healthy-mcp-secret", &healthy_url);
    let (code, out, err) = run_with_home(
        &["--json", "doctor"],
        &healthy_url,
        None,
        healthy_home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    let remote = check(&report, "remote-mcp-oauth");
    assert_eq!(remote["status"], "ok", "{remote}");
    assert_eq!(remote["data"]["protectedResourceStatus"], 200);
    assert_eq!(remote["data"]["issuer"], format!("{healthy_url}/idp/"));
    assert_eq!(remote["data"]["discoveryStatus"], 200);
    assert_eq!(
        remote["data"]["jwksUri"],
        format!("{healthy_url}/idp/jwks.json")
    );
    assert!(
        remote["detail"].as_str().unwrap().contains("jwks_uri"),
        "{remote}"
    );

    let (code, out, err) =
        run_with_home(&["doctor"], &healthy_url, None, healthy_home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[OK] remote-mcp-oauth"), "{out}");
    assert!(
        out.contains("Remote MCP OAuth metadata is reachable and OIDC discovery provides jwks_uri"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-healthy-mcp-secret"]);
    let requests = healthy_seen.requests();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/idp/.well-known/openid-configuration",
    ] {
        let matching: Vec<_> = requests
            .iter()
            .filter(|request| request.path == path)
            .collect();
        assert_eq!(matching.len(), 2, "{path}: {requests:?}");
        assert!(matching
            .iter()
            .all(|request| request.authorization.is_none()));
    }
}

#[tokio::test]
async fn doctor_reports_discovery_issuer_failures_in_text_and_json() {
    let cases = vec![
        (
            "missing issuer",
            DiscoveryReply::Raw {
                status: 200,
                body: r#"{"jwks_uri":"https://id.example.test/keys.json"}"#.to_string(),
            },
            "issuer is missing",
        ),
        ("trailing slash only", DiscoveryReply::MissingTrailingSlash, "issuer does not match authorization_servers"),
        (
            "mismatched issuer",
            DiscoveryReply::Raw {
                status: 200,
                body: r#"{"issuer":"https://other.example.test/idp/","jwks_uri":"https://id.example.test/keys.json"}"#.to_string(),
            },
            "issuer does not match authorization_servers",
        ),
    ];

    for (name, discovery, expected) in cases {
        let (url, _) = start_stub(
            StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
                .with_oauth(OAuthMetadataReply::Healthy)
                .with_discovery(discovery),
        )
        .await;
        let home = TestHome::new();
        home.worker_credential("worker-issuer-failure-secret", &url);

        let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        let report = parse_json(&out);
        assert_eq!(report["ok"], false, "{name}: {report}");
        let remote = check(&report, "remote-mcp-oauth");
        assert_eq!(remote["status"], "fail", "{name}: {remote}");
        assert_eq!(
            remote["data"]["issuer"],
            format!("{url}/idp/"),
            "{name}: {remote}"
        );
        assert!(
            remote["detail"].as_str().unwrap().contains(expected),
            "{name}: {remote}"
        );
        assert_no_secret(&[&out, &err], &["worker-issuer-failure-secret"]);

        let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        assert!(out.contains("[FAIL] remote-mcp-oauth"), "{name}: {out}");
        assert!(out.contains(expected), "{name}: {out}");
        assert_no_secret(&[&out, &err], &["worker-issuer-failure-secret"]);
    }
}

#[tokio::test]
async fn doctor_fails_remote_mcp_oauth_for_misconfigured_or_unreachable_discovery() {
    let cases = vec![
        (
            "metadata status",
            OAuthMetadataReply::Status(503),
            DiscoveryReply::Healthy,
            "metadata returned HTTP 503",
        ),
        (
            "metadata invalid JSON",
            OAuthMetadataReply::Raw {
                status: 200,
                body: "not json".to_string(),
            },
            DiscoveryReply::Healthy,
            "not valid JSON",
        ),
        (
            "missing authorization_servers",
            OAuthMetadataReply::Raw {
                status: 200,
                body: "{}".to_string(),
            },
            DiscoveryReply::Healthy,
            "authorization_servers is missing",
        ),
        (
            "empty authorization_servers",
            OAuthMetadataReply::Raw {
                status: 200,
                body: r#"{"authorization_servers":[]}"#.to_string(),
            },
            DiscoveryReply::Healthy,
            "non-empty array",
        ),
        (
            "invalid issuer",
            OAuthMetadataReply::Raw {
                status: 200,
                body: r#"{"authorization_servers":["ftp://id.example.test"]}"#.to_string(),
            },
            DiscoveryReply::Healthy,
            "invalid HTTP(S) URL",
        ),
        (
            "unreachable issuer",
            OAuthMetadataReply::UnreachableIssuer,
            DiscoveryReply::Healthy,
            "issuer discovery failed",
        ),
        (
            "discovery status",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::Status(503),
            "issuer discovery returned HTTP 503",
        ),
        (
            "discovery invalid JSON",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::Raw {
                status: 200,
                body: "not json".to_string(),
            },
            "not valid JSON",
        ),
        (
            "missing jwks_uri",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::MissingJwksUri,
            "jwks_uri is missing",
        ),
        (
            "invalid jwks_uri",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::InvalidJwksUri,
            "jwks_uri is not an absolute HTTP(S) URL",
        ),
    ];

    for (name, oauth, discovery, expected) in cases {
        let (url, _) = start_stub(
            StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
                .with_oauth(oauth)
                .with_discovery(discovery),
        )
        .await;
        let home = TestHome::new();
        home.worker_credential("worker-oauth-failure-secret", &url);
        let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        let report = parse_json(&out);
        assert_eq!(report["ok"], false, "{name}: {report}");
        let remote = check(&report, "remote-mcp-oauth");
        assert_eq!(remote["status"], "fail", "{name}: {remote}");
        assert!(
            remote["detail"].as_str().unwrap().contains(expected),
            "{name}: {remote}"
        );
        assert_no_secret(&[&out, &err], &["worker-oauth-failure-secret"]);
    }

    let (url, _) = start_stub(
        StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
            .with_oauth(OAuthMetadataReply::Healthy)
            .with_discovery(DiscoveryReply::MissingJwksUri),
    )
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-oauth-text-secret", &url);
    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[FAIL] remote-mcp-oauth"), "{out}");
    assert!(out.contains("jwks_uri is missing"), "{out}");
    assert_no_secret(&[&out, &err], &["worker-oauth-text-secret"]);
}
