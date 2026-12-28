//! Worker-launched Harness identity selection with a shared `MYRLET_HOME`.
//!
//! When a Hub and Worker share one data root, both the operator's readable Admin
//! `credentials.json` and the Worker's `worker/credentials.json` exist. A Harness launched by
//! that Worker must still act as its claiming Worker: send Inbox messages only for its own
//! claimed Task, attribute the sender correctly, and fail closed with no Admin fallback when
//! its Worker credential is unusable. Ordinary operator Admin CLI behavior outside the
//! Harness is unchanged.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::fixtures::{shell_quote, show, show_status, submit_task};
use crate::harness::{
    binaries, cli, enroll_and_pair, poll, register_capability, spawn_daemon, start_hub,
    write_script, Cli, ADMIN_TOKEN, SHARED_BOUNDARY,
};

fn read_worker_id(home: &Path) -> String {
    let text = std::fs::read_to_string(home.join("worker/credentials.json")).expect("worker creds");
    let document: Value = serde_json::from_str(&text).expect("credential json");
    document["credentials"]["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned()
}

fn worker_online(admin: &Cli<'_>, worker_id: &str) -> bool {
    admin.run(&["--json", "list", "workers"])["workers"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|worker| worker["workerId"].as_str() == Some(worker_id) && worker["online"] == true)
}

/// The daemons bridge dependency logs to tracing. Even TRACE must not print the
/// serialized upgrade request (Authorization) or wire frames (welcome token).
#[test]
fn wire_tracing_keeps_session_credentials_private() {
    use crate::harness::{
        free_port, hub_url, prepare_seeded_home, shutdown, write_hub_yaml, ChildGuard,
    };
    use std::io::{BufRead, BufReader};

    let (hub, worker, myrlet) = binaries();
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let start = |bin: &Path, marker: &'static str| {
        let mut child = ChildGuard(
            Command::new(bin)
                .env("MYRLET_HOME", home)
                .env(SHARED_BOUNDARY.0, SHARED_BOUNDARY.1)
                .env("RUST_LOG", "hub=info,worker=info,tungstenite=trace")
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let output = child.0.stdout.take().unwrap();
        let (ready, started) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut private = true;
            for line in BufReader::new(output).lines() {
                let line = line.unwrap();
                private &= !line.to_lowercase().contains("authorization: bearer")
                    && !line.contains("connectionId")
                    && !line.contains("payload: 0x");
                if line.contains(marker) {
                    let _ = ready.try_send(());
                }
            }
            private
        });
        started.recv_timeout(Duration::from_secs(10)).expect(marker);
        (child, reader)
    };
    let port = free_port();
    let url = hub_url(port);
    write_hub_yaml(home, port);
    prepare_seeded_home(home, &url);
    let (mut server, hub_logs) = start(&hub, "myrlet hub listening");
    enroll_and_pair(&cli(&myrlet, home, &url), &worker, home, &url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        format!("hub: '{url}'\nslots: 0\nexecutors: []\n").as_bytes(),
    )
    .unwrap();
    let (mut client, worker_logs) = start(&worker, "worker session established");
    shutdown(&mut client.0, "worker");
    shutdown(&mut server.0, "hub");
    assert!(worker_logs.join().unwrap(), "Worker exposed wire data");
    assert!(hub_logs.join().unwrap(), "Hub exposed wire data");
}

fn raw_cli(
    bin: &Path,
    home: &Path,
    hub_url: &str,
    args: &[&str],
    extras: &[(&str, &str)],
) -> Output {
    let mut command = Command::new(bin);
    command
        .args(args)
        .env("MYRLET_HOME", home)
        .env("MYRLET_HUB_URL", hub_url)
        .env_remove("MYRLET_ADMIN_TOKEN")
        .env_remove("MYRLET_CREDENTIAL_MODE")
        .stdin(Stdio::null());
    for (key, value) in extras {
        command.env(key, value);
    }
    command.output().expect("run myrlet cli")
}

struct ScriptPaths<'a> {
    cli: &'a Path,
    foreign_task: &'a str,
    whoami: &'a Path,
    whoami_err: &'a Path,
    mode: &'a Path,
    own_out: &'a Path,
    own_err: &'a Path,
    own_code: &'a Path,
    foreign_out: &'a Path,
    foreign_err: &'a Path,
    foreign_code: &'a Path,
    nofallback_out: &'a Path,
    nofallback_err: &'a Path,
    nofallback_code: &'a Path,
    admin_only_home: &'a Path,
    hub_url: &'a str,
}

fn harness_script(paths: &ScriptPaths<'_>) -> String {
    let template = r#"#!/bin/sh
set -u
task=""
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      if [ -z "$task" ]; then
        task="$(printf '%s\n' "$line" | sed -n 's/.*Run myrlet context \([A-Za-z0-9]*\)\..*/\1/p')"
        [ -n "$task" ] || { echo "no Task ID in startup prompt" >&2; exit 1; }
        printf '%s' "$MYRLET_CREDENTIAL_MODE" > MODE_PATH
        CLI_PATH --json whoami > WHOAMI_PATH 2> WHOAMI_ERR
        own_code=0
        CLI_PATH --json create message --task-id "$task" --message 'Inbox identity check' \
          --idempotency-key 'cred-mode-own' > OWN_OUT 2> OWN_ERR || own_code=$?
        printf '%s\n' "$own_code" > OWN_CODE
        foreign_code=0
        CLI_PATH --json create message --task-id 'FOREIGN_TASK' --message 'foreign attempt' \
          --idempotency-key 'cred-mode-foreign' > FOREIGN_OUT 2> FOREIGN_ERR || foreign_code=$?
        printf '%s\n' "$foreign_code" > FOREIGN_CODE
        nofallback_code=0
        MYRLET_HOME=ADMIN_ONLY_HOME MYRLET_HUB_URL=@HUB_URL@ MYRLET_CREDENTIAL_MODE=worker \
          MYRLET_ADMIN_TOKEN=@ADMIN_TOKEN@ CLI_PATH --json list tasks \
          > NOFALLBACK_OUT 2> NOFALLBACK_ERR || nofallback_code=$?
        printf '%s\n' "$nofallback_code" > NOFALLBACK_CODE
      fi
      printf '{"type":"system","subtype":"init","session_id":"%s"}\n' "$task"
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"credential-mode scenario"}]},"session_id":"%s"}\n' "$task"
      printf '{"type":"result","subtype":"success","is_error":false,"result":"credential-mode scenario","session_id":"%s","usage":{"input_tokens":1,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}\n' "$task"
      ;;
  esac
done
"#;
    template
        .replace("CLI_PATH", &shell_quote(paths.cli))
        .replace("FOREIGN_TASK", paths.foreign_task)
        .replace("MODE_PATH", &shell_quote(paths.mode))
        .replace("WHOAMI_PATH", &shell_quote(paths.whoami))
        .replace("WHOAMI_ERR", &shell_quote(paths.whoami_err))
        .replace("OWN_OUT", &shell_quote(paths.own_out))
        .replace("OWN_ERR", &shell_quote(paths.own_err))
        .replace("OWN_CODE", &shell_quote(paths.own_code))
        .replace("FOREIGN_OUT", &shell_quote(paths.foreign_out))
        .replace("FOREIGN_ERR", &shell_quote(paths.foreign_err))
        .replace("FOREIGN_CODE", &shell_quote(paths.foreign_code))
        .replace("NOFALLBACK_OUT", &shell_quote(paths.nofallback_out))
        .replace("NOFALLBACK_ERR", &shell_quote(paths.nofallback_err))
        .replace("NOFALLBACK_CODE", &shell_quote(paths.nofallback_code))
        .replace("ADMIN_ONLY_HOME", &shell_quote(paths.admin_only_home))
        .replace("@HUB_URL@", &format!("'{}'", paths.hub_url))
        .replace("@ADMIN_TOKEN@", &format!("'{}'", ADMIN_TOKEN))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_home_harness_uses_worker_identity_and_never_falls_back_to_admin() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("shared-home");
    let other_home = directory.path().join("other-worker-home");
    protocol::ensure_private_dir(&home).expect("shared home");
    protocol::ensure_private_dir(&other_home).expect("other worker home");

    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let admin = cli(&cli_bin, &home, &hub_url);
    register_capability(&admin, "cred-first");
    register_capability(&admin, "cred-second");
    assert!(
        home.join("credentials.json").is_file(),
        "the shared home must contain a readable root Admin credential"
    );

    // Worker 1 shares the Hub data root; Worker 2 uses an isolated home and claims the
    // foreign Task so Worker 1 cannot send for it.
    enroll_and_pair(&admin, &worker_bin, &home, &hub_url);
    enroll_and_pair(&admin, &worker_bin, &other_home, &hub_url);
    let worker1_id = read_worker_id(&home);
    let worker2_id = read_worker_id(&other_home);
    admin.run(&["--json", "approve", &format!("worker:{worker1_id}")]);
    admin.run(&["--json", "approve", &format!("worker:{worker2_id}")]);

    protocol::write_private_file_atomic(
        &other_home.join("worker/worker.yaml"),
        format!(
            "hub: '{hub_url}'\nslots: 1\ncapabilities: [cred-second]\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', 'sleep 60']\n"
        )
        .as_bytes(),
    )
    .expect("other worker yaml");
    let mut other_worker = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", other_home.to_str().unwrap())],
    );
    poll("second worker online", Duration::from_secs(10), || {
        worker_online(&admin, &worker2_id).then_some(())
    });

    let foreign_task = submit_task(
        &admin,
        "cred-foreign",
        "Foreign claimed task",
        "owned by the other worker",
        "cred-second",
        Some(20),
    );
    poll(
        "foreign task claimed by worker 2",
        Duration::from_secs(15),
        || {
            let shown = show(&admin, &foreign_task);
            (show_status(&shown) == "running"
                && shown["task"]["claimedWorkerId"].as_str() == Some(worker2_id.as_str()))
            .then_some(())
        },
    );

    // A synthetic Admin-only home proves a missing Worker credential cannot fall back to a
    // readable root-level Admin file or an inherited MYRLET_ADMIN_TOKEN in Worker mode.
    let admin_only_home = directory.path().join("admin-only-home");
    protocol::ensure_private_dir(&admin_only_home).expect("admin-only home");
    protocol::save_admin_credentials(
        &admin_only_home.join("credentials.json"),
        &protocol::AdminCredentials {
            hub_origin: hub_url.clone(),
            credential_id: "adm_test".to_owned(),
            tier: None,
            token: ADMIN_TOKEN.to_owned(),
        },
    )
    .expect("admin-only credential");

    let whoami_path = directory.path().join("whoami.json");
    let mode_path = directory.path().join("mode.txt");
    let own_out = directory.path().join("own.json");
    let own_err = directory.path().join("own.err");
    let whoami_err = directory.path().join("whoami.err");
    let own_code_path = directory.path().join("own.code");
    let foreign_out = directory.path().join("foreign.json");
    let foreign_err = directory.path().join("foreign.err");
    let foreign_code_path = directory.path().join("foreign.code");
    let nofallback_out = directory.path().join("nofallback.json");
    let nofallback_err = directory.path().join("nofallback.err");
    let nofallback_code_path = directory.path().join("nofallback.code");
    let script = write_script(
        directory.path(),
        "credential-mode-harness.sh",
        &harness_script(&ScriptPaths {
            cli: &cli_bin,
            foreign_task: &foreign_task,
            whoami: &whoami_path,
            whoami_err: &whoami_err,
            mode: &mode_path,
            own_out: &own_out,
            own_err: &own_err,
            own_code: &own_code_path,
            foreign_out: &foreign_out,
            foreign_err: &foreign_err,
            foreign_code: &foreign_code_path,
            nofallback_out: &nofallback_out,
            nofallback_err: &nofallback_err,
            nofallback_code: &nofallback_code_path,
            admin_only_home: &admin_only_home,
            hub_url: &hub_url,
        }),
    );
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        format!(
            "hub: '{hub_url}'\nslots: 1\ncapabilities: [cred-first]\nexecutors:\n  - kind: claude\n    path: '{}'\n",
            script.display()
        )
        .as_bytes(),
    )
    .expect("worker yaml");
    let mut worker = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("shared-home worker online", Duration::from_secs(10), || {
        worker_online(&admin, &worker1_id).then_some(())
    });

    let task = submit_task(
        &admin,
        "cred-own",
        "Worker credential mode",
        "check inbox identity",
        "cred-first",
        None,
    );
    poll("harness files written", Duration::from_secs(20), || {
        (own_code_path.exists()
            && foreign_code_path.exists()
            && nofallback_code_path.exists()
            && mode_path.exists())
        .then_some(())
    });
    poll("own task finished", Duration::from_secs(20), || {
        (show_status(&show(&admin, &task)) == "finished").then_some(())
    });

    assert_eq!(
        std::fs::read_to_string(&mode_path).expect("mode file"),
        "worker",
        "the Worker must pass the explicit credential mode to the Harness"
    );
    let whoami: Value =
        serde_json::from_slice(&std::fs::read(&whoami_path).expect("whoami output"))
            .unwrap_or_else(|_| {
                panic!(
                    "whoami stderr: {}",
                    std::fs::read_to_string(&whoami_err).unwrap_or_default()
                )
            });
    assert_eq!(
        whoami["credentialSource"].as_str(),
        Some("worker/credentials.json"),
        "{whoami}"
    );
    assert!(
        whoami["credentialId"].is_null(),
        "Worker mode must not label the Worker ID as an Admin credentialId: {whoami}"
    );
    assert_eq!(
        whoami["workerId"].as_str(),
        Some(worker1_id.as_str()),
        "{whoami}"
    );
    assert_eq!(
        whoami["hubOrigin"].as_str(),
        Some(hub_url.as_str()),
        "{whoami}"
    );

    assert_eq!(
        std::fs::read_to_string(&own_code_path)
            .expect("own code")
            .trim(),
        "0",
        "own message stderr: {}",
        std::fs::read_to_string(&own_err).unwrap_or_default()
    );
    let own: Value =
        serde_json::from_slice(&std::fs::read(&own_out).expect("own output")).expect("own json");
    assert_eq!(own["taskId"].as_str(), Some(task.as_str()), "{own}");
    assert_eq!(
        own["senderWorkerId"].as_str(),
        Some(worker1_id.as_str()),
        "{own}"
    );
    assert_eq!(
        own["markdown"].as_str(),
        Some("Inbox identity check"),
        "{own}"
    );
    let message_id = own["id"].as_str().expect("message id");
    let stored = admin.run(&["--json", "show", &format!("message:{message_id}")]);
    assert_eq!(stored["taskId"].as_str(), Some(task.as_str()), "{stored}");
    assert_eq!(
        stored["senderWorkerId"].as_str(),
        Some(worker1_id.as_str()),
        "{stored}"
    );

    assert_ne!(
        std::fs::read_to_string(&foreign_code_path)
            .expect("foreign code")
            .trim(),
        "0",
        "a Worker must not send for another Worker's claimed Task"
    );
    let page = admin.run(&["--json", "list", "messages", "--limit", "20"]);
    let messages = page["messages"].as_array().expect("messages");
    assert!(
        messages
            .iter()
            .all(|message| message["taskId"].as_str() != Some(foreign_task.as_str())),
        "the foreign attempt must leave no stored message: {page}"
    );

    assert_ne!(
        std::fs::read_to_string(&nofallback_code_path)
            .expect("nofallback code")
            .trim(),
        "0",
        "a missing Worker credential must fail instead of using Admin"
    );
    let nofallback_err = std::fs::read_to_string(&nofallback_err).expect("no-fallback stderr");
    assert!(
        nofallback_err.contains("MYRLET_CREDENTIAL_MODE=worker"),
        "clear Worker-mode failure expected: {nofallback_err}"
    );
    assert!(
        std::fs::read(&nofallback_out)
            .unwrap_or_default()
            .is_empty(),
        "no Admin-authorized result may be written"
    );

    // Outside the Harness, the same shared home still selects the readable root-level Admin
    // credential without any mode variable or Admin override; Admin reads work and Admin
    // Inbox sends remain forbidden.
    let admin_whoami = raw_cli(&cli_bin, &home, &hub_url, &["--json", "whoami"], &[]);
    assert!(
        admin_whoami.status.success(),
        "{}",
        String::from_utf8_lossy(&admin_whoami.stderr)
    );
    let status: Value = serde_json::from_slice(&admin_whoami.stdout).expect("whoami json");
    assert_eq!(
        status["credentialSource"].as_str(),
        Some("credentials.json"),
        "{status}"
    );
    assert_ne!(
        status["credentialId"].as_str(),
        Some(worker1_id.as_str()),
        "{status}"
    );

    let admin_list = raw_cli(&cli_bin, &home, &hub_url, &["--json", "list", "tasks"], &[]);
    assert!(
        admin_list.status.success(),
        "ordinary Admin CLI reads still work: {}",
        String::from_utf8_lossy(&admin_list.stderr)
    );
    let admin_send = raw_cli(
        &cli_bin,
        &home,
        &hub_url,
        &[
            "--json",
            "create",
            "message",
            "--task-id",
            &task,
            "--message",
            "admin cannot send",
            "--idempotency-key",
            "admin-send-check",
        ],
        &[],
    );
    assert!(
        !admin_send.status.success(),
        "Admin must remain unable to send Inbox messages outside the Harness"
    );
    let admin_error = String::from_utf8_lossy(&admin_send.stderr);
    assert!(
        admin_error.contains("403") || admin_error.contains("Forbidden"),
        "expected an Admin Inbox denial: {admin_error}"
    );
    let after_admin = admin.run(&["--json", "list", "messages", "--limit", "20"]);
    assert!(
        after_admin["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|message| message["markdown"].as_str() != Some("admin cannot send")),
        "Admin's failed send must not store a message: {after_admin}"
    );

    // A Worker-only installation (no root-level Admin file) keeps working both with and
    // without the explicit mode.
    assert!(!other_home.join("credentials.json").exists());
    for extras in [&[][..], &[("MYRLET_CREDENTIAL_MODE", "worker")][..]] {
        let worker_only = raw_cli(
            &cli_bin,
            &other_home,
            &hub_url,
            &["--json", "list", "tasks"],
            extras,
        );
        assert!(
            worker_only.status.success(),
            "Worker-only installation failed: {}",
            String::from_utf8_lossy(&worker_only.stderr)
        );
    }

    // Stop the long-running foreign execution cleanly so its process group is not leaked.
    other_worker.0.kill().ok();
    other_worker.0.wait().ok();
    worker.0.kill().ok();
    worker.0.wait().ok();
    crate::harness::shutdown(&mut hub_guard.0, "hub");
}
