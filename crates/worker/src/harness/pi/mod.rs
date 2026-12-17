//! Pi coding agent RPC (`pi --mode rpc`).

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
            withdraw_queued_before_interrupt: true,
            turn_id_required: false,
            // `clear_queue` withdraws the pending native queue, then `abort` stops the turn.
            native_interrupt: true,
            interrupt_receipt_required: false,
            background_tail_turn: false,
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
