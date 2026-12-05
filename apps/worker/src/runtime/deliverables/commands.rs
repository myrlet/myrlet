//! Execution-local Deliverable commands: staging, intent persistence, and local receipts.

use std::path::Path;
use std::sync::Arc;

use myrlet_protocol::{
    generate_artifact_id, generate_link_id, LinkRegistrationRequest, LocalCommand, LocalReply,
    TaskId, MAX_ARTIFACTS_PER_TASK, MAX_ARTIFACT_TOTAL_BYTES, MAX_LINKS_PER_TASK,
};
use myrlet_worker::{
    stage_artifact, LocalTaskRecord, PendingArtifact, PendingLink, StagedArtifact,
};

use super::super::{blocking, RuntimeCore};

impl RuntimeCore {
    /// Execute one execution-local Deliverable command.
    pub(crate) async fn deliverable_command(&self, command: &LocalCommand) -> LocalReply {
        match command {
            LocalCommand::DeliverableArtifactAdd { task_id, path } => {
                self.add_artifact(command, task_id, path).await
            }
            LocalCommand::DeliverableArtifactRemove {
                task_id,
                artifact_id,
            } => self.remove_artifact(command, task_id, artifact_id).await,
            LocalCommand::DeliverableLinkAdd {
                task_id,
                url,
                title,
            } => self.add_link(command, task_id, url, title.as_deref()).await,
            LocalCommand::DeliverableLinkRemove { task_id, link_id } => {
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
        let live = record
            .deliverable_artifacts
            .iter()
            .filter(|artifact| !artifact.remove_pending)
            .count();
        if live >= MAX_ARTIFACTS_PER_TASK {
            return LocalReply::rejected(command, "this Task already has the maximum Artifacts");
        }
        let artifact_id = self.next_artifact_id(&record);
        let source = path.to_path_buf();
        let task_dir = record.task_dir.clone();
        let id = artifact_id.clone();
        let staged = match tokio::task::spawn_blocking(move || {
            stage_artifact(&source, &task_dir, &id)
        })
        .await
        {
            Ok(Ok(staged)) => staged,
            Ok(Err(error)) => return LocalReply::rejected(command, error.to_string()),
            Err(error) => {
                return LocalReply::rejected(command, format!("Artifact staging failed: {error}"))
            }
        };
        if self.aggregate_too_large(&record, &staged) {
            let _ = tokio::fs::remove_file(&staged.staged_path).await;
            return LocalReply::rejected(
                command,
                "this Task's Artifacts would exceed the aggregate size bound",
            );
        }

        let pending = PendingArtifact {
            artifact_id: artifact_id.clone(),
            name: staged.name.clone(),
            media_type: staged.media_type.clone(),
            size_bytes: staged.size_bytes,
            sha256: staged.sha256.clone(),
            staged_path: staged.staged_path.clone(),
            confirmed: false,
            remove_pending: false,
        };
        let pending_for_write = pending.clone();
        let saved =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                record.deliverable_artifacts.push(pending_for_write);
            })
            .await;
        if let Err(error) = saved {
            let _ = tokio::fs::remove_file(&staged.staged_path).await;
            return LocalReply::rejected(
                command,
                format!("the Artifact intent could not be saved: {error}"),
            );
        }

        let connected = self.sync_deliverables_now(task_id).await;
        let confirmed = self
            .store
            .get(task_id)
            .and_then(|record| {
                record
                    .deliverable_artifacts
                    .into_iter()
                    .find(|artifact| artifact.artifact_id == artifact_id)
            })
            .is_some_and(|artifact| artifact.confirmed);
        let mut reply = LocalReply::accepted(
            command,
            if confirmed {
                "the Hub verified and stored the Artifact"
            } else if connected {
                "the Artifact is staged and its upload is pending"
            } else {
                "the Artifact is staged; no live Hub connection, the upload will resume"
            },
        );
        reply.hub_confirmed = Some(confirmed);
        reply.artifact_id = Some(artifact_id);
        reply.local_sha256 = Some(staged.sha256);
        reply
    }

    async fn remove_artifact(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        artifact_id: &str,
    ) -> LocalReply {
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
        let connected = self.sync_deliverables_now(task_id).await;
        let remaining = self.store.get(task_id).is_some_and(|record| {
            record
                .deliverable_artifacts
                .iter()
                .any(|artifact| artifact.artifact_id == artifact_id)
        });
        let mut reply = LocalReply::accepted(
            command,
            if remaining {
                "the Artifact removal is pending Hub confirmation"
            } else {
                "the Hub removed the Artifact"
            },
        );
        reply.hub_confirmed = Some(!remaining);
        reply.artifact_id = Some(artifact_id.to_string());
        if !connected {
            reply.outcome = "the Artifact removal is recorded; no live Hub connection".into();
            reply.hub_confirmed = Some(false);
        }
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
        };
        if let Err(error) = request.validate() {
            return LocalReply::rejected(command, error.to_string());
        }
        let Some(record) = self.store.get(task_id) else {
            return LocalReply::rejected(command, "no locally recorded Task has this ID");
        };
        let live = record
            .deliverable_links
            .iter()
            .filter(|link| !link.remove_pending)
            .count();
        if live >= MAX_LINKS_PER_TASK {
            return LocalReply::rejected(command, "this Task already has the maximum Links");
        }
        let link_id = self.next_link_id(&record);
        let pending = PendingLink {
            link_id: link_id.clone(),
            title: request.title,
            url: request.url,
            registered: false,
            remove_pending: false,
        };
        let pending_for_write = pending.clone();
        if let Err(error) =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                record.deliverable_links.push(pending_for_write);
            })
            .await
        {
            return LocalReply::rejected(
                command,
                format!("the Link intent could not be saved: {error}"),
            );
        }
        let connected = self.sync_deliverables_now(task_id).await;
        let registered = self
            .store
            .get(task_id)
            .and_then(|record| {
                record
                    .deliverable_links
                    .into_iter()
                    .find(|link| link.link_id == link_id)
            })
            .is_some_and(|link| link.registered);
        let mut reply = LocalReply::accepted(
            command,
            if registered {
                "the Hub stored the Link"
            } else if connected {
                "the Link is recorded and its registration is pending"
            } else {
                "the Link is recorded; no live Hub connection, its registration will resume"
            },
        );
        reply.hub_confirmed = Some(registered);
        reply.link_id = Some(link_id);
        reply
    }

    async fn remove_link(
        &self,
        command: &LocalCommand,
        task_id: &TaskId,
        link_id: &str,
    ) -> LocalReply {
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
        let connected = self.sync_deliverables_now(task_id).await;
        let remaining = self.store.get(task_id).is_some_and(|record| {
            record
                .deliverable_links
                .iter()
                .any(|link| link.link_id == link_id)
        });
        let mut reply = LocalReply::accepted(
            command,
            if remaining {
                "the Link removal is pending Hub confirmation"
            } else {
                "the Hub removed the Link"
            },
        );
        reply.hub_confirmed = Some(!remaining);
        reply.link_id = Some(link_id.to_string());
        if !connected {
            reply.outcome = "the Link removal is recorded; no live Hub connection".into();
            reply.hub_confirmed = Some(false);
        }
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

    fn aggregate_too_large(&self, record: &LocalTaskRecord, staged: &StagedArtifact) -> bool {
        let existing: u64 = record
            .deliverable_artifacts
            .iter()
            .filter(|artifact| !artifact.remove_pending)
            .map(|artifact| artifact.size_bytes)
            .sum();
        existing.saturating_add(staged.size_bytes) > MAX_ARTIFACT_TOTAL_BYTES
    }
}
