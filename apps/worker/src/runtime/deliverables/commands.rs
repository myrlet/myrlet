//! Execution-local Deliverable commands: staging, intent persistence, and local receipts.

use std::path::Path;
use std::sync::Arc;

use execution::{stage_artifact, LocalTaskRecord, PendingArtifact, PendingLink};
use protocol::{
    generate_artifact_id, generate_link_id, DeliverableOutcome, LinkRegistrationRequest,
    LocalCommand, LocalReply, TaskId, MAX_ARTIFACTS_PER_TASK, MAX_ARTIFACT_TOTAL_BYTES,
    MAX_LINKS_PER_TASK,
};

use super::super::{blocking, RuntimeCore};

impl RuntimeCore {
    /// Execute one execution-local Deliverable command.
    pub(crate) async fn deliverable_command(&self, command: &LocalCommand) -> LocalReply {
        match command {
            LocalCommand::Attach { task_id, path } => {
                self.add_artifact(command, task_id, path).await
            }
            LocalCommand::Detach {
                task_id,
                artifact_id,
            } => self.remove_artifact(command, task_id, artifact_id).await,
            LocalCommand::Link {
                task_id,
                url,
                title,
            } => self.add_link(command, task_id, url, title.as_deref()).await,
            LocalCommand::Unlink { task_id, link_id } => {
                self.remove_link(command, task_id, link_id).await
            }
            _ => LocalReply::rejected(command, "not a Deliverable command"),
        }
    }

    async fn add_artifact(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        raw_path: &str,
    ) -> LocalReply {
        let entry = self.registry.entry(task_id);
        let guard = entry.deliverables.clone().lock_owned().await;
        let Some(record) = self.store.get(task_id) else {
            return LocalReply::rejected(command, "no locally recorded Task has this ID");
        };
        let path = Path::new(raw_path);
        if !path.is_absolute() {
            return LocalReply::rejected(
                command,
                "the Artifact path must be absolute; the CLI resolves it against the Harness working directory",
            );
        }
        let live = record.deliverable_artifacts.len();
        if live >= MAX_ARTIFACTS_PER_TASK {
            return LocalReply::rejected(command, "this Task already has the maximum Artifacts");
        }
        let artifact_id = self.next_artifact_id(&record);
        let source_round_number = record.open_round().map(|round| round.number);
        let source = path.to_path_buf();
        let task_dir = record.task_dir.clone();
        let id = artifact_id.clone();
        let store = self.store.clone();
        // A socket deadline cannot cancel a blocking copy. Keep admission and its
        // permit together until either task.json owns the file or it is removed.
        let saved = tokio::task::spawn_blocking(move || {
            let staged = stage_artifact(&source, &task_dir, &id).map_err(|e| e.to_string())?;
            let existing: u64 = record
                .deliverable_artifacts
                .iter()
                .map(|a| a.size_bytes)
                .sum();
            if existing.saturating_add(staged.size_bytes) > MAX_ARTIFACT_TOTAL_BYTES {
                let _ = std::fs::remove_file(&staged.staged_path);
                return Err(
                    "this Task's Artifacts would exceed the aggregate size bound".to_string(),
                );
            }
            let pending = PendingArtifact {
                artifact_id: id,
                name: staged.name,
                media_type: staged.media_type,
                size_bytes: staged.size_bytes,
                sha256: staged.sha256.clone(),
                source_round_number,
                staged_path: staged.staged_path.clone(),
                confirmed: false,
                remove_pending: false,
            };
            if !matches!(
                store.update(&record.task_id, move |r| r
                    .deliverable_artifacts
                    .push(pending)),
                Ok(Some(_))
            ) {
                let _ = std::fs::remove_file(staged.staged_path);
                return Err("the Artifact intent could not be saved".into());
            }
            Ok((guard, staged.sha256))
        })
        .await;
        let (_guard, digest) = match saved {
            Ok(Ok(result)) => result,
            Ok(Err(reason)) => return LocalReply::rejected(command, reason),
            Err(error) => return LocalReply::rejected(command, error.to_string()),
        };
        let outcome = self.sync_artifact_locked(task_id, &artifact_id).await;
        let mut reply = LocalReply::accepted(
            command,
            match outcome {
                DeliverableOutcome::Confirmed => "the Hub verified and stored the Artifact",
                DeliverableOutcome::Pending if self.session.connection_id().is_none() => {
                    "the Artifact is staged; no live Hub connection, the upload will resume"
                }
                DeliverableOutcome::Pending => "the Artifact is staged and its upload is pending",
                DeliverableOutcome::Rejected => {
                    "the Hub permanently rejected the Artifact; the local intent was discarded"
                }
            },
        );
        reply.hub_confirmed = Some(outcome == DeliverableOutcome::Confirmed);
        reply.deliverable_outcome = Some(outcome);
        reply.artifact_id = Some(artifact_id);
        reply.local_sha256 = Some(digest);
        reply
    }

    async fn remove_artifact(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> LocalReply {
        let entry = self.registry.entry(task_id);
        let _guard = entry.deliverables.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return LocalReply::rejected(command, "no locally recorded Task has this ID");
        };
        if !record
            .deliverable_artifacts
            .iter()
            .any(|artifact| artifact.artifact_id == artifact_id)
        {
            return LocalReply::rejected(
                command,
                "this Task has no such pending or confirmed Artifact",
            );
        }
        let id = artifact_id.to_string();
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                if let Some(artifact) = record
                    .deliverable_artifacts
                    .iter_mut()
                    .find(|artifact| artifact.artifact_id == id)
                {
                    artifact.remove_pending = true;
                }
            })
            .await
        {
            return LocalReply::rejected(
                command,
                format!("the removal intent could not be saved: {error}"),
            );
        }
        let outcome = self.sync_artifact_locked(task_id, artifact_id).await;
        let mut reply = LocalReply::accepted(
            command,
            match outcome {
                DeliverableOutcome::Confirmed => "the Hub removed the Artifact",
                DeliverableOutcome::Pending => "the Artifact removal is pending Hub confirmation",
                DeliverableOutcome::Rejected => {
                    "the Hub permanently rejected the removal; the local intent was discarded"
                }
            },
        );
        reply.hub_confirmed = Some(outcome == DeliverableOutcome::Confirmed);
        reply.deliverable_outcome = Some(outcome);
        reply.artifact_id = Some(artifact_id.to_string());
        reply
    }

    async fn add_link(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        url: &str,
        title: Option<&str>,
    ) -> LocalReply {
        let request = LinkRegistrationRequest {
            title: title.map(str::to_owned),
            url: url.to_string(),
            source_round_number: None,
        };
        if let Err(error) = request.validate() {
            return LocalReply::rejected(command, error.to_string());
        }
        let entry = self.registry.entry(task_id);
        let guard = entry.deliverables.clone().lock_owned().await;
        let Some(record) = self.store.get(task_id) else {
            return LocalReply::rejected(command, "no locally recorded Task has this ID");
        };
        let live = record.deliverable_links.len();
        if live >= MAX_LINKS_PER_TASK {
            return LocalReply::rejected(command, "this Task already has the maximum Links");
        }
        let link_id = self.next_link_id(&record);
        let source_round_number = record.open_round().map(|round| round.number);
        let pending = PendingLink {
            link_id: link_id.clone(),
            title: request.title,
            url: request.url,
            source_round_number,
            registered: false,
            remove_pending: false,
        };
        let id = task_id.clone();
        let saved = blocking::run_store(self.store.clone(), move |store| {
            store.update(&id, move |r| r.deliverable_links.push(pending))?;
            Ok(guard)
        })
        .await;
        let _guard = match saved {
            Ok(guard) => guard,
            Err(error) => {
                return LocalReply::rejected(
                    command,
                    format!("the Link intent could not be saved: {error}"),
                )
            }
        };
        let outcome = self.sync_link_locked(task_id, &link_id).await;
        let mut reply = LocalReply::accepted(
            command,
            match outcome {
                DeliverableOutcome::Confirmed => "the Hub stored the Link",
                DeliverableOutcome::Pending if self.session.connection_id().is_none() => {
                    "the Link is recorded; no live Hub connection, its registration will resume"
                }
                DeliverableOutcome::Pending => {
                    "the Link is recorded and its registration is pending"
                }
                DeliverableOutcome::Rejected => {
                    "the Hub permanently rejected the Link; the local intent was discarded"
                }
            },
        );
        reply.hub_confirmed = Some(outcome == DeliverableOutcome::Confirmed);
        reply.deliverable_outcome = Some(outcome);
        reply.link_id = Some(link_id);
        reply
    }

    async fn remove_link(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        link_id: &str,
    ) -> LocalReply {
        let entry = self.registry.entry(task_id);
        let _guard = entry.deliverables.lock().await;
        let Some(record) = self.store.get(task_id) else {
            return LocalReply::rejected(command, "no locally recorded Task has this ID");
        };
        if !record
            .deliverable_links
            .iter()
            .any(|link| link.link_id == link_id)
        {
            return LocalReply::rejected(command, "this Task has no such Link");
        }
        let id = link_id.to_string();
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                if let Some(link) = record
                    .deliverable_links
                    .iter_mut()
                    .find(|link| link.link_id == id)
                {
                    link.remove_pending = true;
                }
            })
            .await
        {
            return LocalReply::rejected(
                command,
                format!("the removal intent could not be saved: {error}"),
            );
        }
        let outcome = self.sync_link_locked(task_id, link_id).await;
        let mut reply = LocalReply::accepted(
            command,
            match outcome {
                DeliverableOutcome::Confirmed => "the Hub removed the Link",
                DeliverableOutcome::Pending => "the Link removal is pending Hub confirmation",
                DeliverableOutcome::Rejected => {
                    "the Hub permanently rejected the removal; the local intent was discarded"
                }
            },
        );
        reply.hub_confirmed = Some(outcome == DeliverableOutcome::Confirmed);
        reply.deliverable_outcome = Some(outcome);
        reply.link_id = Some(link_id.to_string());
        reply
    }

    fn next_artifact_id(&self, record: &LocalTaskRecord) -> String {
        loop {
            let id = generate_artifact_id();
            if !record
                .deliverable_artifacts
                .iter()
                .any(|artifact| artifact.artifact_id == id)
            {
                return id;
            }
        }
    }

    fn next_link_id(&self, record: &LocalTaskRecord) -> String {
        loop {
            let id = generate_link_id();
            if !record
                .deliverable_links
                .iter()
                .any(|link| link.link_id == id)
            {
                return id;
            }
        }
    }
}
