//! The vehicles shells can hit as they were on each of a battle's last ticks, for a
//! shell to meet them where its shooter saw them, and a client's aim to start from where
//! it saw its own vehicle, see [`ShotTargetHistory`].
//!
//! A client shows every vehicle late: its round trip, and the time it blends their moves
//! over, two updates, as BigWorld's avatar filter does. A shell flies against the
//! vehicles that long in the past, its [`Shot::rewind`](super::shot::Shot::rewind).
//!
//! ```text
//!   each tick    record: the slot after the newest, the oldest, takes the vehicles
//!                as they end the tick, the ring going round
//!   a shell      at: each step, the vehicles as they were its rewind before, between
//!                the two ticks around then
//!   an aim       position_at: where the client's vehicle was, as it shows it
//!   a sight      position_at: where its gun pitched, as its client shows it, the
//!                foliage near it faded
//! ```

use std::time::Duration;

use glam::Vec3;

use wgtk::app::entity::EntityId;

use crate::game::collision::VehiclePart;
use crate::base::TICK;

use super::shot::ShotTarget;


/// How far back the vehicles are kept, see [`ShotTargetHistory`]: past the longest a
/// client shows them late, a slow round trip and its display's 0.2 s. Our choice.
const HISTORY_LENGTH: Duration = Duration::from_secs(1);
/// The ticks kept to cover [`HISTORY_LENGTH`], the newest included.
const HISTORY_SLOTS: usize = (HISTORY_LENGTH.as_millis() / TICK.as_millis()) as usize + 1;


/// The vehicles shells can hit as they were on each of the last ticks, see the module's
/// documentation: a ring of [`HISTORY_SLOTS`] slots.
#[derive(Debug)]
pub struct ShotTargetHistory {
    /// The ticks kept, the newest at `newest`, the older before it, round the ring.
    slots: [HistorySlot; HISTORY_SLOTS],
    /// The index of the newest slot.
    newest: usize,
}

/// The vehicles as they ended a tick, see [`ShotTargetHistory`].
#[derive(Debug, Clone, Default)]
struct HistorySlot {
    /// The game time the tick ended at, in seconds, none while it is not recorded yet.
    time: Option<f64>,
    /// The vehicles then, in the battle's order.
    targets: Vec<ShotTarget>,
}

impl Default for ShotTargetHistory {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| HistorySlot::default()),
            newest: 0,
        }
    }
}

impl ShotTargetHistory {

    /// The vehicles as they end the tick at game time `time`: the oldest slot takes them,
    /// its memory reused, and becomes the newest.
    pub fn record(&mut self, time: f64, targets: impl IntoIterator<Item = ShotTarget>) {

        self.newest = (self.newest + 1) % HISTORY_SLOTS;

        let slot = &mut self.slots[self.newest];
        slot.time = Some(time);
        slot.targets.clear();
        slot.targets.extend(targets);

    }

    /// The vehicles as they were at game time `time`, into `targets`, its memory reused:
    /// each between the two ticks around then, see [`ShotTarget::lerp`], as the oldest
    /// kept before it, as the newest after. None before the first tick.
    pub fn at(&self, time: f64, targets: &mut Vec<ShotTarget>) {

        targets.clear();
        let Some((older, newer, share)) = self.around(time) else { return };

        targets.extend(newer.targets.iter().enumerate().map(|(index, target)| {
            match older.targets.get(index) {
                Some(old) if old.entity_id == target.entity_id => old.lerp(target, share),
                _ => target.clone(),
            }
        }));

    }

    /// The two ticks kept around game time `time`, the older first, and the share of the
    /// way from it to the newer `time` is at: the oldest twice before it, the newest
    /// twice after it.
    fn around(&self, time: f64) -> Option<(&HistorySlot, &HistorySlot, f32)> {

        let (mut newer, mut newer_time) = self.recorded(0)?;
        if time >= newer_time {
            return Some((newer, newer, 0.0));
        }

        for back in 1..HISTORY_SLOTS {
            let Some((older, older_time)) = self.recorded(back) else { break };
            if time >= older_time {
                let share = (time - older_time) / (newer_time - older_time);
                return Some((older, newer, share as f32));
            }
            newer = older;
            newer_time = older_time;
        }

        Some((newer, newer, 0.0))

    }

    /// The slot recorded this many ticks before the newest, and its game time, if
    /// recorded yet.
    fn recorded(&self, back: usize) -> Option<(&HistorySlot, f64)> {
        let slot = &self.slots[(self.newest + HISTORY_SLOTS - back) % HISTORY_SLOTS];
        Some((slot, slot.time?))
    }

    /// Where this part of the vehicle of this entity id stood at game time `time`, its
    /// origin, as [`Self::at`] has it, if kept.
    pub fn position_at(&self, entity_id: EntityId, part: VehiclePart, time: f64) -> Option<Vec3> {

        let (older, newer, share) = self.around(time)?;
        let newer = newer.targets.iter().find(|target| target.entity_id == entity_id)?;
        let older = older.targets.iter().find(|target| target.entity_id == entity_id).unwrap_or(newer);

        let start = Vec3::from(older.transforms[part as usize].translation);
        let end = Vec3::from(newer.transforms[part as usize].translation);
        Some(start.lerp(end, share))

    }

}


#[cfg(test)]
mod tests {

    use std::sync::Arc;

    use glam::{Affine3A, Quat};

    use super::super::fixtures::vehicle;
    use super::*;

    /// The vehicle of entity id 7, at `x` along X, turned this much about Y.
    fn target_at(x: f32, yaw: f32) -> ShotTarget {
        let (collision, _) = vehicle(vec![]);
        let transform = Affine3A::from_rotation_translation(Quat::from_rotation_y(yaw), Vec3::X * x);
        ShotTarget {
            entity_id: EntityId(7),
            collision: Arc::new(collision),
            transforms: [transform; 4],
        }
    }

    #[test]
    fn rewinds_between_ticks() {

        // 1 m along X and 0.1 rad further each tick of 0.1 s.
        let mut history = ShotTargetHistory::default();
        for tick in 0..=20 {
            history.record(tick as f64 * 0.1, [target_at(tick as f32, tick as f32 * 0.1)]);
        }

        let mut targets = Vec::new();
        history.at(1.75, &mut targets);
        let [target] = targets.as_slice() else { panic!("{targets:?}") };
        let (_, rotation, translation) = target.transforms[0].to_scale_rotation_translation();
        assert!(translation.distance(Vec3::X * 17.5) < 1e-3, "{translation}");
        assert!(rotation.angle_between(Quat::from_rotation_y(1.75)) < 1e-3, "{rotation}");

        let position = history.position_at(EntityId(7), VehiclePart::Chassis, 1.75).unwrap();
        assert!(position.distance(Vec3::X * 17.5) < 1e-3, "{position}");

        // As the newest after it, the oldest kept before it: HISTORY_LENGTH back.
        assert_eq!(history.position_at(EntityId(7), VehiclePart::Chassis, 3.0), Some(Vec3::X * 20.0));
        let oldest = (20 + 1 - HISTORY_SLOTS) as f32;
        assert_eq!(history.position_at(EntityId(7), VehiclePart::Chassis, 0.0), Some(Vec3::X * oldest));
        assert_eq!(history.position_at(EntityId(8), VehiclePart::Chassis, 1.75), None);

    }

    #[test]
    fn keeps_nothing_before_the_first_tick() {

        let history = ShotTargetHistory::default();
        let mut targets = vec![target_at(0.0, 0.0)];
        history.at(1.0, &mut targets);
        assert!(targets.is_empty());
        assert_eq!(history.position_at(EntityId(7), VehiclePart::Chassis, 1.0), None);

    }

}
