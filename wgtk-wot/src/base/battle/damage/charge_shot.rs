//! A gun whose shot heats up before it is fired, as the server runs it, see
//! [`GunChargeShot`]: started on its loaded gun, by its client, it climbs a level after
//! each level's time, its shot dealing more damage at each; held at its top level for
//! that level's time, the gun is blocked a while. Its clients show it from its flags and
//! level, as the client's `ChargeShotComponent` expects them.
//!
//! ```text
//!   idle       the gun fires as usual; loaded, its client can start charging
//!   charging   a level after each level's time, the shot dealing more at each
//!   fired      its shot deals its level's damage, idle again
//!   top level  held for its time, the gun is blocked: it fires nothing for a while
//! ```

use bitflags::bitflags;
use tracing::debug;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::ballistics::shot::Shot;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::ChargeShotDef;
use crate::base::battle::gun::Gun;
use crate::base::battle::Battle;


/// `CHARGE_SHOT_FLAGS.PUBLIC_MASK`: the flags every client is told, the others only
/// its own client.
const CHARGE_SHOT_PUBLIC_FLAGS: ChargeShotFlags = ChargeShotFlags::CHARGING
    .union(ChargeShotFlags::BLOCKED)
    .union(ChargeShotFlags::GUN_DESTROYED);


bitflags! {

    /// Where a gun's charge shot is, as its clients show it, numbered as they know it,
    /// `CHARGE_SHOT_FLAGS`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct ChargeShotFlags: u16 {
        /// Its shot heats up.
        const CHARGING = 1;
        /// Its gun is blocked, `SHOT_BLOCK`.
        const BLOCKED = 2;
        /// Its gun reloads, it can't start charging.
        const RELOADING = 64;
        /// Its gun is destroyed.
        const GUN_DESTROYED = 128;
        /// Its gun has no shell left.
        const LAST_SHELL_FIRED = 256;
    }

}


/// Where a gun's charge shot is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChargeShotPhase {
    /// Not charging: the gun fires as usual.
    Idle,
    /// Its shot heats up.
    Charging {
        /// Its level, 0 until its first level's time is over.
        level: u8,
        /// The game time it climbs a level at, or the gun is blocked at, at its top one.
        end: f64,
    },
    /// Its gun is blocked, its top level held too long.
    Blocked {
        /// The game time its gun fires again at.
        end: f64,
    },
}

/// A gun whose shot heats up before it is fired, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/chargeShot`: its client starts it through
/// it, and every client shows it from it.
#[derive(Debug, Clone)]
pub struct GunChargeShot {
    /// Its levels' times and damage, and how long the gun is blocked.
    def: ChargeShotDef,
    /// Where it is.
    phase: ChargeShotPhase,
    /// Its flags and level as its clients were last told, told again only once they
    /// change.
    told: Option<(ChargeShotFlags, u8)>,
}

impl Component<Vehicle> for GunChargeShot {

    const NAME: &'static str = "ChargeShotComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::PUBLIC_STATE)
            .property(Self::PRIVATE_STATE)
            .on_entity(Self::TRY_CHARGE, Self::charge);
    }

}

impl GunChargeShot {

    /// Its flags and level, for every client, see [`ChargeShotPublicState`].
    pub const PUBLIC_STATE: Property<Self, Option<ChargeShotPublicState>> = Property::new("publicState");
    /// Its flags, level and when its phase ends, for its own client, see
    /// [`ChargeShotPrivateState`].
    pub const PRIVATE_STATE: Property<Self, Option<ChargeShotPrivateState>> = Property::new("privateState");
    /// Its shot is to start heating up, sent while its gun is loaded.
    pub const TRY_CHARGE: CellMethod<Self, ()> = Method::cell("tryCharge");

    /// The client driving its vehicle starts heating up its shot: it starts if its gun is
    /// ready and it is idle, see [`Self::start`], and the clients are told, its own one told it
    /// didn't otherwise.
    fn charge(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |vehicle, ctx, step| {

            let ready = step.fights() && vehicle.with_gun(ctx, |gun, _, components| gun.is_ready(components, step.now));
            self.settle(step.now);
            if !ready || !self.start(step.now) {
                debug!(entity_id = %step.vehicle.entity_id(), "Refused a charge shot: the gun is not ready");
                self.told = None;
            }

            self.step(ctx, step, &vehicle.gun);

        });
    }

    /// A gun's charge shot of this definition, idle.
    pub fn new(def: ChargeShotDef) -> Self {
        Self { def, phase: ChargeShotPhase::Idle, told: None }
    }

    /// The client driving its `vehicle` has it: it is given it, and told it as it steps next.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.told = None;
    }

    /// Step it, on its `gun`, see [`Self::settle`]: the clients of its vehicle are told its
    /// flags and level once they changed, if a client drives it.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &VehicleStep, gun: &Gun) {

        self.settle(step.now);
        let vehicle = step.vehicle;
        let loaded = gun.is_loaded(step.now);
        let left = gun.shells().0.is_some();
        let state = (self.flags(loaded, left), self.level());
        if !ctx.is_component_shown::<Self>(vehicle) || self.told == Some(state) {
            return;
        }

        self.told = Some(state);
        let (flags, level) = state;
        let end = self.end();
        debug!(entity_id = %vehicle.entity_id(), ?flags, level, end, "Gave the charge shot's state");

        ctx.set(vehicle, Self::PUBLIC_STATE, Some(ChargeShotPublicState {
            flags: (flags & CHARGE_SHOT_PUBLIC_FLAGS).bits() as u8,
            level,
        }));
        ctx.set(vehicle, Self::PRIVATE_STATE, Some(ChargeShotPrivateState {
            flags: flags.bits(),
            level,
            endTime: end as f32,
        }));

    }

    /// Start charging at game time `now`, its gun loaded, if idle. Whether it started.
    fn start(&mut self, now: f64) -> bool {

        if self.phase != ChargeShotPhase::Idle {
            return false;
        }

        let end = now + f64::from(self.def.level_times[0]);
        self.phase = ChargeShotPhase::Charging { level: 0, end };
        true

    }

    /// Settle it at game time `now`: charging, a level more after each level's time,
    /// its gun blocked after its top one's; blocked, idle once its block is over.
    fn settle(&mut self, now: f64) {
        loop {
            self.phase = match self.phase {
                ChargeShotPhase::Charging { level, end } if now >= end => {
                    if level < self.def.max_level() {
                        let level = level + 1;
                        let end = end + f64::from(self.def.level_times[usize::from(level)]);
                        ChargeShotPhase::Charging { level, end }
                    } else {
                        ChargeShotPhase::Blocked { end: end + f64::from(self.def.block_time) }
                    }
                }
                ChargeShotPhase::Blocked { end } if now >= end => ChargeShotPhase::Idle,
                _ => return,
            };
        }
    }

    /// Whether its gun fires at game time `now`: not while blocked.
    pub fn fires(&mut self, now: f64) -> bool {
        self.settle(now);
        !matches!(self.phase, ChargeShotPhase::Blocked { .. })
    }

    /// Its gun fired this shot: charging, the shot deals as its level has it, and it is idle
    /// again.
    pub fn fired(&mut self, shot: &mut Shot) {
        let damage_factor = self.damage_factor();
        shot.def.damage_near *= damage_factor;
        shot.def.damage_far *= damage_factor;
        self.phase = ChargeShotPhase::Idle;
    }

    /// What its gun's shot's damage is multiplied by, if fired now: its level's factor
    /// while charging, 1 else.
    fn damage_factor(&self) -> f32 {
        match self.phase {
            ChargeShotPhase::Charging { level, .. } => self.def.damage_factors[usize::from(level)],
            _ => 1.0,
        }
    }

    /// Its level, 0 while not charging.
    fn level(&self) -> u8 {
        match self.phase {
            ChargeShotPhase::Charging { level, .. } => level,
            _ => 0,
        }
    }

    /// The game time its phase ends at, 0 idle.
    fn end(&self) -> f64 {
        match self.phase {
            ChargeShotPhase::Charging { end, .. } |
            ChargeShotPhase::Blocked { end } => end,
            ChargeShotPhase::Idle => 0.0,
        }
    }

    /// Its flags, its gun `loaded` or not, and with shells `left` or not.
    fn flags(&self, loaded: bool, left: bool) -> ChargeShotFlags {

        let mut flags = match self.phase {
            ChargeShotPhase::Idle => ChargeShotFlags::empty(),
            ChargeShotPhase::Charging { .. } => ChargeShotFlags::CHARGING,
            ChargeShotPhase::Blocked { .. } => ChargeShotFlags::BLOCKED,
        };

        if !loaded {
            flags |= ChargeShotFlags::RELOADING;
        }
        if !left {
            flags |= ChargeShotFlags::LAST_SHELL_FIRED;
        }
        flags

    }

}

script_dict! {
    /// `CHARGE_SHOT_PUBLIC_STATE`: a charge shot as every client sees it.
    #[derive(Debug, Clone)]
    pub struct ChargeShotPublicState {
        /// Its `CHARGE_SHOT_FLAGS` within `PUBLIC_MASK`.
        pub flags: u8,
        /// Its level.
        pub level: u8,
    }
}

script_dict! {
    /// `CHARGE_SHOT_PRIVATE_STATE`: a charge shot as its own client sees it.
    #[derive(Debug, Clone)]
    pub struct ChargeShotPrivateState {
        /// Its `CHARGE_SHOT_FLAGS`.
        pub flags: u16,
        /// Its level.
        pub level: u8,
        /// The game time its level, or its gun's block, ends at, 0 idle.
        pub endTime: f32,
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::base::battle::ballistics::fixture::shot;
    use crate::res::item_def::ShellKind;

    use super::*;

    /// An Object 432U's: levels of 1, 2.5 and 3.5 s, its top one held 6 s, blocked 4 s.
    fn object_432u() -> GunChargeShot {
        GunChargeShot::new(ChargeShotDef {
            level_times: vec![1.0, 2.5, 3.5, 6.0],
            damage_factors: vec![1.0, 1.045, 1.177, 1.244],
            block_time: 4.0,
        })
    }

    #[test]
    fn climbs_its_levels_then_fires_them() {

        let mut gun = object_432u();
        assert!(gun.start(10.0) && !gun.start(10.5));
        gun.settle(10.9);
        assert_eq!(gun.level(), 0);
        gun.settle(13.5);
        assert_eq!((gun.level(), gun.end()), (2, 17.0));

        let mut shot = Shot::new(1, shot(ShellKind::ArmorPiercing, 100.0, 200.0), Vec3::ZERO, Vec3::Z);
        let [near, far] = [shot.def.damage_near, shot.def.damage_far];
        gun.fired(&mut shot);
        assert_eq!([shot.def.damage_near, shot.def.damage_far], [near * 1.177, far * 1.177]);
        assert_eq!((gun.level(), gun.end()), (0, 0.0));

        // Idle, the next one deals as usual.
        gun.fired(&mut shot);
        assert_eq!(shot.def.damage_near, near * 1.177);

    }

    #[test]
    fn blocks_its_gun_once_held_too_long() {

        let mut gun = object_432u();
        gun.start(0.0);
        gun.settle(12.9);
        assert_eq!((gun.level(), gun.end()), (3, 13.0));
        gun.settle(13.0);
        assert!(!gun.fires(13.0) && gun.end() == 17.0 && !gun.start(14.0));
        assert_eq!(gun.flags(true, true), ChargeShotFlags::BLOCKED);
        gun.settle(17.0);
        assert!(gun.fires(17.0) && gun.start(17.0));

    }

}
