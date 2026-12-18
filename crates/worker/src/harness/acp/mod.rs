//! Agent Client Protocol (ACP) generic Harness: stdio newline-delimited JSON-RPC 2.0.

pub(crate) mod activity;
pub(crate) mod codec;

use super::{Handshake, Harness, Launch, ModelArg};

pub(super) fn harness() -> Harness {
    Harness {
        launch: &LAUNCH,
        profile: super::state::Profile {
            acks_prompt: true,
            prompt_ack_on_write: true,
            // ACP has no Steer operation; a running Append is explicitly unsupported.
            native_steer: false,
            capability_gated: false,
            steer_fallback_next_turn: false,
            withdraw_queued_before_interrupt: false,
            turn_id_required: false,
            // `session/cancel` is a notification; the cancelled prompt record settles it.
            native_interrupt: true,
            interrupt_receipt_required: false,
        },
        codec: || super::codec::Codec::Acp(codec::Codec::default()),
    }
}

static LAUNCH: Launch = Launch {
    args: &[],
    // The operator supplies the agent's invocation through `args` in `worker.yaml`.
    model: ModelArg::SessionOpen,
    handshake: Handshake::Acp,
};
