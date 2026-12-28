use serde_json::Value;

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
    Some(serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": { "level": "info", "logger": "myrlet", "data": data },
    }))
}
