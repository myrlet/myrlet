//! Bounded Activity upload sizing and ordered prefix selection.

use protocol::{ActivityItem, RunRecord};

use super::ObservationLimit;

/// The maximum encoded Activity items one in-memory observation window may hold.
const ACTIVITY_OBSERVATION_WINDOW_BYTES: usize = 4 * 1024 * 1024;

/// Room the envelope must leave for at least one item (a placeholder is far smaller).
const MIN_ITEM_HEADROOM: usize = 4 * 1024;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BorrowedUpload<'a> {
    run: Option<&'a RunRecord>,
    items: &'a [ActivityItem],
}

struct EncodedLen(usize);

impl std::io::Write for EncodedLen {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn encoded_len<T: serde::Serialize + ?Sized>(value: &T) -> usize {
    let mut writer = EncodedLen(0);
    serde_json::to_writer(&mut writer, value).map_or(usize::MAX / 4, |()| writer.0)
}

/// Bound one observation in place. Reject the entire window if it cannot be queued.
pub(super) fn bound_observation(
    mut items: Vec<ActivityItem>,
) -> Result<Vec<ActivityItem>, ObservationLimit> {
    let item_count = items.len();
    let mut bytes = 0usize;
    let mut exceeded = false;
    for item in &mut items {
        let mut size = item_wire_len(item);
        if size > protocol::MAX_REQUEST_BODY_BYTES {
            *item = oversized_placeholder(item, size);
            size = item_wire_len(item);
        }
        bytes = bytes.saturating_add(size + 1);
        exceeded |= bytes > ACTIVITY_OBSERVATION_WINDOW_BYTES;
    }
    if exceeded {
        return Err(ObservationLimit {
            items: item_count,
            bytes,
            limit_bytes: ACTIVITY_OBSERVATION_WINDOW_BYTES,
        });
    }
    Ok(items)
}

/// Exact encoded size of the whole request with an empty `items` array.
pub(super) fn envelope_bytes(run: Option<&RunRecord>) -> usize {
    encoded_len(&BorrowedUpload { run, items: &[] })
}

/// Bound the non-item payload so the whole request can never exceed `max_bytes`.
pub(super) fn fit_envelope(run: Option<RunRecord>, max_bytes: usize) -> Option<RunRecord> {
    let budget = max_bytes.saturating_sub(MIN_ITEM_HEADROOM);
    if envelope_bytes(run.as_ref()) <= budget {
        return run;
    }

    // The run record's free-form identifiers; timestamps are small integers.
    let mut run = run;
    if let Some(record) = &mut run {
        record.model = record
            .model
            .take()
            .map(|text| bounded_note("model", text.len()));
        record.session_id = record
            .session_id
            .take()
            .map(|text| bounded_note("sessionId", text.len()));
    }
    if envelope_bytes(run.as_ref()) <= budget {
        tracing::warn!(
            "Activity run record exceeds the upload budget; uploading bounded identifiers"
        );
        return run;
    }

    // Last resort: the run record is optional Activity metadata. Dropping it keeps the
    // timeline and Finish flowing; the omission is logged.
    tracing::warn!(
        "Activity run record cannot fit the upload budget; omitting it from this upload"
    );
    None
}

/// A short deterministic note recording an omitted field and its original encoded size.
fn bounded_note(field: &str, bytes: usize) -> String {
    format!("[{field} omitted by Worker: {bytes} bytes exceeds the 2 MiB upload limit]")
}

/// The exact wire size of one item, or a large sentinel when it cannot be encoded.
pub(super) fn item_wire_len(item: &ActivityItem) -> usize {
    encoded_len(item)
}

/// Split the ordered queue into the longest prefix whose encoded request stays within
/// `max_bytes`. A single record that alone cannot fit is replaced in place by one deterministic
/// placeholder for the same `seq`, so progress is guaranteed and nothing is silently lost.
pub(super) fn split_prefix(
    items: &[ActivityItem],
    envelope_bytes: usize,
    max_bytes: usize,
) -> (usize, Vec<ActivityItem>) {
    let mut batch = Vec::new();
    let mut used = envelope_bytes;
    for (index, item) in items.iter().enumerate() {
        let separator = usize::from(!batch.is_empty());
        let size = item_wire_len(item);
        let next = used.saturating_add(separator).saturating_add(size);
        if next <= max_bytes {
            used = next;
            batch.push(item.clone());
            continue;
        }
        if !batch.is_empty() {
            return (index, batch);
        }
        // The first item does not fit — either the record itself exceeds the budget or the
        // required run envelope pushes the request over. Upload one deterministic
        // placeholder for its `seq` instead, so the request always stays within the Hub's
        // body bound while progress is guaranteed and the omission stays visible.
        tracing::warn!(
            seq = item.seq,
            bytes = size,
            limit = max_bytes,
            "Activity record does not fit the upload budget; uploading a deterministic placeholder"
        );
        let placeholder = oversized_placeholder(item, size);
        used = used.saturating_add(item_wire_len(&placeholder));
        batch.push(placeholder);
    }
    (items.len(), batch)
}

/// The durable record that replaces one individually oversized item: the same `seq` and
/// `kind`, its provenance, and the documented `omittedBytes` placeholder in place of the
/// ordinary `data`.
pub(super) fn oversized_placeholder(item: &ActivityItem, bytes: usize) -> ActivityItem {
    let mut placeholder = ActivityItem::omitted(item.seq, bytes as u64);
    placeholder.round_number = item.round_number;
    placeholder.source_type = item.source_type.clone();
    placeholder.source_subtype = item.source_subtype.clone();
    placeholder.source_id = item.source_id.clone();
    placeholder.parent_seq = item.parent_seq;
    placeholder.timestamp_ms = item.timestamp_ms;
    placeholder
}
