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
use tracing::debug;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::res::item_def::AutoReloadSurgeDef;
use crate::base::battle::gun::TimeInterval;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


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
///
/// It is a component of a vehicle of `mechanics/autoreloaderSurge`: its client spends a
/// charge through it, and every client shows its charges from it.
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
    /// Its state as its clients were last told, told again only once it changes.
    told: Option<AutoreloaderSurgeState>,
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

impl Component<Vehicle> for GunAutoReloadSurge {

    const NAME: &'static str = "AutoreloaderSurgeController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::ABILITY_STATE)
            .on_entity(Self::ACTIVATE, Self::hurry);
    }

}

impl GunAutoReloadSurge {

    /// Its state, charges and restrictions, see [`AutoreloaderSurgeState`].
    pub const ABILITY_STATE: Property<Self, AutoreloaderSurgeState> = Property::new("abilityState");
    /// A charge is to be spent, sent once its client finds no restriction.
    pub const ACTIVATE: CellMethod<Self, ()> = Method::cell("activate");

    /// The client driving its vehicle spends a charge, which hurries its gun's shell loading, see
    /// [`Gun::spend_surge`](crate::base::battle::gun::Gun::spend_surge).
    fn hurry(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |vehicle, ctx, step| vehicle.gun.spend_surge(ctx, step, self));
    }

    /// A surge of this definition, holding its first charges, which come back once its
    /// battle fights, see [`Self::start`].
    pub fn new(def: AutoReloadSurgeDef) -> Self {
        Self {
            charges: def.start_charges,
            def,
            recharge: SurgeRecharge::Waiting,
            in_use: false,
            magazine_full: false,
            told: None,
        }
    }

    /// The client driving its `vehicle` has it, this keeping it from being spent: it is given
    /// it.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, restrictions: AutoReloadSurgeRestrictions) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.told = None;
        self.show(ctx, vehicle, restrictions);
    }

    /// Tell the clients of its `vehicle` its state once it changed, this keeping it from being
    /// spent, see `Gun::surge_restrictions`, if a client drives it.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, restrictions: AutoReloadSurgeRestrictions) {

        let (start, end) = self.charge_interval();
        let state = AutoreloaderSurgeState {
            state: self.state() as u8,
            charges: self.charges,
            restrictions: restrictions.bits(),
            chargeTimeInterval: TimeInterval::new(start, end),
        };

        if !ctx.is_component_shown::<Self>(vehicle) || self.told.as_ref() == Some(&state) {
            return;
        }

        debug!(entity_id = %vehicle.entity_id(), "Gave the surge's state: {state:?}");
        self.told = Some(state.clone());
        ctx.set(vehicle, Self::ABILITY_STATE, state);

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
    fn state(&self) -> AutoReloadSurgeState {
        match self.recharge {
            SurgeRecharge::Waiting => AutoReloadSurgeState::Unavailable,
            _ if self.in_use => AutoReloadSurgeState::InUse,
            SurgeRecharge::Charging { .. } => AutoReloadSurgeState::Charging,
            SurgeRecharge::Topped => AutoReloadSurgeState::MaxCharges,
        }
    }

    /// The game times its next charge started coming back at and comes back at, both 0
    /// while none does.
    fn charge_interval(&self) -> (f64, f64) {
        match self.recharge {
            SurgeRecharge::Charging { start, end } => (start, end),
            _ => (0.0, 0.0),
        }
    }

}

script_dict! {
    /// `AUTORELOADER_SURGE_STATE`: a surge as its clients show it.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AutoreloaderSurgeState {
        /// Its `AUTORELOADER_SURGE_STATE`.
        pub state: u8,
        /// The charges it holds.
        pub charges: u8,
        /// Its `AUTORELOADER_SURGE_RESTRICTION` flags.
        pub restrictions: u16,
        /// When its next charge started coming back and comes back, both 0 while none
        /// does, see [`TimeInterval`].
        pub chargeTimeInterval: TimeInterval,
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
        assert_eq!(surge.charges, 2);
        surge.settle(52.0, true);
        assert_eq!((surge.charges, surge.state()), (3, AutoReloadSurgeState::MaxCharges));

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
