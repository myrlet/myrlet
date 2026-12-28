//! Process-local Slot avoidance: Slots the Hub refused as `SlotOccupied` are skipped until
//! their short TTL expires.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use protocol::SlotId;

/// How long a Slot refused as `SlotOccupied` is skipped before retrying it.
const SLOT_OCCUPIED_AVOID_TTL: Duration = Duration::from_secs(60);

/// Process-local, expiring set of Slots the Hub refused as occupied.
#[derive(Default)]
pub(crate) struct SlotAvoidance {
    until: Mutex<HashMap<SlotId, Instant>>,
}

impl SlotAvoidance {
    pub(super) fn avoid(&self, slot: &SlotId, now: Instant) {
        self.lock()
            .insert(slot.clone(), now + SLOT_OCCUPIED_AVOID_TTL);
    }

    fn is_avoided(&self, slot: &SlotId, now: Instant) -> bool {
        let mut until = self.lock();
        match until.get(slot).copied() {
            Some(expires) if expires > now => true,
            Some(_) => {
                until.remove(slot);
                false
            }
            None => false,
        }
    }

    pub(super) fn clear_slot(&self, slot: &SlotId) {
        self.lock().remove(slot);
    }

    pub(super) fn clear(&self) {
        self.lock().clear();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SlotId, Instant>> {
        self.until.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The lowest free Slot within the current Slot count, skipping occupied and avoided Slots.
///
/// Scale-down stops new claims while occupied Slots already meet or exceed the new count;
/// existing Tasks drain naturally and release their Slots without being killed.
pub(super) fn choose_slot(
    slot_ids: Vec<SlotId>,
    occupied: &[SlotId],
    avoidance: &SlotAvoidance,
    now: Instant,
) -> Option<SlotId> {
    if slot_ids.is_empty() || occupied.len() >= slot_ids.len() {
        return None;
    }
    slot_ids
        .into_iter()
        .find(|id| !occupied.contains(id) && !avoidance.is_avoided(id, now))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_avoidance_skips_occupied_slot_until_ttl_expires() {
        let avoidance = SlotAvoidance::default();
        let now = Instant::now();
        let slot_one = SlotId::new("slot-1");
        let slot_two = SlotId::new("slot-2");
        let slots = vec![slot_one.clone(), slot_two.clone()];

        avoidance.avoid(&slot_one, now);
        assert_eq!(
            choose_slot(slots.clone(), &[], &avoidance, now),
            Some(slot_two.clone()),
            "the avoided Slot is skipped when another Slot is free"
        );
        assert_eq!(
            choose_slot(
                slots.clone(),
                std::slice::from_ref(&slot_two),
                &avoidance,
                now
            ),
            None,
            "an avoided Slot is not selected when every other Slot is occupied"
        );
        assert_eq!(
            choose_slot(
                slots.clone(),
                &[],
                &avoidance,
                now + SLOT_OCCUPIED_AVOID_TTL
            ),
            Some(slot_one.clone()),
            "the avoided Slot is eligible again once its TTL expires"
        );

        avoidance.avoid(&slot_one, now);
        avoidance.clear_slot(&slot_one);
        assert_eq!(choose_slot(slots, &[], &avoidance, now), Some(slot_one));
        avoidance.avoid(&SlotId::new("slot-1"), now);
        avoidance.clear();
        assert!(!avoidance.is_avoided(&SlotId::new("slot-1"), now));
    }
}
