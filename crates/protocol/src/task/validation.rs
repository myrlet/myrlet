use std::collections::HashSet;

use thiserror::Error;

use super::{
    TaskDefinition, TaskReference, MAX_CLIENT_REF_BYTES, MAX_DEPENDENCIES, MAX_EXTERNAL_REFERENCES,
    MAX_PREFERRED_MODEL_BYTES, MAX_PROMPT_BYTES, MAX_TAGS, MAX_TAG_CHARS, MAX_TITLE_CHARS,
};
use crate::id::{is_space_id, TaskId};

impl<R: AsRef<str>> TaskDefinition<R> {
    fn validate_executable(&self) -> Result<(), TaskValidationError> {
        self.validate_common(true)
    }

    fn validate_common(&self, require_prompt: bool) -> Result<(), TaskValidationError> {
        if self.title.trim().is_empty() {
            return Err(TaskValidationError::EmptyTitle);
        }
        if self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(TaskValidationError::TitleTooLong);
        }
        if require_prompt && self.prompt.trim().is_empty() {
            return Err(TaskValidationError::EmptyPrompt);
        }
        if self.prompt.len() > MAX_PROMPT_BYTES {
            return Err(TaskValidationError::PromptTooLong);
        }
        if !is_space_id(self.space_id.as_str()) {
            return Err(TaskValidationError::InvalidSpace);
        }
        if let Some(client_ref) = &self.client_ref {
            if client_ref.is_empty() {
                return Err(TaskValidationError::EmptyClientRef);
            }
            if client_ref.len() > MAX_CLIENT_REF_BYTES {
                return Err(TaskValidationError::ClientRefTooLong);
            }
        }
        validate_tag_list(&self.tags)?;
        if self.dependencies.len() > MAX_DEPENDENCIES {
            return Err(TaskValidationError::TooManyDependencies);
        }
        let mut seen = HashSet::with_capacity(self.dependencies.len());
        if self
            .dependencies
            .iter()
            .any(|dep| !seen.insert(dep.task_id.as_ref()))
        {
            return Err(TaskValidationError::DuplicateDependency);
        }
        if self.external_references.len() > MAX_EXTERNAL_REFERENCES {
            return Err(TaskValidationError::TooManyExternalReferences);
        }
        if self.routing.required_capabilities.len() > crate::MAX_WORKER_CAPABILITIES {
            return Err(TaskValidationError::TooManyRequiredCapabilities);
        }
        if self
            .routing
            .required_capabilities
            .iter()
            .any(|name| !crate::is_capability_name(name))
        {
            return Err(TaskValidationError::InvalidCapability);
        }
        if let Some(name) = &self.routing.preferred_executor_name {
            if !crate::is_executor_name(name) {
                return Err(TaskValidationError::InvalidExecutorName);
            }
        }
        if let Some(model) = &self.execution.preferred_model {
            if model.len() > MAX_PREFERRED_MODEL_BYTES {
                return Err(TaskValidationError::PreferredModelTooLong);
            }
        }
        // A whole-execution bound must fit the signed millisecond clock used by recovery.
        if self
            .execution
            .timeout_seconds
            .is_some_and(|seconds| seconds > i64::MAX as u64 / 1_000)
        {
            return Err(TaskValidationError::TimeoutTooLong);
        }
        Ok(())
    }
}

impl TaskDefinition<TaskId> {
    /// The definition for a business retry: a brand-new Task repeating `source` without its
    /// submission-only `clientRef`, `role`, or `handle`, linked back through `sourceTaskId`.
    pub fn retry_from(source: Self, source_task_id: TaskId) -> Result<Self, &'static str> {
        Ok(Self {
            client_ref: None,
            source_task_id: Some(source_task_id),
            role: None,
            handle: None,
            ..source
        })
    }

    /// Validate an executable definition before the Hub authorizes execution.
    pub fn validate(&self) -> Result<(), TaskValidationError> {
        self.validate_executable()
    }

    /// Validate a draft definition: every bound applies, but a draft may keep a blank prompt
    /// until it is triggered. A triggered draft requires the complete executable definition.
    pub fn validate_draft(&self) -> Result<(), TaskValidationError> {
        self.validate_common(false)
    }

    /// Validate a standalone Schedule template.
    pub fn validate_schedule(&self) -> Result<(), TaskValidationError> {
        self.validate()
    }
}

impl TaskDefinition<TaskReference> {
    /// Validate one raw bundle task before local `clientRef` resolution.
    pub fn validate_bundle(&self) -> Result<(), TaskValidationError> {
        if self.role.is_some() {
            // Role resolution may compose the Named Prompt before the Hub validates the
            // resolved executable snapshot.
            self.validate_common(false)
        } else {
            self.validate_executable()
        }
    }
}

/// Validate the shared Task/Role tag list bounds.
pub(crate) fn validate_tag_list(tags: &[String]) -> Result<(), TaskValidationError> {
    if tags.len() > MAX_TAGS {
        return Err(TaskValidationError::TooManyTags);
    }
    if tags.iter().any(|tag| tag.chars().count() > MAX_TAG_CHARS) {
        return Err(TaskValidationError::TagTooLong);
    }
    Ok(())
}

/// Rejection reasons for an invalid [`TaskDefinition`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TaskValidationError {
    #[error("title must not be empty")]
    EmptyTitle,
    #[error("title exceeds the maximum length")]
    TitleTooLong,
    #[error("prompt must not be empty")]
    EmptyPrompt,
    #[error("prompt exceeds the maximum size")]
    PromptTooLong,
    #[error("spaceId must match the ASCII token format")]
    InvalidSpace,
    #[error("clientRef must not be empty")]
    EmptyClientRef,
    #[error("clientRef exceeds the maximum size")]
    ClientRefTooLong,
    #[error("too many tags")]
    TooManyTags,
    #[error("tag exceeds the maximum length")]
    TagTooLong,
    #[error("too many dependencies")]
    TooManyDependencies,
    #[error("dependencies must be unique")]
    DuplicateDependency,
    #[error("too many external references")]
    TooManyExternalReferences,
    #[error("too many required capabilities")]
    TooManyRequiredCapabilities,
    #[error("invalid capability name")]
    InvalidCapability,
    #[error("routing.preferredExecutorName is not a valid lowercase Executor alias")]
    InvalidExecutorName,
    #[error("execution.preferredModel exceeds the maximum size")]
    PreferredModelTooLong,
    #[error("execution.timeoutSeconds exceeds the supported duration")]
    TimeoutTooLong,
}
