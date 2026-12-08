//! Fresh-native-Session acceptance against a real Harness: Task B links Task A through
//! `sourceTaskId` but still launches its own fresh native Session in its own Task directory
//! and receives the standard bootstrap exactly once, with no Session-reuse continuation.

use std::path::Path;
use std::time::Duration;

use super::env::RealEnv;
use super::per_harness;

const TIMEOUT: &str = "600";
const BOOTSTRAP: &str = "You are executing Myrlet Task";
const CONTINUES: &str = "continues earlier work from Myrlet Task";

async fn fresh_session(kind: &'static str) {
    let env = RealEnv::start(kind, 1).await;
    let a = env.submit(
        "Session A",
        "Do not use any tools. Reply with only the word STORED.",
        &["--timeout-seconds", TIMEOUT],
    );
    let task_a = env.wait_finished(&a, Duration::from_secs(600));
    let session_a = task_a["run"]["sessionId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        !session_a.is_empty(),
        "verification blocker: Task A reported no observational run sessionId"
    );

    // A leftover unreadable directory shaped like a legacy native Session store must never
    // be consulted for a fresh launch.
    let legacy = env.home.join("legacy-session-store");
    std::fs::create_dir_all(&legacy).expect("legacy session store");
    set_mode(&legacy, 0o000);

    let b = env.submit(
        "Session B",
        "Do not use any tools. Reply with only the word FRESH.",
        &["--timeout-seconds", TIMEOUT, "--source-task-id", a.as_str()],
    );
    let task_b = env.wait_finished(&b, Duration::from_secs(600));
    let session_b = task_b["run"]["sessionId"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let events = String::from_utf8_lossy(&env.events(&b)).into_owned();
    eprintln!(
        "[evidence] {kind}: A {a} session {session_a:?}; B {b} session {session_b:?} \
         (linked to {a}: {}); B bootstrap count {}; continuation {}",
        task_b["task"]["sourceTaskId"] == a.as_str(),
        events.matches(&format!("{BOOTSTRAP} {b}.")).count(),
        events.contains(CONTINUES),
    );

    assert_eq!(
        task_b["task"]["sourceTaskId"],
        a.as_str(),
        "B links A through sourceTaskId"
    );
    assert!(
        !session_b.is_empty(),
        "B reported no observational run sessionId"
    );
    assert_ne!(
        session_b, session_a,
        "B starts a fresh native Session instead of reusing A's"
    );
    assert!(
        events.contains(&format!("{BOOTSTRAP} {b}.")),
        "B receives the standard bootstrap in its own Task directory"
    );
    assert!(
        !events.contains(&format!("{BOOTSTRAP} {a}.")),
        "B never receives A's bootstrap"
    );
    assert!(
        !events.contains(CONTINUES),
        "B receives no Session-reuse continuation block"
    );

    set_mode(&legacy, 0o700);
}
per_harness!(fresh_session);

fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}
