//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0).

pub(crate) mod activity;
pub(crate) mod codec;

use crate::activity::Inner;

use super::{Events, Handshake, Harness, Launch, ModelArg};

pub(super) fn harness() -> Harness {
    Harness {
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
    }
}

static LAUNCH: Launch = Launch {
    args: &["app-server"],
    model: ModelArg::SessionOpen,
    handshake: Handshake::AppServer,
};
