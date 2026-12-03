//! Hub-managed prompt/skill catalog and binding CLI commands.

use crate::support::*;

#[tokio::test]
async fn catalog_and_binding_commands_send_the_canonical_routes() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "prompts", "list"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["prompts"][0]["name"], "review");
    assert_eq!(value["prompts"][0]["byteLength"], 14);
    assert!(value["prompts"][0].get("text").is_none());
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts");

    let (raw, _) = ok(&["--json", "prompts", "read", "review"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["text"], "Review safely.");
    assert_eq!(hub.all().pop().unwrap().path, "/v1/prompts/review");

    let dir = tempfile::tempdir().unwrap();
    let prompt_file = dir.path().join("review.md");
    std::fs::write(&prompt_file, "Review v2.").unwrap();
    ok(
        &[
            "--json",
            "prompts",
            "put",
            "review",
            "--file",
            prompt_file.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/prompts/review");
    assert_eq!(recorded.body["text"], "Review v2.");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );

    let skill_dir = dir.path().join("review");
    std::fs::create_dir_all(skill_dir.join("references")).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "---\nname: review\n---\n").unwrap();
    std::fs::write(skill_dir.join("references/checklist.md"), "- one\n").unwrap();
    let (raw, _) = ok(
        &[
            "--json",
            "skills",
            "put",
            "review",
            skill_dir.to_str().unwrap(),
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["files"].as_array().unwrap().len(), 2);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/skills/review");
    assert_eq!(recorded.body["files"][0]["path"], "SKILL.md");
    assert_eq!(recorded.body["files"][1]["path"], "references/checklist.md");

    ok(
        &[
            "--json",
            "bindings",
            "set",
            "workspace:release-1",
            "--prompt",
            "review",
            "--skill",
            "review",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/bindings/workspace:release-1");
    assert_eq!(recorded.body["prompts"], json!(["review"]));
    assert_eq!(recorded.body["skills"], json!(["review"]));

    let (raw, _) = ok(&["--json", "bindings", "show", "workspace:release-1"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["scope"], "workspace:release-1");
}

#[cfg(unix)]
#[tokio::test]
async fn skills_put_rejects_symlinks() {
    use std::os::unix::fs::symlink;

    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("review");
    std::fs::create_dir(&skill_dir).unwrap();
    std::fs::write(skill_dir.join("SKILL.md"), "# Review\n").unwrap();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    symlink(&outside, skill_dir.join("linked.txt")).unwrap();
    let (code, _, err) = ok_err(
        &["skills", "put", "review", skill_dir.to_str().unwrap()],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("must not be a symlink"), "{err}");
    assert!(hub.all().is_empty(), "nothing may be published");
}
