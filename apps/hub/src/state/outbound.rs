//! Live Worker sessions and the frames queued to them.

use super::*;

/// Outbound frame queue depth of one live Worker session.
pub const CONNECTION_QUEUE: usize = 256;

/// Concurrent large downloads (raw archive and Artifact bytes). These responses may hold
/// up to the fixed 128 MiB artifact/archive bounds in memory each, so they get their own
/// smaller budget instead of sharing the 128-command pool.
pub const MAX_CONCURRENT_DOWNLOADS: usize = 4;

/// Concurrent binary uploads (raw archive and Artifact bytes). Uploads have their own pool so
/// slow transfers cannot consume the download capacity.
pub const MAX_CONCURRENT_UPLOADS: usize = 4;

/// One live Worker WSS session. Its opaque `connection_id` is the current connection token
/// every Worker HTTP write must present; a superseded session is dropped and closed.
pub struct LiveWorker {
    pub connection_id: String,
    pub tx: mpsc::Sender<Outbound>,
}

/// One queued outbound frame. A live control request carries its [`ControlGuard`], so the
/// socket discards the frame instead of writing it once its pending entry is gone.
pub struct Outbound {
    pub frame: String,
    pub control: Option<ControlGuard>,
}

impl Outbound {
    /// Whether this frame may be written now (always, unless it is a stale control frame).
    pub fn writable(&self) -> bool {
        self.control.as_ref().is_none_or(ControlGuard::claim_write)
    }
}

impl From<String> for Outbound {
    fn from(frame: String) -> Self {
        Self {
            frame,
            control: None,
        }
    }
}

/// One connection's reported live-interactive-execution set, tagged with the connection that
/// supplied it so a superseded connection's sample can never be read.
pub struct ConnectionPresence {
    pub connection_id: String,
    pub live_task_ids: Vec<TaskId>,
}
