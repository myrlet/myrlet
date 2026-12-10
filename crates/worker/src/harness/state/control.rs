//! Transition rules of [`Machine`] for Append requests.

use protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{Call, Command, Machine, Purpose};

impl Machine {
    pub(super) fn on_append(&mut self, call: Call, text: String, delivery: Option<AppendDelivery>) {
        let steer = delivery == Some(AppendDelivery::Steer);
        // The Hub rejects a blank message before relaying, so this is a contract guard for
        // a malformed payload rather than an ordinary client path.
        if text.trim().is_empty() {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        }
        if steer && !self.profile.steer {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        }
        if self.closing {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::Closing),
            );
            return;
        }
        if !self.turn_active || (steer && !self.turn_ready) {
            if steer {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    None,
                    Some(ControlReason::NoActiveTurn),
                );
            } else {
                // Held for the next turn of this active execution.
                self.hold(call, text);
                self.advance();
            }
            return;
        }
        if steer {
            self.issue(Purpose::Steer { call }, Command::Steer(text));
        } else if self.profile.native_follow_up {
            let purpose = Purpose::FollowUp {
                call,
                text: text.clone(),
            };
            self.issue(purpose, Command::FollowUp(text));
        } else {
            self.hold(call, text);
        }
    }
}
