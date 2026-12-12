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

use crate::game::item_defs::ChargeShotDef;


/// `CHARGE_SHOT_FLAGS.PUBLIC_MASK`: the flags every client is told, the others only
/// its own client.
pub const CHARGE_SHOT_PUBLIC_FLAGS: ChargeShotFlags = ChargeShotFlags::CHARGING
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
#[derive(Debug, Clone)]
pub struct GunChargeShot {
    /// Its levels' times and damage, and how long the gun is blocked.
    def: ChargeShotDef,
    /// Where it is.
    phase: ChargeShotPhase,
}

impl GunChargeShot {

    /// A gun's charge shot of this definition, idle.
    pub fn new(def: ChargeShotDef) -> Self {
        Self { def, phase: ChargeShotPhase::Idle }
    }

    /// Start charging at game time `now`, its gun loaded, if idle. Whether it started.
    pub fn start(&mut self, now: f64) -> bool {

        if self.phase != ChargeShotPhase::Idle {
            return false;
        }

        let end = now + f64::from(self.def.level_times[0]);
        self.phase = ChargeShotPhase::Charging { level: 0, end };
        true

    }

    /// Settle it at game time `now`: charging, a level more after each level's time,
    /// its gun blocked after its top one's; blocked, idle once its block is over.
    pub fn settle(&mut self, now: f64) {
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

    /// Whether its gun fires: not while blocked.
    pub fn fires(&self) -> bool {
        !matches!(self.phase, ChargeShotPhase::Blocked { .. })
    }

    /// What its gun's shot's damage is multiplied by, if fired now: its level's factor
    /// while charging, 1 else.
    pub fn damage_factor(&self) -> f32 {
        match self.phase {
            ChargeShotPhase::Charging { level, .. } => self.def.damage_factors[usize::from(level)],
            _ => 1.0,
        }
    }

    /// Its gun fired: charging, it is idle again.
    pub fn fired(&mut self) {
        if let ChargeShotPhase::Charging { .. } = self.phase {
            self.phase = ChargeShotPhase::Idle;
        }
    }

    /// Its level, 0 while not charging.
    pub fn level(&self) -> u8 {
        match self.phase {
            ChargeShotPhase::Charging { level, .. } => level,
            _ => 0,
        }
    }

    /// The game time its phase ends at, 0 idle.
    pub fn end(&self) -> f64 {
        match self.phase {
            ChargeShotPhase::Charging { end, .. } | ChargeShotPhase::Blocked { end } => end,
            ChargeShotPhase::Idle => 0.0,
        }
    }

    /// Its flags, its gun `loaded` or not, and with shells `left` or not.
    pub fn flags(&self, loaded: bool, left: bool) -> ChargeShotFlags {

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


#[cfg(test)]
mod tests {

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
        assert_eq!(gun.damage_factor(), 1.177);
        gun.fired();
        assert_eq!((gun.level(), gun.end()), (0, 0.0));
        assert_eq!(gun.damage_factor(), 1.0);

    }

    #[test]
    fn blocks_its_gun_once_held_too_long() {

        let mut gun = object_432u();
        gun.start(0.0);
        gun.settle(12.9);
        assert_eq!((gun.level(), gun.end()), (3, 13.0));
        gun.settle(13.0);
        assert!(!gun.fires() && gun.end() == 17.0 && !gun.start(14.0));
        assert_eq!(gun.flags(true, true), ChargeShotFlags::BLOCKED);
        gun.settle(17.0);
        assert!(gun.fires() && gun.start(17.0));

    }

}
