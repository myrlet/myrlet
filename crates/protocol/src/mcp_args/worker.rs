use serde::Deserialize;

use crate::id::{SlotId, TaskId};
use crate::progress::ProgressStep;
use crate::worker_api::ClaimRequest;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ClaimTaskArgs {
    pub task_id: Option<TaskId>,
    pub slot_id: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub executor_kind: Option<crate::ExecutorKind>,
}

impl ClaimTaskArgs {
    pub fn into_request(self) -> Result<ClaimRequest, String> {
        let slot_id = self
            .slot_id
            .map(|raw| {
                let id = SlotId::new(raw);
                if id.index().is_some() {
                    Ok(id)
                } else {
                    Err("slot_id must be slot-1 through slot-256".to_owned())
                }
            })
            .transpose()?;
        Ok(ClaimRequest {
            task_id: self.task_id,
            slot_id,
            executor_kind: self.executor_kind,
            capabilities: self.capabilities,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ReportProgressArgs {
    pub task_id: TaskId,
    #[serde(alias = "roundNumber")]
    pub round_number: Option<u32>,
    #[serde(alias = "steps")]
    pub progress: Vec<ProgressStep>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ReportResultArgs {
    pub task_id: TaskId,
    #[serde(alias = "roundNumber")]
    pub round_number: Option<u32>,
    #[serde(alias = "result", alias = "result_text")]
    pub text: Option<String>,
    #[serde(default)]
    pub clear: bool,
    pub usage: Option<crate::Usage>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct RegisterLinkArgs {
    pub task_id: TaskId,
    pub url: String,
    pub title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct SettleTaskArgs {
    pub task_id: TaskId,
    #[serde(alias = "status")]
    pub outcome: String,
    pub diagnostic: Option<String>,
    pub round_number: Option<u32>,
}
