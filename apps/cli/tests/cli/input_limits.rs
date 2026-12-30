//! Protocol bounds applied to CLI file inputs before decoding or Hub dispatch.

use crate::support::*;
use protocol::{MAX_DOCUMENT_BYTES, MAX_PROMPT_TEXT_BYTES, MAX_REQUEST_BODY_BYTES};

#[tokio::test]
async fn command_file_readers_enforce_limits_before_utf8_decoding_or_hub_calls() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let directory = tempfile::tempdir().unwrap();

    let request_path = directory.path().join("request.json");
    std::fs::write(&request_path, vec![0xff; MAX_REQUEST_BODY_BYTES + 1]).unwrap();
    let document_path = directory.path().join("memory.md");
    std::fs::write(&document_path, vec![0xff; MAX_DOCUMENT_BYTES + 1]).unwrap();
    let prompt_path = directory.path().join("prompt.md");
    std::fs::write(&prompt_path, vec![0xff; MAX_PROMPT_TEXT_BYTES + 1]).unwrap();

    let request = request_path.to_str().unwrap();
    let document = document_path.to_str().unwrap();
    let prompt = prompt_path.to_str().unwrap();
    let cases = [
        (
            vec!["submit", "--file", request],
            MAX_REQUEST_BODY_BYTES,
            "JSON file",
        ),
        (
            vec!["update", "R1DX502S605EFK24", "--file", request],
            MAX_REQUEST_BODY_BYTES,
            "JSON file",
        ),
        (
            vec![
                "create",
                "schedule",
                "--name",
                "bounded",
                "--file",
                request,
                "--next-trigger-at-ms",
                "0",
            ],
            MAX_REQUEST_BODY_BYTES,
            "JSON file",
        ),
        (
            vec![
                "update",
                "doc:hub:memory",
                "--file",
                document,
                "--expected-revision",
                "0",
            ],
            MAX_DOCUMENT_BYTES,
            "document file",
        ),
        (
            vec!["update", "prompt:hub", "--file", prompt],
            MAX_PROMPT_TEXT_BYTES,
            "prompt file",
        ),
    ];

    for (args, limit, label) in cases {
        let (code, _, error) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(1u8), "{args:?}: {error}");
        assert!(
            error.contains(&format!("{limit}-byte limit")),
            "{args:?}: {error}"
        );
        assert!(error.contains(label), "{args:?}: {error}");
        assert!(
            !error.to_ascii_lowercase().contains("utf-8"),
            "the byte cap must run before UTF-8 decoding: {error}"
        );
        assert!(
            !error.contains("failed to decode"),
            "the byte cap must run before payload parsing: {error}"
        );
    }
    assert!(
        hub.all().is_empty(),
        "oversized CLI files must never reach the Hub"
    );
}
