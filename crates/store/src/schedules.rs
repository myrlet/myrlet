//! Standalone Schedules: CRUD and the transactional due-occurrence release
//! (`hub-api.md#schedules`).
//!
//! A Schedule is not a Draft or a Task. It stores a Task Definition template, its next
//! trigger instant, an optional repeat interval, and an enabled state. When due, the
//! Scheduler transactionally creates a normal Task from the template, records the stable
//! occurrence identity `(schedule_id, occurrence_at_ms)` (primary key), and advances or
//! clears the next trigger in the same transaction. Restart or concurrent due scans
//! therefore cannot create duplicate Tasks for one occurrence.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    CreateScheduleRequest, DeleteScheduleResponse, HubEventEnvelope, Schedule,
    ScheduleChangedPayload, ScheduleId, ScheduleListResponse, TaskDefinition, TaskId, TaskStatus,
    UpdateScheduleRequest, WorkerId,
};

use crate::access::Coordinator;
use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::task_row::load_task;
use crate::tasks::{
    allocate_task_id, insert_task_with_status, place_new_task, recompute_readiness,
    validate_source_task, NewTask,
};

pub const EVENT_SCHEDULE_CHANGED: &str = "schedule.changed";

const OP_CREATE: &str = "schedules.create";
const OP_UPDATE: &str = "schedules.update";
const OP_DELETE: &str = "schedules.delete";

const COLUMNS: &str = "id, name, definition_json, next_trigger_at_ms, repeat_every_seconds, \
                       enabled, created_by_worker_id, created_at_ms, updated_at_ms";

fn parse_stored_schedule_definition(raw: &str) -> Result<TaskDefinition, serde_json::Error> {
    let mut value: serde_json::Value = serde_json::from_str(raw)?;
    // Pre-release stored definitions carried the removed `kind` discriminator. The wire
    // contract still rejects `kind`; only stored payloads ignore this legacy key.
    if let Some(object) = value.as_object_mut() {
        object.remove("kind");
    }
    serde_json::from_value(value)
}

fn parse_schedule(row: &rusqlite::Row<'_>) -> rusqlite::Result<Schedule> {
    let definition_json: String = row.get(2)?;
    let definition = parse_stored_schedule_definition(&definition_json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Schedule {
        id: stored_id("schedules.id", row.get::<_, String>(0)?)?,
        name: row.get(1)?,
        definition,
        next_trigger_at_ms: row.get(3)?,
        repeat_every_seconds: row.get(4)?,
        enabled: row.get::<_, i64>(5)? != 0,
        created_by_worker_id: row
            .get::<_, Option<String>>(6)?
            .map(|raw| stored_id("schedules.created_by_worker_id", raw))
            .transpose()?,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

fn changed_event(id: &ScheduleId, removed: bool, now_ms: i64) -> HubEventEnvelope {
    invalidation(
        EVENT_SCHEDULE_CHANGED,
        serde_json::to_value(ScheduleChangedPayload {
            id: id.clone(),
            removed,
        })
        .unwrap_or(serde_json::Value::Null),
        now_ms,
    )
}

fn require_space_and_capabilities(
    tx: &Connection,
    definition: &TaskDefinition,
) -> Result<(), StoreError> {
    crate::capability::validate_required_capabilities(tx, definition)?;
    crate::space::require_space(tx, definition)?;
    Ok(())
}

fn validate_schedule_template(definition: &TaskDefinition) -> Result<(), StoreError> {
    definition
        .validate_schedule()
        .map_err(|error| StoreError::invalid(error.to_string()))
}

fn load_schedule(conn: &Connection, id: &ScheduleId) -> Result<Schedule, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM schedules WHERE id = ?1");
    conn.query_row(&sql, params![id.as_str()], parse_schedule)
        .optional()?
        .ok_or(StoreError::NotFound)
}

/// List Schedules, ID-ordered. Schedule management and reads require the Owner tier or
/// Admin; a Worker-tier credential receives a tier denial.
pub fn list_schedules(
    conn: &Connection,
    caller: &Coordinator,
) -> Result<ScheduleListResponse, StoreError> {
    caller.authenticate(conn)?;
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM schedules ORDER BY id ASC"))?;
    let rows = stmt.query_map([], parse_schedule)?;
    let mut schedules = Vec::new();
    for row in rows {
        schedules.push(row?);
    }
    Ok(ScheduleListResponse { schedules })
}

/// Read one Schedule. Requires the Owner tier or Admin.
pub fn get_schedule(
    conn: &Connection,
    id: &ScheduleId,
    caller: &Coordinator,
) -> Result<Schedule, StoreError> {
    caller.authenticate(conn)?;
    load_schedule(conn, id)
}

/// Create one Schedule. Only the Admin principal or an owner-tier Worker may write.
pub fn create_schedule(
    conn: &mut Connection,
    idempotency_key: &str,
    request: &CreateScheduleRequest,
    caller: &Coordinator,
    now_ms: i64,
) -> Result<(Schedule, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = digest_request(request)?;
    let tx = conn.transaction()?;
    caller.authenticate(&tx)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, caller.idempotency_caller(), idempotency_key),
        &digest,
    )? {
        let schedule: Schedule = serde_json::from_str(&hit.response_json)?;
        return Ok((schedule, None));
    }
    if request.definition.role.is_some() {
        return Err(StoreError::invalid(
            "role applies only to Task submission, not Schedule capture",
        ));
    }
    require_space_and_capabilities(&tx, &request.definition)?;
    validate_schedule_template(&request.definition)?;
    crate::tasks::validate_source_task(&tx, &request.definition)?;
    crate::tasks::place_new_task(&tx, &request.definition, &protocol::TaskId::generate())?;
    let schedule = insert_schedule(&tx, request, caller.owner(), now_ms)?;
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_CREATE, caller.idempotency_caller(), idempotency_key),
        &digest,
        &serde_json::to_string(&schedule)?,
        now_ms,
    )?;
    let event = changed_event(&schedule.id, false, now_ms);
    tx.commit()?;
    Ok((schedule, Some(event)))
}

fn insert_schedule(
    conn: &Connection,
    request: &CreateScheduleRequest,
    creator: Option<&WorkerId>,
    now_ms: i64,
) -> Result<Schedule, StoreError> {
    let id = ScheduleId::generate();
    let definition_json = serde_json::to_string(&request.definition)?;
    conn.execute(
        "INSERT INTO schedules (id, name, definition_json, next_trigger_at_ms, \
         repeat_every_seconds, enabled, created_by_worker_id, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            id.as_str(),
            request.name,
            definition_json,
            request.next_trigger_at_ms,
            request.repeat_every_seconds,
            i64::from(request.enabled),
            creator.map(WorkerId::as_str),
            now_ms
        ],
    )?;
    Ok(Schedule {
        id,
        name: request.name.clone(),
        definition: request.definition.clone(),
        next_trigger_at_ms: Some(request.next_trigger_at_ms),
        repeat_every_seconds: request.repeat_every_seconds,
        enabled: request.enabled,
        created_by_worker_id: creator.cloned(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

/// Edit a Schedule. Edits operate on the Schedule record, never on a Draft or Task.
pub fn update_schedule(
    conn: &mut Connection,
    idempotency_key: &str,
    id: &ScheduleId,
    request: &UpdateScheduleRequest,
    caller: &Coordinator,
    now_ms: i64,
) -> Result<(Schedule, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = digest_request(&serde_json::json!({
        "scheduleId": id.as_str(),
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    caller.authenticate(&tx)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_UPDATE, caller.idempotency_caller(), idempotency_key),
        &digest,
    )? {
        let schedule: Schedule = serde_json::from_str(&hit.response_json)?;
        return Ok((schedule, None));
    }
    let current = load_schedule(&tx, id)?;
    let name = request.name.clone().unwrap_or(current.name.clone());
    let definition = request
        .definition
        .clone()
        .unwrap_or(current.definition.clone());
    if request.definition.is_some() {
        if definition.role.is_some() {
            return Err(StoreError::invalid(
                "role applies only to Task submission, not Schedule capture",
            ));
        }
        validate_schedule_template(&definition)?;
        require_space_and_capabilities(&tx, &definition)?;
        crate::tasks::validate_source_task(&tx, &definition)?;
        crate::tasks::place_new_task(&tx, &definition, &protocol::TaskId::generate())?;
    }
    let next_trigger_at_ms = match request.next_trigger_at_ms {
        Some(value) => value,
        None => current.next_trigger_at_ms,
    };
    let repeat_every_seconds = match request.repeat_every_seconds {
        Some(value) => value,
        None => current.repeat_every_seconds,
    };
    if let (Some(at), Some(seconds)) = (next_trigger_at_ms, repeat_every_seconds) {
        if at.checked_add(seconds.saturating_mul(1_000)).is_none() {
            return Err(StoreError::invalid(
                "the next trigger plus the repeat interval overflows",
            ));
        }
    }
    if let Some(Some(at)) = request.next_trigger_at_ms {
        // Retiming to an already recorded occurrence would be skipped forever by the
        // occurrence dedup and silently wedge the Schedule; reject it as invalid input.
        let recorded: i64 = tx.query_row(
            "SELECT COUNT(*) FROM schedule_occurrences \
             WHERE schedule_id = ?1 AND occurrence_at_ms = ?2",
            params![id.as_str(), at],
            |row| row.get(0),
        )?;
        if recorded > 0 {
            return Err(StoreError::invalid(
                "nextTriggerAtMs already has a recorded occurrence for this Schedule",
            ));
        }
    }
    let enabled = request.enabled.unwrap_or(current.enabled);
    tx.execute(
        "UPDATE schedules SET name = ?1, definition_json = ?2, next_trigger_at_ms = ?3, \
         repeat_every_seconds = ?4, enabled = ?5, updated_at_ms = ?6 WHERE id = ?7",
        params![
            name,
            serde_json::to_string(&definition)?,
            next_trigger_at_ms,
            repeat_every_seconds,
            i64::from(enabled),
            now_ms,
            id.as_str()
        ],
    )?;
    let updated = Schedule {
        id: id.clone(),
        name,
        definition,
        next_trigger_at_ms,
        repeat_every_seconds,
        enabled,
        created_by_worker_id: current.created_by_worker_id,
        created_at_ms: current.created_at_ms,
        updated_at_ms: now_ms,
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_UPDATE, caller.idempotency_caller(), idempotency_key),
        &digest,
        &serde_json::to_string(&updated)?,
        now_ms,
    )?;
    let event = changed_event(id, false, now_ms);
    tx.commit()?;
    Ok((updated, Some(event)))
}

/// Delete one Schedule and its occurrence records (cascade).
pub fn delete_schedule(
    conn: &mut Connection,
    idempotency_key: &str,
    id: &ScheduleId,
    caller: &Coordinator,
    now_ms: i64,
) -> Result<(DeleteScheduleResponse, Option<HubEventEnvelope>), StoreError> {
    let digest = digest_request(&serde_json::json!({ "scheduleId": id.as_str() }))?;
    let tx = conn.transaction()?;
    caller.authenticate(&tx)?;
    if let Some(hit) = check_idempotency(
        &tx,
        IdempotencyScope::new(OP_DELETE, caller.idempotency_caller(), idempotency_key),
        &digest,
    )? {
        let response: DeleteScheduleResponse = serde_json::from_str(&hit.response_json)?;
        return Ok((response, None));
    }
    let removed = tx.execute("DELETE FROM schedules WHERE id = ?1", params![id.as_str()])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    let response = DeleteScheduleResponse {
        id: id.clone(),
        removed: true,
    };
    record_idempotency(
        &tx,
        IdempotencyScope::new(OP_DELETE, caller.idempotency_caller(), idempotency_key),
        &digest,
        &serde_json::to_string(&response)?,
        now_ms,
    )?;
    let event = changed_event(id, true, now_ms);
    tx.commit()?;
    Ok((response, Some(event)))
}

/// One due Schedule ID in `(next_trigger_at_ms, id)` order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueScheduleCursor {
    pub next_trigger_at_ms: i64,
    pub schedule_id: ScheduleId,
}

/// One bounded page of due Schedules after a cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DueSchedulePage {
    pub ids: Vec<ScheduleId>,
    pub resume_after: Option<DueScheduleCursor>,
}

/// At most [`protocol::MAX_DUE_SCHEDULES`] enabled due Schedules, in due order.
pub fn due_schedule_ids(
    conn: &Connection,
    now_ms: i64,
    after: Option<&DueScheduleCursor>,
) -> Result<DueSchedulePage, StoreError> {
    let limit = i64::try_from(protocol::MAX_DUE_SCHEDULES).unwrap_or(32);
    let mut stmt = conn.prepare(
        "SELECT id, next_trigger_at_ms FROM schedules \
         WHERE enabled = 1 AND next_trigger_at_ms IS NOT NULL AND next_trigger_at_ms <= ?1 \
           AND (?2 IS NULL OR next_trigger_at_ms > ?2 \
                OR (next_trigger_at_ms = ?2 AND id > ?3)) \
         ORDER BY next_trigger_at_ms ASC, id ASC LIMIT ?4",
    )?;
    let after_at = after.map(|cursor| cursor.next_trigger_at_ms);
    let after_id = after.map(|cursor| cursor.schedule_id.as_str());
    let rows = stmt.query_map(params![now_ms, after_at, after_id, limit], |row| {
        Ok((
            stored_id::<ScheduleId>("schedules.id", row.get::<_, String>(0)?)?,
            row.get::<_, i64>(1)?,
        ))
    })?;
    let mut page = DueSchedulePage::default();
    for row in rows {
        let (schedule_id, next_trigger_at_ms) = row?;
        page.ids.push(schedule_id.clone());
        page.resume_after = Some(DueScheduleCursor {
            next_trigger_at_ms,
            schedule_id,
        });
    }
    if i64::try_from(page.ids.len()).unwrap_or(limit) < limit {
        page.resume_after = None;
    }
    Ok(page)
}

/// The next trigger after an occurrence: a one-shot clears it, while a repeat interval
/// advances from the scheduled occurrence instant to the first whole UTC interval strictly
/// after `now_ms`, coalescing downtime into one release.
///
/// The grid is Unix milliseconds, not civil time, so a daylight-saving transition does not
/// move an interval. Arithmetic is checked: a corrupt occurrence near the `i64` bounds must
/// fail the firing transaction instead of panicking the maintenance task (which would stop
/// the Hub) or wrapping to a trigger in the past.
fn next_trigger_after(
    schedule: &Schedule,
    occurrence: i64,
    now_ms: i64,
) -> Result<Option<i64>, StoreError> {
    let Some(seconds) = schedule.repeat_every_seconds else {
        return Ok(None);
    };
    let period = seconds.saturating_mul(1_000);
    if period <= 0 {
        return Ok(None);
    }
    // `max` is panic-free; the subtraction is not when `occurrence` is negative and `now_ms`
    // is near `i64::MAX`.
    let floor = now_ms.max(occurrence);
    let Some(elapsed) = floor.checked_sub(occurrence) else {
        return Err(StoreError::invalid("repeat instant overflow"));
    };
    let remainder = elapsed % period;
    // A zero remainder means `floor` itself is on the grid. The next occurrence is one whole
    // period later, strictly after the firing time, including an on-time fire (`elapsed == 0`).
    let delta = if remainder == 0 {
        period
    } else {
        period - remainder
    };
    floor
        .checked_add(delta)
        .map(Some)
        .ok_or_else(|| StoreError::invalid("repeat instant overflow"))
}

/// Fire one Schedule if it is still enabled and due, creating one normal Task.
///
/// The occurrence identity `(schedule_id, next_trigger_at_ms)` is the primary key of
/// `schedule_occurrences`; the Task creation, occurrence insert, and next-trigger update
/// commit or roll back together. A repeat interval advances from the scheduled occurrence
/// instant to the first whole interval strictly after `now_ms`, coalescing downtime into
/// one release. A one-shot Schedule clears its next trigger after firing.
pub fn fire_schedule(
    conn: &mut Connection,
    schedule_id: &ScheduleId,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let schedule = match load_schedule(&tx, schedule_id) {
        Ok(schedule) => schedule,
        Err(StoreError::NotFound) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let Some(occurrence) = schedule.next_trigger_at_ms else {
        return Ok(Vec::new());
    };
    if !schedule.enabled || occurrence > now_ms {
        return Ok(Vec::new());
    }
    // The occurrence identity is unique; an already-recorded occurrence is never repeated.
    let already: i64 = tx.query_row(
        "SELECT COUNT(*) FROM schedule_occurrences \
         WHERE schedule_id = ?1 AND occurrence_at_ms = ?2",
        params![schedule_id.as_str(), occurrence],
        |row| row.get(0),
    )?;
    if already > 0 {
        // Stale or replayed due state for an already recorded occurrence: create nothing,
        // but still advance or clear the next trigger so the due scan cannot spin forever
        // on the same recorded occurrence.
        let next = next_trigger_after(&schedule, occurrence, now_ms)?;
        tx.execute(
            "UPDATE schedules SET next_trigger_at_ms = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![next, now_ms, schedule_id.as_str()],
        )?;
        tx.commit()?;
        return Ok(Vec::new());
    }
    let definition = &schedule.definition;
    validate_schedule_template(definition)?;
    crate::capability::validate_required_capabilities(&tx, definition)?;
    crate::space::require_space(&tx, definition)?;
    validate_source_task(&tx, definition)?;
    let id = allocate_task_id(&tx, &mut std::collections::HashSet::new())?;
    let (root_task_id, depth) = place_new_task(&tx, definition, &id)?;
    let created_by_worker_id = schedule.created_by_worker_id.clone();
    insert_task_with_status(
        &tx,
        &NewTask {
            id: &id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id: None,
            created_by_worker_id: created_by_worker_id.as_ref(),
        },
        definition,
        TaskStatus::Held,
        now_ms,
    )?;
    tx.execute(
        "INSERT INTO schedule_occurrences (schedule_id, occurrence_at_ms, task_id, created_at_ms) \
         VALUES (?1, ?2, ?3, ?4)",
        params![schedule_id.as_str(), occurrence, id.as_str(), now_ms],
    )?;
    let next = next_trigger_after(&schedule, occurrence, now_ms)?;
    tx.execute(
        "UPDATE schedules SET next_trigger_at_ms = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![next, now_ms, schedule_id.as_str()],
    )?;
    let row = recompute_readiness(&tx, &load_task(&tx, &id)?, now_ms)?;
    let mut events = vec![crate::commands::created_event(&row, now_ms)];
    if row.status == TaskStatus::Queued {
        events.push(crate::commands::queue_event(&id, now_ms));
    }
    events.push(changed_event(schedule_id, false, now_ms));
    tx.commit()?;
    Ok(events)
}

/// Task ID created for one recorded occurrence, if any.
pub fn occurrence_task(
    conn: &Connection,
    schedule_id: &ScheduleId,
    occurrence_at_ms: i64,
) -> Result<Option<TaskId>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT task_id FROM schedule_occurrences \
             WHERE schedule_id = ?1 AND occurrence_at_ms = ?2",
            params![schedule_id.as_str(), occurrence_at_ms],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|raw| stored_id("schedule_occurrences.task_id", raw))
        .transpose()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::StoreError;
    use protocol::{Schedule, ScheduleId};
    use rusqlite::{params, Connection};

    fn schedule_with(repeat_every_seconds: Option<i64>) -> Schedule {
        Schedule {
            id: ScheduleId::new("0123456789ABCDEF").unwrap(),
            name: "boundary".into(),
            definition: serde_json::from_value(serde_json::json!({
                "title": "t",
                "prompt": "p"
            }))
            .unwrap(),
            next_trigger_at_ms: Some(0),
            repeat_every_seconds,
            enabled: true,
            created_by_worker_id: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn repeat_advance_is_the_next_whole_utc_interval_strictly_after_now() {
        let schedule = schedule_with(Some(60));
        let occurrence = 1_000_000_i64;
        let period = 60_000;
        assert_eq!(
            next_trigger_after(&schedule, occurrence, occurrence).unwrap(),
            Some(occurrence + period),
            "an on-time fire schedules the following interval"
        );
        assert_eq!(
            next_trigger_after(&schedule, occurrence, occurrence + period).unwrap(),
            Some(occurrence + 2 * period),
            "landing exactly on a later grid point coalesces it and steps one period past now"
        );
        assert_eq!(
            next_trigger_after(&schedule, occurrence, occurrence + period + 1).unwrap(),
            Some(occurrence + 2 * period)
        );
        assert_eq!(
            next_trigger_after(&schedule, occurrence, occurrence + 500).unwrap(),
            Some(occurrence + period)
        );
        // Three missed hours plus 500 ms, matching the store-level late-fire regression.
        let hourly = schedule_with(Some(3_600));
        let late = occurrence + 3_600_000 * 3 + 500;
        assert_eq!(
            next_trigger_after(&hourly, occurrence, late).unwrap(),
            Some(occurrence + 3_600_000 * 4)
        );
    }

    #[test]
    fn one_shot_and_non_positive_intervals_clear_the_next_trigger() {
        let occurrence = 50_000;
        assert_eq!(
            next_trigger_after(&schedule_with(None), occurrence, occurrence).unwrap(),
            None
        );
        assert_eq!(
            next_trigger_after(&schedule_with(Some(0)), occurrence, occurrence).unwrap(),
            None
        );
        assert_eq!(
            next_trigger_after(&schedule_with(Some(-5)), occurrence, occurrence).unwrap(),
            None
        );
    }

    /// `now - occurrence` overflows when the stored occurrence is negative and `now` is near
    /// the top of `i64`. That used to panic in debug (taking down maintenance) and wrap in
    /// release. The firing transaction must fail instead.
    #[test]
    fn extreme_occurrence_instants_fail_instead_of_panicking() {
        let schedule = schedule_with(Some(60));
        assert!(matches!(
            next_trigger_after(&schedule, i64::MIN, i64::MAX),
            Err(StoreError::InvalidInput(_))
        ));
        assert!(matches!(
            next_trigger_after(&schedule, 0, i64::MAX),
            Err(StoreError::InvalidInput(_))
        ));
        // A negative occurrence whose subtraction still fits keeps the UTC grid.
        assert_eq!(
            next_trigger_after(&schedule, -60_000, 500).unwrap(),
            Some(60_000)
        );
    }

    #[test]
    fn due_pages_cover_every_due_schedule_once_and_skip_the_rest() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let definition = r#"{"title":"t","prompt":"p"}"#;
        let mut due = Vec::new();
        for _ in 0..=protocol::MAX_DUE_SCHEDULES {
            let id = ScheduleId::generate();
            conn.execute(
                "INSERT INTO schedules (id, name, definition_json, next_trigger_at_ms, \
                 repeat_every_seconds, enabled, created_by_worker_id, created_at_ms, updated_at_ms) \
                 VALUES (?1, 'due', ?2, 5000, 60, 1, NULL, 1, 1)",
                params![id.as_str(), definition],
            )
            .unwrap();
            due.push(id);
        }
        due.sort();
        let excluded = [
            (ScheduleId::generate(), Some(5_000_i64), 0_i64),
            (ScheduleId::generate(), Some(9_000), 1),
            (ScheduleId::generate(), None, 1),
        ];
        for (id, next, enabled) in excluded {
            conn.execute(
                "INSERT INTO schedules (id, name, definition_json, next_trigger_at_ms, \
                 repeat_every_seconds, enabled, created_by_worker_id, created_at_ms, updated_at_ms) \
                 VALUES (?1, 'skip', ?2, ?3, NULL, ?4, NULL, 1, 1)",
                params![id.as_str(), definition, next, enabled],
            )
            .unwrap();
        }

        let first = due_schedule_ids(&conn, 5_000, None).unwrap();
        assert_eq!(first.ids, due[..protocol::MAX_DUE_SCHEDULES]);
        let cursor = first.resume_after.expect("a full page resumes");
        assert_eq!(cursor.schedule_id, due[protocol::MAX_DUE_SCHEDULES - 1]);
        let second = due_schedule_ids(&conn, 5_000, Some(&cursor)).unwrap();
        assert_eq!(second.ids, vec![due[protocol::MAX_DUE_SCHEDULES].clone()]);
        assert!(second.resume_after.is_none(), "a short page ends the pass");
        assert!(
            !second.ids.contains(&cursor.schedule_id),
            "the cursor schedule is not fired twice in one pass"
        );
    }
}
