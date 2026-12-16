//! Async `HubStore` facade for standalone Schedules.

use protocol::{
    CreateScheduleRequest, DeleteScheduleResponse, HubEventEnvelope, Schedule, ScheduleId,
    ScheduleListResponse, UpdateScheduleRequest,
};

use crate::access::Coordinator;
use crate::schedules;

store_facade! {
    conn,
    list_schedules(caller: Coordinator) -> ScheduleListResponse {
        schedules::list_schedules(conn, &caller)
    }
    get_schedule(id: ScheduleId, caller: Coordinator) -> Schedule {
        schedules::get_schedule(conn, &id, &caller)
    }
    create_schedule(idempotency_key: String, request: CreateScheduleRequest, caller: Coordinator, now_ms: i64)
        -> (Schedule, Option<HubEventEnvelope>)
    {
        schedules::create_schedule(conn, &idempotency_key, &request, &caller, now_ms)
    }
    update_schedule(idempotency_key: String, id: ScheduleId, request: UpdateScheduleRequest, caller: Coordinator, now_ms: i64)
        -> (Schedule, Option<HubEventEnvelope>)
    {
        schedules::update_schedule(conn, &idempotency_key, &id, &request, &caller, now_ms)
    }
    delete_schedule(idempotency_key: String, id: ScheduleId, caller: Coordinator, now_ms: i64)
        -> (DeleteScheduleResponse, Option<HubEventEnvelope>)
    {
        schedules::delete_schedule(conn, &idempotency_key, &id, &caller, now_ms)
    }
    due_schedule_ids(now_ms: i64, after: Option<schedules::DueScheduleCursor>)
        -> schedules::DueSchedulePage
    {
        schedules::due_schedule_ids(conn, now_ms, after.as_ref())
    }
    fire_schedule(schedule_id: ScheduleId, now_ms: i64) -> Vec<HubEventEnvelope> {
        schedules::fire_schedule(conn, &schedule_id, now_ms)
    }
    occurrence_task(schedule_id: ScheduleId, occurrence_at_ms: i64) -> Option<protocol::TaskId> {
        schedules::occurrence_task(conn, &schedule_id, occurrence_at_ms)
    }
}
