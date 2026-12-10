//! Real-Harness acceptance for native Session path resolution (Issue #103).
//!
//! Each test launches the installed Pi, Claude Code, or Codex through the existing native
//! adapter into an **isolated** store named by the environment, waits for handling to end,
//! reads the observed native Session ID from the captured Activity facts, and resolves the
//! Session under that store. It then proves the resolved file is readable and that resolution
//! did not modify the store.
//!
//! These tests are `#[ignore]` because they spend model tokens. Run one explicitly:
//!
//! ```text
//! PI_CODING_AGENT_DIR=/tmp/ns-pi CLAUDE_CONFIG_DIR=/tmp/ns-claude CODEX_HOME=/tmp/ns-codex \
//! cargo test -p execution --test native_session_acceptance_test -- --ignored --nocapture --test-threads=1
//! ```
//!
//! The environment must already authenticate the Harness (for example a Magpie mock gateway).

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use execution::native_session;
use execution::{
    ActivityParser, ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind, SubmitRequest,
};
use protocol::{TaskDefinition, TaskId};
use tokio::sync::mpsc;

const PROMPT: &str = "Reply with the single word DONE. Do not use any tools.";

fn selected(kind: &str) -> bool {
    std::env::var("MYRLET_REAL_HARNESS")
        .map(|value| value.split(',').any(|name| name.trim() == kind))
        .unwrap_or(true)
}

/// The isolated Session root each Harness writes to, from the environment.
fn session_root(kind: HarnessKind) -> PathBuf {
    let (variable, child) = match kind {
        HarnessKind::Pi => ("PI_CODING_AGENT_DIR", "sessions"),
        HarnessKind::Claude => ("CLAUDE_CONFIG_DIR", "projects"),
        HarnessKind::Codex => ("CODEX_HOME", "sessions"),
    };
    let value = std::env::var(variable).unwrap_or_else(|_| {
        panic!("{variable} must name an isolated store before running this acceptance test")
    });
    PathBuf::from(value).join(child)
}

enum TreeEntry {
    File(PathBuf, u64, Option<SystemTime>),
    Dir(PathBuf),
}

/// A read-only snapshot of one directory tree, to prove resolution changed nothing.
fn snapshot(root: &Path) -> Vec<TreeEntry> {
    fn walk(dir: &Path, out: &mut Vec<TreeEntry>) {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                out.push(TreeEntry::Dir(path.clone()));
                walk(&path, out);
            } else {
                out.push(TreeEntry::File(
                    path,
                    metadata.len(),
                    metadata.modified().ok(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out
}

fn same_tree(before: &[TreeEntry], after: &[TreeEntry]) -> bool {
    fn key(entry: &TreeEntry) -> (&Path, u64, Option<SystemTime>) {
        match entry {
            TreeEntry::File(path, len, modified) => (path, *len, *modified),
            TreeEntry::Dir(path) => (path, u64::MAX, None),
        }
    }
    before.len() == after.len() && before.iter().zip(after).all(|(l, r)| key(l) == key(r))
}

/// The native Session ID the Activity parser observed in the Harness stdout.
fn observed_session_id(events: &Path, kind: HarnessKind) -> Option<String> {
    let text = std::fs::read_to_string(events).ok()?;
    let mut parser = ActivityParser::new(kind);
    for line in text.lines() {
        parser.push_line(line);
    }
    parser.facts().session_id.clone()
}

async fn accept(kind: HarnessKind, name: &str) {
    if !selected(name) {
        return;
    }
    let root = session_root(kind);
    let temp = tempfile::tempdir().expect("temp dir");
    let task_dir = temp.path().join("task");
    protocol::ensure_private_dir(&task_dir).expect("task dir");
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Native session acceptance",
        "prompt": PROMPT,
        "execution": {"timeoutSeconds": 180},
    }))
    .expect("task definition");
    let adapter = HarnessCliAdapter::new(kind, None);
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    adapter
        .submit(
            SubmitRequest {
                task_id: TaskId::new("task_native_session"),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: PROMPT.to_owned(),
                hub_url: None,
                hub_ca_file: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    tokio::time::timeout(Duration::from_secs(240), exited.recv())
        .await
        .expect("handling ends")
        .expect("end event");

    let events = task_dir.join("events.jsonl");
    let session_id = observed_session_id(&events, kind)
        .unwrap_or_else(|| panic!("[{name}] the Harness emitted no native session id"));
    eprintln!(
        "[{name}] observed session {session_id} after {:?}",
        started.elapsed()
    );

    let before = snapshot(&root);
    let resolved = native_session::resolve(kind, &root, Some(&session_id), &task_dir);
    let after = snapshot(&root);

    let resolved = resolved.unwrap_or_else(|error| {
        panic!("[{name}] the Task's Session must resolve read-only: {error:?}")
    });
    eprintln!(
        "[{name}] resolved {} (openable for reading)",
        resolved.path.display()
    );
    assert_eq!(resolved.session_id, session_id);
    assert!(
        resolved.path.is_file(),
        "[{name}] the resolved path is a file"
    );
    assert!(
        same_tree(&before, &after),
        "[{name}] resolution must not modify any native file"
    );

    // Resolving again is idempotent and still read-only.
    let again = native_session::resolve(kind, &root, Some(&session_id), &task_dir).unwrap();
    assert_eq!(again.path, resolved.path);
    assert!(same_tree(&before, &snapshot(&root)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens; requires an isolated native store in the environment"]
async fn pi() {
    accept(HarnessKind::Pi, "pi").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens; requires an isolated native store in the environment"]
async fn claude() {
    accept(HarnessKind::Claude, "claude").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens; requires an isolated native store in the environment"]
async fn codex() {
    accept(HarnessKind::Codex, "codex").await;
}
