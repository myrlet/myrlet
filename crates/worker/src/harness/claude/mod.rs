//! Claude Code: bidirectional Stream JSON
//! (`claude -p --input-format stream-json --output-format stream-json`).

pub(crate) mod activity;
pub(crate) mod codec;

use super::{Handshake, Harness, Launch, ModelArg};

pub(super) fn harness() -> Harness {
    Harness {
        launch: &LAUNCH,
        profile: super::state::Profile {
            acks_prompt: false,
            native_steer: true,
            capability_gated: true,
            steer_fallback_next_turn: true,
            withdraw_queued_before_interrupt: false,
            turn_id_required: false,
            native_interrupt: true,
            interrupt_receipt_required: true,
            background_tail_turn: true,
        },
        codec: || super::codec::Codec::Claude(codec::Codec::default()),
    }
}

static LAUNCH: Launch = Launch {
    args: &[
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--dangerously-skip-permissions",
        "--replay-user-messages",
    ],
    model: ModelArg::Cli,
    handshake: Handshake::None,
};
