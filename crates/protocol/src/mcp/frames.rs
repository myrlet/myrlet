use serde_json::Value;

fn notification_frame(data: Value) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": { "level": "info", "logger": "myrlet", "data": data },
    })
}

/// Independent `notifications/message` frame for a live MCP stream gap.
pub fn mcp_resync_frame(created_at_ms: i64) -> Value {
    notification_frame(serde_json::json!({
        "eventId": Value::Null,
        "name": crate::EVENT_RESYNC_REQUIRED,
        "timestamp": crate::format_rfc3339_utc(created_at_ms),
        "data": { "resyncRequired": true },
        "resyncRequired": true,
    }))
}

/// Both transports forward only complete catalog occurrences, never same-name cache
/// invalidations. An explicit Hub resync has its own envelope rather than an occurrence.
pub fn mcp_notification_frame(event: &crate::HubStreamEvent, gap: bool) -> Option<Value> {
    let payload = &event.payload;
    let mut data = if event.kind == crate::EVENT_RESYNC_REQUIRED {
        serde_json::json!({
            "eventId": payload.get("eventId"),
            "name": crate::EVENT_RESYNC_REQUIRED,
            "timestamp": crate::format_rfc3339_utc(event.created_at_ms),
            "data": payload,
            "resyncRequired": true,
        })
    } else {
        let name = crate::EventName::parse(&event.kind)?.as_str();
        let id = payload.get("eventId")?.as_str()?;
        let timestamp = payload.get("timestamp")?.as_str()?;
        if id.is_empty() || timestamp.is_empty() || payload.get("name")?.as_str()? != name {
            return None;
        }
        serde_json::json!({
            "eventId": id,
            "name": name,
            "timestamp": timestamp,
            "data": payload.get("data")?.as_object()?,
        })
    };
    if gap {
        data["resyncRequired"] = Value::Bool(true);
    }
    Some(notification_frame(data))
}
