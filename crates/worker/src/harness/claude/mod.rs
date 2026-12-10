//! Claude Code: bidirectional Stream JSON
//! (`claude -p --input-format stream-json --output-format stream-json`).

pub(crate) mod activity;
pub(crate) mod codec;

use crate::activity::Inner;

use super::{Events, Handshake, Harness, HarnessKind, Launch, Layout, ModelArg, Sessions};

pub(super) fn harness() -> Harness {
    Harness {
        kind: HarnessKind::Claude,
        launch: &LAUNCH,
        profile: super::state::Profile {
            steer: false,
            acks_prompt: false,
            native_follow_up: false,
            turn_id_required: false,
        },
        events: Events {
            codec: || super::codec::Codec::Claude(codec::Codec),
            parser: |usage| Inner::Claude(activity::ClaudeParser::new(usage)),
        },
        sessions: Sessions {
            layout: Layout::Claude,
        },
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
    query_state: false,
    handshake: Handshake::None,
};
