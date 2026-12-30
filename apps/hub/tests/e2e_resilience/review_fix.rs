//! The Owner-driven Review/Fix lifecycle over real `hub`, `worker`, and `myrlet` processes.
//!
//! Two manual Tasks run as two distinct live scripted native executions on one two-Slot
//! Worker. An authorized Owner drives three Rounds on each: inspect every durable Round
//! Result and Progress snapshot, the per-Round usage, the Task Result append/replace, a
//! stale `--after-round` guard, request-ID correlated Idle waits, and a graceful Close.
//! Each Task keeps one claim from `starting` through `idle` until Finish proves release.
//!
//! The fixture is a Claude Stream JSON Harness: it settles one native turn per user message
//! without provider access, so every Round boundary is a real Worker-observed Idle.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

use crate::fixtures::clear_trust_gates;
use crate::fixtures::write_worker_yaml;
use crate::harness::{
    binaries, cli, enroll_and_pair, poll, register_capability, run_cli_once, shutdown,
    spawn_daemon, start_hub, start_hub_with_config, write_script, ChildGuard, Cli, SHARED_BOUNDARY,
};

/// The scripted native execution: one settled turn per user message.
///
/// Each turn is one Round: it emits the canonical final assistant output, writes its own
/// Round-local Progress snapshot and the Task-wide Result, reconciles both through the
/// documented CLI, then emits the native `result` record carrying that turn's usage.
const HARNESS: &str = r#"#!/bin/sh
set -eu
task=""
turn=0
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      # The first user message is the startup prompt: `Run myrlet context <task>.`
      if [ -z "$task" ]; then
        task="$(printf '%s\n' "$line" | sed -n 's/.*Run myrlet context \([A-Za-z0-9]*\)\..*/\1/p')"
        [ -n "$task" ] || { echo "no Task ID in the startup prompt" >&2; exit 1; }
        umask 077
      fi
      turn=$((turn + 1))
      # Emit execution evidence before looking up the open Round. The Worker follows
      # stdout asynchronously, so wait for this exact path with a bounded deadline.
      text="REVIEWFIX-MARKER $task round $turn"
      printf '{"type":"system","subtype":"init","session_id":"%s"}\n' "$task"
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"%s"}]},"session_id":"%s"}\n' "$text" "$task"
      tries=0
      while :; do
        context="$("$MYRLET_CLI" context "$task")"
        progress="$(printf '%s\n' "$context" | sed -n 's/^Progress file: //p' | head -n 1)"
        case "$progress" in */rounds/"$turn"/progress.json) break ;; esac
        tries=$((tries + 1))
        [ "$tries" -lt 100 ] || exit 2
        sleep 0.05
      done
      result_file="$(printf '%s\n' "$context" | sed -n 's/^Result file: //p' | head -n 1)"
      printf '{"progress":[{"index":1,"title":"round %d step","status":"done","estimateMin":1}]}' "$turn" > "$progress"
      case "$turn" in
        1) printf '# Review %s\n\n- round 1\n' "$task" > "$result_file" ;;
        2) printf -- '- round 2 appended\n' >> "$result_file" ;;
        *) printf '# Review %s final\n' "$task" > "$result_file" ;;
      esac
      "$MYRLET_CLI" --json progress "$task" >/dev/null
      "$MYRLET_CLI" --json result "$task" >/dev/null
      # 3. Settle the native turn with its own attributed usage.
      in=$((turn * 100))
      out=$((turn * 10))
      printf '{"type":"result","subtype":"success","is_error":false,"result":"%s","session_id":"%s","usage":{"input_tokens":%d,"output_tokens":%d,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}\n' "$text" "$task" "$in" "$out"
      ;;
  esac
done
"#;

fn worker_yaml(hub_url: &str, harness: &Path) -> String {
    format!(
        "hub: '{hub_url}'\nslots: 2\ncapabilities: [review]\nexecutors:\n  - kind: claude\n    path: '{}'\n",
        harness.display()
    )
}

/// The Owner uses a paired Worker home without the administrative credential.
struct Owner<'a> {
    cli: Cli<'a>,
}

impl Owner<'_> {
    fn run(&self, args: &[&str]) -> Value {
        let (code, value) = self.try_run(args);
        assert_eq!(code, 0, "owner {args:?}: {value}");
        value
    }

    fn try_run(&self, args: &[&str]) -> (i32, Value) {
        let output = Command::new(self.cli.bin)
            .arg("--json")
            .args(args)
            .env_remove("MYRLET_ADMIN_TOKEN")
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env("MYRLET_HOME", self.cli.home)
            .env("MYRLET_HUB_URL", self.cli.hub_url)
            .stdin(Stdio::null())
            .output()
            .expect("run owner myrlet cli");
        (
            output.status.code().unwrap_or(-1),
            serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
                panic!("{args:?}: {}", String::from_utf8_lossy(&output.stderr))
            }),
        )
    }

    fn show(&self, id: &str) -> Value {
        self.run(&["show", id])
    }

    /// One Round detail through the Owner credential.
    fn round(&self, id: &str, number: u32) -> Value {
        self.run(&["show", id, "--round", &number.to_string()])
    }

    /// The ascending durable Round history through the Owner credential.
    fn rounds(&self, id: &str) -> Value {
        self.run(&["rounds", id])
    }

    /// The Task-wide Markdown Result (distinct from any Round Result).
    fn result(&self, id: &str) -> Value {
        self.show(id)["task"]["deliverable"]["result"]["markdown"].clone()
    }

    fn watch(&self, id: &str, condition: &[&str], timeout: &str) -> Value {
        let mut args = vec!["watch", id];
        args.extend_from_slice(condition);
        args.extend(["--timeout", timeout]);
        self.run(&args)
    }
}

/// Every durable fact one settled Round must expose for `task`/`round`.
///
/// `request_id` is the exact accepted idle input that started the Round, or `None` for the
/// initial launch. Re-read the original message and Progress even after later Rounds.
fn assert_round(owner: &Owner<'_>, task: &str, round: u32, request_id: Option<&str>) -> Value {
    let detail = owner.round(task, round);
    assert_eq!(detail["taskId"], json!(task), "detail: {detail}");
    assert_eq!(detail["number"], json!(round), "detail: {detail}");
    assert_eq!(detail["reason"], "idle", "detail: {detail}");
    assert_eq!(detail["hasResult"], true, "detail: {detail}");
    assert_eq!(
        detail["requestId"],
        request_id.map_or(Value::Null, |id| json!(id)),
        "the Round names the exact input that began it: {detail}"
    );
    // Round Result is this Round's actual final output, never carried over.
    assert_eq!(
        detail["result"],
        format!("REVIEWFIX-MARKER {task} round {round}")
    );
    // Round-local Progress is the latest snapshot of this Round.
    assert_eq!(
        detail["progress"][0]["title"],
        json!(format!("round {round} step")),
        "Round {round} Progress: {detail}"
    );
    assert_eq!(detail["progress"][0]["status"], "done");
    assert_eq!(detail["completedSteps"], 1, "detail: {detail}");
    assert_eq!(detail["knownSteps"], 1, "detail: {detail}");
    // Usage is attributed per Round; unknown is never zero.
    assert_eq!(
        detail["usage"]["inputTokens"],
        json!(u64::from(round) * 100),
        "Round {round} attributed input usage: {detail}"
    );
    assert_eq!(
        detail["usage"]["outputTokens"],
        json!(u64::from(round) * 10),
        "Round {round} attributed output usage: {detail}"
    );
    detail
}

fn start_owner_worker(
    admin: &Cli<'_>,
    worker_bin: &Path,
    home: &Path,
    harness: &Path,
) -> (ChildGuard, String) {
    let hub_url = admin.hub_url;
    let cli_bin = admin.bin;
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(admin, "review");

    enroll_and_pair(admin, worker_bin, home, hub_url);
    write_worker_yaml(home, &worker_yaml(hub_url, harness));
    run_cli_once(cli_bin, home, &["check", "config"]);
    let cli_path = cli_bin.to_str().expect("cli path");
    let worker = spawn_daemon(
        worker_bin,
        &[
            ("MYRLET_HOME", env_home),
            ("MYRLET_CLI", cli_path),
            SHARED_BOUNDARY,
        ],
    );
    poll("worker online", Duration::from_secs(10), || {
        (crate::harness::worker_json(admin)["online"] == json!(true)).then_some(())
    });
    clear_trust_gates(admin);

    // A separate Owner home holds the owner-tier Worker credential, with no Admin token:
    // every read and Task management write below is authorized by Task ownership alone.
    let worker_id = crate::harness::worker_json(admin)["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    admin.run(&[
        "--json",
        "update",
        &format!("worker:{worker_id}"),
        "--permission-tier",
        "owner",
    ]);
    (worker, worker_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_drives_three_round_review_fix_on_two_manual_live_tasks() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let harness = write_script(directory.path(), "reviewfix.sh", HARNESS);
    let hub_home = directory.path().join("hub");
    protocol::ensure_private_dir(&hub_home).unwrap();
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &hub_home).await;
    let admin = cli(&cli_bin, &hub_home, &hub_url);
    let (mut worker, worker_id) = start_owner_worker(&admin, &worker_bin, &home, &harness);
    let owner = Owner {
        cli: cli(&cli_bin, &home, &hub_url),
    };
    let submit = |role: &str, prompt: &str| {
        let receipt = owner.run(&[
            "submit",
            "--idempotency-key",
            role,
            "--title",
            role,
            "--prompt",
            prompt,
            "--capability",
            "review",
            "--completion-policy",
            "manual",
            "--timeout-seconds",
            "300",
        ]);
        assert_eq!(receipt["ownerWorkerId"], worker_id);
        let id = receipt["id"].as_str().unwrap().to_owned();
        let (code, result) = owner.try_run(&["watch", &id, "--until", "idle", "--timeout", "15"]);
        let state = owner.show(&id);
        assert_eq!(
            code,
            0,
            "{result}: status={} rounds={} online={} control={}",
            state["task"]["status"],
            state["task"]["rounds"],
            state["task"]["workerOnline"],
            state["task"]["controlAvailable"]
        );
        assert_eq!(result["outcome"], "idle");
        let task = owner.show(&id)["task"].clone();
        assert!(task["claimReleasedAtMs"].is_null());
        assert_eq!(task["controlAvailable"], true);
        assert_eq!(task["workerOnline"], true);
        assert_round(&owner, &id, 1, None);
        assert_eq!(owner.result(&id), format!("# Review {id}\n\n- round 1\n"));
        (id, task["slotId"].clone())
    };
    let (dev, dev_slot) = submit("Developer", "Implement the change");
    let first = owner.round(&dev, 1);
    let (reviewer, rev_slot) = submit(
        "Reviewer",
        &format!("Review {}", first["result"].as_str().unwrap()),
    );
    assert_ne!(dev_slot, rev_slot);
    let append = |id: &str, prior: u32, message: String| {
        let next = prior + 1;
        let request = format!("{id}-{next}");
        let receipt = owner.run(&[
            "append",
            id,
            "--message",
            &message,
            "--request-id",
            &request,
            "--after-round",
            &prior.to_string(),
            "--wait",
            "--timeout",
            "40",
        ]);
        assert_eq!(receipt["outcome"], "settled", "{receipt}");
        assert_eq!(receipt["requestId"], request);
        assert_eq!(receipt["round"], next);
        assert_eq!(
            owner.watch(id, &["--round", &next.to_string()], "10")["outcome"],
            "round"
        );
        let round = assert_round(&owner, id, next, Some(&request));
        let expected = if next == 2 {
            format!("# Review {id}\n\n- round 1\n- round 2 appended\n")
        } else {
            format!("# Review {id} final\n")
        };
        assert_eq!(owner.result(id), expected);
        round["result"].as_str().unwrap().to_owned()
    };
    let mut findings = owner.round(&reviewer, 1)["result"]
        .as_str()
        .unwrap()
        .to_owned();
    for prior in 1..=2 {
        let revised = append(&dev, prior, format!("Fix these findings: {findings}"));
        findings = append(&reviewer, prior, format!("Review this revision: {revised}"));
    }
    let (code, stale) =
        owner.try_run(&["append", &dev, "--message", "stale", "--after-round", "1"]);
    assert_ne!(code, 0);
    assert_eq!(stale["outcome"], "rejected");
    assert_eq!(stale["reason"], "roundMismatch");
    for id in [&dev, &reviewer] {
        assert_eq!(owner.run(&["close", id])["outcome"], "accepted");
    }
    for (id, slot) in [(&dev, dev_slot), (&reviewer, rev_slot)] {
        assert_eq!(owner.watch(id, &[], "30")["outcome"], "terminal");
        let task = owner.show(id)["task"].clone();
        assert_eq!(task["status"], "finished");
        assert_eq!(task["slotId"], slot);
        assert!(task["claimReleasedAtMs"].is_number());
        assert!(task["rounds"]["current"].is_null());
        for key in ["observed", "settled", "completedSteps", "knownSteps"] {
            assert_eq!(task["rounds"][key], 3, "{task}");
        }
        assert_eq!(task["rounds"]["usage"]["inputTokens"], 600);
        assert_eq!(task["rounds"]["usage"]["outputTokens"], 60);
        let page = owner.rounds(id);
        assert!(page["nextAfter"].is_null());
        assert_eq!(page["rounds"].as_array().unwrap().len(), 3);
        for n in 1..=3 {
            assert_eq!(page["rounds"][n - 1]["number"], n);
            let request = (n > 1).then(|| format!("{id}-{n}"));
            assert_round(&owner, id, n as u32, request.as_deref());
        }
    }
    assert_eq!(crate::harness::worker_json(&admin)["activeTasks"], 0);
    shutdown(&mut worker.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_answers_webhook_decision_and_resumes_originating_task() {
    use axum::{routing::post, Json, Router};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    let hook = Router::new().route(
        "/",
        post(move |Json(event): Json<Value>| async move {
            tx.send(event).unwrap();
        }),
    );
    let receiver = tokio::spawn(async move { axum::serve(listener, hook).await.unwrap() });

    let (hub_bin, worker_bin, cli_bin) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let hub_home = dir.path().join("hub");
    protocol::ensure_private_dir(&home).unwrap();
    protocol::ensure_private_dir(&hub_home).unwrap();
    let config = format!("webhooks:\n  - id: owner\n    url: http://{address}/\n    events: [inbox.attention_required]\n");
    let (mut hub, port) = start_hub_with_config(&hub_bin, &hub_home, &config).await;
    let url = crate::harness::hub_url(port);
    let admin = cli(&cli_bin, &hub_home, &url);
    // The test credential bootstrap creates the database without the default Hub prompt.
    let prompt = dir.path().join("hub.md");
    std::fs::write(&prompt, "Review release decisions.").unwrap();
    admin.run(&[
        "--json",
        "update",
        "prompt:hub",
        "--file",
        prompt.to_str().unwrap(),
    ]);
    let script = write_script(
        dir.path(),
        "decision.sh",
        r#"#!/bin/sh
set -eu
while IFS= read -r line; do
  case "$line" in
    *'Run myrlet context '*)
      task="$(printf '%s\n' "$line" | sed -n 's/.*Run myrlet context \([A-Za-z0-9]*\)\..*/\1/p')"
      "$MYRLET_CLI" create message --task-id "$task" --message "Publish?" \
        --intent decision --choice A=Hold --choice B=Publish >/dev/null
      result=waiting ;;
    *'choice B (Publish)'*) result=published ;;
    *) continue ;;
  esac
  printf '{"type":"assistant","message":{"content":[{"type":"text","text":"%s"}]}}\n' "$result"
  printf '{"type":"result","subtype":"success","is_error":false,"result":"%s"}\n' "$result"
done
"#,
    );
    let (mut worker, _) = start_owner_worker(&admin, &worker_bin, &home, &script);
    let owner = Owner {
        cli: cli(&cli_bin, &home, &url),
    };
    let task = owner.run(&[
        "submit",
        "--title",
        "Release",
        "--prompt",
        "Ask first",
        "--completion-policy",
        "manual",
    ]);
    let id = task["id"].as_str().unwrap();
    let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
        .await
        .expect("decision webhook")
        .unwrap();
    assert_eq!(event["name"], "inbox.attention_required");
    let data = &event["data"];
    assert_eq!(data["attention_kind"], "decision_request");
    assert_eq!(data["task_id"], id);
    let space = data["space_id"].as_str().unwrap();
    let hint = event["onboardingHint"].as_str().unwrap();
    assert!(hint.contains(&format!("myrlet brief --space {space}")));
    assert!(hint.contains("myrlet show prompt:owner"));
    let brief = owner.run(&["brief", "--space", space]);
    assert_eq!(brief["hubPrompt"]["text"], "Review release decisions.");

    // The webhook can arrive before the first turn settles.
    owner.watch(id, &["--round", "1"], "15");
    let target = format!("message:{}", data["message_id"].as_str().unwrap());
    let answered = owner.run(&["answer", &target, "--choice-id", "B"]);
    assert_eq!(answered["taskId"], id);
    assert_eq!(answered["answer"]["choiceId"], "B");
    assert_eq!(answered["answer"]["appendResult"]["outcome"], "accepted");
    owner.watch(id, &["--round", "2"], "15");
    assert_eq!(owner.round(id, 2)["result"], "published");
    owner.run(&["close", id]);
    owner.watch(id, &[], "15");
    shutdown(&mut worker.0, "worker");
    shutdown(&mut hub.0, "hub");
    receiver.abort();
}
