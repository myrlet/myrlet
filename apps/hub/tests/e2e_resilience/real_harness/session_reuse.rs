//! Session reuse against a real Harness: restore with context recall (Claude, Codex), a
//! fresh Pi Session naming the previous Task, fresh starts without or with an unknown
//! preference, an unauthorized owner, an absent/corrupted/unreadable native Session in a
//! disposable `sessionDir` copy, a deleted previous directory, and a busy Session.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use super::env::RealEnv;
use super::evidence::{settled_task_evidence, timeline_mentions};
use super::interaction::{pgrep, LONG, TICKS, TIMEOUT};
use super::per_harness;

const CONTINUES: &str = "continues earlier work from Myrlet Task";
const RECALL: &str = "What word did I ask you to remember earlier in this conversation? \
     Do not use any tools. Reply with only that word, or NONE if you do not know it.";

/// Task A stores a secret and finishes; its reported run Session ID.
fn remembered(env: &RealEnv) -> (String, String, String) {
    // Plain dictionary words: a model gateway may mask token-like strings (letters plus
    // digits) before the model sees them, which defeats a recall check.
    let secret = "marmalade".to_owned();
    let a = env.submit(
        "Session A",
        &format!(
            "Do not use any tools. Remember this word: {secret}. Reply with only the word STORED."
        ),
        &["--timeout-seconds", TIMEOUT],
    );
    let task = env.wait_finished(&a, LONG);
    let session = task["run"]["sessionId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    eprintln!(
        "[evidence] {}: Task A {a} run sessionId {:?}; local nativeSessionId {}",
        env.kind,
        task["run"]["sessionId"],
        env.local_record(&a)["nativeSessionId"]
    );
    assert!(
        !session.is_empty(),
        "verification blocker: Task A reported no run sessionId, so no Session can be reused"
    );
    (a, session, secret)
}

fn recall(env: &RealEnv, session: &str) -> String {
    env.submit(
        "Session B",
        RECALL,
        &[
            "--timeout-seconds",
            TIMEOUT,
            "--preferred-session-id",
            session,
        ],
    )
}

fn prompt_of(env: &RealEnv, id: &str) -> String {
    String::from_utf8_lossy(&env.events(id)).into_owned()
}

/// The canonical Task directory as the Harness sees it (`/tmp` may be `/private/tmp`).
fn canonical(dir: &Path) -> String {
    std::fs::canonicalize(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .display()
        .to_string()
}

/// Restore (Claude/Codex) or fresh-with-pointer (Pi), plus the fresh-start cases.
async fn session_reuse(kind: &'static str) {
    let env = RealEnv::start(kind, 1, "").await;
    let (a, session, secret) = remembered(&env);

    let b = recall(&env, &session);
    let task_b = env.wait_finished(&b, LONG);
    let items = settled_task_evidence(&env, &b).await;
    let events = prompt_of(&env, &b);
    let recalled = timeline_mentions(&items, &secret);
    let b_dir = canonical(&env.task_dir(&b));
    eprintln!(
        "[evidence] {kind}: Task B {b} run sessionId {:?} (A {session}); recalled secret: \
         {recalled}; prompt names A: {}; prompt names A's dir: {}; B cwd on stdout: {}",
        task_b["run"]["sessionId"],
        events.contains(&format!("{CONTINUES} {a}")),
        events.contains(&env.task_dir(&a).display().to_string()),
        events.contains(&b_dir) || events.contains(&env.task_dir(&b).display().to_string()),
    );
    assert!(
        events.contains(&format!("{CONTINUES} {a}")),
        "B's prompt names Task A"
    );
    if kind == "pi" {
        assert_ne!(
            task_b["run"]["sessionId"],
            session.as_str(),
            "Pi starts fresh"
        );
    } else {
        assert!(
            recalled,
            "B recalls A's context through the restored Session"
        );
        assert!(
            events.contains(&format!("\"cwd\":\"{b_dir}\""))
                || events.contains(&format!("\"cwd\":\"{}\"", env.task_dir(&b).display())),
            "the restored Session runs in B's own directory"
        );
        // The run record carries the Session the Harness actually opened, read back from its
        // own output (never seeded from the preference). It must be the Session requested from
        // Task A; a Harness that silently starts a new Session is rejected here, not passed as
        // some string.
        let expected = session.as_str();
        let reported = task_b["run"]["sessionId"].as_str();
        assert_eq!(
            reported,
            Some(expected),
            "B's run sessionId must be the Session requested from Task A: expected {expected:?}, \
             got {reported:?}"
        );
        let record = env.local_record(&b);
        let opened = record["nativeSessionId"].as_str();
        assert_eq!(
            opened,
            Some(expected),
            "the native Session B actually opened must be the Session requested from Task A: \
             expected {expected:?}, got {opened:?}"
        );
    }

    // No preference, and an unknown preference: fresh, with no continuation block.
    let c = env.submit(
        "No preference",
        "Do not use any tools. Reply with only the word FRESH.",
        &[],
    );
    let d = env.submit(
        "Unknown preference",
        "Do not use any tools. Reply with only the word FRESH.",
        &["--preferred-session-id", "nosuch_session_0001"],
    );
    for id in [&c, &d] {
        let task = env.wait_finished(id, LONG);
        let fresh = task["run"]["sessionId"].as_str().unwrap_or_default();
        eprintln!("[evidence] {kind}: fresh Task {id} run sessionId {fresh:?}");
        assert_ne!(fresh, session, "a new Session");
        assert!(
            !prompt_of(&env, id).contains(CONTINUES),
            "no previous Task named"
        );
    }
    unauthorized_owner(&env, &session, &secret).await;
}
per_harness!(session_reuse);

/// A Task submitted by an Owner-tier Worker credential that has no authority over Task A
/// treats the preference as absent.
async fn unauthorized_owner(env: &RealEnv, session: &str, secret: &str) {
    let other = env.dir.path().join("owner-home");
    myrlet_protocol::ensure_private_dir(&other).expect("owner home");
    let (worker_bin, cli_bin) = env.paths();
    crate::harness::enroll_and_pair(&env.cli(), worker_bin, &other, &env.hub_url);
    let listed = env.cli().run(&["--json", "list", "workers"]);
    let owner_id = listed["workers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|worker| worker["workerId"].as_str())
        .find(|id| *id != env.worker_id)
        .expect("second worker")
        .to_owned();
    env.cli()
        .run(&["--json", "approve", &format!("worker:{owner_id}")]);
    env.cli().run(&[
        "--json",
        "update",
        &format!("worker:{owner_id}"),
        "--permission-tier",
        "owner",
    ]);
    let output = Command::new(cli_bin)
        .args([
            "--json",
            "submit",
            "--title",
            "Unauthorized",
            "--prompt",
            RECALL,
        ])
        .args([
            "--preferred-session-id",
            session,
            "--preferred-worker-id",
            &env.worker_id,
        ])
        .env("MYRLET_HOME", &other)
        .env("MYRLET_HUB_URL", &env.hub_url)
        .env_remove("MYRLET_ADMIN_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("owner submit");
    let created: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "owner submit failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let id = created["id"].as_str().expect("task id").to_owned();
    let task = env.wait_finished(&id, LONG);
    let items = env.activity(&id);
    eprintln!(
        "[evidence] {}: unauthorized-owner Task {id} run sessionId {:?}; prompt names a previous \
         Task: {}; recalled secret: {}",
        env.kind,
        task["run"]["sessionId"],
        prompt_of(env, &id).contains(CONTINUES),
        timeline_mentions(&items, secret)
    );
    assert_ne!(
        task["run"]["sessionId"], session,
        "treated as no preference"
    );
    assert!(!prompt_of(env, &id).contains(CONTINUES));
}

/// The native Session store root the Worker inherits for `kind`.
fn native_root(kind: &str) -> PathBuf {
    let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    match kind {
        "claude" => var("CLAUDE_CONFIG_DIR")
            .unwrap_or(home.join(".claude"))
            .join("projects"),
        "codex" => var("CODEX_HOME")
            .unwrap_or(home.join(".codex"))
            .join("sessions"),
        _ => var("PI_CODING_AGENT_SESSION_DIR").unwrap_or(home.join(".pi/agent/sessions")),
    }
}

fn find_file(root: &Path, session: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, session) {
                return Some(found);
            }
        } else if path.to_string_lossy().contains(session)
            && path.extension() == Some("jsonl".as_ref())
        {
            return Some(path);
        }
    }
    None
}

/// Copy the native Session file of `session` into a disposable `sessionDir`, keeping its
/// layout below the root; returns the copied file.
fn copy_session(kind: &str, session: &str, into: &Path) -> (PathBuf, PathBuf) {
    let root = native_root(kind);
    let original = find_file(&root, session).expect("native Session file");
    let copy = into.join(original.strip_prefix(&root).expect("inside root"));
    std::fs::create_dir_all(copy.parent().expect("parent")).expect("copy dirs");
    std::fs::copy(&original, &copy).expect("copy session");
    (original, copy)
}

fn sessiondir_yaml(dir: &Path) -> String {
    format!("    sessionDir: {}\n", dir.display())
}

/// A start failure converges as Finish with a local diagnostic and no Harness output.
fn assert_start_failure(env: &RealEnv, id: &str, what: &str) {
    env.wait_finished(id, LONG);
    let record = env.local_record(id);
    eprintln!(
        "[evidence] {}: {what}: Task {id} finished; submitError {}; stdout {} bytes",
        env.kind,
        record["submitError"],
        env.events(id).len()
    );
    assert!(
        record["submitError"].is_string(),
        "{what} is a start failure"
    );
    assert!(env.events(id).is_empty(), "no Harness was launched");
}

/// Absent, corrupted and unreadable native Sessions (disposable copies), then a deleted
/// previous directory.
async fn session_unusable(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1, "").await;
    let (a, session, secret) = remembered(&env);
    let original = find_file(&native_root(kind), &session).expect("native Session file");
    let before = std::fs::read(&original).expect("read native Session");

    let empty = env.dir.path().join("sessions-empty");
    myrlet_protocol::ensure_private_dir(&empty).expect("empty sessionDir");
    env.restart_worker_with(&sessiondir_yaml(&empty));
    let absent = recall(&env, &session);
    let task = env.wait_finished(&absent, LONG);
    eprintln!(
        "[evidence] {kind}: native Session absent -> run sessionId {:?}; names A: {}",
        task["run"]["sessionId"],
        prompt_of(&env, &absent).contains(&format!("{CONTINUES} {a}"))
    );
    assert_ne!(
        task["run"]["sessionId"],
        session.as_str(),
        "absent Session starts fresh"
    );

    for (case, damage) in [("corrupted", 0o600), ("unreadable", 0o000)] {
        let dir = env.dir.path().join(format!("sessions-{case}"));
        myrlet_protocol::ensure_private_dir(&dir).expect("sessionDir copy");
        let (_, copy) = copy_session(kind, &session, &dir);
        if case == "corrupted" {
            std::fs::write(&copy, b"{\"not a session record\n").expect("corrupt copy");
        }
        set_mode(&copy, damage);
        env.restart_worker_with(&sessiondir_yaml(&dir));
        let id = recall(&env, &session);
        if kind == "pi" {
            let task = env.wait_finished(&id, LONG);
            eprintln!(
                "[evidence] pi: {case} copy -> fresh run {:?}",
                task["run"]["sessionId"]
            );
        } else {
            assert_start_failure(&env, &id, &format!("{case} native Session"));
        }
        set_mode(&copy, 0o600);
    }
    assert_eq!(
        std::fs::read(&original).expect("reread native Session")[..before.len()],
        before[..],
        "the native Session file was never modified (only appended to by the Harness)"
    );

    // The previous directory is gone; Claude and Codex still restore.
    env.restart_worker_with("");
    std::fs::remove_dir_all(env.task_dir(&a)).expect("remove A's directory");
    let gone = recall(&env, &session);
    env.wait_finished(&gone, LONG);
    let items = settled_task_evidence(&env, &gone).await;
    let prompt = prompt_of(&env, &gone);
    eprintln!(
        "[evidence] {kind}: previous directory deleted -> prompt says unavailable: {}; \
         recalled: {}",
        prompt.contains("previous working directory is no longer available"),
        timeline_mentions(&items, &secret)
    );
    assert!(prompt.contains("previous working directory is no longer available"));
    if kind != "pi" {
        assert!(
            timeline_mentions(&items, &secret),
            "restored without the old directory"
        );
    }
}
per_harness!(session_unusable);

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// A Session still held by a running Task is busy: start failure, the first execution keeps
/// running, and no second writer is launched.
async fn session_busy(kind: &'static str) {
    let env = RealEnv::start(kind, 2, "").await;
    let a = env.submit("Busy A", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&a, "ticks.txt", 2, LONG);
    let session = env.task(&a)["run"]["sessionId"]
        .as_str()
        .map(str::to_owned)
        .expect("verification blocker: running Task A reported no run sessionId");
    let b = recall(&env, &session);
    if kind == "pi" {
        let task = env.wait_finished(&b, LONG);
        eprintln!(
            "[evidence] pi: busy preference -> fresh run {:?}",
            task["run"]["sessionId"]
        );
    } else {
        assert_start_failure(&env, &b, "busy native Session");
    }
    assert_eq!(env.status(&a), "dispatched", "A keeps running");
    let writers = pgrep(&session);
    eprintln!("[evidence] {kind}: processes naming Session {session}: {writers:?}");
    assert!(
        writers.is_empty(),
        "no second writer was launched with --resume"
    );
    let cancelled = env.cli().run(&["--json", "cancel", &a]);
    eprintln!("[evidence] {kind}: cancel A -> {}", cancelled["status"]);
    env.wait(
        "A cancelled and its group gone",
        Duration::from_secs(60),
        || {
            let record = env.local_record(&a);
            (record["groupObservedGone"] == true).then_some(())
        },
    );
    assert!(
        pgrep("seq 1 90").is_empty(),
        "A's tool child is gone after cancel"
    );
}
per_harness!(session_busy);
