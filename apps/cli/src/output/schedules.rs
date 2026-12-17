//! Human and `--json` rendering for standalone Schedules.

use std::io::{self, Write};

use protocol::{DeleteScheduleResponse, Schedule, ScheduleListResponse};

use super::{optional, sanitize_terminal};

pub fn schedule_list<W: Write>(out: &mut W, page: &ScheduleListResponse) -> io::Result<()> {
    if page.schedules.is_empty() {
        return writeln!(out, "No schedules.");
    }
    writeln!(
        out,
        "SCHEDULE ID      | ENABLED | NEXT TRIGGER (MS) | REPEAT (S) | NAME"
    )?;
    for schedule in &page.schedules {
        writeln!(
            out,
            "{:<16} | {:<7} | {:<17} | {:<10} | {}",
            schedule.id.as_str(),
            schedule.enabled,
            optional(schedule.next_trigger_at_ms.as_ref()),
            optional(schedule.repeat_every_seconds.as_ref()),
            sanitize_terminal(&schedule.name)
        )?;
    }
    Ok(())
}

pub fn schedule_record<W: Write>(out: &mut W, schedule: &Schedule) -> io::Result<()> {
    writeln!(out, "Schedule: {}", schedule.id)?;
    writeln!(out, "Name: {}", sanitize_terminal(&schedule.name))?;
    writeln!(out, "Enabled: {}", schedule.enabled)?;
    writeln!(
        out,
        "NextTriggerAtMs: {}",
        optional(schedule.next_trigger_at_ms.as_ref())
    )?;
    writeln!(
        out,
        "RepeatEverySeconds: {}",
        optional(schedule.repeat_every_seconds.as_ref())
    )?;
    writeln!(
        out,
        "CreatedBy: {}",
        optional(schedule.created_by_worker_id.as_ref())
    )?;
    writeln!(
        out,
        "TaskTitle: {}",
        sanitize_terminal(&schedule.definition.title)
    )
}

pub fn schedule_removed<W: Write>(
    out: &mut W,
    response: &DeleteScheduleResponse,
) -> io::Result<()> {
    writeln!(out, "Schedule: {}", response.id)?;
    writeln!(out, "Removed: {}", response.removed)
}
