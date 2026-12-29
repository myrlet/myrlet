//! Local Task Bundle template preparation: decoding, variable expansion, symbolic
//! dependency normalization, and deterministic topological ordering.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use protocol::{
    DependencyCondition, SpaceId, TaskBundleImportRequest, TaskDefinition, TaskReference,
};
use serde_json::{Map, Value};

use crate::template;
use crate::CliError;

const MAX_BUNDLE_BYTES: u64 = 1024 * 1024;

/// Read, expand, validate, and topologically order one JSON or YAML Bundle template.
///
/// The returned request is ready for the unchanged bundle-import wire contract. Role defaults
/// remain deferred to the Hub; local validation only checks what can be known offline.
pub(crate) fn prepare_bundle(
    path: &str,
    variables: &BTreeMap<String, String>,
) -> Result<TaskBundleImportRequest, CliError> {
    let file = File::open(path)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    let mut bytes = Vec::new();
    file.take(MAX_BUNDLE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(CliError::Runtime(format!(
            "bundle {path} exceeds the {MAX_BUNDLE_BYTES}-byte limit"
        )));
    }
    let text = String::from_utf8(bytes)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    let mut document = decode_document(path, &text)?;
    template::expand_value(&mut document, variables)
        .map_err(|error| CliError::Runtime(format!("invalid bundle {path}: {error}")))?;
    normalize_dependency_aliases(&mut document)
        .map_err(|error| CliError::Runtime(format!("invalid bundle {path}: {error}")))?;
    let mut request: TaskBundleImportRequest = serde_json::from_value(document)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))?;
    request
        .validate()
        .map_err(|error| CliError::Runtime(format!("invalid bundle {path}: {error}")))?;
    sort_tasks(&mut request)
        .map_err(|error| CliError::Runtime(format!("invalid bundle {path}: {error}")))?;
    Ok(request)
}

fn decode_document(path: &str, text: &str) -> Result<Value, CliError> {
    let is_yaml = Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
        });
    let parsed: Result<Value, String> = if is_yaml {
        serde_saphyr::from_str(text).map_err(|error| error.to_string())
    } else {
        serde_json::from_str(text).map_err(|error| error.to_string())
    };
    parsed.map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}

/// Convert the template-only `dependsOn` / `dependsOnIdle` aliases into the wire
/// `dependencies` shape while preserving any explicitly authored dependencies.
fn normalize_dependency_aliases(document: &mut Value) -> Result<(), String> {
    let Some(tasks) = document.get_mut("tasks").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    for (index, task) in tasks.iter_mut().enumerate() {
        let Some(object) = task.as_object_mut() else {
            continue;
        };
        let finished = remove_dependency_alias(object, "dependsOn", index)?;
        let idle = remove_dependency_alias(object, "dependsOnIdle", index)?;
        if finished.is_empty() && idle.is_empty() {
            continue;
        }
        let dependencies = object
            .entry("dependencies")
            .or_insert_with(|| Value::Array(Vec::new()));
        let Some(dependencies) = dependencies.as_array_mut() else {
            return Err(format!(
                "task at index {index} field `dependencies` must be an array"
            ));
        };
        dependencies.extend(
            finished
                .into_iter()
                .map(|task_id| dependency_value(task_id, DependencyCondition::Finished)),
        );
        dependencies.extend(
            idle.into_iter()
                .map(|task_id| dependency_value(task_id, DependencyCondition::Idle)),
        );
    }
    Ok(())
}

fn remove_dependency_alias(
    object: &mut Map<String, Value>,
    field: &str,
    index: usize,
) -> Result<Vec<String>, String> {
    let Some(raw) = object.remove(field) else {
        return Ok(Vec::new());
    };
    match raw {
        Value::String(reference) => Ok(vec![reference]),
        Value::Array(items) => items
            .into_iter()
            .enumerate()
            .map(|(item_index, item)| match item {
                Value::String(reference) => Ok(reference),
                _ => Err(format!(
                    "task at index {index} field `{field}[{item_index}]` must be a string"
                )),
            })
            .collect(),
        _ => Err(format!(
            "task at index {index} field `{field}` must be a string or array of strings"
        )),
    }
}

fn dependency_value(task_id: String, condition: DependencyCondition) -> Value {
    serde_json::json!({
        "taskId": task_id,
        "condition": condition.as_str(),
    })
}

/// Resolve bundle-local dependency references and stable-sort Tasks so prerequisites precede
/// dependents. External Hub Task IDs stay external and do not constrain local order.
fn sort_tasks(request: &mut TaskBundleImportRequest) -> Result<(), String> {
    let count = request.tasks.len();
    let refs: HashMap<String, usize> = request
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(index, task)| {
            task.client_ref
                .as_ref()
                .map(|reference| (reference.clone(), index))
        })
        .collect();
    let mut handles: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, task) in request.tasks.iter().enumerate() {
        if let Some(handle) = &task.handle {
            handles
                .entry(handle.as_str().to_owned())
                .or_default()
                .push(index);
        }
    }

    let mut edges = vec![Vec::new(); count];
    let mut indegree = vec![0usize; count];
    for (index, task) in request.tasks.iter().enumerate() {
        let parent = match &task.parent_task_id {
            Some(parent) => resolve_reference(index, parent, &refs, &handles, &request.tasks)?,
            None => None,
        };
        if parent == Some(index) {
            return Err(format!(
                "task {} cannot be its own parent",
                task_label(index, task)
            ));
        }
        let mut dependencies = Vec::new();
        let mut seen = HashSet::new();
        for dependency in &task.dependencies {
            let Some(target) =
                resolve_reference(index, &dependency.task_id, &refs, &handles, &request.tasks)?
            else {
                continue;
            };
            if !seen.insert(target) {
                return Err(format!(
                    "task {} has duplicate dependencies after reference resolution",
                    task_label(index, task)
                ));
            }
            dependencies.push(target);
        }
        if let Some(parent) = parent {
            edges[parent].push(index);
            indegree[index] += 1;
        }
        for target in dependencies {
            if Some(target) == parent {
                continue;
            }
            edges[target].push(index);
            indegree[index] += 1;
        }
    }

    let mut ready = BinaryHeap::new();
    for (index, degree) in indegree.iter().enumerate() {
        if *degree == 0 {
            ready.push(Reverse(index));
        }
    }
    let mut order = Vec::with_capacity(count);
    while let Some(Reverse(index)) = ready.pop() {
        order.push(index);
        for &dependent in &edges[index] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.push(Reverse(dependent));
            }
        }
    }
    if order.len() != count {
        let cycle: Vec<String> = request
            .tasks
            .iter()
            .enumerate()
            .filter(|(index, _)| indegree[*index] > 0)
            .map(|(index, task)| task_label(index, task))
            .collect();
        return Err(format!(
            "bundle parent or dependency cycle involves {}",
            cycle.join(", ")
        ));
    }

    let mut slots: Vec<_> = std::mem::take(&mut request.tasks)
        .into_iter()
        .map(Some)
        .collect();
    request.tasks = order
        .into_iter()
        .map(|index| {
            slots
                .get_mut(index)
                .and_then(Option::take)
                .ok_or_else(|| "invalid bundle task order".to_owned())
        })
        .collect::<Result<_, _>>()?;
    Ok(())
}

fn resolve_reference(
    source_index: usize,
    reference: &TaskReference,
    refs: &HashMap<String, usize>,
    handles: &HashMap<String, Vec<usize>>,
    tasks: &[TaskDefinition<TaskReference>],
) -> Result<Option<usize>, String> {
    let TaskReference::ClientRef(local) = reference else {
        return Ok(None);
    };
    if let Some(handle) = local.strip_prefix('@') {
        let candidates = handles
            .get(handle)
            .ok_or_else(|| format!("unknown bundle handle reference {local:?}"))?;
        if let [only] = candidates.as_slice() {
            return Ok(Some(*only));
        }
        if let Some(space) = known_space(&tasks[source_index]) {
            let matches: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&index| known_space(&tasks[index]) == Some(space))
                .collect();
            if let [only] = matches.as_slice() {
                return Ok(Some(*only));
            }
            if matches.len() > 1 {
                return Err(format!(
                    "bundle handle reference {local:?} is duplicated in Space {:?}",
                    space.as_str()
                ));
            }
        }
        return Err(format!(
            "bundle handle reference {local:?} is ambiguous; set explicit spaceId values"
        ));
    }
    refs.get(local)
        .copied()
        .map(Some)
        .ok_or_else(|| format!("unknown bundle clientRef {local:?}"))
}

/// A Task's Space is known locally unless a Role must supply it at import time.
fn known_space(task: &TaskDefinition<TaskReference>) -> Option<&SpaceId> {
    (task.role.is_none() || task.presence.space_id).then_some(&task.space_id)
}

fn task_label(index: usize, task: &TaskDefinition<TaskReference>) -> String {
    task.client_ref
        .as_deref()
        .map(|reference| format!("{reference:?}"))
        .or_else(|| task.handle.as_ref().map(|handle| format!("@{handle}")))
        .unwrap_or_else(|| format!("#{index}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(value: Value) -> TaskBundleImportRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn normalizes_dependency_aliases_and_preserves_explicit_dependencies() {
        let mut document = json!({
            "tasks": [{
                "title": "task",
                "prompt": "p",
                "dependencies": [{"taskId": "existing"}],
                "dependsOn": ["first", "@second"],
                "dependsOnIdle": "gate"
            }]
        });
        normalize_dependency_aliases(&mut document).unwrap();
        let request = request(document);
        let dependencies = &request.tasks[0].dependencies;
        assert_eq!(dependencies.len(), 4);
        assert_eq!(dependencies[0].task_id.as_str(), "existing");
        assert_eq!(dependencies[1].condition, DependencyCondition::Finished);
        assert_eq!(dependencies[2].task_id.as_str(), "@second");
        assert_eq!(dependencies[3].condition, DependencyCondition::Idle);
    }

    #[test]
    fn sorts_dependencies_before_dependents_and_detects_handle_cycles() {
        let mut bundle = request(json!({
            "tasks": [
                { "clientRef": "deploy", "title": "Deploy", "prompt": "p",
                  "handle": "deploy", "dependencies": [{"taskId": "@build"}] },
                { "clientRef": "build", "title": "Build", "prompt": "p", "handle": "build" }
            ]
        }));
        sort_tasks(&mut bundle).unwrap();
        assert_eq!(bundle.tasks[0].client_ref.as_deref(), Some("build"));
        assert_eq!(bundle.tasks[1].client_ref.as_deref(), Some("deploy"));

        let mut cyclic = request(json!({
            "tasks": [
                { "clientRef": "a", "title": "A", "prompt": "p", "handle": "a",
                  "dependencies": [{"taskId": "@b"}] },
                { "clientRef": "b", "title": "B", "prompt": "p", "handle": "b",
                  "dependencies": [{"taskId": "@a"}] }
            ]
        }));
        let error = sort_tasks(&mut cyclic).unwrap_err();
        assert!(error.contains("cycle"), "{error}");
    }

    #[test]
    fn unknown_handle_and_external_task_id_behave_differently() {
        let mut bundle = request(json!({
            "tasks": [
                { "clientRef": "a", "title": "A", "prompt": "p",
                  "dependencies": [{"taskId": "R1DX502S605EFK24"}] }
            ]
        }));
        sort_tasks(&mut bundle).unwrap();

        let mut missing = request(json!({
            "tasks": [
                { "clientRef": "a", "title": "A", "prompt": "p",
                  "dependencies": [{"taskId": "@missing"}] }
            ]
        }));
        let error = sort_tasks(&mut missing).unwrap_err();
        assert!(error.contains("unknown bundle handle"), "{error}");
    }

    #[test]
    fn rejects_mutual_parents_and_parent_dependency_cycles() {
        let mut mutual_parents = request(json!({
            "tasks": [
                { "clientRef": "a", "handle": "a", "title": "A", "prompt": "p",
                  "parentTaskId": "@b" },
                { "clientRef": "b", "handle": "b", "title": "B", "prompt": "p",
                  "parentTaskId": "@a" }
            ]
        }));
        let error = sort_tasks(&mut mutual_parents).unwrap_err();
        assert!(error.contains("cycle"), "{error}");

        let mut parent_dependency = request(json!({
            "tasks": [
                { "clientRef": "parent", "handle": "parent", "title": "Parent", "prompt": "p",
                  "dependencies": [{"taskId": "@child"}] },
                { "clientRef": "child", "handle": "child", "title": "Child", "prompt": "p",
                  "parentTaskId": "@parent" }
            ]
        }));
        let error = sort_tasks(&mut parent_dependency).unwrap_err();
        assert!(error.contains("cycle"), "{error}");
    }

    #[test]
    fn sorts_acyclic_parent_and_dependency_chains() {
        let mut bundle = request(json!({
            "tasks": [
                { "clientRef": "grandchild", "title": "Grandchild", "prompt": "p",
                  "parentTaskId": "@child" },
                { "clientRef": "sibling", "title": "Sibling", "prompt": "p",
                  "parentTaskId": "@root",
                  "dependencies": [{"taskId": "@root"}, {"taskId": "@child"}] },
                { "clientRef": "child", "handle": "child", "title": "Child", "prompt": "p",
                  "parentTaskId": "@root" },
                { "clientRef": "root", "handle": "root", "title": "Root", "prompt": "p" }
            ]
        }));
        sort_tasks(&mut bundle).unwrap();
        let order: Vec<&str> = bundle
            .tasks
            .iter()
            .map(|task| task.client_ref.as_deref().unwrap())
            .collect();
        assert_eq!(order, vec!["root", "child", "grandchild", "sibling"]);
    }
}
