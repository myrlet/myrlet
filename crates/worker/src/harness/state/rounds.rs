//! Guard, open and settle Rounds at the observed byte offsets; reconcile prompt ownership.

use protocol::RoundEndReason;

use super::{Action, Machine, Op};

impl Machine {
    /// Whether the execution is genuinely usable idle and the anticipated Round is `number`.
    fn idle_anticipates(&self, number: u32) -> bool {
        self.is_usable_idle() && self.next_round == number
    }

    /// Whether an `afterRound` guard matches what this execution can actually accept now.
    ///
    /// The guard never infers from a stale prior idle: a message that starts a new Round must
    /// name the Round it expects to follow, and a message into the running Round must name
    /// that running Round.
    pub(super) fn guard_matches(&self, after_round: Option<u32>) -> bool {
        match (after_round, self.open_round) {
            (None, _) => true,
            // `afterRound == current`: append into the Round that is genuinely running.
            (Some(guard), Some(open)) => guard == open,
            // `afterRound == last settled`: only a genuine usable idle anticipates the next.
            (Some(guard), None) => self.idle_anticipates(guard.saturating_add(1)),
        }
    }

    /// Open the next Round before the currently observed evidence record begins.
    pub(super) fn ensure_round(&mut self) {
        if self.open_round.is_some()
            || self.ended
            || !self.turn_active && self.native_queued == 0
            || (self.next_round > 1 && self.pending_idle_request.is_none())
        {
            return;
        }
        let number = self.next_round;
        self.next_round = self.next_round.saturating_add(1);
        self.interrupted_idle = false;
        self.open_round = Some(number);
        let request_id = self.pending_idle_request.take();
        if let Some(request_id) = &request_id {
            self.recent.consume_round_start(request_id);
        }
        self.pending_idle_op = None;
        self.out.push(Action::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: number,
                request_id,
            },
            end_offset: self.span.start,
        });
    }

    /// Remember native text and usage for the open Round. Neither opens nor settles it.
    pub(super) fn note(&mut self, text: Option<String>, usage: Option<protocol::Usage>) {
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            self.captured_text = Some(crate::activity::bounded(
                text,
                protocol::MAX_OUTPUT_TEXT_BYTES,
            ));
        }
        if let Some(usage) = usage {
            self.captured_usage.accumulate(&usage);
        }
    }

    /// End the open Round at the end of the record that drained the work.
    pub(super) fn settle_round(&mut self, reason: RoundEndReason) {
        let Some(number) = self.open_round.take() else {
            return;
        };
        self.discard_timed_out_steers();
        self.pending_idle_request = None;
        self.active_children = 0;
        let text = self.captured_text.take();
        let usage = std::mem::take(&mut self.captured_usage);
        let usage = (usage != protocol::Usage::default()).then_some(usage);
        if text.is_some() || usage.is_some() {
            self.out.push(Action::RoundFacts { text, usage });
        }
        self.out.push(Action::Lifecycle {
            event: protocol::LifecycleEvent::Settle {
                round_number: number,
                reason,
            },
            end_offset: self.span.end,
        });
    }

    /// Publish the one Closing transition exactly once, before the caller is woken or any
    /// termination begins. Close, control loss and reconciliation all converge here.
    pub(super) fn announce_closing(&mut self) {
        if self.closing_announced || self.ended {
            return;
        }
        self.closing_announced = true;
        self.out.push(Action::Lifecycle {
            event: protocol::LifecycleEvent::Closing,
            end_offset: self.span.end,
        });
    }

    /// A conclusively rejected input that started no Round leaves the execution idle without
    /// inventing a boundary. Only the op that still owns the anticipated Round may reject it;
    /// a stale no-run for an older input never clears a newer anticipation.
    pub(super) fn reject_idle(&mut self, op: Op, request_id: Option<String>) {
        if self.pending_idle_op != Some(op) {
            return;
        }
        self.pending_idle_request = None;
        self.pending_idle_op = None;
        // A latched Close already moved the Task to closing; a late no-run must not report a
        // return to idle.
        if self.close_requested || self.closing || self.ended {
            return;
        }
        if let Some(request_id) = request_id {
            self.recent.consume_round_start(&request_id);
            self.out.push(Action::Lifecycle {
                event: protocol::LifecycleEvent::Rejected {
                    request_id: Some(request_id),
                },
                end_offset: self.span.end,
            });
        }
    }

    /// A definitive no-run for the startup prompt: the execution stays usable idle with no
    /// Round. Auto retains its settlement behavior; manual stays available for the next
    /// explicit Append.
    pub(super) fn no_run(&mut self) {
        if !self.close_requested {
            self.out.push(Action::Lifecycle {
                event: protocol::LifecycleEvent::Rejected { request_id: None },
                end_offset: self.span.end,
            });
        }
        self.turn_active = false;
        self.turn_ready = false;
        self.optimistic_prompt = None;
        self.advance();
    }

    /// The active turn is the one `op`'s prompt optimistically started and no native record
    /// has reconciled: only this prompt may release it.
    pub(super) fn owns_turn(&self, op: Op) -> bool {
        self.optimistic_prompt == Some(op)
    }

    /// Native evidence (a turn-start record or a settlement) has reconciled the optimistic
    /// turn, so a later response for that prompt no longer owns it.
    pub(super) fn corroborate_turn(&mut self, op: Op) {
        if self.optimistic_prompt == Some(op) {
            self.optimistic_prompt = None;
        }
    }

    /// Release the optimistic turn only when `op` still owns it; an older response must never
    /// clear the state of a newer turn.
    pub(super) fn release_owned_turn(&mut self, op: Op) {
        if self.optimistic_prompt == Some(op) {
            self.optimistic_prompt = None;
            self.turn_active = false;
            self.turn_ready = false;
        }
    }
}
