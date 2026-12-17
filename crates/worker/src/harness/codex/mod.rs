//! Codex App Server (`codex app-server`, stdio JSON-RPC 2.0).

pub(crate) mod activity;
pub(crate) mod codec;

use super::{Handshake, Harness, Launch, ModelArg};

pub(super) fn harness() -> Harness {
    Harness {
        launch: &LAUNCH,
        profile: super::state::Profile {
            acks_prompt: true,
            native_steer: true,
            capability_gated: false,
            steer_fallback_next_turn: false,
            withdraw_queued_before_interrupt: false,
            turn_id_required: true,
            // `turn/interrupt` stops the active turn while preserving the thread/Session.
            native_interrupt: true,
            interrupt_receipt_required: false,
            background_tail_turn: false,
        },
        codec: || super::codec::Codec::Codex(codec::Codec::default()),
    }
}

static LAUNCH: Launch = Launch {
    args: &["app-server"],
    model: ModelArg::SessionOpen,
    handshake: Handshake::AppServer,
};
