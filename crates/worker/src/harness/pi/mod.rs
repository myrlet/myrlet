//! Pi coding agent RPC (`pi --mode rpc`).

pub(crate) mod activity;
pub(crate) mod codec;

use super::{Handshake, Harness, Launch, ModelArg};

pub(super) fn harness() -> Harness {
    Harness {
        launch: &LAUNCH,
        profile: super::state::Profile {
            steer: true,
            acks_prompt: true,
            native_follow_up: true,
            turn_id_required: false,
        },
        codec: || super::codec::Codec::Pi(codec::Codec::default()),
    }
}

static LAUNCH: Launch = Launch {
    args: &["--mode", "rpc"],
    model: ModelArg::Cli,
    // The run record's Session ID and model come from Pi's `get_state` reply.
    handshake: Handshake::QueryState,
};
