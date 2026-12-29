use axum::http::{header, HeaderMap, HeaderValue};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::support::*;

#[derive(Clone, Copy)]
pub(super) enum StatsReply {
    Ok,
    Forbidden,
    ForbiddenMissingTier,
    ForbiddenUnexpectedTier,
    Unauthorized,
}

#[derive(Clone)]
pub(super) enum OAuthMetadataReply {
    Disabled,
    Status(u16),
    Raw { status: u16, body: String },
    Healthy,
    UnreachableIssuer,
}

#[derive(Clone)]
pub(super) enum DiscoveryReply {
    Healthy,
    Status(u16),
    Raw { status: u16, body: String },
    MissingJwksUri,
    MissingTrailingSlash,
    InvalidJwksUri,
}

#[derive(Clone)]
pub(super) struct StubConfig {
    pub(super) probe_barrier: Option<Arc<tokio::sync::Barrier>>,
    health_status: u16,
    date: Option<String>,
    stats_reply: StatsReply,
    oauth: OAuthMetadataReply,
    discovery: DiscoveryReply,
}

impl StubConfig {
    pub(super) fn healthy(date: Option<String>, stats_reply: StatsReply) -> Self {
        Self {
            probe_barrier: None,
            health_status: 200,
            date,
            stats_reply,
            oauth: OAuthMetadataReply::Disabled,
            discovery: DiscoveryReply::Healthy,
        }
    }

    pub(super) fn with_oauth(mut self, oauth: OAuthMetadataReply) -> Self {
        self.oauth = oauth;
        self
    }

    pub(super) fn with_discovery(mut self, discovery: DiscoveryReply) -> Self {
        self.discovery = discovery;
        self
    }
}

#[derive(Clone, Debug)]
pub(super) struct SeenRequest {
    pub(super) path: String,
    pub(super) authorization: Option<String>,
}

#[derive(Clone, Default)]
pub(super) struct Seen(Arc<Mutex<Vec<SeenRequest>>>);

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

    pub(super) fn requests(&self) -> Vec<SeenRequest> {
        self.0.lock().unwrap().clone()
    }

    pub(super) fn stats_authorizations(&self) -> Vec<Option<String>> {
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

pub(super) async fn start_stub(config: StubConfig) -> (String, Seen) {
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
pub(super) async fn start_bare_health() -> String {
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
    if let Some(barrier) = &stub.config.probe_barrier {
        barrier.wait().await;
    }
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
    if let Some(barrier) = &stub.config.probe_barrier {
        barrier.wait().await;
    }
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
    if let Some(barrier) = &stub.config.probe_barrier {
        barrier.wait().await;
    }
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

/// Current UTC time as an IMF-fixdate value; the parser ignores the weekday token.
pub(super) fn http_date_now() -> String {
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
