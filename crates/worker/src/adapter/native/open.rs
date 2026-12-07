//! Opening the native Session before the startup prompt (Codex `initialize` →
//! `initialized` → `thread/start|resume`), and ending an execution whose Session never
//! opened.

use std::path::Path;
use std::time::Duration;

use myrlet_protocol::CancelState;
use serde_json::Value;
use tokio::time::Instant;

use super::codec::Codec;
use super::codex::CodexCodec;
use super::driver::{stopped, Driver};
use crate::adapter::runner::ExecutionPhase;
use crate::process_group::CANCEL_ACK_BOUND;

/// Bound for each handshake answer; App Server startup loads configuration and providers.
pub const OPEN_BOUND: Duration = Duration::from_secs(30);
/// How long records written just before an exit are still awaited.
const EXIT_DRAIN: Duration = Duration::from_millis(250);

/// Why the Session did not open. No startup prompt was delivered in any case.
#[derive(Debug)]
pub enum OpenFailure {
    /// The Harness answered the Session open with an error.
    Rejected(String),
    /// No answer within [`OPEN_BOUND`].
    Unanswered(&'static str),
    /// The execution ended before the Session opened.
    Exited,
    /// The startup prompt (or the query before it) could not be written to the Harness.
    Undelivered,
}

impl OpenFailure {
    pub fn diagnostic(&self) -> String {
        match self {
            Self::Rejected(message) if message.contains("active writer") => {
                format!("native Session is busy: {message}")
            }
            Self::Rejected(message) => format!("native Session open was refused: {message}"),
            Self::Unanswered(method) => format!(
                "native {method} was not answered within {} s",
                OPEN_BOUND.as_secs()
            ),
            Self::Exited => "the Harness exited before its native Session opened".to_owned(),
            Self::Undelivered => {
                "the startup prompt could not be written to the Harness".to_owned()
            }
        }
    }
}

/// Initialize the App Server and open (or resume) the thread in the Task directory.
pub async fn codex(
    driver: &mut Driver,
    resume: Option<&str>,
    cwd: &Path,
    model: Option<&str>,
) -> Result<(), OpenFailure> {
    let initialize = CodexCodec::initialize_params();
    request(driver, "initialize", initialize).await?;
    if !driver.write(&CodexCodec::notification("initialized")).await {
        return Err(OpenFailure::Exited);
    }
    let (method, params) = CodexCodec::open_params(resume, cwd, model);
    let result = request(driver, method, params).await?;
    let Codec::Codex(codec) = &mut driver.codec else {
        return Err(OpenFailure::Rejected("not a Codex execution".to_owned()));
    };
    codec
        .opened(&result)
        .map(|_| ())
        .ok_or_else(|| OpenFailure::Rejected(format!("{method} returned no thread id")))
}

/// Wait until a restored Claude Session reports `system/init`; an exit before that is the
/// Harness refusing the restore. Records seen meanwhile are processed normally, and a slow
/// start converges through the ordinary path once [`OPEN_BOUND`] passes.
pub async fn claude_restored(driver: &mut Driver) -> Result<(), OpenFailure> {
    let deadline = Instant::now() + OPEN_BOUND;
    loop {
        tokio::select! {
            biased;
            record = driver.lines.recv() => {
                let Some(record) = record else {
                    return Err(OpenFailure::Exited);
                };
                if claude_init(driver, &record).await {
                    return Ok(());
                }
            }
            _ = stopped(&mut driver.phase) => {
                // The exit can race its last records: read what the follower still has.
                while let Ok(Some(record)) = tokio::time::timeout(EXIT_DRAIN, driver.lines.recv()).await {
                    if claude_init(driver, &record).await {
                        return Ok(());
                    }
                }
                return Err(OpenFailure::Exited);
            }
            () = tokio::time::sleep_until(deadline) => return Ok(()),
        }
    }
}

/// Process one record; `true` when it is Claude's `system/init`.
async fn claude_init(driver: &mut Driver, record: &[u8]) -> bool {
    let init = serde_json::from_slice::<Value>(record).is_ok_and(|value| {
        value.get("type").and_then(Value::as_str) == Some("system")
            && value.get("subtype").and_then(Value::as_str) == Some("init")
    });
    driver.on_record(record).await;
    init
}

/// Send one handshake request and await its answer, declining server requests meanwhile.
async fn request(
    driver: &mut Driver,
    method: &'static str,
    params: Value,
) -> Result<Value, OpenFailure> {
    let Codec::Codex(codec) = &mut driver.codec else {
        return Err(OpenFailure::Rejected("not a Codex execution".to_owned()));
    };
    let (id, bytes) = codec.request(method, params);
    if !driver.write(&bytes).await {
        return Err(OpenFailure::Exited);
    }
    let deadline = Instant::now() + OPEN_BOUND;
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut driver.phase) => return Err(OpenFailure::Exited),
            record = driver.lines.recv() => {
                let Some(record) = record else {
                    return Err(OpenFailure::Exited);
                };
                let decoded = driver.codec.decode(&record);
                for reply in decoded.replies {
                    let _ = driver.write(&reply).await;
                }
                if let Some((_, result)) = decoded.rpc.into_iter().find(|(answered, _)| *answered == id) {
                    return result.map_err(OpenFailure::Rejected);
                }
            }
            () = tokio::time::sleep_until(deadline) => return Err(OpenFailure::Unanswered(method)),
        }
    }
}

/// End an execution whose Session never opened; `true` only once the group was observed
/// gone, so `submit` may report the start failure.
pub async fn end_unopened(driver: &mut Driver, failure: &OpenFailure) -> bool {
    tracing::warn!(task = %driver.task_id, diagnostic = %failure.diagnostic(), "native Session did not open");
    driver.stdin = None;
    if matches!(failure, OpenFailure::Exited) {
        let settled = tokio::time::timeout(
            CANCEL_ACK_BOUND,
            driver.phase.wait_for(|phase| {
                matches!(phase, ExecutionPhase::Ended | ExecutionPhase::Unresolved)
            }),
        )
        .await;
        return matches!(settled, Ok(Ok(phase)) if *phase == ExecutionPhase::Ended);
    }
    driver.runner.cancel(&driver.execution_ref).await == CancelState::Confirmed
}
