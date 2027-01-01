//! A vehicle burning, see [`VehicleFire`].
//!
//! ```text
//!   starts     a shell damages its engine, by chance, or destroys its fuel tanks
//!   burns      damaging it each [`TICK_INTERVAL`], ever less
//!   ends       after [`TICKS`] of them, after the next one once an extinguisher is used, or once it is destroyed
//! ```

use wgtk::app::entity::{Audience, EntityId, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::res::module::VehicleModuleKind;

use super::module::extra_index;
use super::vehicle::Vehicle;
use super::Battle;


/// How long a fire takes to damage its vehicle, first, then again, in seconds. As in the game's replays.
const TICK_INTERVAL: f64 = 0.5;

/// How many times a fire damages its vehicle, its crew without the firefighting skill. As in the game's replays.
const TICKS: u32 = 20;

/// The share of its vehicle's whole health that a fire takes first, before its spread. As in the game's replays, on
/// average.
const FIRST_DAMAGE: f32 = 0.042;

/// `DEVICE_STARTED_FIRE_AT_SHOT`: a shell started the fire, an index of `FIRE_NOTIFICATION_CODES`.
const STARTED_BY_SHOT: u8 = 0;


/// A vehicle burning, a shell having started it: it loses health at regular times, each time less than the last by as
/// much, down to none.
///
/// It is a component of the vehicle for as long as it burns, its clients showing its flames, and its own client the
/// warning of it.
#[derive(Debug)]
pub struct VehicleFire {
    /// The vehicle whose shell started it, which its damage is of.
    attacker_id: EntityId,
    /// The game time it started at.
    started: f64,
    /// The damage it deals first, in health points.
    first_damage: f32,
    /// How many times it damaged its vehicle.
    ticks: u32,
    /// How many times it does in all before it ends.
    last_tick: u32,
}

impl Component<Vehicle> for VehicleFire {

    const NAME: &'static str = "Fire";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::FIRE_INFO);
    }

}

impl VehicleFire {

    /// What started it, for its vehicle's own client, as its `MY_VEHICLE` level of detail.
    pub const FIRE_INFO: Property<Self, Option<FireInfo>> = Property::new("fireInfo");

    /// A shell of `attacker_id` starts one at game time `now`, by this module of the `vehicle`, of this health in full,
    /// its first damage multiplied by `spread`. One that burns already goes on as it does. Whether it started.
    pub fn start(
        ctx: &mut Ctx<Battle>,
        vehicle: EntityRef<Vehicle>,
        attacker_id: EntityId,
        module_kind: VehicleModuleKind,
        max_health: i64,
        spread: f32,
        now: f64,
    ) -> bool {

        if ctx.is_component_shown::<Self>(vehicle) {
            return false;
        }

        ctx.add_component(vehicle, Self::new(attacker_id, max_health, spread, now));
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::FIRE_INFO, Some(FireInfo {
            deviceExtraIndex: extra_index(module_kind),
            notificationIndex: STARTED_BY_SHOT,
            attackerID: attacker_id,
            equipmentID: 0,
            startTime: now,
        }));
        true

    }

    /// That of a vehicle of this health in full, started by `attacker_id` at game time `now`.
    fn new(attacker_id: EntityId, max_health: i64, spread: f32, now: f64) -> Self {
        Self {
            attacker_id,
            started: now,
            first_damage: max_health as f32 * FIRST_DAMAGE * spread,
            ticks: 0,
            last_tick: TICKS,
        }
    }

    /// The vehicle whose shell started it.
    pub fn attacker_id(&self) -> EntityId {
        self.attacker_id
    }

    /// The damage it deals its vehicle at game time `now`, in health points, once each time it is due to.
    pub fn take_due_damage(&mut self, now: f64) -> Option<i64> {

        if self.is_over() || now < self.started + f64::from(self.ticks + 1) * TICK_INTERVAL {
            return None;
        }

        let left = 1.0 - self.ticks as f32 / TICKS as f32;
        self.ticks += 1;
        Some((self.first_damage * left).round() as i64)

    }

    /// Whether it ended, burnt out or put out.
    pub fn is_over(&self) -> bool {
        self.ticks >= self.last_tick
    }

    /// An extinguisher puts it out: it damages its vehicle once more, when due to, then ends, as in the game's replays.
    /// Whether it ends sooner for it.
    pub fn extinguish(&mut self) -> bool {
        let sooner = !self.is_ending();
        if sooner {
            self.last_tick = self.ticks + 1;
        }
        sooner
    }

    /// Whether it ends the next time it damages its vehicle, an extinguisher being of no use.
    pub fn is_ending(&self) -> bool {
        self.ticks + 1 >= self.last_tick
    }

}

script_dict! {
    /// `FIRE_INFO`: what started the fire of its own vehicle.
    #[derive(Debug, Clone)]
    pub struct FireInfo {
        /// The module that caught fire, among the vehicle's extras.
        pub deviceExtraIndex: u8,
        /// How it did, an index of `FIRE_NOTIFICATION_CODES`.
        pub notificationIndex: u8,
        /// The vehicle that started it.
        pub attackerID: EntityId,
        /// The equipment that started it, 0 for none.
        pub equipmentID: u16,
        /// The game time it started at.
        pub startTime: f64,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The Versuchspanzer 57's in a replay of the 2.4 game, of 1900 health points: 77, 73, 69, 65, 62, 58 before it was
    /// put out. Left to burn, a fire ends after 10 s, having dealt 10.5 times its first damage.
    #[test]
    fn burns_as_in_a_replay() {

        let mut fire = VehicleFire::new(EntityId(1), 1900, 77.0 / (1900.0 * FIRST_DAMAGE), 100.0);
        assert_eq!(fire.take_due_damage(100.4), None);

        let mut damages = Vec::new();
        for tick in 1..=200 {
            damages.extend(fire.take_due_damage(100.0 + f64::from(tick) * 0.1 + 1e-6));
            assert_eq!(fire.is_over(), tick >= 100, "{tick}");
        }

        assert_eq!(damages.len(), 20);
        for (damage, replay_damage) in damages.iter().zip([77, 73, 69, 65, 62, 58]) {
            assert!((damage - replay_damage).abs() <= 1, "{damages:?}");
        }
        assert!((damages.iter().sum::<i64>() - 808).abs() < 10, "{damages:?}");

    }

    /// A fire put out as soon as it starts damages its vehicle once, 0.5 s later, as those of the automatic extinguishers in
    /// the replays of the 2.4 game. Put out again, or on its last damage, it ends no sooner.
    #[test]
    fn extinguished() {

        for ticks_before in [0, 3, TICKS - 1] {

            let mut fire = VehicleFire::new(EntityId(1), 1900, 1.0, 100.0);
            let mut now = 100.0;
            for _ in 0..ticks_before {
                now += TICK_INTERVAL;
                assert!(fire.take_due_damage(now).is_some());
            }

            assert_eq!(fire.extinguish(), ticks_before != TICKS - 1);
            assert!(!fire.extinguish() && fire.is_ending() && !fire.is_over());
            assert_eq!(fire.take_due_damage(now + 0.4), None);
            assert!(fire.take_due_damage(now + 0.5).is_some() && fire.is_over());
            assert_eq!(fire.take_due_damage(now + 1.0), None);

        }

    }

}
