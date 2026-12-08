//! Transition rules of [`Machine`] for Append requests.

use myrlet_protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{Call, Command, Machine, Purpose};

impl Machine {
    pub(super) fn on_append(
        &mut self,
        call: Call,
        message: Option<String>,
        delivery: Option<AppendDelivery>,
    ) {
        let steer = delivery == Some(AppendDelivery::Steer);
        let Some(text) = message.filter(|text| !text.trim().is_empty()) else {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        };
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
