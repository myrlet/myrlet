use crate::error::ClientError;

/// Require an absolute `http(s)` URL with no credentials, query, or fragment; trim a trailing `/`.
pub fn normalize_http_url(raw: &str) -> Result<String, ClientError> {
    normalize_http_url_with(raw, "expected an absolute HTTP(S) URL")
}

/// Validate an absolute `http(s)` URL with a host and no embedded credentials.
pub fn validate_http_url(raw: &str) -> Result<String, ClientError> {
    Ok(parse_http_url(raw.trim(), "expected an absolute HTTP(S) URL")?.to_string())
}

/// Require an absolute `http(s)` Hub URL with no query or fragment; trailing `/` is trimmed.
pub(super) fn normalize_base_url(raw: &str) -> Result<String, ClientError> {
    normalize_http_url_with(raw, "expected an HTTP(S) Hub URL")
}

fn parse_http_url(raw: &str, message: &str) -> Result<url::Url, ClientError> {
    let parsed = url::Url::parse(raw).map_err(|_| ClientError::InvalidUrl(message.to_string()))?;
    let absolute = matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some();
    if !absolute || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ClientError::InvalidUrl(message.to_string()));
    }
    Ok(parsed)
}

fn normalize_http_url_with(raw: &str, message: &str) -> Result<String, ClientError> {
    let parsed = parse_http_url(raw, message)?;
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ClientError::InvalidUrl(message.to_string()));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}
