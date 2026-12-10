//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0).

pub(crate) mod activity;
pub(crate) mod codec;

use crate::activity::Inner;

use super::{Events, Handshake, Harness, HarnessKind, Launch, Layout, ModelArg, Sessions};

pub(super) fn harness() -> Harness {
    Harness {
        kind: HarnessKind::Codex,
        launch: &LAUNCH,
        profile: super::state::Profile {
            steer: true,
            acks_prompt: true,
            native_follow_up: false,
            turn_id_required: true,
        },
        events: Events {
            codec: || super::codec::Codec::Codex(codec::Codec::default()),
            parser: |usage| Inner::Codex(activity::CodexParser::new(usage)),
        },
        sessions: Sessions {
            layout: Layout::Codex,
        },
    }
}

static LAUNCH: Launch = Launch {
    args: &["app-server"],
    model: ModelArg::SessionOpen,
    query_state: false,
    handshake: Handshake::AppServer,
};
