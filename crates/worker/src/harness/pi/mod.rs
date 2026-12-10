//! Pi coding agent RPC (`pi --mode rpc`).

pub(crate) mod activity;
pub(crate) mod codec;

use crate::activity::Inner;

use super::{Events, Handshake, Harness, HarnessKind, Launch, Layout, ModelArg, Sessions};

pub(super) fn harness() -> Harness {
    Harness {
        kind: HarnessKind::Pi,
        launch: &LAUNCH,
        profile: super::state::Profile {
            steer: true,
            acks_prompt: true,
            native_follow_up: true,
            turn_id_required: false,
        },
        events: Events {
            codec: || super::codec::Codec::Pi(codec::Codec::default()),
            parser: |usage| Inner::Pi(activity::PiParser::new(usage)),
        },
        sessions: Sessions { layout: Layout::Pi },
    }
}

static LAUNCH: Launch = Launch {
    args: &["--mode", "rpc"],
    model: ModelArg::Cli,
    // The run record's Session ID and model come from Pi's `get_state` reply.
    query_state: true,
    handshake: Handshake::None,
};
