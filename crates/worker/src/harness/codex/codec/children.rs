//! Explicit collaboration links and the Round-scoped managed-child drain gate.

use serde_json::Value;

use super::{valid_child_id, Codec, MAX_MANAGED_CHILDREN};
use crate::harness::codec::text;

impl Codec {
    /// Admit one new managed child within the fixed ID budget and length bound. Pending
    /// children are pinned; a terminal or inactive child is evicted first, and an
    /// over-budget child is refused so the caller can fail the Round gate closed.
    fn admit_child(&mut self, receiver: &str) -> bool {
        if !valid_child_id(receiver) {
            return false;
        }
        if self.managed_children.contains(receiver) {
            return true;
        }
        if self.managed_children.len() >= MAX_MANAGED_CHILDREN {
            let victim = self
                .terminal_children
                .iter()
                .find(|child| !self.pending_children.contains(*child))
                .or_else(|| {
                    self.managed_children
                        .iter()
                        .find(|child| !self.pending_children.contains(*child))
                })
                .cloned();
            let Some(victim) = victim else {
                return false;
            };
            self.managed_children.remove(&victim);
            self.terminal_children.remove(&victim);
        }
        self.managed_children.insert(receiver.to_owned());
        true
    }

    pub(super) fn pending_child_count(&self) -> usize {
        self.pending_children
            .len()
            .max(usize::from(self.children_overflowed))
    }

    /// Track explicit parent/child managed agent threads from collab tool-call items on
    /// this execution's own thread (or a managed descendant). Only their lifecycle gates
    /// settlement; messages and usage stay out of the main thread result. A child observed
    /// terminal is never revived by a stale running `agentsStates` observation.
    pub(super) fn track_collab_item(&mut self, params: &Value) -> Option<usize> {
        let item = params.get("item")?;
        if text(item, "type") != Some("collabAgentToolCall") {
            return None;
        }
        let sender = text(item, "senderThreadId")?;
        let ours_or_descendant =
            self.thread_id.as_deref() == Some(sender) || self.managed_children.contains(sender);
        if !ours_or_descendant {
            return None;
        }
        let receivers = item.get("receiverThreadIds")?.as_array()?;
        let states = item.get("agentsStates");
        let fresh_resume = text(item, "tool") == Some("resumeAgent");
        let mut synced = false;
        for receiver in receivers.iter().filter_map(Value::as_str) {
            if self.thread_id.as_deref() == Some(receiver) {
                continue;
            }
            if !self.admit_child(receiver) {
                if !self.children_overflowed {
                    self.children_overflowed = true;
                    synced = true;
                }
                continue;
            }
            if fresh_resume {
                // An explicit resume of the same child thread starts new activity; it is not
                // a stale running snapshot of the already-terminal child.
                self.terminal_children.remove(receiver);
            }
            let status = states
                .and_then(|states| states.get(receiver))
                .and_then(|state| text(state, "status"));
            let terminal = matches!(
                status,
                Some("completed" | "errored" | "interrupted" | "shutdown" | "notFound")
            );
            if terminal {
                self.terminal_children.insert(receiver.to_owned());
                self.pending_children.remove(receiver);
                synced = true;
            } else if !self.terminal_children.contains(receiver) {
                self.pending_children.insert(receiver.to_owned());
                synced = true;
            }
        }
        // Fresh collaboration evidence re-synchronizes the Machine's current-Round absolute
        // count even when the Round-scoped set already contains the same child (for example
        // sendInput re-associating a child carried across an Interrupt/Round boundary). A
        // stale running snapshot for a terminal child takes neither branch and emits nothing.
        synced.then(|| self.pending_child_count())
    }

    /// A managed child thread notification gates settlement without becoming main-thread
    /// turn/result/usage evidence. Terminal child state is monotonic.
    pub(super) fn track_child_notification(
        &mut self,
        method: &str,
        params: &Value,
    ) -> Option<usize> {
        let thread = text(params, "threadId")?;
        if !self.managed_children.contains(thread) {
            return None;
        }
        let handled = match method {
            "turn/started" => {
                // A new native child turn is fresh activity on the managed child, including
                // a resumed thread; stale running snapshots are guarded in track_collab_item.
                self.terminal_children.remove(thread);
                self.pending_children.insert(thread.to_owned());
                true
            }
            "turn/completed" | "thread/closed" | "thread/deleted" => {
                self.terminal_children.insert(thread.to_owned());
                self.pending_children.remove(thread);
                true
            }
            "thread/status/changed" => {
                let status = params.get("status").and_then(|s| text(s, "type"));
                let terminal = matches!(status, Some("systemError" | "notLoaded"));
                if terminal {
                    self.terminal_children.insert(thread.to_owned());
                    self.pending_children.remove(thread);
                }
                terminal
            }
            _ => false,
        };
        // Fresh child lifecycle evidence always re-synchronizes the Machine's current-Round
        // absolute count even when the Round-scoped pending set cardinality is unchanged.
        handled.then(|| self.pending_child_count())
    }
}
