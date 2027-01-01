//! An automatic gun's trigger and dispersion as the server runs them, see
//! [`AutoShootGun`]: it fires its magazine while its trigger is held, as the client's
//! `AutoShootController` and `AutoShootGunController` expect it.
//!
//! ```text
//!   pressed        a discrete shot: its first shell, as soon as it is loaded
//!   held 0.25 s    a gun firing faster than every 0.25 s shoots continuously, its
//!                  dispersion growing as it fires; a slower one fires discrete shots on
//!   let go         or unconfirmed for 2 s, or its magazine empty: it stops, and its
//!                  dispersion falls back; let go before its first shell, once fired
//! ```
//!
//! While held, its shells come every interval of its magazine, each at the time it is
//! due, see [`AutoShootGun::next_shell`], several a tick for the fastest guns. Its
//! clients are shown each discrete shot, its flash and its sound, while continuous shooting has its own, a sound loop
//! played from its start to its end.

use tracing::{debug, info};

use wgtk::app::entity::{Audience, CellMethod, ClientMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::firing::heat::GunHeat;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::AutoShootDef;
use crate::base::battle::Battle;
use crate::base::TICK;


/// How long the trigger stays held after its client last confirmed it, in seconds: the
/// client's `BURST_CONFIRMATION_TIMEOUT`, four of its 0.5 s confirmations.
const CONFIRMATION_TIMEOUT: f64 = 2.0;

/// The client's `DISCRETE_SHOOTING_THRESHOLD`, in seconds: a gun firing faster than
/// this shoots continuously once its trigger is held this long, a slower one shoots
/// discrete shots. The fast guns' sounds have a continuous loop, the slow ones only a
/// single shot.
const DISCRETE_THRESHOLD: f64 = 0.25;


/// An automatic gun, see the module's documentation.
///
/// It is a component of a vehicle tagged `autoShoot`: the client fires it through it, and
/// shows its shooting and its growing dispersion from it.
#[derive(Debug, Clone)]
pub struct AutoShootGun {
    /// How its dispersion grows, and its shells' groups.
    def: AutoShootDef,
    /// Seconds between two groups of its shells, its magazine's interval.
    interval: f32,
    /// Its trigger, while held.
    trigger: Option<AutoShootTrigger>,
    /// Whether it shoots, as its clients are told.
    state: AutoShootGunState,
    /// What its shells add to its dispersion factor.
    dispersion: AutoShootDispersion,
    /// Whether its state or its dispersion changed since last told.
    changed: bool,
    /// Whether it fired discrete shots since last stepped, which its clients are shown, their
    /// flash and their sound: continuous shooting has its own.
    shot: bool,
}

/// An automatic gun's trigger, held, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq)]
struct AutoShootTrigger {
    /// The game time it was pressed at.
    since: f64,
    /// The game time it lapses at, unless its client confirms it again.
    until: f64,
    /// The game time its next shell is due at, once it fired one: an interval after
    /// that one. None before its first, which is due as soon as the gun is loaded.
    next: Option<f64>,
    /// Whether its client let it go before the gun fired.
    released: bool,
}

/// Whether an automatic gun shoots, as `AutoShootGunState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoShootGunState {
    /// Its trigger let go.
    None = 0,
    /// Its trigger held past the discrete threshold, a fast gun.
    Continuous = 1,
    /// Its trigger just pressed, or held on a slow gun: shell by shell.
    Discrete = 2,
}

/// What an automatic gun's shells add to its dispersion factor, as the client's
/// `AutoShootDispersionState` computes it: `factor` at game time `since`, growing by
/// `rate` a second up to `max`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoShootDispersion {
    /// What its shells add at game time `since`.
    pub factor: f32,
    /// The game time `factor` is as of.
    pub since: f64,
    /// How much it grows by a second from there.
    pub rate: f32,
    /// The most it grows to.
    pub max: f32,
}

impl AutoShootDispersion {

    /// None added, up to `max`.
    fn none(max: f32) -> Self {
        Self { factor: 0.0, since: 0.0, rate: 0.0, max }
    }

    /// What it adds at game time `now`.
    pub fn at(&self, now: f64) -> f32 {
        let grown = self.factor + (now - self.since).max(0.0) as f32 * self.rate;
        grown.min(self.max)
    }

}

impl Component<Vehicle> for AutoShootGun {

    const NAME: &'static str = "AutoShootGunController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .method(Self::ON_DISCRETE_SHOT)
            .property(Self::DEFAULT_SHOT_RATE)
            .property(Self::STATE_STATUS)
            .property(Self::DISPERSION_STATUS)
            .on_entity(Self::ACTIVATE_SHOOTING, Self::press_trigger)
            .on_entity(Self::DEACTIVATE_SHOOTING, Self::release_trigger);
    }

}

impl AutoShootGun {

    /// It fired a shell.
    pub const ON_DISCRETE_SHOT: ClientMethod<Self, ()> = Method::client("onDiscreteShot");
    /// Seconds between two groups of shells, `groupSize / defaultShotRate`
    /// groups a second to the client.
    pub const DEFAULT_SHOT_RATE: Property<Self, f32> = Property::new("defaultShotRate");
    /// Whether it shoots, discretely or continuously.
    pub const STATE_STATUS: Property<Self, Option<AutoShootGunStateStatus>> = Property::new("stateStatus");
    /// What its shells add to its dispersion, and how fast that grows.
    pub const DISPERSION_STATUS: Property<Self, Option<AutoShootGunDispersionStatus>> = Property::new("dispersionStatus");
    /// The trigger is held, sent again every `BURST_CONFIRMATION_DELTA` 0.5 s
    /// while it is.
    pub const ACTIVATE_SHOOTING: CellMethod<Self, ()> = Method::cell("activateShooting");
    /// The trigger is let go.
    pub const DEACTIVATE_SHOOTING: CellMethod<Self, ()> = Method::cell("deactivateShooting");

    /// The client driving its vehicle holds its trigger: it shoots, while its battle fights and its
    /// gun is not overheated, for one that heats, see [`GunHeat`].
    fn press_trigger(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |vehicle, ctx, step| {
            let entity_id = vehicle.entity.entity_id();
            if !step.fights() {
                debug!(%entity_id, "Refused an automatic gun's trigger: the battle is not on, or the vehicle is destroyed");
            } else if ctx.component::<GunHeat>(vehicle.entity).is_some_and(|heat| !heat.fires()) {
                debug!(%entity_id, "Refused an automatic gun's trigger: the gun is overheated");
            } else {
                self.activate(step.now);
            }
        });
    }

    /// The client driving its vehicle lets its trigger go.
    fn release_trigger(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, _, _| self.release());
    }

    /// The automatic gun of this definition, firing a group every `interval` seconds,
    /// its trigger let go.
    pub fn new(def: AutoShootDef, interval: f32) -> Self {
        let dispersion = AutoShootDispersion::none(def.max_dispersion);
        Self {
            def,
            interval,
            trigger: None,
            state: AutoShootGunState::None,
            dispersion,
            changed: false,
            shot: false,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::DEFAULT_SHOT_RATE, self.interval);
        ctx.set(vehicle, Self::STATE_STATUS, None);
        ctx.set(vehicle, Self::DISPERSION_STATUS, None);
    }

    /// Step it: its trigger lapses or it shoots on continuously, see [`Self::settle`], its
    /// vehicle's turret's dispersion takes what its shells add, and the clients are shown it
    /// shoot.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        self.settle(step.now);
        let driven = &mut *step.driven;
        driven.turret.set_shot_factor(self.dispersion.at(step.now), &driven.hull);

        self.show(ctx, step.vehicle);

    }

    /// Show the clients of its `vehicle` whether it shoots, and what its shells add to its
    /// dispersion, once they changed, and that it fired discrete shots, if it did, once however
    /// many: the client plays the shots of one tick together. Continuous fire is heard in its
    /// own sound loop, which the client plays while it shoots continuously. Nobody is shown it
    /// unless a client drives its vehicle.
    fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        let shot = std::mem::take(&mut self.shot);
        if !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        if std::mem::take(&mut self.changed) {
            info!(entity_id = %vehicle.entity_id(), state = ?self.state, "Gave the automatic gun's state: {:?}", self.dispersion);
            ctx.set(vehicle, Self::STATE_STATUS, Some(AutoShootGunStateStatus {
                state: self.state as u8,
                rateMultFactor: 1.0,
            }));
            ctx.set(vehicle, Self::DISPERSION_STATUS, Some(AutoShootGunDispersionStatus {
                dispersionFactor: self.dispersion.factor,
                updateTime: self.dispersion.since as f32,
                shotDispersionPerSec: self.dispersion.rate,
                maxShotDispersion: self.dispersion.max,
            }));
        }

        if shot {
            ctx.call(vehicle, Self::ON_DISCRETE_SHOT, ());
        }

    }

    /// Its `vehicle` is destroyed: it stops shooting, its clients told.
    pub fn destroyed(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        self.stop();
        self.show(ctx, vehicle);
    }

    // -- Its trigger --

    /// Its client holds its trigger at game time `now`: pressed, a discrete shot, or held
    /// on, for [`CONFIRMATION_TIMEOUT`] more.
    pub fn activate(&mut self, now: f64) {

        let until = now + CONFIRMATION_TIMEOUT;
        if let Some(trigger) = &mut self.trigger {
            trigger.until = until;
            return;
        }

        self.trigger = Some(AutoShootTrigger {
            since: now,
            until,
            next: None,
            released: false,
        });
        self.state = AutoShootGunState::Discrete;
        self.changed = true;

    }

    /// Its client lets its trigger go: it stops, once it fired its first shell if it has
    /// not yet, for a tap within a tick to fire one.
    pub fn release(&mut self) {
        match &mut self.trigger {
            Some(trigger) if trigger.next.is_none() => trigger.released = true,
            _ => self.stop(),
        }
    }

    /// Settle it at game time `now`: its trigger lapsed, it stops; held past the
    /// discrete threshold, a fast gun shoots continuously, its dispersion growing from
    /// there by each shell's share every interval.
    pub fn settle(&mut self, now: f64) {

        let Some(trigger) = self.trigger else { return };
        if now > trigger.until {
            self.stop();
            return;
        }

        let fast = f64::from(self.interval) < DISCRETE_THRESHOLD;
        let held = !trigger.released && now - trigger.since >= DISCRETE_THRESHOLD;
        let continuous = fast && held;
        if self.state == AutoShootGunState::Discrete && continuous {
            self.state = AutoShootGunState::Continuous;
            self.dispersion = AutoShootDispersion {
                factor: self.dispersion.at(now),
                since: now,
                rate: self.dispersion_rate(),
                max: self.def.max_dispersion,
            };
            self.changed = true;
        }

    }

    /// How fast its dispersion grows while it shoots continuously, a second: each
    /// shell's share, a group every interval.
    fn dispersion_rate(&self) -> f32 {
        if self.interval > 0.0 {
            self.def.dispersion_per_shot * self.def.group_size as f32 / self.interval
        } else {
            0.0
        }
    }

    /// The game time its next shell is due at, while its trigger is held: as soon as
    /// pressed, then an interval after the last one, a tick late at most, the shells
    /// missed further back skipped.
    pub fn next_shell(&self, now: f64) -> Option<f64> {
        let trigger = self.trigger?;
        Some(trigger.next.map_or(now, |next| next.max(now - TICK.as_secs_f64())))
    }

    /// It fired a shell at game time `now`, the next one due `interval` seconds later: a
    /// discrete shot, shown to its clients, adds its share to its dispersion at once;
    /// continuous ones grow it as they go, heard in its continuous sound. Its trigger
    /// let go before, it stops.
    pub fn fired(&mut self, now: f64, interval: f32) {

        let Some(trigger) = &mut self.trigger else { return };
        trigger.next = Some(now + f64::from(interval));
        let released = trigger.released;

        if self.state == AutoShootGunState::Discrete {
            self.shot = true;
            let factor = self.dispersion.at(now) + self.def.dispersion_per_shot;
            self.dispersion = AutoShootDispersion {
                factor: factor.min(self.def.max_dispersion),
                since: now,
                rate: 0.0,
                max: self.def.max_dispersion,
            };
            self.changed = true;
        }

        if released {
            self.stop();
        }

    }

    /// Stop shooting: its trigger let go, its dispersion back to none.
    pub fn stop(&mut self) {
        if self.trigger.take().is_some() || self.state != AutoShootGunState::None {
            self.state = AutoShootGunState::None;
            self.dispersion = AutoShootDispersion::none(self.def.max_dispersion);
            self.changed = true;
        }
    }

}

script_dict! {
    /// `AUTO_SHOOT_GUN_STATE_STATUS`: whether an automatic gun shoots, an
    /// `AutoShootGunState`, and its rate's factor, which divides its rate.
    #[derive(Debug, Clone)]
    pub struct AutoShootGunStateStatus {
        /// An `AutoShootGunState`.
        pub state: u8,
        /// What divides its rate.
        pub rateMultFactor: f32,
    }
}

script_dict! {
    /// `AUTO_SHOOT_GUN_DISPERSION_STATUS`: what an automatic gun's shells add to its
    /// dispersion factor, as of `updateTime` in server time, growing by
    /// `shotDispersionPerSec` up to `maxShotDispersion`.
    #[derive(Debug, Clone)]
    pub struct AutoShootGunDispersionStatus {
        /// What its shells add to its dispersion factor at `updateTime`.
        pub dispersionFactor: f32,
        /// The server time `dispersionFactor` is as of.
        pub updateTime: f32,
        /// How much it grows by a second from there.
        pub shotDispersionPerSec: f32,
        /// The most it grows to.
        pub maxShotDispersion: f32,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A gun firing every 0.3 s, each shell adding 0.45 to its dispersion, up to 10: the
    /// Ares 90's.
    fn ares() -> AutoShootGun {
        let def = AutoShootDef {
            dispersion_per_shot: 0.45,
            max_dispersion: 10.0,
            group_size: 1,
            aiming_delay: 0.3,
        };
        AutoShootGun::new(def, 0.3)
    }

    /// A gun firing every 0.054 s, each shell adding 0.05 to its dispersion, up to 5:
    /// about the Tesák's.
    fn tesak() -> AutoShootGun {
        let def = AutoShootDef {
            dispersion_per_shot: 0.05,
            max_dispersion: 5.0,
            group_size: 1,
            aiming_delay: 0.0,
        };
        AutoShootGun::new(def, 0.054)
    }

    #[test]
    fn fires_a_discrete_shot_then_continuously() {

        let mut gun = tesak();
        gun.activate(1.0);
        assert!(gun.next_shell(0.0).is_some());
        assert_eq!(gun.state, AutoShootGunState::Discrete);
        assert!(std::mem::take(&mut gun.changed));

        gun.fired(1.0, 0.054);
        assert!(std::mem::take(&mut gun.shot));
        assert!((gun.dispersion.at(1.0) - 0.05).abs() < 1e-6);

        // Held past the threshold, growing by its shells' share, its shots unshown.
        gun.settle(1.25);
        assert_eq!(gun.state, AutoShootGunState::Continuous);
        gun.fired(1.3, 0.054);
        assert!(!gun.shot);
        let rate = 0.05 / 0.054;
        assert!((gun.dispersion.at(2.25) - (0.05 + rate)).abs() < 1e-4);
        assert!((gun.dispersion.at(100.0) - 5.0).abs() < 1e-6);

        gun.release();
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state, AutoShootGunState::None);
        assert_eq!(gun.dispersion.at(3.0), 0.0);

    }

    #[test]
    fn fires_a_slow_gun_shot_by_shot() {

        let mut gun = ares();
        gun.activate(1.0);
        gun.fired(1.0, 0.3);

        // Held past the threshold, still discrete: each shell shown, its share added.
        gun.settle(1.25);
        assert_eq!(gun.state, AutoShootGunState::Discrete);
        gun.fired(1.3, 0.3);
        assert!(std::mem::take(&mut gun.shot));
        assert!((gun.dispersion.at(5.0) - 0.9).abs() < 1e-6);

    }

    #[test]
    fn fires_a_tap_let_go_before_its_shell() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.release();
        assert!(gun.next_shell(0.0).is_some());

        // Not continuous, however long until it is loaded.
        gun.settle(0.5);
        assert_eq!(gun.state, AutoShootGunState::Discrete);
        gun.fired(0.5, 0.3);
        assert!(std::mem::take(&mut gun.shot));
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state, AutoShootGunState::None);

    }

    #[test]
    fn stops_once_unconfirmed() {

        let mut gun = ares();
        gun.activate(0.0);
        gun.activate(1.5);
        gun.settle(3.0);
        assert!(gun.next_shell(0.0).is_some());

        gun.settle(3.6);
        assert!(gun.next_shell(0.0).is_none());
        assert_eq!(gun.state, AutoShootGunState::None);

    }

}
