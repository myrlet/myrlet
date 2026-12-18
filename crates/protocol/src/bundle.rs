//! Atomic Task Bundle import: up to 100 Tasks with bundle-local references.

use crate::id::TaskId;
use crate::task::{TaskDefinition, TaskReference, TaskValidationError};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use thiserror::Error;

pub const MAX_BUNDLE_TASKS: usize = 100;
pub const MAX_TREE_DEPTH: u8 = 5;

/// Bundle import request; creates and submit-authorizes every Task in one transaction.
///
/// Executions become `queued` or `held` according to dependency readiness. Coordination
/// state is derived. Import never picks a Worker or claims a Task.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskBundleImportRequest {
    pub tasks: Vec<TaskDefinition<TaskReference>>,
}

impl Serialize for TaskBundleImportRequest {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;

        // Preserve each Task's submit-time field presence so omitted values can still inherit
        // from its Role after the request crosses the wire. The stored response remains the
        // ordinary full Task snapshot.
        let tasks: Vec<_> = self
            .tasks
            .iter()
            .map(TaskDefinition::submission_json)
            .collect();
        let mut state = serializer.serialize_struct("TaskBundleImportRequest", 1)?;
        state.serialize_field("tasks", &tasks)?;
        state.end()
    }
}

/// Bundle import response with resolved local references and receipts in input order.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBundleImportResponse {
    pub client_ref_to_task_id: BTreeMap<String, TaskId>,
    pub tasks: Vec<crate::TaskReceipt>,
    /// Task IDs that are `queued` and claimable immediately.
    #[serde(default)]
    pub eligible_task_ids: Vec<TaskId>,
}

impl TaskBundleImportRequest {
    /// Validate the bundle and every contained definition before persistence.
    pub fn validate(&self) -> Result<(), BundleValidationError> {
        if self.tasks.is_empty() || self.tasks.len() > MAX_BUNDLE_TASKS {
            return Err(BundleValidationError::TaskCountOutOfRange);
        }
        let mut refs: HashMap<&str, usize> = HashMap::with_capacity(self.tasks.len());
        for (index, task) in self.tasks.iter().enumerate() {
            task.validate_bundle()
                .map_err(|source| BundleValidationError::InvalidTask(index, source))?;
            let Some(client_ref) = task.client_ref.as_deref() else {
                continue;
            };
            if TaskId::new(client_ref).is_ok() {
                return Err(BundleValidationError::ReservedClientRef(
                    client_ref.to_owned(),
                ));
            }
            if refs.insert(client_ref, index).is_some() {
                return Err(BundleValidationError::DuplicateClientRef(
                    client_ref.to_owned(),
                ));
            }
        }
        let mut parent_edges = vec![Vec::new(); self.tasks.len()];
        let mut dependency_edges = vec![Vec::new(); self.tasks.len()];
        let mut parent_of = Vec::with_capacity(self.tasks.len());
        for (index, task) in self.tasks.iter().enumerate() {
            let self_parent = task
                .parent_task_id
                .as_ref()
                .is_some_and(|parent| task.client_ref.as_deref() == Some(parent.as_str()));
            if self_parent {
                return Err(BundleValidationError::SelfParent(index));
            }
            let parent = task
                .parent_task_id
                .as_ref()
                .and_then(|parent| refs.get(parent.as_str()).copied());
            if let Some(parent_index) = parent {
                parent_edges[parent_index].push(index);
            }
            parent_of.push(parent);
            for dependency in &task.dependencies {
                let Some(&dependency_index) = refs.get(dependency.task_id.as_str()) else {
                    continue;
                };
                if self.tasks[dependency_index].parent_task_id != task.parent_task_id {
                    return Err(BundleValidationError::NonSiblingDependency(
                        index,
                        dependency.task_id.clone(),
                    ));
                }
                let task_space_resolved = task.role.is_none() || task.presence.space_id;
                let dependency_task = &self.tasks[dependency_index];
                let dependency_space_resolved =
                    dependency_task.role.is_none() || dependency_task.presence.space_id;
                if task_space_resolved
                    && dependency_space_resolved
                    && dependency_task.space_id != task.space_id
                {
                    return Err(BundleValidationError::CrossSpaceDependency(
                        index,
                        dependency.task_id.clone(),
                    ));
                }
                dependency_edges[dependency_index].push(index);
            }
        }
        if let Some(index) = find_cycle(&parent_edges) {
            return Err(BundleValidationError::ParentCycle(index));
        }
        if let Some(index) = find_cycle(&dependency_edges) {
            return Err(BundleValidationError::DependencyCycle(index));
        }
        match (0..self.tasks.len()).find(|&index| depth_of(index, &parent_of) > MAX_TREE_DEPTH) {
            Some(index) => Err(BundleValidationError::DepthExceeded(index)),
            None => Ok(()),
        }
    }
}

fn find_cycle(edges: &[Vec<usize>]) -> Option<usize> {
    let mut indegree = vec![0usize; edges.len()];
    for targets in edges {
        for &target in targets {
            indegree[target] += 1;
        }
    }
    let mut ready: Vec<usize> = (0..edges.len())
        .filter(|&index| indegree[index] == 0)
        .collect();
    while let Some(index) = ready.pop() {
        for &target in &edges[index] {
            indegree[target] -= 1;
            if indegree[target] == 0 {
                ready.push(target);
            }
        }
    }
    (0..edges.len()).find(|&index| indegree[index] > 0)
}

fn depth_of(index: usize, parent_of: &[Option<usize>]) -> u8 {
    let mut depth = 1u8;
    let mut current = index;
    while let Some(parent) = parent_of[current] {
        depth = depth.saturating_add(1);
        current = parent;
    }
    depth
}

/// Rejection reasons for an invalid Bundle import.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BundleValidationError {
    #[error("bundle must contain between 1 and 100 tasks")]
    TaskCountOutOfRange,
    #[error("task at index {0} is invalid")]
    InvalidTask(usize, #[source] TaskValidationError),
    #[error("clientRef {0} is a canonical Hub Task ID")]
    ReservedClientRef(String),
    #[error("duplicate clientRef {0}")]
    DuplicateClientRef(String),
    #[error("task at index {0} cannot be its own parent")]
    SelfParent(usize),
    #[error("task at index {0} introduces a parent cycle")]
    ParentCycle(usize),
    #[error("task at index {0} exceeds the maximum tree depth")]
    DepthExceeded(usize),
    #[error("task at index {0} depends on non-sibling task {1}")]
    NonSiblingDependency(usize, TaskReference),
    #[error("task at index {0} depends on task {1} in another Space")]
    CrossSpaceDependency(usize, TaskReference),
    #[error("task at index {0} participates in a dependency cycle")]
    DependencyCycle(usize),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::DependencyCondition;
    use BundleValidationError as E;

    fn reference(raw: &str) -> TaskReference {
        match TaskId::new(raw) {
            Ok(id) => TaskReference::TaskId(id),
            Err(_) => TaskReference::ClientRef(raw.to_owned()),
        }
    }

    fn dependency(raw: &str) -> crate::Dependency<TaskReference> {
        crate::Dependency {
            task_id: reference(raw),
            condition: DependencyCondition::Finished,
        }
    }

    fn task(client_ref: &str, parent: Option<&str>) -> TaskDefinition<TaskReference> {
        let mut task: TaskDefinition<TaskReference> = serde_json::from_value(serde_json::json!({
            "clientRef": client_ref, "title": client_ref, "prompt": "p"
        }))
        .unwrap();
        task.parent_task_id = parent.map(reference);
        task
    }

    fn check(specs: Vec<(&str, Option<&str>)>) -> Result<(), E> {
        let tasks = specs.into_iter().map(|(r, p)| task(r, p)).collect();
        TaskBundleImportRequest { tasks }.validate()
    }

    #[test]
    fn accepts_valid_and_rejects_bad_references_and_excess_depth() {
        let mut child = task("child", Some("root"));
        child.dependencies = vec![dependency("sibling")];
        let valid = vec![task("root", None), child, task("sibling", Some("root"))];
        assert_eq!(TaskBundleImportRequest { tasks: valid }.validate(), Ok(()));
        let duplicate = check(vec![("a", None), ("a", None)]);
        assert_eq!(duplicate, Err(E::DuplicateClientRef("a".into())));
        assert_eq!(check(vec![("a", Some("a"))]), Err(E::SelfParent(0)));
        let cycle = check(vec![("a", Some("b")), ("b", Some("a"))]);
        assert_eq!(cycle, Err(E::ParentCycle(0)));
        let refs = ["d1", "d2", "d3", "d4", "d5", "d6"];
        let chain = (0..refs.len()).map(|i| (refs[i], i.checked_sub(1).map(|p| refs[p])));
        let depth = check(chain.collect());
        assert_eq!(depth, Err(E::DepthExceeded(5)));
    }

    /// An empty `clientRef` is rejected by the contained definition's own validation, so the
    /// bundle reports it as an invalid task rather than carrying a second, redundant rule.
    #[test]
    fn an_empty_client_ref_is_reported_as_an_invalid_task() {
        let mut blank: TaskDefinition<TaskReference> = serde_json::from_value(serde_json::json!({
            "title": "z", "prompt": "p"
        }))
        .unwrap();
        blank.client_ref = Some(String::new());
        assert_eq!(
            TaskBundleImportRequest { tasks: vec![blank] }.validate(),
            Err(E::InvalidTask(0, TaskValidationError::EmptyClientRef))
        );
    }

    #[test]
    fn reserves_client_refs_that_are_canonical_hub_task_ids() {
        for client_ref in ["7K3M9X2R5T8N4Q6P", "0000000000000000", "ZZZZZZZZZZZZZZZZ"] {
            assert_eq!(
                check(vec![(client_ref, None)]),
                Err(E::ReservedClientRef(client_ref.into()))
            );
        }
        assert_eq!(check(vec![("backend", None)]), Ok(()));
        assert_eq!(check(vec![("task_existing", None)]), Ok(()));
    }

    #[test]
    fn rejects_non_sibling_and_cyclic_dependencies() {
        let mut other = task("other", None);
        other.dependencies = vec![dependency("child")];
        let bundle = vec![task("root", None), task("child", Some("root")), other];
        let error = TaskBundleImportRequest { tasks: bundle }.validate();
        let expected = E::NonSiblingDependency(2, reference("child"));
        assert_eq!(error, Err(expected));
        let mut first = task("first", Some("root"));
        let mut second = task("second", Some("root"));
        first.dependencies = vec![dependency("second")];
        second.dependencies = vec![dependency("first")];
        let bundle = vec![task("root", None), first, second];
        let error = TaskBundleImportRequest { tasks: bundle }.validate();
        assert_eq!(error, Err(E::DependencyCycle(1)));

        // Dependencies must stay in the same Space even when both are siblings.
        let mut cross = task("cross", None);
        cross.space_id = crate::SpaceId::new("other");
        cross.dependencies = vec![dependency("root")];
        let bundle = vec![task("root", None), cross];
        assert_eq!(
            TaskBundleImportRequest { tasks: bundle }.validate(),
            Err(E::CrossSpaceDependency(1, reference("root")))
        );
    }

    #[test]
    fn serialization_preserves_role_presence_and_explicit_defaults() {
        let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
            "tasks": [{ "title": "Role task", "role": "dev" }]
        }))
        .unwrap();
        assert_eq!(request.validate(), Ok(()));
        let encoded = serde_json::to_value(&request).unwrap();
        let task = &encoded["tasks"][0];
        assert!(task.get("spaceId").is_none());
        assert!(task.get("priority").is_none());
        assert!(task.get("routing").is_none());
        assert!(task.get("execution").is_none());

        let explicit: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
            "tasks": [{
                "title": "Explicit role task",
                "role": "dev",
                "spaceId": "ops",
                "priority": "normal",
                "routing": { "requiredCapabilities": ["docker"] },
                "execution": { "completionPolicy": "auto" }
            }]
        }))
        .unwrap();
        let encoded = serde_json::to_value(&explicit).unwrap();
        let task = &encoded["tasks"][0];
        assert_eq!(task["spaceId"], "ops");
        assert_eq!(task["priority"], "normal");
        assert_eq!(
            task["routing"]["requiredCapabilities"],
            serde_json::json!(["docker"])
        );
        assert_eq!(task["execution"]["completionPolicy"], "auto");
    }

    #[test]
    fn deferred_role_space_is_validated_after_submission_resolution() {
        let mut first = task("first", None);
        first.space_id = crate::SpaceId::new("reviews");
        let mut second = task("second", None);
        second.role = Some(crate::RoleName::new("reviewer").unwrap());
        second.dependencies = vec![dependency("first")];
        let deferred = TaskBundleImportRequest {
            tasks: vec![first.clone(), second.clone()],
        };
        assert_eq!(deferred.validate(), Ok(()));

        // Once the caller supplies an explicit Space, it already overrides the Role and can
        // be checked without Hub-side Role lookup.
        second.presence.space_id = true;
        assert_eq!(
            TaskBundleImportRequest {
                tasks: vec![first, second],
            }
            .validate(),
            Err(E::CrossSpaceDependency(1, reference("first")))
        );
    }
}
