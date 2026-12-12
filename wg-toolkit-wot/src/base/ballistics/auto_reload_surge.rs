//! Hurrying a magazine's shell loading on demand, as the server runs it, see
//! [`GunAutoReloadSurge`]: its client spends a charge, and the shell loading loads in a
//! short fixed time instead, until loaded. Its charges come back one at a time from its
//! battle's start, faster while its magazine is full.
//!
//! ```text
//!   unavailable   before its battle fights, its first charges held
//!   charging      a charge coming back, its time by its magazine full or not
//!   max charges   all of them held, none coming back
//!   in use        a charge spent, its shell loading hurried until loaded
//! ```

use bitflags::bitflags;

use crate::game::item_defs::AutoReloadSurgeDef;


bitflags! {

    /// What keeps a surge from being spent, numbered as the clients know it,
    /// `AUTORELOADER_SURGE_RESTRICTION`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AutoReloadSurgeRestrictions: u16 {
        /// Before its battle fights.
        const UNAVAILABLE = 1;
        /// No charge held.
        const NO_CHARGES = 2;
        /// Its magazine full, loading nothing, `CLIP_FULL`.
        const MAGAZINE_FULL = 4;
        /// Its shell loading ends sooner than a hurried one would.
        const SHORT_RELOAD_TIME = 8;
        /// No shell left to load.
        const NO_AMMO = 16;
        /// A charge spent already hurries its shell loading.
        const ALREADY_ACTIVE = 32;
    }

}


/// A magazine's shell loading hurried on demand, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunAutoReloadSurge {
    /// Its charges, and how they come back and hurry the shell loading.
    def: AutoReloadSurgeDef,
    /// The charges it holds.
    charges: u8,
    /// How its next charge comes back.
    recharge: SurgeRecharge,
    /// Whether a charge spent hurries its shell loading, until loaded.
    in_use: bool,
    /// Whether its magazine was full when last settled, its charge coming back faster.
    magazine_full: bool,
}

/// How a surge's next charge comes back.
#[derive(Debug, Clone, Copy, PartialEq)]
enum SurgeRecharge {
    /// Not yet: its battle does not fight.
    Waiting,
    /// Coming back between these game times.
    Charging {
        /// The game time it started at, or would have, at its current pace.
        start: f64,
        /// The game time it comes back at.
        end: f64,
    },
    /// None: all its charges are held.
    Topped,
}

/// `AUTORELOADER_SURGE_STATE`: a surge's state as its clients show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AutoReloadSurgeState {
    /// Before its battle fights.
    Unavailable = 0,
    /// A charge coming back.
    Charging = 1,
    /// A charge spent hurrying its shell loading.
    InUse = 2,
    /// All its charges held.
    MaxCharges = 4,
}

impl GunAutoReloadSurge {

    /// A surge of this definition, holding its first charges, which come back once its
    /// battle fights, see [`Self::start`].
    pub fn new(def: AutoReloadSurgeDef) -> Self {
        Self {
            charges: def.start_charges,
            def,
            recharge: SurgeRecharge::Waiting,
            in_use: false,
            magazine_full: false,
        }
    }

    /// Its battle fights from game time `now`, its magazine full or not: its charges
    /// come back from then.
    pub fn start(&mut self, now: f64, magazine_full: bool) {
        self.magazine_full = magazine_full;
        self.recharge_from(now);
    }

    /// Bring it to game time `now`, its magazine full or not since it last was: the
    /// charges due come back, the one coming back then at the pace its magazine has it,
    /// as far along as it was.
    pub fn settle(&mut self, now: f64, magazine_full: bool) {

        while let SurgeRecharge::Charging { end, .. } = self.recharge && now >= end {
            self.charges += 1;
            self.recharge_from(end);
        }

        if magazine_full != self.magazine_full {
            self.magazine_full = magazine_full;
            if let SurgeRecharge::Charging { start, end } = self.recharge {
                let progress = (now - start) / (end - start);
                let charge_time = f64::from(self.charge_time());
                let start = now - progress * charge_time;
                self.recharge = SurgeRecharge::Charging { start, end: start + charge_time };
            }
        }

    }

    /// Have its next charge come back from game time `at`, unless all are held.
    fn recharge_from(&mut self, at: f64) {
        self.recharge = if self.charges >= self.def.max_charges {
            SurgeRecharge::Topped
        } else {
            SurgeRecharge::Charging { start: at, end: at + f64::from(self.charge_time()) }
        };
    }

    /// How long a charge takes to come back, in seconds, at its magazine's pace.
    fn charge_time(&self) -> f32 {
        if self.magazine_full { self.def.full_charge_time } else { self.def.charge_time }
    }

    /// Spend a charge at game time `now`, which hurries its shell loading until loaded:
    /// held all, its next one starts coming back. Its gun checks it may first, see
    /// [`Self::restrictions`].
    pub fn spend(&mut self, now: f64) {
        self.charges -= 1;
        self.in_use = true;
        if self.recharge == SurgeRecharge::Topped {
            self.recharge_from(now);
        }
    }

    /// Its hurried shell got loaded: it is no longer in use.
    pub fn loaded(&mut self) {
        self.in_use = false;
    }

    /// Whether a charge spent hurries its shell loading.
    pub fn in_use(&self) -> bool {
        self.in_use
    }

    /// How long its shell loading takes once hurried, in seconds.
    pub fn reload_time(&self) -> f32 {
        self.def.reload_time
    }

    /// What keeps it from being spent, of its own: its gun adds its magazine's.
    pub fn restrictions(&self) -> AutoReloadSurgeRestrictions {

        let mut restrictions = AutoReloadSurgeRestrictions::empty();
        if self.recharge == SurgeRecharge::Waiting {
            restrictions |= AutoReloadSurgeRestrictions::UNAVAILABLE;
        }
        if self.charges == 0 {
            restrictions |= AutoReloadSurgeRestrictions::NO_CHARGES;
        }
        if self.in_use {
            restrictions |= AutoReloadSurgeRestrictions::ALREADY_ACTIVE;
        }
        restrictions

    }

    /// Its state, as its clients show it.
    pub fn state(&self) -> AutoReloadSurgeState {
        match self.recharge {
            SurgeRecharge::Waiting => AutoReloadSurgeState::Unavailable,
            _ if self.in_use => AutoReloadSurgeState::InUse,
            SurgeRecharge::Charging { .. } => AutoReloadSurgeState::Charging,
            SurgeRecharge::Topped => AutoReloadSurgeState::MaxCharges,
        }
    }

    /// The charges it holds.
    pub fn charges(&self) -> u8 {
        self.charges
    }

    /// The game times its next charge started coming back at and comes back at, both 0
    /// while none does.
    pub fn charge_interval(&self) -> (f64, f64) {
        match self.recharge {
            SurgeRecharge::Charging { start, end } => (start, end),
            _ => (0.0, 0.0),
        }
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A CAV mod. 71's: 3 charges, 1 to start with, back in 50 s, 18 s with its
    /// magazine full, each loading a shell in 8.5 s.
    fn surge() -> GunAutoReloadSurge {
        GunAutoReloadSurge::new(AutoReloadSurgeDef {
            max_charges: 3,
            start_charges: 1,
            charge_time: 50.0,
            full_charge_time: 18.0,
            reload_time: 8.5,
        })
    }

    #[test]
    fn charges_come_back_at_their_magazine_pace() {

        let mut surge = surge();
        assert_eq!(surge.state(), AutoReloadSurgeState::Unavailable);
        assert_eq!(surge.restrictions(), AutoReloadSurgeRestrictions::UNAVAILABLE);

        // Not full: 50 s a charge.
        surge.start(0.0, false);
        assert_eq!(surge.state(), AutoReloadSurgeState::Charging);
        assert_eq!(surge.charge_interval(), (0.0, 50.0));

        // Full halfway: the rest at its faster pace.
        surge.settle(25.0, true);
        assert_eq!(surge.charge_interval(), (16.0, 34.0));
        surge.settle(34.0, true);
        assert_eq!(surge.charges(), 2);
        surge.settle(52.0, true);
        assert_eq!((surge.charges(), surge.state()), (3, AutoReloadSurgeState::MaxCharges));

    }

    #[test]
    fn spends_its_charges_until_none() {

        let mut surge = surge();
        surge.start(0.0, true);
        surge.spend(1.0);
        assert_eq!(surge.state(), AutoReloadSurgeState::InUse);
        assert_eq!(surge.restrictions(), AutoReloadSurgeRestrictions::NO_CHARGES | AutoReloadSurgeRestrictions::ALREADY_ACTIVE);

        surge.loaded();
        assert_eq!(surge.state(), AutoReloadSurgeState::Charging);
        assert_eq!(surge.restrictions(), AutoReloadSurgeRestrictions::NO_CHARGES);

    }

}
