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
            native_follow_up: false,
            turn_id_required: false,
            // No safe, session-preserving native interruption path has been verified for
            // Claude Code; Interrupt stays `unsupported` rather than falling back to signals.
            native_interrupt: false,
        },
        codec: || super::codec::Codec::Claude(codec::Codec),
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
