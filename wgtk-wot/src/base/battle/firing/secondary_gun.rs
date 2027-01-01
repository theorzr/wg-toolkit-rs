//! A gun's secondary gun, as the server runs it, see [`SecondaryGun`]: its second gun
//! installation, which fires a burst of shells along its gun on demand, from its
//! barrels in turn, then reloads.
//!
//! ```text
//!   ready      loaded, fired on demand
//!   active     firing its burst, a shell each interval
//!   cooldown   reloading, until its reload time is over
//! ```

use std::mem;

use tracing::debug;
use glam::Vec3;

use wgtk::app::entity::{Audience, CellMethod, ClientMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::ballistics::shot::{GunInstallation, Shot};
use crate::base::battle::physics::{GunAim, GunDispersion};
use crate::base::battle::gun::{disperse, Gun, GunReload};
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::SecondaryGunDef;
use crate::base::battle::Battle;


/// A gun's secondary gun, see the module's documentation.
///
/// It is held by the component of its vehicle that it is, an [`AuxiliaryRocketLauncherComponent`]
/// or a [`SupportWeaponComponent`], its clients showing it firing from [`SecondaryGunComponent`].
#[derive(Debug, Clone)]
pub struct SecondaryGun {
    /// Its shell, its burst, its barrels, its reload and its dispersion.
    def: SecondaryGunDef,
    /// Its shells' dispersion as a share of its gun's shells': they stray as much more
    /// as its gun's do, moving or not aimed.
    dispersion_factor: f32,
    /// Its burst being fired, none unless active.
    burst: Option<SecondaryBurst>,
    /// Its reload after its last burst, none while it is loaded.
    reload: Option<GunReload>,
    /// Whether its state changed since its clients were last told.
    changed: bool,
}

/// A secondary gun's burst being fired.
#[derive(Debug, Clone, Copy)]
struct SecondaryBurst {
    /// The game time it started at, its first shell's.
    start: f64,
    /// How many of its shells were fired.
    fired: u32,
}

/// `SECONDARY_GUN_STATE`: where a secondary gun is, of those it goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SecondaryGunState {
    /// Loaded: `READY`.
    Ready = 1,
    /// Firing its burst: `ACTIVE`.
    Active = 2,
    /// Reloading: `COOLDOWN`.
    Cooldown = 3,
}

impl SecondaryGun {

    /// A secondary gun of this definition, on a gun of this base dispersion angle, in
    /// radians, loaded.
    pub fn new(def: SecondaryGunDef, gun_dispersion_angle: f32) -> Self {
        Self {
            dispersion_factor: def.dispersion_angle / gun_dispersion_angle.max(f32::EPSILON),
            def,
            burst: None,
            reload: None,
            changed: false,
        }
    }

    /// The client driving its `vehicle` has it: it is given what shows it firing.
    fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<SecondaryGunComponent>(vehicle, Audience::AllClients);
        ctx.set(vehicle, SecondaryGunComponent::GUN_INSTALLATION_INDEX, GunInstallation::Secondary as u8);
        self.changed = true;
    }

    /// Start firing its burst at game time `now`, if it is loaded, see
    /// [`Self::settle`]: its shells are then due, see [`Self::fire_due`]. Whether it
    /// started.
    pub fn activate(&mut self, now: f64) -> bool {

        self.settle(now);
        if self.state() != SecondaryGunState::Ready {
            return false;
        }

        self.burst = Some(SecondaryBurst { start: now, fired: 0 });
        self.changed = true;
        true

    }

    /// Fire the shells of its burst due by game time `now`, see [`Self::fire_due`], along its
    /// `gun` aimed so, as much more dispersed as it is, each from its barrel, starting where
    /// `barrel_start` gives for the barrel's place in the turret's frame.
    pub fn fire(&mut self, gun: &mut Gun, now: f64, aim: &GunAim, barrel_start: impl Fn(Vec3) -> Vec3) -> Vec<Shot> {

        let barrels = self.fire_due(now);
        let shot_def = &self.def.shot_def;
        let dispersion = GunDispersion {
            angle: aim.dispersion.angle * self.dispersion_factor,
            focus: aim.dispersion.focus,
        };

        let mut shots = Vec::new();
        for barrel in barrels {
            let direction = disperse(aim.velocity.normalize(), dispersion, &mut rand::thread_rng());
            let start = self.def.barrels.get(usize::from(barrel)).map_or(aim.position, |&place| barrel_start(place));
            let mut shot = Shot::new(gun.take_shot_id(), shot_def.clone(), start, direction * shot_def.speed);
            shot.installation = GunInstallation::Secondary;
            shot.barrel = barrel;
            shots.push(shot);
        }

        shots

    }

    /// Fire the shells of its burst due by game time `now`, a burst interval apart:
    /// which barrel fires each, in turn, by its index, the [`Shot::barrel`] of its shell.
    /// Its reload starts with its last one.
    fn fire_due(&mut self, now: f64) -> Vec<u8> {

        let mut barrels = Vec::new();
        let Some(burst) = &mut self.burst else { return barrels };
        let interval = f64::from(self.def.burst_interval);
        let barrel_count = self.def.barrels.len().max(1) as u32;

        while burst.fired < self.def.burst {
            let at = burst.start + f64::from(burst.fired) * interval;
            if at > now {
                break;
            }
            barrels.push((burst.fired % barrel_count) as u8);
            burst.fired += 1;
        }

        if burst.fired >= self.def.burst {
            let last = burst.start + f64::from(self.def.burst - 1) * interval;
            self.burst = None;
            self.reload = Some(GunReload {
                base_time: self.def.reload_time,
                end: last + f64::from(self.def.reload_time),
            });
            self.changed = true;
        }

        barrels

    }

    /// Bring it to game time `now`: loaded once its reload is over.
    fn settle(&mut self, now: f64) {
        if self.reload.is_some_and(|reload| reload.over(now)) {
            self.reload = None;
            self.changed = true;
        }
    }

    /// Where it is.
    fn state(&self) -> SecondaryGunState {
        if self.burst.is_some() {
            SecondaryGunState::Active
        } else if self.reload.is_some() {
            SecondaryGunState::Cooldown
        } else {
            SecondaryGunState::Ready
        }
    }

    /// Its burst going on, if any, as a reload of its length, from its first shell to
    /// its last.
    fn burst(&self) -> Option<GunReload> {
        let burst = self.burst?;
        let length = self.def.burst_interval * self.def.burst.saturating_sub(1) as f32;
        Some(GunReload {
            base_time: length,
            end: burst.start + f64::from(length),
        })
    }

}

/// A vehicle's secondary gun, its second gun installation: every client shows it
/// firing from it.
#[derive(Debug)]
pub enum SecondaryGunComponent {}

impl Component<Vehicle> for SecondaryGunComponent {

    const NAME: &'static str = "SecondaryGunComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .method(Self::ON_DISCRETE_SHOT)
            .property(Self::GUN_INSTALLATION_INDEX);
    }

}

impl SecondaryGunComponent {

    /// It fired a shell by this barrel.
    pub const ON_DISCRETE_SHOT: ClientMethod<Self, (u8,)> = Method::client("onDiscreteShot");
    /// Its gun installation's index, 1.
    pub const GUN_INSTALLATION_INDEX: Property<Self, u8> = Property::new("gunInstallationIndex");

    /// The clients of its `vehicle` are shown it firing these shots, each by its barrel, if a
    /// client drives it.
    pub fn show_shots(ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, shots: &[Shot]) {
        if ctx.is_component_shown::<Self>(vehicle) {
            for shot in shots {
                ctx.call(vehicle, Self::ON_DISCRETE_SHOT, (shot.barrel,));
            }
        }
    }

}

/// The coaxial rocket launcher of a vehicle, its secondary gun of
/// `mechanics/auxiliaryRocketLauncher`: every client shows it from it, and its own
/// client launches its rocket through it.
#[derive(Debug)]
pub struct AuxiliaryRocketLauncherComponent {
    /// Its rocket, its barrel and its reload.
    pub secondary_gun: SecondaryGun,
}

impl Component<Vehicle> for AuxiliaryRocketLauncherComponent {

    const NAME: &'static str = "AuxiliaryRocketLauncherComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .property(Self::VISUAL_STATUS)
            .property(Self::GUN_INSTALLATION_INDEX)
            .on_entity(Self::TRY_ACTIVATE, Self::launch);
    }

}

impl AuxiliaryRocketLauncherComponent {

    /// Where it is, see [`AuxiliaryRocketLauncherStatus`].
    pub const STATUS: Property<Self, Option<AuxiliaryRocketLauncherStatus>> = Property::new("status");
    /// How its prefab shows it, see [`AuxiliaryRocketLauncherVisualStatus`].
    pub const VISUAL_STATUS: Property<Self, AuxiliaryRocketLauncherVisualStatus> = Property::new("visualStatus");
    /// Its gun installation's index, 1.
    pub const GUN_INSTALLATION_INDEX: Property<Self, u8> = Property::new("gunInstallationIndex");
    /// Its rocket is to be launched, sent while it is ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");

    /// The client driving its vehicle launches its rocket, which its battle fires.
    fn launch(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.with_battle(ctx, |battle, ctx, vehicle| {
            battle.activate_secondary_gun(ctx, vehicle, &mut self.secondary_gun);
            self.show(ctx, vehicle.entity);
        });
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::GUN_INSTALLATION_INDEX, GunInstallation::Secondary as u8);
        self.secondary_gun.appear(ctx, vehicle);
        self.show(ctx, vehicle);
    }

    /// Step it, see [`SecondaryGun::settle`]: the clients are told it once it changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &VehicleStep) {
        self.secondary_gun.settle(step.now);
        self.show(ctx, step.vehicle);
    }

    /// Tell the clients its status and how its prefab shows it, once they changed, if a client
    /// drives its `vehicle`.
    fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        let changed = mem::take(&mut self.secondary_gun.changed);
        if !changed || !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        let status = self.status();
        debug!(entity_id = %vehicle.entity_id(), "Gave the rocket launcher: {status:?}");
        ctx.set(vehicle, Self::STATUS, Some(status));
        ctx.set(vehicle, Self::VISUAL_STATUS, self.visual_status());

    }

    /// Where it is, and its reload.
    fn status(&self) -> AuxiliaryRocketLauncherStatus {
        let reload = self.secondary_gun.reload;
        AuxiliaryRocketLauncherStatus {
            state: self.secondary_gun.state() as u8,
            baseTime: reload.map_or(0.0, |reload| reload.base_time),
            endTime: reload.map_or(-1.0, |reload| reload.end as f32),
        }
    }

    /// How its prefab shows it: whether it holds its rocket.
    fn visual_status(&self) -> AuxiliaryRocketLauncherVisualStatus {
        let reload = self.secondary_gun.reload;
        AuxiliaryRocketLauncherVisualStatus {
            isReloaded: reload.is_none(),
            reloadStartTime: reload.map_or(0.0, |reload| (reload.end - f64::from(reload.base_time)) as f32),
        }
    }

}

script_dict! {
    /// `AUXILIARY_ROCKET_LAUNCHER_STATUS`: where a rocket launcher is, its reload's
    /// progress run on by its clients from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AuxiliaryRocketLauncherStatus {
        /// Its `SECONDARY_GUN_STATE`.
        pub state: u8,
        /// The length of its reload, in seconds, 0 while ready.
        pub baseTime: f32,
        /// The server time its reload ends at, -1 while ready.
        pub endTime: f32,
    }
}

script_dict! {
    /// `AUXILIARY_ROCKET_LAUNCHER_VISUAL_STATUS`: whether a rocket launcher's prefab
    /// shows its rocket, which it posts as `vehicle/secondaryGun` variables.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AuxiliaryRocketLauncherVisualStatus {
        /// Whether it holds its rocket.
        pub isReloaded: bool,
        /// The server time its reload started at, while it reloads, else 0.
        pub reloadStartTime: f32,
    }
}

/// The support weapon of a vehicle of `mechanics/supportWeapon`, its secondary gun:
/// every client shows it from it, and its own client fires its burst through it.
#[derive(Debug)]
pub struct SupportWeaponComponent {
    /// Its burst, its barrels and its reload.
    pub secondary_gun: SecondaryGun,
}

impl Component<Vehicle> for SupportWeaponComponent {

    const NAME: &'static str = "SupportWeaponComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .on_entity(Self::TRY_ACTIVATE, Self::start_burst);
    }

}

impl SupportWeaponComponent {

    /// Where it is, see [`SupportWeaponStatus`].
    pub const STATUS: Property<Self, Option<SupportWeaponStatus>> = Property::new("status");
    /// Its burst is to be fired, sent while it is ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");

    /// The client driving its vehicle starts its burst, whose shells its battle fires.
    fn start_burst(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.with_battle(ctx, |battle, ctx, vehicle| {
            battle.activate_secondary_gun(ctx, vehicle, &mut self.secondary_gun);
            self.show(ctx, vehicle.entity);
        });
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.secondary_gun.appear(ctx, vehicle);
        self.show(ctx, vehicle);
    }

    /// Step it, see [`SecondaryGun::settle`]: the clients are told it once it changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &VehicleStep) {
        self.secondary_gun.settle(step.now);
        self.show(ctx, step.vehicle);
    }

    /// Tell the clients its status, once it changed, if a client drives its `vehicle`.
    fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        let changed = mem::take(&mut self.secondary_gun.changed);
        if !changed || !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        let status = self.status();
        debug!(entity_id = %vehicle.entity_id(), "Gave the support weapon: {status:?}");
        ctx.set(vehicle, Self::STATUS, Some(status));

    }

    /// Where it is: its burst going on, else its reload, their length and end.
    fn status(&self) -> SupportWeaponStatus {
        let timing = self.secondary_gun.burst().or(self.secondary_gun.reload);
        SupportWeaponStatus {
            state: self.secondary_gun.state() as u8,
            baseTime: timing.map_or(0.0, |timing| timing.base_time),
            endTime: timing.map_or(-1.0, |timing| timing.end as f32),
            gunInstallationIndex: GunInstallation::Secondary as u8,
        }
    }

}

script_dict! {
    /// `SUPPORT_WEAPON_STATUS`: where a support weapon is, its burst's or its reload's
    /// progress run on by its clients from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SupportWeaponStatus {
        /// Its `SECONDARY_GUN_STATE`.
        pub state: u8,
        /// The length of its burst or its reload, in seconds, 0 while ready.
        pub baseTime: f32,
        /// The server time its burst or its reload ends at, -1 while ready.
        pub endTime: f32,
        /// Its gun installation's index, 1, which its client draws its markers from.
        pub gunInstallationIndex: u8,
    }
}


#[cfg(test)]
mod tests {

    use crate::res::item_def::{SecondaryGunKind, ShellKind};

    use crate::base::battle::ballistics::fixture::shot;
    use super::*;

    /// A secondary gun of `burst` shells 0.5 s apart from two barrels, reloading in
    /// 60 s.
    fn secondary_gun(burst: u32) -> SecondaryGun {
        let def = SecondaryGunDef {
            kind: SecondaryGunKind::SupportWeapon,
            shot_def: shot(ShellKind::HighExplosive, 81.4, 80.0),
            reload_time: 60.0,
            dispersion_angle: 0.0015,
            burst,
            burst_interval: 0.5,
            barrels: vec![Vec3::new(-0.35, 0.6, 1.8), Vec3::new(0.35, 0.6, 1.8)],
            prefab: None,
        };
        SecondaryGun::new(def, 0.0036)
    }

    #[test]
    fn fires_one_shell_then_reloads() {

        let mut secondary_gun = secondary_gun(1);
        assert!(secondary_gun.activate(10.0));
        assert_eq!(secondary_gun.fire_due(10.0), [0]);
        assert!(std::mem::take(&mut secondary_gun.changed));
        assert_eq!(secondary_gun.state(), SecondaryGunState::Cooldown);

        assert!(!secondary_gun.activate(69.0));
        assert!(!std::mem::take(&mut secondary_gun.changed));

        secondary_gun.settle(70.0);
        assert!(std::mem::take(&mut secondary_gun.changed));
        assert_eq!(secondary_gun.state(), SecondaryGunState::Ready);
        assert!(secondary_gun.activate(70.0));

    }

    #[test]
    fn fires_its_burst_from_its_barrels_in_turn() {

        let mut secondary_gun = secondary_gun(2);
        assert!(secondary_gun.activate(10.0));
        assert_eq!(secondary_gun.fire_due(10.0), [0]);
        assert_eq!(secondary_gun.state(), SecondaryGunState::Active);
        assert_eq!(secondary_gun.burst().unwrap().end, 10.5);
        assert!(secondary_gun.fire_due(10.3).is_empty());
        assert!(!secondary_gun.activate(10.4));

        assert_eq!(secondary_gun.fire_due(10.6), [1]);
        assert_eq!(secondary_gun.state(), SecondaryGunState::Cooldown);
        assert_eq!(secondary_gun.reload.unwrap().end, 70.5);

    }

}
