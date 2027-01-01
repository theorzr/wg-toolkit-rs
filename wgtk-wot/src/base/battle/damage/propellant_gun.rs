//! A gun's charge boosting its shells' damage, as the server runs it, see
//! [`GunPropellant`]: from its battle's start, it charges at its rate up to its limit,
//! its overcharge's once its limit is lifted, and discharges back down to its limit once
//! set again. Each shell fired deals more the higher it is, within its stage's damage
//! factors, spends some of it, and pauses its charging for a moment. Its clients run its
//! charge on from its last state and time at its rates, so it is told only as it
//! changes: its state, or the stage its charge is in.
//!
//! ```text
//!   idle         at its limit, or before its battle starts
//!   charging     up to its limit
//!   pause        a moment after a shot
//!   discharging  down to its limit, set again above it
//! ```

use tracing::{debug, info};

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::res::item_def::{PropellantGunDef, PropellantStageDef};
use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::ballistics::shot::Shot;
use crate::res::item_descr::IntCompactDescr;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::gun::Gun;
use crate::base::battle::Battle;


/// A gun's charge boosting its shells' damage, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/propellantAfterburnerGun`: every client
/// shows it from its status, and its own client lifts or sets its limit through it.
#[derive(Debug, Clone)]
pub struct GunPropellant {
    /// Its rates, limits and stages.
    def: PropellantGunDef,
    /// Where it is.
    state: PropellantGunState,
    /// Its charge at `charge_time`.
    charge: f32,
    /// The game time its charge was `charge`, which it runs on from while charging or
    /// discharging.
    charge_time: f64,
    /// Whether its limit is lifted.
    overcharge: bool,
    /// The game time its limit can be switched again from.
    switch_ready: f64,
    /// The game time its pause after a shot ends at, while paused.
    pause_end: f64,
    /// The game time of its last shot it boosted, 0 before any.
    last_shot_time: f64,
    /// Its charge as that shot was fired.
    last_shot_charge: f32,
    /// The index of the stage its gun aims as, its charge's when last stepped.
    aimed_stage: usize,
    /// Its status as its clients were last told, told again only once it changes.
    told: Option<PropellantGunStatus>,
}

/// `PROPELLANT_GUN_STATE`: where a gun's charge is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PropellantGunState {
    /// At its limit, or before its battle starts.
    Idle = 0,
    /// Charging up to its limit.
    Charging = 1,
    /// A moment after a shot, before it charges again.
    Pause = 2,
    /// Discharging down to its limit, set again above it.
    Discharging = 3,
}

impl Component<Vehicle> for GunPropellant {

    const NAME: &'static str = "PropellantGunController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .on_entity(Self::SWITCH_OVERCHARGE, Self::switch);
    }

}

impl GunPropellant {

    /// Where it is, see [`PropellantGunStatus`].
    pub const STATUS: Property<Self, Option<PropellantGunStatus>> = Property::new("status");
    /// Its limit is to be lifted, or set again, sent unless its switch cools
    /// down.
    pub const SWITCH_OVERCHARGE: CellMethod<Self, ()> = Method::cell("switchOvercharge");

    /// The client driving its vehicle lifts its limit, or sets it again, see
    /// [`Self::switch_overcharge`]: the clients are told as it steps next.
    fn switch(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, _, step| {
            let entity_id = step.vehicle.entity_id();
            if step.fights() && self.switch_overcharge(step.now) {
                info!(%entity_id, overcharge = self.overcharge, "Switched the gun's charge limit");
            } else {
                debug!(%entity_id, "Refused a charge limit switch: cooling down or not fighting");
            }
        });
    }

    /// A charge of this definition, empty and idle, its limit set.
    pub fn new(def: PropellantGunDef) -> Self {
        Self {
            def,
            state: PropellantGunState::Idle,
            charge: 0.0,
            charge_time: 0.0,
            overcharge: false,
            switch_ready: 0.0,
            pause_end: 0.0,
            last_shot_time: 0.0,
            last_shot_charge: 0.0,
            aimed_stage: 0,
            told: None,
        }
    }

    /// Whether it boosts this shell.
    fn boosts(&self, shell_descr: IntCompactDescr) -> bool {
        !self.def.forbidden_shells.contains(&shell_descr)
    }

    /// The client driving its `vehicle` has it at game time `now`: it is given it, on its `gun`.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64, gun: &Gun) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.told = None;
        self.show(ctx, vehicle, now, gun);
    }

    /// Step it, on its `gun`, see [`Self::settle`]: its gun aims as the stage its charge is in
    /// has it, and the clients are told, once they changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &Gun) {

        self.settle(step.now);
        if self.aimed_stage != self.stage() {
            self.aimed_stage = self.stage();
            step.modifiers_changed = true;
        }

        self.show(ctx, step.vehicle, step.now, gun);

    }

    /// Tell the clients of its `vehicle` its status at game time `now`, on its `gun`, once it
    /// changed, if a client drives it.
    fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64, gun: &Gun) {

        let loaded_descr = gun.shells().0.map(|loaded| loaded.compact_descr);
        let status = self.status(now, loaded_descr);
        if !ctx.is_component_shown::<Self>(vehicle) || self.told.as_ref() == Some(&status) {
            return;
        }

        debug!(entity_id = %vehicle.entity_id(), "Gave the gun's charge: {status:?}");
        self.told = Some(status.clone());
        ctx.set(vehicle, Self::STATUS, Some(status));

    }

    /// Its status at game time `now`, its gun loaded with this shell: as of its last change,
    /// which its clients run on from, and whether it boosts none of that shell.
    fn status(&self, now: f64, loaded_descr: Option<IntCompactDescr>) -> PropellantGunStatus {
        PropellantGunStatus {
            state: self.state as u8,
            chargeStageID: self.stage() as u8,
            chargeProgress: self.charge,
            isOverchargeEnabled: self.overcharge,
            isSwitchCooldownActive: now < self.switch_ready,
            updateTimestamp: self.charge_time as f32,
            isForbiddenShell: loaded_descr.is_some_and(|loaded_descr| !self.boosts(loaded_descr)),
            lastShotTimestamp: self.last_shot_time as f32,
            lastShotCharge: self.last_shot_charge,
        }
    }

    /// Start charging at game time `now`, as its battle starts fighting.
    pub fn start(&mut self, now: f64) {
        self.charge_time = now;
        self.state = self.state_to_limit();
    }

    /// Where its charge goes from where it is: up to its limit, down to it, or idle at
    /// it.
    fn state_to_limit(&self) -> PropellantGunState {
        let limit = self.limit();
        if self.charge < limit {
            PropellantGunState::Charging
        } else if self.charge > limit {
            PropellantGunState::Discharging
        } else {
            PropellantGunState::Idle
        }
    }

    /// Its top charge as its limit is: lifted or set.
    fn limit(&self) -> f32 {
        if self.overcharge { self.def.max_overcharge() } else { self.def.max_charge() }
    }

    /// Settle it by game time `now`: its charge run on at its rate up to its next stage
    /// or its limit, idle there, and its pause after a shot over, each in turn.
    fn settle(&mut self, now: f64) {
        loop {
            match self.state {
                PropellantGunState::Idle => return,
                PropellantGunState::Pause => {
                    if now < self.pause_end {
                        return;
                    }
                    self.charge_time = self.pause_end;
                    self.state = self.state_to_limit();
                }
                PropellantGunState::Charging |
                PropellantGunState::Discharging => {
                    let (next_charge, next_time) = self.next_change();
                    if now < next_time {
                        return;
                    }
                    self.charge = next_charge;
                    self.charge_time = next_time;
                    self.state = self.state_to_limit();
                }
            }
        }
    }

    /// The charge, and the game time, its charge next changes stage or reaches its
    /// limit at, charging or discharging.
    fn next_change(&self) -> (f32, f64) {

        let limit = self.limit();
        let (next_charge, rate) = if self.state == PropellantGunState::Charging {
            let next_stage = self.def.stage_defs.iter()
                .map(|stage_def| stage_def.max_charge)
                .find(|&max_charge| max_charge > self.charge)
                .unwrap_or(limit);

            (next_stage.min(limit), self.def.charge_rate)
        } else {
            (limit, self.def.discharge_rate)
        };

        let time = (next_charge - self.charge).abs() / rate.max(f32::EPSILON);
        (next_charge, self.charge_time + f64::from(time))

    }

    /// Lift or set again its limit at game time `now`, unless its switch cools down: it
    /// charges up to its new one, or discharges down to it. Whether it switched.
    fn switch_overcharge(&mut self, now: f64) -> bool {

        self.settle(now);
        if now < self.switch_ready {
            return false;
        }

        self.charge = self.charge_at(now);
        self.charge_time = now;
        self.overcharge = !self.overcharge;
        self.switch_ready = now + f64::from(self.def.switch_cooldown);
        if self.state != PropellantGunState::Pause {
            self.state = self.state_to_limit();
        }
        true

    }

    /// Its charge at game time `now`, settled by then, as its clients run it on.
    fn charge_at(&self, now: f64) -> f32 {
        let elapsed = (now - self.charge_time).max(0.0) as f32;
        match self.state {
            PropellantGunState::Charging => (self.charge + elapsed * self.def.charge_rate).min(self.limit()),
            PropellantGunState::Discharging => (self.charge - elapsed * self.def.discharge_rate).max(self.limit()),
            PropellantGunState::Idle |
            PropellantGunState::Pause => self.charge,
        }
    }

    /// What its shell fired at game time `now`, settled by then, deals is multiplied
    /// by: its stage's damage factor, from its first at the stage's start to its last at
    /// its top charge.
    fn damage_factor(&self, now: f64) -> f32 {

        let charge = self.charge_at(now);
        let stage = self.stage_at(charge);
        let start = stage.checked_sub(1).map_or(0.0, |previous| self.def.stage_defs[previous].max_charge);
        let stage_def = &self.def.stage_defs[stage];

        let share = ((charge - start) / (stage_def.max_charge - start)).clamp(0.0, 1.0);
        let [first, last] = stage_def.damage_factors;
        first + (last - first) * share

    }

    /// The index of the stage this charge is in, as its clients take it: the next one
    /// from a stage's top charge on, while charging past it.
    fn stage_at(&self, charge: f32) -> usize {
        let charging = self.state == PropellantGunState::Charging;
        let last = self.def.stage_defs.len() - 1;
        self.def.stage_defs.iter()
            .position(|stage_def| if charging { charge < stage_def.max_charge } else { charge <= stage_def.max_charge })
            .unwrap_or(last)
    }

    /// Its gun fired this shot at game time `now`: it deals as its charge has it, which is
    /// spent, unless it is one it boosts none of.
    pub fn fired(&mut self, shot: &mut Shot, now: f64) {

        self.settle(now);
        if !self.boosts(shot.def.compact_descr) {
            return;
        }

        let damage_factor = self.damage_factor(now);
        shot.def.damage_near *= damage_factor;
        shot.def.damage_far *= damage_factor;
        self.spend(now);

    }

    /// Spend its charge's share at game time `now`, settled by then, for a shell it boosted, and
    /// pause its charging a moment.
    fn spend(&mut self, now: f64) {
        let charge = self.charge_at(now);
        self.last_shot_time = now;
        self.last_shot_charge = charge;
        self.charge = (charge - self.def.shot_cost).max(0.0);
        self.charge_time = now;
        self.pause_end = now + f64::from(self.def.charge_delay);
        self.state = PropellantGunState::Pause;
    }

    /// Its gun aims and disperses as the stage its charge is in has it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        let stage_def = self.stage_def();
        modifiers.disperse(stage_def.dispersion_factor);
        modifiers.aiming_def.aiming_time *= stage_def.aiming_time_factor;
    }

    /// The index of the stage its charge is in, see [`Self::stage_at`].
    fn stage(&self) -> usize {
        self.stage_at(self.charge)
    }

    /// The stage its charge is in, which its gun aims as.
    fn stage_def(&self) -> &PropellantStageDef {
        &self.def.stage_defs[self.stage()]
    }

}

script_dict! {
    /// `PROPELLANT_GUN_STATUS`: a gun's charge as its clients show it, which they run
    /// on from its time at its rates.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PropellantGunStatus {
        /// Its `PROPELLANT_GUN_STATE`.
        pub state: u8,
        /// The index of the stage its charge is in.
        pub chargeStageID: u8,
        /// Its charge at `updateTimestamp`.
        pub chargeProgress: f32,
        /// Whether its limit is lifted.
        pub isOverchargeEnabled: bool,
        /// Whether its limit can't be switched yet.
        pub isSwitchCooldownActive: bool,
        /// The server time its charge was at `chargeProgress`.
        pub updateTimestamp: f32,
        /// Whether the shell loaded is one it boosts none of.
        pub isForbiddenShell: bool,
        /// The server time of its last shot it boosted, 0 before any.
        pub lastShotTimestamp: f32,
        /// Its charge as that shot was fired.
        pub lastShotCharge: f32,
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::base::battle::ballistics::fixture::shot;
    use crate::res::item_def::ShellKind;

    use super::*;

    /// A Fauteur's: 4 a second up to 70, 100 overcharged, 61 a shot.
    fn fauteur() -> GunPropellant {
        GunPropellant::new(PropellantGunDef {
            charge_rate: 4.0,
            discharge_rate: 10.0,
            shot_cost: 61.0,
            forbidden_shells: Vec::new(),
            charge_delay: 0.1,
            switch_cooldown: 2.0,
            stage_defs: vec![
                stage(70.0, false, [1.0, 1.25]),
                stage(100.0, true, [1.45, 1.575]),
            ],
        })
    }

    fn stage(max_charge: f32, overcharge: bool, damage_factors: [f32; 2]) -> PropellantStageDef {
        PropellantStageDef {
            max_charge,
            overcharge,
            damage_factors,
            dispersion_factor: 1.0,
            aiming_time_factor: 1.0,
        }
    }

    #[test]
    fn charges_up_to_its_limit_then_spends_it() {

        let mut propellant = fauteur();
        propellant.start(0.0);

        // Full at 17.5 s, idle there.
        propellant.settle(20.0);
        assert_eq!(propellant.state, PropellantGunState::Idle);
        assert_eq!((propellant.charge, propellant.charge_time), (70.0, 17.5));
        assert!((propellant.damage_factor(20.0) - 1.25).abs() < 1e-6);

        // A shot, boosted, spends 61, then it charges again after its pause.
        let mut shot = Shot::new(1, shot(ShellKind::ArmorPiercing, 120.0, 300.0), Vec3::ZERO, Vec3::X);
        let damage = shot.def.damage_near;
        propellant.fired(&mut shot, 20.0);
        assert!((shot.def.damage_near - damage * 1.25).abs() < 1e-3);
        assert_eq!(propellant.charge, 9.0);
        propellant.settle(20.2);
        assert_eq!(propellant.state, PropellantGunState::Charging);
        assert!((propellant.charge_at(22.6) - 19.0).abs() < 1e-3);

    }

    #[test]
    fn overcharges_into_its_next_stage_then_discharges() {

        let mut propellant = fauteur();
        propellant.start(0.0);
        propellant.settle(20.0);

        // Lifted at 20 s: its next stage from 70, full at 100 at 27.5 s.
        assert!(propellant.switch_overcharge(20.0));
        assert!(!propellant.switch_overcharge(21.0));
        assert_eq!(propellant.stage(), 1);
        propellant.settle(30.0);
        assert_eq!((propellant.charge, propellant.state), (100.0, PropellantGunState::Idle));
        assert!((propellant.damage_factor(30.0) - 1.575).abs() < 1e-6);

        // Set again: down to 70 at 10 a second, back in its first stage.
        assert!(propellant.switch_overcharge(30.0));
        assert_eq!(propellant.state, PropellantGunState::Discharging);
        propellant.settle(33.0);
        assert_eq!((propellant.charge, propellant.stage()), (70.0, 0));

    }

}
