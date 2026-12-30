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
async fn import_preserves_epic_parent_role_tags_and_completion_policy_in_one_bundle() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let file = temp_json(
        "bundle-epic-child-tasks",
        r#"{
          "tasks": [
            {
              "clientRef": "api", "handle": "api", "parentTaskId": "R1DX502S605EFK24",
              "role": "backend", "tags": ["api", "release"],
              "title": "Implement API", "prompt": "Implement and verify the API.",
              "execution": {"completionPolicy": "manual"}
            },
            {
              "clientRef": "audit", "parentTaskId": "R1DX502S605EFK24",
              "dependsOn": "@api", "role": "auditor", "tags": ["audit", "release"],
              "title": "Audit API", "prompt": "Audit the API change.",
              "execution": {"completionPolicy": "auto"}
            }
          ]
        }"#,
    );

    let _ = ok(&["import", "--file", file.path().to_str().unwrap()], &url).await;
    let requests = hub.all();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.path, "/v1/task-bundles/import");
    let tasks = request.body["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0]["clientRef"], "api");
    assert_eq!(tasks[0]["parentTaskId"], "R1DX502S605EFK24");
    assert_eq!(tasks[0]["role"], "backend");
    assert_eq!(tasks[0]["tags"], json!(["api", "release"]));
    assert_eq!(tasks[0]["execution"]["completionPolicy"], "manual");
    assert_eq!(tasks[1]["clientRef"], "audit");
    assert_eq!(tasks[1]["parentTaskId"], "R1DX502S605EFK24");
    assert_eq!(
        tasks[1]["dependencies"],
        json!([
            {"taskId": "@api", "condition": "finished"}
        ])
    );
    assert_eq!(tasks[1]["role"], "auditor");
    assert_eq!(tasks[1]["tags"], json!(["audit", "release"]));
    assert_eq!(tasks[1]["execution"]["completionPolicy"], "auto");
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

    let duplicate = temp_yaml(
        "duplicate-dependency",
        "tasks:\n  - title: Audit\n    prompt: Check API\n    dependsOn: R1DX502S605EFK24\n    dependsOnIdle: R1DX502S605EFK24\n",
    );
    let (code, _, error) = ok_err(
        &["import", "--file", duplicate.path().to_str().unwrap()],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(error.contains("index 0"), "{error}");
    assert!(error.contains("dependencies must be unique"), "{error}");
    assert!(hub.all().is_empty());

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
async fn dry_run_orders_parent_and_dependency_edges_together() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let file = temp_json(
        "bundle-dry-run-parent-order",
        r#"{
          "tasks": [
            {
              "clientRef": "grandchild", "title": "Grandchild", "prompt": "p",
              "parentTaskId": "@child"
            },
            {
              "clientRef": "sibling", "title": "Sibling", "prompt": "p",
              "parentTaskId": "@root", "dependsOn": ["@child"]
            },
            {
              "clientRef": "child", "handle": "child", "title": "Child", "prompt": "p",
              "parentTaskId": "@root"
            },
            {
              "clientRef": "root", "handle": "root", "title": "Root", "prompt": "p"
            }
          ]
        }"#,
    );
    let (output, _) = ok(
        &[
            "--json",
            "import",
            "--file",
            file.path().to_str().unwrap(),
            "--dry-run",
        ],
        &url,
    )
    .await;
    let report: Value = serde_json::from_str(&output).unwrap();
    let tasks = report["tasks"].as_array().unwrap();
    let refs: Vec<&str> = tasks
        .iter()
        .map(|task| task["clientRef"].as_str().unwrap())
        .collect();
    assert_eq!(refs, vec!["root", "child", "grandchild", "sibling"]);
    assert_eq!(tasks[1]["parentTaskId"], "@root");
    assert_eq!(tasks[2]["parentTaskId"], "@child");
    assert_eq!(tasks[3]["parentTaskId"], "@root");
    assert_eq!(
        tasks[3]["dependencies"],
        json!([{"taskId": "@child", "condition": "finished"}])
    );
    assert!(hub.all().is_empty(), "dry-run sends zero Hub requests");
}

#[tokio::test]
async fn dry_run_rejects_parent_and_dependency_cycles_offline() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let cases = [
        (
            "mutual-parents",
            r#"{"tasks":[
              {"clientRef":"a","title":"A","prompt":"p","parentTaskId":"b"},
              {"clientRef":"b","title":"B","prompt":"p","parentTaskId":"a"}
            ]}"#,
            "cycle",
        ),
        (
            "dependency-cycle",
            r#"{"tasks":[
              {"clientRef":"a","handle":"a","title":"A","prompt":"p","dependsOn":["@b"]},
              {"clientRef":"b","handle":"b","title":"B","prompt":"p","dependsOnIdle":["@a"]}
            ]}"#,
            "cycle",
        ),
        (
            "parent-dependency-cycle",
            r#"{"tasks":[
              {"clientRef":"parent","handle":"parent","title":"Parent","prompt":"p",
               "dependsOn":["@child"]},
              {"clientRef":"child","handle":"child","title":"Child","prompt":"p",
               "parentTaskId":"@parent"}
            ]}"#,
            "cycle",
        ),
        (
            "self-parent",
            r#"{"tasks":[
              {"clientRef":"a","handle":"a","title":"A","prompt":"p","parentTaskId":"@a"}
            ]}"#,
            "own parent",
        ),
        (
            "self-dependency",
            r#"{"tasks":[
              {"clientRef":"a","title":"A","prompt":"p","dependsOn":["a"]}
            ]}"#,
            "cycle",
        ),
    ];
    for (name, document, expected_error) in cases {
        let file = temp_json(&format!("bundle-dry-run-cycle-{name}"), document);
        let (code, stdout, error) = ok_err(
            &[
                "--json",
                "import",
                "--file",
                file.path().to_str().unwrap(),
                "--dry-run",
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(1u8), "{name}: {error}");
        assert!(
            error.contains(expected_error),
            "{name}: expected {expected_error:?} in {error}"
        );
        assert!(
            stdout.is_empty(),
            "{name}: dry-run printed a report: {stdout}"
        );
    }
    assert!(
        hub.all().is_empty(),
        "dry-run cycle validation must stay offline"
    );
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

    let (imported, _) = ok(
        &[
            "--json",
            "import",
            "--file",
            exact.path().to_str().unwrap(),
            "--idempotency-key",
            "bundle-at-limit",
        ],
        &url,
    )
    .await;
    let imported: Value = serde_json::from_str(&imported).unwrap();
    assert_eq!(imported["eligibleTaskIds"], json!(["R1DX502S605EFK24"]));
    let accepted_requests = hub.all().len();
    assert_eq!(accepted_requests, 1);
    assert_eq!(hub.all()[0].body["tasks"][0]["title"], "Limit");

    let oversized_valid = temp_json(
        "bundle-over-limit-valid-json",
        &format!("{body}{}", " ".repeat(MAX_BUNDLE_BYTES + 1 - body.len())),
    );
    let oversized_invalid = tempfile::Builder::new()
        .prefix("myrlet-bundle-oversized-")
        .suffix(".json")
        .tempfile()
        .unwrap();
    std::fs::write(oversized_invalid.path(), vec![0xff; MAX_BUNDLE_BYTES + 1]).unwrap();
    let yaml = "tasks:\n  - title: Limit\n    prompt: P\n";
    let oversized_yaml = temp_yaml(
        "bundle-over-limit-yaml",
        &format!("{yaml}{}", " ".repeat(MAX_BUNDLE_BYTES + 1 - yaml.len())),
    );

    for (label, path) in [
        ("valid JSON", oversized_valid.path()),
        ("non-UTF-8 bytes", oversized_invalid.path()),
        ("valid YAML", oversized_yaml.path()),
    ] {
        let path = path.to_str().unwrap();
        for args in [
            vec!["import", "--file", path],
            vec!["--json", "import", "--file", path, "--dry-run"],
        ] {
            let (code, _, error) = ok_err(&args, &url).await;
            assert_eq!(code, ExitCode::from(1u8), "{label}: {error}");
            assert!(
                error.contains("exceeds the 1048576-byte limit"),
                "{label}: {error}"
            );
            assert!(
                !error.to_ascii_lowercase().contains("utf-8"),
                "{label}: the cap must be checked before UTF-8 conversion: {error}"
            );
            assert!(
                !error.contains("failed to decode"),
                "{label}: the cap must be checked before JSON parsing: {error}"
            );
            assert_eq!(
                hub.all().len(),
                accepted_requests,
                "{label}: an oversized bundle reaches no Hub"
            );
        }
    }
}
