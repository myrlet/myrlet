//! Standalone Schedule operations over the Hub API.

use std::io::Write;

use client::Client;
use protocol::{
    CreateScheduleRequest, DeleteScheduleResponse, Schedule, ScheduleId, ScheduleListResponse,
    UpdateScheduleRequest,
};

use super::{new_key, render, runtime, runtime_idempotent};
use crate::args::{CreateCommand, UpdateCommand};
use crate::output;
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let schedules: ScheduleListResponse = client.list_schedules().await.map_err(runtime)?;
    render(stdout, &schedules, json, |out| {
        output::schedule_list(out, &schedules)
    })
}

pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let schedule: Schedule = client
        .get_schedule(&ScheduleId::new(id))
        .await
        .map_err(runtime)?;
    render(stdout, &schedule, json, |out| {
        output::schedule_record(out, &schedule)
    })
}

pub(super) async fn create<W: Write>(
    client: &Client,
    command: CreateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let CreateCommand::Schedule {
        idempotency_key,
        request,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Schedule create routed to Schedule execution".into(),
        ));
    };
    let key = idempotency_key.unwrap_or_else(new_key);
    let schedule = client
        .create_schedule(&key, &request)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &schedule, json, |out| {
        output::schedule_record(out, &schedule)
    })
}

pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Schedule {
        id,
        idempotency_key,
        request,
    } = command
    else {
        return Err(CliError::Runtime(
            "internal error: non-Schedule update routed to Schedule execution".into(),
        ));
    };
    let key = idempotency_key.unwrap_or_else(new_key);
    let schedule = client
        .update_schedule(&key, &ScheduleId::new(id), &request)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &schedule, json, |out| {
        output::schedule_record(out, &schedule)
    })
}

pub(super) async fn delete<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response: DeleteScheduleResponse = client
        .delete_schedule(&new_key(), &ScheduleId::new(id))
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::schedule_removed(out, &response)
    })
}

#[allow(dead_code)]
fn _assert_types(_: &CreateScheduleRequest, _: &UpdateScheduleRequest) {}
