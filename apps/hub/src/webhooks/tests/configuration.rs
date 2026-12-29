use super::*;

#[test]
fn standard_webhook_signature_matches_protocol_signing_key() {
    let key = WebhookSigningKey::from_bytes(vec![7_u8; 32]).unwrap();
    let body = br#"{"eventId":"evt_1","name":"task.failed","timestamp":"2026-12-21T00:00:00Z","data":{},"cursor":null}"#;
    let expected = key.signature_header("evt_1", 1_797_843_350, body);
    assert_eq!(
        signature_header(key.bytes(), "evt_1", 1_797_843_350, body),
        expected
    );
    assert!(expected.starts_with("v1,"));
}

#[test]
fn signature_covers_key_event_id_timestamp_and_exact_body() {
    let body = br#"{"eventId":"evt_1"}"#;
    let base = signature_header(b"secret", "evt_1", 1_797_843_350, body);
    let encoded = base.strip_prefix("v1,").expect("v1 prefix");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("base64 signature");
    assert_eq!(decoded.len(), 32);
    assert_ne!(
        base,
        signature_header(b"other-secret", "evt_1", 1_797_843_350, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_2", 1_797_843_350, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_1", 1_797_843_351, body)
    );
    assert_ne!(
        base,
        signature_header(b"secret", "evt_1", 1_797_843_350, b"{}")
    );
}

#[test]
fn accepts_https_and_loopback_http_targets() {
    for url in [
        "https://hooks.example.com/myrlet",
        "https://127.0.0.1:8443/hook",
        "http://127.0.0.1:9/hook",
        "http://localhost:8080/hook",
        "http://[::1]:8080/hook",
    ] {
        let webhooks = validate(vec![raw("ops", url, &["task.failed"])]).unwrap();
        assert_eq!(webhooks.len(), 1);
        assert!(webhooks[0].enabled);
    }
}

#[test]
fn rejects_unsafe_urls() {
    for url in [
        "http://hooks.example.com/myrlet",
        "http://10.0.0.5/hook",
        "http://169.254.169.254/latest",
        "ftp://hooks.example.com/myrlet",
        "file:///etc/passwd",
        "https://user:password@hooks.example.com/myrlet",
        "/relative/hook",
        "https://",
    ] {
        assert!(
            validate(vec![raw("ops", url, &["task.failed"])]).is_err(),
            "{url} must be rejected"
        );
    }
    let long = format!("https://hooks.example.com/{}", "a".repeat(2048));
    assert!(validate(vec![raw("ops", &long, &["task.failed"])]).is_err());
}

#[test]
fn validates_all_six_events_filters_ids_and_secrets() {
    let all: Vec<&str> = EventName::ALL.iter().map(|name| name.as_str()).collect();
    assert_eq!(
        validate(vec![raw("all", "https://example.com/h", &all)])
            .unwrap()
            .len(),
        1
    );
    assert!(validate(vec![raw("ops", "https://example.com/h", &[])]).is_err());
    assert!(validate(vec![raw(
        "ops",
        "https://example.com/h",
        &["task.failed", "task.failed"]
    )])
    .is_err());
    assert!(validate(vec![raw("ops", "https://example.com/h", &["webhook.test"])]).is_err());
    assert!(validate(vec![raw(
        "ops",
        "https://example.com/h",
        &["activity.updated"]
    )])
    .is_err());
    assert!(validate(vec![raw(
        "Bad ID",
        "https://example.com/h",
        &["task.failed"]
    )])
    .is_err());
    assert!(validate(vec![
        raw("dup", "https://example.com/a", &["task.failed"]),
        raw("dup", "https://example.com/b", &["task.failed"]),
    ])
    .is_err());

    let mut filtered = raw("filtered", "https://example.com/h", &["task.failed"]);
    filtered.space_id = Some("general".to_owned());
    filtered.task_id = Some("ABCDEFGHJKMNPQRS".to_owned());
    filtered.worker_id = Some("0000000000000000".to_owned());
    let validated = validate(vec![filtered]).unwrap();
    assert_eq!(
        validated[0].filter.space_id.as_ref().unwrap().as_str(),
        "general"
    );
    assert_eq!(
        validated[0].filter.task_id.as_ref().unwrap().as_str(),
        "ABCDEFGHJKMNPQRS"
    );
    assert_eq!(
        validated[0].filter.worker_id.as_ref().unwrap().as_str(),
        "0000000000000000"
    );

    for (field, value) in [
        ("space", "bad space"),
        ("task", "BAD"),
        ("worker", "000000000000000I"),
    ] {
        let mut invalid = raw("ops", "https://example.com/h", &["task.failed"]);
        match field {
            "space" => invalid.space_id = Some(value.to_owned()),
            "task" => invalid.task_id = Some(value.to_owned()),
            _ => invalid.worker_id = Some(value.to_owned()),
        }
        assert!(validate(vec![invalid]).is_err(), "{field}");
    }

    let mut empty_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    empty_secret.secret = Some(String::new());
    assert!(validate(vec![empty_secret]).is_err());
    let mut long_secret = raw("ops", "https://example.com/h", &["task.failed"]);
    long_secret.secret = Some("s".repeat(257));
    assert!(validate(vec![long_secret]).is_err());
    let mut bad_whsec = raw("ops", "https://example.com/h", &["task.failed"]);
    bad_whsec.secret = Some("whsec_not-base64".to_owned());
    assert!(validate(vec![bad_whsec]).is_err());

    let mut whsec = raw("ops", "https://example.com/h", &["task.failed"]);
    whsec.secret = Some(format!(
        "whsec_{}",
        base64::engine::general_purpose::STANDARD.encode([9_u8; 32])
    ));
    let validated = validate(vec![whsec]).unwrap();
    assert_eq!(validated[0].secret.as_ref().unwrap().bytes(), &[9_u8; 32]);
}

#[test]
fn debug_never_prints_the_secret() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.secret = Some("top-secret-value".to_owned());
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-secret-value"), "{rendered}");
}

#[test]
fn debug_never_prints_the_bearer_token() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.bearer_token = Some("top-bearer-value".to_owned());
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-bearer-value"), "{rendered}");
}

#[test]
fn validates_bearer_token_bounds_and_rejects_controls() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.bearer_token = Some("cursor-token".to_owned());
    let validated = validate(vec![entry]).unwrap();
    assert_eq!(
        validated[0].bearer_token.as_ref().unwrap().bytes(),
        b"cursor-token"
    );

    let mut longest = raw("ops", "https://example.com/h", &["task.failed"]);
    longest.bearer_token = Some("t".repeat(512));
    assert!(validate(vec![longest]).is_ok());

    for invalid in [
        String::new(),
        "t".repeat(513),
        "line\nbreak".to_owned(),
        "carriage\rreturn".to_owned(),
        "tab\there".to_owned(),
        "nul\0byte".to_owned(),
        "del\u{7f}".to_owned(),
        "c1\u{85}".to_owned(),
    ] {
        let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
        entry.bearer_token = Some(invalid.clone());
        let error = validate(vec![entry]).unwrap_err();
        assert!(error.contains("bearerToken"), "{error}");
        if !invalid.is_empty() {
            assert!(
                !error.contains(&invalid),
                "validation echoed token: {error}"
            );
        }
    }

    let mut leaking = raw("ops", "https://example.com/h", &["task.failed"]);
    leaking.bearer_token = Some("leak-secret\nvalue".to_owned());
    let error = validate(vec![leaking]).unwrap_err();
    assert!(!error.contains("leak-secret"), "{error}");
}

#[test]
fn yaml_defaults_enabled_true_and_rejects_unknown_keys() {
    let entry: RawWebhook =
        serde_saphyr::from_str("id: ops\nurl: https://example.com/h\nevents: [task.failed]\n")
            .unwrap();
    assert!(entry.enabled);
    let entry: RawWebhook = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nenabled: false\n",
    )
    .unwrap();
    assert!(!entry.enabled);
    let entry: RawWebhook = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nbearerToken: yaml-token\n",
    )
    .unwrap();
    assert_eq!(entry.bearer_token.as_deref(), Some("yaml-token"));
    let unknown: Result<RawWebhook, _> = serde_saphyr::from_str(
        "id: ops\nurl: https://example.com/h\nevents: [task.failed]\nextra: 1\n",
    );
    assert!(unknown.is_err());
}

#[test]
fn validates_custom_headers() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.headers = std::collections::BTreeMap::from([
        ("X-API-Key".to_owned(), "value".to_owned()),
        ("X-Tenant".to_owned(), "tenant".to_owned()),
    ]);
    let validated = validate(vec![entry]).unwrap();
    assert_eq!(
        validated[0].headers.keys().cloned().collect::<Vec<_>>(),
        vec!["X-API-Key", "X-Tenant"]
    );
    assert_eq!(validated[0].headers["X-API-Key"].bytes(), b"value");

    for (headers, expected) in [
        (
            std::collections::BTreeMap::from([("Host".to_owned(), "example.com".to_owned())]),
            "reserved",
        ),
        (
            std::collections::BTreeMap::from([("Bad Name".to_owned(), "value".to_owned())]),
            "invalid header name",
        ),
        (
            std::collections::BTreeMap::from([("X-A".to_owned(), "line\nbreak".to_owned())]),
            "invalid value",
        ),
        (
            std::collections::BTreeMap::from([
                ("X-A".to_owned(), "1".to_owned()),
                ("x-a".to_owned(), "2".to_owned()),
            ]),
            "duplicate",
        ),
        (
            std::collections::BTreeMap::from([
                ("X-A".to_owned(), "1".to_owned()),
                ("X-B".to_owned(), "2".to_owned()),
                ("X-C".to_owned(), "3".to_owned()),
            ]),
            "at most 2",
        ),
    ] {
        let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
        entry.headers = headers;
        let error = validate(vec![entry]).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn debug_never_prints_custom_header_values() {
    let mut entry = raw("ops", "https://example.com/h", &["task.failed"]);
    entry.headers =
        std::collections::BTreeMap::from([("X-API-Key".to_owned(), "top-header-value".to_owned())]);
    let webhooks = validate(vec![entry]).unwrap();
    let rendered = format!("{webhooks:?}");
    assert!(rendered.contains("<redacted>"), "{rendered}");
    assert!(!rendered.contains("top-header-value"), "{rendered}");
}
