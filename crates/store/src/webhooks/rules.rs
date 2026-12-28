//! Pure validation and merge rules for dynamic webhook scope filters and custom
//! static headers.

use std::collections::BTreeMap;

use protocol::{EventFilter, SpaceId, TaskId, WorkerId};

use super::types::WebhookFilterUpdate;
use crate::error::StoreError;

fn parse_space_filter(raw: Option<&str>) -> Result<Option<SpaceId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => {
            let parsed = SpaceId::new(raw);
            if !parsed.is_canonical() {
                return Err(StoreError::invalid("spaceId is not a canonical Space id"));
            }
            Ok(Some(parsed))
        }
    }
}

fn parse_task_filter(raw: Option<&str>) -> Result<Option<TaskId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => TaskId::new(raw)
            .map(Some)
            .map_err(|_| StoreError::invalid("taskId is not a canonical Task id")),
    }
}

fn parse_worker_filter(raw: Option<&str>) -> Result<Option<WorkerId>, StoreError> {
    match raw {
        None => Ok(None),
        Some(raw) => WorkerId::new(raw)
            .map(Some)
            .map_err(|_| StoreError::invalid("workerId is not a canonical Worker id")),
    }
}

pub(super) fn apply_filter_update(
    current: &EventFilter,
    update: &WebhookFilterUpdate,
) -> Result<EventFilter, StoreError> {
    let space_id = match &update.space_id {
        None => current.space_id.clone(),
        Some(raw) => parse_space_filter(raw.as_deref())?,
    };
    let task_id = match &update.task_id {
        None => current.task_id.clone(),
        Some(raw) => parse_task_filter(raw.as_deref())?,
    };
    let worker_id = match &update.worker_id {
        None => current.worker_id.clone(),
        Some(raw) => parse_worker_filter(raw.as_deref())?,
    };
    Ok(EventFilter {
        space_id,
        task_id,
        worker_id,
    })
}

pub(super) fn apply_headers_patch(
    current: &BTreeMap<String, String>,
    set: &BTreeMap<String, String>,
    clear: &[String],
) -> Result<BTreeMap<String, String>, StoreError> {
    // Folding into the existing map would otherwise silently discard case-only duplicates.
    protocol::validate_webhook_headers(set).map_err(StoreError::invalid)?;
    for name in clear {
        if !protocol::is_webhook_header_name(name)
            || protocol::is_reserved_webhook_header_name(name)
        {
            return Err(StoreError::invalid(
                "headers contains an invalid header name",
            ));
        }
    }
    let mut next = current.clone();
    for name in clear {
        next.retain(|existing, _| !existing.eq_ignore_ascii_case(name));
    }
    for (name, value) in set {
        next.retain(|existing, _| !existing.eq_ignore_ascii_case(name));
        next.insert(name.clone(), value.clone());
    }
    protocol::validate_webhook_headers(&next).map_err(StoreError::invalid)?;
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_patch_must_not_overwrite_case_only_duplicates_within_set() {
        let current = BTreeMap::from([("X-Key".into(), "old".into())]);
        let mut set = BTreeMap::from([("x-key".into(), "new".into())]);
        assert_eq!(apply_headers_patch(&current, &set, &[]).unwrap(), set);
        set.insert("X-Key".into(), "other".into());
        let error = apply_headers_patch(&current, &set, &[]).unwrap_err();
        assert!(error.to_string().contains("duplicate header name"));
    }
}
