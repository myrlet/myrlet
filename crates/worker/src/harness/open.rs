//! Opening the native Session before the startup prompt (Codex `initialize` →
//! `initialized` → `thread/start`), and ending an execution whose Session never opened.

use std::path::Path;
use std::time::Duration;

use protocol::CancelState;
use serde_json::Value;
use tokio::time::Instant;

use super::acp::codec::Codec as AcpCodec;
use super::codec::Codec;
use super::codex::codec::Codec as CodexCodec;
use super::driver::{stopped, Driver};
use crate::adapter::runner::ExecutionPhase;
use crate::process_group::CANCEL_ACK_BOUND;

/// Bound for each handshake answer; App Server startup loads configuration and providers.
pub const OPEN_BOUND: Duration = Duration::from_secs(30);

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
    /// Rejected/unanswered/undelivered opens are explicit abnormal launch failures; only an
    /// exited process preserves the Runner's natural-exit classification.
    pub fn is_start_failure(&self) -> bool {
        !matches!(self, Self::Exited)
    }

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

/// Initialize the App Server and open the thread in the Task directory.
pub async fn codex(
    driver: &mut Driver,
    cwd: &Path,
    model: Option<&str>,
) -> Result<(), OpenFailure> {
    let initialize = CodexCodec::initialize_params();
    request(driver, "initialize", initialize).await?;
    if !driver.write(&CodexCodec::notification("initialized")).await {
        return Err(OpenFailure::Exited);
    }
    let (method, params) = CodexCodec::open_params(cwd, model);
    let result = request(driver, method, params).await?;
    codex_codec(driver)?
        .opened(&result)
        .map(|_| ())
        .ok_or_else(|| OpenFailure::Rejected(format!("{method} returned no thread id")))
}

fn codex_codec(driver: &mut Driver) -> Result<&mut CodexCodec, OpenFailure> {
    match &mut driver.codec {
        Codec::Codex(codec) => Ok(codec),
        _ => Err(OpenFailure::Rejected("not a Codex execution".to_owned())),
    }
}

fn acp_codec(driver: &mut Driver) -> Result<&mut AcpCodec, OpenFailure> {
    match &mut driver.codec {
        Codec::Acp(codec) => Ok(codec),
        _ => Err(OpenFailure::Rejected("not an ACP execution".to_owned())),
    }
}

/// ACP `initialize` → `session/new` in the Task directory, then the requested model on
/// the opened Session when one was given.
pub async fn acp(driver: &mut Driver, cwd: &Path, model: Option<&str>) -> Result<(), OpenFailure> {
    let initialized = request(driver, "initialize", AcpCodec::initialize_params()).await?;
    acp_codec(driver)?
        .negotiated(&initialized)
        .map_err(OpenFailure::Rejected)?;
    let result = request(driver, "session/new", AcpCodec::new_session_params(cwd)).await?;
    let session = acp_codec(driver)?
        .opened(&result, cwd)
        .map(str::to_owned)
        .ok_or_else(|| OpenFailure::Rejected("session/new returned no sessionId".to_owned()))?;
    if let Some(model) = model {
        request(
            driver,
            "session/set_model",
            serde_json::json!({"sessionId": session, "modelId": model}),
        )
        .await?;
    }
    Ok(())
}

/// Send one handshake request and await its answer, declining server requests meanwhile.
async fn request(
    driver: &mut Driver,
    method: &'static str,
    params: Value,
) -> Result<Value, OpenFailure> {
    let Some((id, bytes)) = driver.codec.request(method, params) else {
        return Err(OpenFailure::Rejected(
            "not a JSON-RPC handshake execution".to_owned(),
        ));
    };
    if !driver.write(&bytes).await {
        return Err(OpenFailure::Exited);
    }
    let deadline = Instant::now() + OPEN_BOUND;
    loop {
        tokio::select! {
            biased;
            _ = stopped(&mut driver.phase) => return Err(OpenFailure::Exited),
            // Keep an unanswered handshake bounded even if stdout never goes idle.
            record = driver.lines.recv(), if Instant::now() < deadline => {
                let Some(record) = record else {
                    return Err(OpenFailure::Exited);
                };
                let Some(bytes) = record.bytes else {
                    continue;
                };
                let decoded = driver.codec.decode(&bytes);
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
    if let Some(input) = driver.stdin.take() {
        input.close().await;
    }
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
