use super::{decode_direct, message_page_path, normalize_http_url, validate_http_url, Client};
use crate::error::ClientError;
use crate::sse::{decode_hub_stream_event, SseFrame};

#[test]
fn base_urls_and_link_urls_differ_only_where_intended() {
    assert_eq!(
        normalize_http_url("https://hub.example.test/prefix///").unwrap(),
        "https://hub.example.test/prefix"
    );
    for suffix in ["?view=1", "#fragment", "?", "#"] {
        let url = format!("https://hub.example.test/path{suffix}");
        assert_eq!(validate_http_url(&url).unwrap(), url);
        assert!(normalize_http_url(&url).is_err());
        assert!(Client::new(&url, "test").is_err());
    }
    for url in [
        "https://private-marker@host/",
        "ftp://host/private-marker",
        "private-marker",
    ] {
        for err in [
            validate_http_url(url).unwrap_err(),
            normalize_http_url(url).unwrap_err(),
            Client::new(url, "test").unwrap_err(),
        ] {
            assert!(matches!(err, ClientError::InvalidUrl(_)));
            assert!(!format!("{err:?} {err}").contains("private-marker"));
        }
    }
    let client = Client::new("https://host/private-marker-path", "private-marker-token").unwrap();
    assert!(!format!("{client:#?}").contains("private-marker"));
}

#[test]
fn malformed_json_and_sse_do_not_echo_rejected_values() {
    let frame = SseFrame {
        id: None,
        event: None,
        data: r#"{"eventSeq":"private-marker"}"#.into(),
    };
    for err in [
        decode_direct::<protocol::TaskStatus>(br#""private-marker""#).unwrap_err(),
        decode_direct::<protocol::TaskStatus>(&[0xff]).unwrap_err(),
        decode_hub_stream_event(&frame).unwrap_err(),
    ] {
        assert!(matches!(err, ClientError::Decode(_)));
        assert!(!err.is_retryable());
        assert!(!format!("{err:?} {err}").contains("private-marker"));
    }
}

#[test]
fn a_request_serializer_failure_returns_a_sanitized_local_error() {
    struct Invalid;
    impl serde::Serialize for Invalid {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("private-marker"))
        }
    }
    let err = crate::wire::encode_json(&Invalid).unwrap_err();
    assert!(matches!(err, ClientError::InvalidArgument(_)));
    assert!(!format!("{err:?} {err}").contains("private-marker"));
}

#[test]
fn message_cursors_are_encoded_as_one_query_value() {
    for key in ["before", "cursor"] {
        assert_eq!(
            message_page_path("/messages".into(), None, key, None),
            "/messages"
        );
        assert_eq!(
            message_page_path("/messages".into(), Some(50), key, Some("a+b&limit=0#x")),
            format!("/messages?limit=50&{key}=a%2Bb%26limit%3D0%23x")
        );
    }
}

#[test]
fn http_errors_keep_remediation_out_of_debug_logs() {
    let body=br#"{"error":"InvalidInput","message":"check the request","hint":"private-marker", "field":"private-marker"}"#;
    let error = ClientError::from_http_response(400, body);
    let detail = error.http_detail().unwrap();
    assert_eq!(detail.hint.as_deref(), Some("private-marker"));
    assert!(error.to_string().contains("check the request"));
    assert!(!format!("{error:#?} {detail:?}").contains("private-marker"));
    let denied = ClientError::from_http_response(401, body);
    let ClientError::Unauthorized(Some(detail)) = &denied else {
        panic!("expected unauthorized")
    };
    assert!(!format!("{denied} {denied:?} {detail:?}").contains("private-marker"));
}
