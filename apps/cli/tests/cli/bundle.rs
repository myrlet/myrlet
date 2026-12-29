//! Task Bundle template import: JSON/YAML, variables, symbolic DAGs, and dry-run.

use crate::support::*;

fn task_by_ref<'a>(tasks: &'a [Value], client_ref: &str) -> &'a Value {
    tasks
        .iter()
        .find(|task| task["clientRef"] == client_ref)
        .unwrap_or_else(|| panic!("missing task {client_ref}: {tasks:?}"))
}

#[tokio::test]
async fn import_json_expands_variables_sorts_dependencies_and_retries_same_request() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let file = temp_json(
        "bundle-template",
        r#"{
          "tasks": [
            {
              "clientRef": "deploy", "handle": "deploy", "role": "release",
              "title": "Deploy {version}", "prompt": "Promote {{version}}",
              "dependsOn": ["@build", "verify"], "dependsOnIdle": ["@gate"]
            },
            {
              "clientRef": "build", "handle": "build", "role": "builder",
              "priority": "normal", "title": "Build {version}",
              "prompt": "Compile {version}"
            },
            {
              "clientRef": "gate", "handle": "gate",
              "title": "Gate", "prompt": "Approve {version}"
            },
            {
              "clientRef": "verify", "title": "Verify", "prompt": "Check {version}",
              "dependsOn": "build"
            }
          ]
        }"#,
    );
    let args = [
        "--json",
        "import",
        "--file",
        file.path().to_str().unwrap(),
        "--var",
        "version=1.2.3",
        "--idempotency-key",
        "template-retry-1",
    ];
    let _ = ok(&args, &url).await;
    let _ = ok(&args, &url).await;
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/v1/task-bundles/import");
    assert_eq!(requests[0].key.as_deref(), Some("template-retry-1"));
    assert_eq!(
        requests[0].body, requests[1].body,
        "retry must send the same ordered body"
    );
    assert_eq!(requests[0].key, requests[1].key);

    let tasks = requests[0].body["tasks"].as_array().unwrap();
    let refs: Vec<&str> = tasks
        .iter()
        .map(|task| task["clientRef"].as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["build", "gate", "verify", "deploy"]);

    let build = task_by_ref(tasks, "build");
    assert_eq!(build["title"], "Build 1.2.3");
    assert_eq!(build["prompt"], "Compile 1.2.3");
    assert_eq!(
        build["priority"], "normal",
        "explicit normal must override a Role default"
    );
    assert!(build.get("spaceId").is_none());
    assert!(build.get("routing").is_none());
    assert!(build.get("execution").is_none());

    let gate = task_by_ref(tasks, "gate");
    assert_eq!(gate["title"], "Gate");
    assert_eq!(gate["prompt"], "Approve 1.2.3");
    assert!(gate["dependencies"].as_array().unwrap().is_empty());

    let verify = task_by_ref(tasks, "verify");
    assert_eq!(
        verify["dependencies"],
        json!([{"taskId": "build", "condition": "finished"}])
    );

    let deploy = task_by_ref(tasks, "deploy");
    assert_eq!(deploy["title"], "Deploy 1.2.3");
    assert_eq!(deploy["prompt"], "Promote 1.2.3");
    assert_eq!(deploy["role"], "release");
    assert!(deploy.get("spaceId").is_none());
    assert!(deploy.get("priority").is_none());
    assert_eq!(
        deploy["dependencies"],
        json!([
            {"taskId": "@build", "condition": "finished"},
            {"taskId": "verify", "condition": "finished"},
            {"taskId": "@gate", "condition": "idle"}
        ])
    );
}

#[tokio::test]
async fn import_yaml_accepts_roles_handles_and_idle_dependencies() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let file = temp_yaml(
        "bundle-yaml",
        r#"tasks:
  - clientRef: release
    title: Release 2.0
    prompt: Publish release
    dependsOn: [build]
    dependsOnIdle: ['@gate']
  - clientRef: gate
    handle: gate
    role: reviewer
    title: Quality gate
    prompt: Review the build
  - clientRef: build
    title: Build
    prompt: Build the release
"#,
    );
    let _ = ok(&["import", "--file", file.path().to_str().unwrap()], &url).await;
    let request = hub.all().pop().unwrap();
    assert_eq!(request.path, "/v1/task-bundles/import");
    let tasks = request.body["tasks"].as_array().unwrap();
    let refs: Vec<&str> = tasks
        .iter()
        .map(|task| task["clientRef"].as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["gate", "build", "release"]);
    assert_eq!(tasks[0]["role"], "reviewer");
    assert!(tasks[0].get("spaceId").is_none());
    assert_eq!(
        tasks[2]["dependencies"],
        json!([
            {"taskId": "build", "condition": "finished"},
            {"taskId": "@gate", "condition": "idle"}
        ])
    );
}

#[tokio::test]
async fn import_rejects_cycles_missing_variables_and_unknown_handles_without_requests() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let cyclic = temp_json(
        "bundle-cycle",
        r#"{"tasks": [
          {"clientRef":"a","handle":"a","title":"A","prompt":"p","dependsOn":["@b"]},
          {"clientRef":"b","handle":"b","title":"B","prompt":"p","dependsOn":["@a"]}
        ]}"#,
    );
    let (code, _, error) =
        ok_err(&["import", "--file", cyclic.path().to_str().unwrap()], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{error}");
    assert!(error.contains("cycle"), "{error}");
    assert!(hub.all().is_empty(), "a cycle never reaches the Hub");

    let templated = temp_json(
        "bundle-missing-var",
        r#"{"tasks":[{"title":"Release","prompt":"Ship {{version}}"}]}"#,
    );
    let (code, _, error) = ok_err(
        &["import", "--file", templated.path().to_str().unwrap()],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{error}");
    assert!(error.contains("missing bundle variable"), "{error}");
    assert!(error.contains("version"), "{error}");
    assert!(error.contains("--var version="), "{error}");
    assert!(
        hub.all().is_empty(),
        "a missing variable never reaches the Hub"
    );

    let (code, _, error) = ok_err(
        &[
            "import",
            "--file",
            templated.path().to_str().unwrap(),
            "--var",
            "version",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{error}");
    assert!(error.contains("KEY=VALUE"), "{error}");
    assert!(
        hub.all().is_empty(),
        "malformed --var is rejected before any request"
    );

    let unknown = temp_json(
        "bundle-unknown-handle",
        r#"{"tasks":[{"title":"T","prompt":"p","dependsOn":["@missing"]}]}"#,
    );
    let (code, _, error) = ok_err(
        &["import", "--file", unknown.path().to_str().unwrap()],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{error}");
    assert!(error.contains("unknown bundle handle"), "{error}");
    assert!(hub.all().is_empty());
}

#[tokio::test]
async fn dry_run_is_offline_and_prints_the_expanded_topological_plan() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let file = temp_json(
        "bundle-dry-run",
        r#"{
          "tasks": [
            {
              "clientRef": "publish", "role": "publisher",
              "title": "Publish {version}", "prompt": "Ship {{version}}",
              "dependsOn": ["@build"]
            },
            {
              "clientRef": "build", "handle": "build",
              "title": "Build {version}", "prompt": "Compile {version}"
            }
          ]
        }"#,
    );
    let path = file.path().to_str().unwrap();
    let (json_output, _) = ok(
        &[
            "--json",
            "import",
            "--file",
            path,
            "--var",
            "version=2.0",
            "--dry-run",
        ],
        &url,
    )
    .await;
    let report: Value = serde_json::from_str(&json_output).unwrap();
    assert_eq!(report["dryRun"], true);
    assert_eq!(report["valid"], true);
    assert_eq!(report["taskCount"], 2);
    let tasks = report["tasks"].as_array().unwrap();
    assert_eq!(tasks[0]["clientRef"], "build");
    assert_eq!(tasks[0]["title"], "Build 2.0");
    assert_eq!(tasks[1]["clientRef"], "publish");
    assert_eq!(tasks[1]["title"], "Publish 2.0");
    assert_eq!(tasks[1]["prompt"], "Ship 2.0");
    assert!(tasks[1].get("spaceId").is_none());
    assert_eq!(
        tasks[1]["dependencies"],
        json!([{"taskId": "@build", "condition": "finished"}])
    );

    // Even without any credential, dry-run validates locally and never contacts the Hub.
    let (code, human, error) = run(
        &[
            "import",
            "--file",
            path,
            "--var",
            "version=2.0",
            "--dry-run",
        ],
        Some(&url),
        None,
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{error}");
    assert!(human.contains("Dry run: valid"), "{human}");
    assert!(
        human.contains("1. Build 2.0 [clientRef=build, handle=build]"),
        "{human}"
    );
    assert!(
        human.contains("2. Publish 2.0 [clientRef=publish, role=publisher]"),
        "{human}"
    );
    assert!(human.contains("deps: @build (finished)"), "{human}");
    assert!(hub.all().is_empty(), "dry-run sends zero Hub requests");
}

#[tokio::test]
async fn import_and_dry_run_enforce_the_bundle_read_cap_before_utf8_decoding() {
    const MAX_BUNDLE_BYTES: usize = 1024 * 1024;

    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let body = r#"{"tasks":[{"title":"Limit","prompt":"P"}]}"#;
    let exact = temp_json(
        "bundle-at-limit",
        &format!("{body}{}", " ".repeat(MAX_BUNDLE_BYTES - body.len())),
    );
    let (output, _) = ok(
        &[
            "--json",
            "import",
            "--file",
            exact.path().to_str().unwrap(),
            "--dry-run",
        ],
        &url,
    )
    .await;
    let output: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["valid"], true);
    assert_eq!(output["taskCount"], 1);

    let oversized = tempfile::Builder::new()
        .prefix("myrlet-bundle-oversized-")
        .suffix(".json")
        .tempfile()
        .unwrap();
    std::fs::write(oversized.path(), vec![0xff; MAX_BUNDLE_BYTES + 1]).unwrap();
    let path = oversized.path().to_str().unwrap();
    for args in [
        vec!["import", "--file", path],
        vec!["--json", "import", "--file", path, "--dry-run"],
    ] {
        let (code, _, error) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(1u8), "{error}");
        assert!(error.contains("exceeds the 1048576-byte limit"), "{error}");
        assert!(
            !error.to_ascii_lowercase().contains("utf-8"),
            "the cap must be checked before UTF-8 conversion: {error}"
        );
        assert!(
            !error.contains("failed to decode"),
            "the cap must be checked before JSON parsing: {error}"
        );
        assert!(hub.all().is_empty(), "an oversized bundle reaches no Hub");
    }
}
