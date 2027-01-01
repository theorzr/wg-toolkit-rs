//! A vehicle's infrared scanner, see [`InfraredScanner`].
//!
//! ```text
//! state      ends at                                              then
//! Disabled   the battle fighting, then its deploy time            Preparing
//!            short of PREPARING_TIME
//! Preparing  PREPARING_TIME                                       Ready
//! Ready      its client switches it on                            Active
//! Active     its stages over, or its client switches it off       Cooldown
//! Cooldown   its reload time short of PREPARING_TIME              Preparing
//! ```
//!
//! While it scans, stage by stage, its sector narrows ahead of its turret, see
//! [`ScanSector`]: within it, its vehicle sees farther and its enemies hide less, see
//! the `spotting` module.

use tracing::{debug, info};
use glam::Vec3;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::res::item_def::{SightPointerDef, SightPointerStageDef};
use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::{Battle, VIEW_RANGE};
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;


/// How long an infrared scanner prepares before it is ready, the end of its deploying
/// and cooling down, in seconds: `SIGHT_POINTER_COMMON_CONSTANTS.ANIMATION_DELAY`, which
/// its clients animate it for.
const PREPARING_TIME: f64 = 3.0;

/// How long an infrared scanner scans at least before its client can switch it off, in
/// seconds: `SIGHT_POINTER_COMMON_CONSTANTS.MIN_ACTIVE_DURATION`.
const MIN_SCAN_TIME: f64 = 1.5;


/// Where a vehicle's infrared scanner is, numbered as the clients know them,
/// `SIGHT_POINTER_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfraredScannerState {
    /// Before the battle starts, deploying as it does, or out of use, the vehicle
    /// destroyed.
    Disabled = 0,
    /// Getting ready, the end of its deploying and cooling down.
    Preparing = 1,
    /// Ready to scan.
    Ready = 2,
    /// Scanning.
    Active = 3,
    /// Cooling down after a scan.
    Cooldown = 4,
}

/// A vehicle's infrared scanner, see [`SightPointerDef`]: deployed as the battle
/// starts, then switched on at will, it scans stage by stage, and cools down.
///
/// It is a component of a vehicle of `mechanics/sightPointer`: its client switches it on
/// and off through it, and its clients show it, its sector and its gauge from it.
#[derive(Debug, Clone)]
pub struct InfraredScanner {
    /// What it is.
    def: SightPointerDef,
    /// Where it is.
    state: InfraredScannerState,
    /// The game time its state started at, 0 before the battle starts.
    since: f64,
    /// The game time its state ends at, if it does.
    until: Option<f64>,
    /// The stage its scan is at, while it scans.
    stage: usize,
    /// Whether some enemy was within its sector as its clients were last told.
    under_scan: bool,
}

/// The sector an infrared scanner scans, its stage's, see the `spotting` module: from
/// its vehicle's turret, ahead of it, on the ground plane.
#[derive(Debug, Clone)]
pub struct ScanSector {
    /// Where it starts, on the ground plane: its turret.
    origin: Vec3,
    /// Which way it goes, on the ground plane: its turret's heading, of length 1.
    forward: Vec3,
    /// Half its angle, side to side, in radians.
    half_angle: f32,
    /// How far it reaches, and its vehicle sees within it, in metres on the ground
    /// plane: its view range times its stage's factor, at most [`VIEW_RANGE`].
    pub range: f32,
    /// What the camouflage the foliage gives enemies within it is multiplied by.
    pub foliage_factor: f32,
    /// What the camouflage of enemies moving within it is multiplied by.
    pub moving_factor: f32,
    /// How long spotting an enemy hidden until then reveals its vehicle, in seconds,
    /// none if it doesn't.
    pub self_reveal_time: Option<f32>,
}

impl Component<Vehicle> for InfraredScanner {

    const NAME: &'static str = "SightPointerComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATUS)
            .property(Self::ABILITY_INFO)
            .on_entity(Self::TRY_ACTIVATE, Self::switch_on)
            .on_entity(Self::TRY_DEACTIVATE, Self::switch_off);
    }

}

impl InfraredScanner {

    /// Where the scanner is: deploying, ready, scanning or cooling down.
    pub const STATUS: Property<Self, SightPointerStatus> = Property::new("status");
    /// Its scan, while it scans.
    pub const ABILITY_INFO: Property<Self, SightPointerAbilityInfo> = Property::new("abilityInfo");
    /// The scanner is to scan, sent while it is ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");
    /// The scanner is to stop scanning, sent while it scans, once it has for
    /// `MIN_ACTIVE_DURATION`.
    pub const TRY_DEACTIVATE: CellMethod<Self, ()> = Method::cell("tryDeactivate");

    /// The client driving its vehicle switches it on.
    fn switch_on(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| self.switch(ctx, step, true));
    }

    /// The client driving its vehicle switches it off.
    fn switch_off(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| self.switch(ctx, step, false));
    }

    /// Switch it on, or off as `on` says, see [`Self::start_scan`] and [`Self::stop_scan`]:
    /// its vehicle's turret turns as it has it, and its clients are told.
    fn switch(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, on: bool) {

        let entity_id = step.vehicle.entity_id();
        if !step.fights() {
            debug!(%entity_id, on, "Refused an infrared scanner: the battle is not on, or the vehicle is destroyed");
            return;
        }

        let switched = if on { self.start_scan(step.now) } else { self.stop_scan(step.now) };
        if !switched {
            debug!(%entity_id, on, state = ?self.state, "Refused an infrared scanner: not in a state to switch");
            return;
        }

        info!(%entity_id, on, status = ?self.status(), "Switched the infrared scanner");
        step.modifiers_changed = true;
        self.show(ctx, step.vehicle, step.view_range);

    }

    /// A scanner of this definition, out of use before the battle starts.
    pub fn new(def: SightPointerDef) -> Self {
        Self {
            def,
            state: InfraredScannerState::Disabled,
            since: 0.0,
            until: None,
            stage: 0,
            under_scan: false,
        }
    }

    /// The client driving its `vehicle`, seeing as far as `view_range`, has it: it is given
    /// it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, view_range: f32) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle, view_range);
    }

    /// Tell the clients where it is and its scan, if a client drives its `vehicle`, seeing
    /// as far as `view_range`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, view_range: f32) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::STATUS, self.status());
            ctx.set(vehicle, Self::ABILITY_INFO, self.ability_info(view_range));
        }
    }

    /// Step it, see [`Self::advance`]: out of use once its vehicle is destroyed, its clients
    /// are told where it is as that changes, its turret turning as it has it.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        let changed = if step.alive {
            self.advance(step.now, step.fighting)
        } else {
            self.disable(step.now)
        };

        if changed {
            debug!(entity_id = %step.vehicle.entity_id(), state = ?self.state, "Changed the infrared scanner's state");
            step.modifiers_changed = true;
            self.show(ctx, step.vehicle, step.view_range);
        }

    }

    /// Some enemy is within its sector, or none as `under_scan` says: the clients of its
    /// `vehicle`, seeing as far as `view_range`, are told once that changes.
    pub fn show_under_scan(
        &mut self,
        ctx: &mut Ctx<Battle>,
        vehicle: EntityRef<Vehicle>,
        view_range: f32,
        under_scan: bool,
    ) {
        if under_scan != self.under_scan {
            self.under_scan = under_scan;
            self.show(ctx, vehicle, view_range);
        }
    }

    /// Its vehicle's turret turns as slowly as its scan's stage has it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        if let Some(stage_def) = self.stage_def() {
            modifiers.aiming_def.turret_rotation_speed *= stage_def.turret_rotation_speed;
        }
    }

    /// The stage its scan is at, while it scans.
    fn stage_def(&self) -> Option<&SightPointerStageDef> {
        (self.state == InfraredScannerState::Active).then(|| &self.def.stage_defs[self.stage])
    }

    /// Bring it to game time `now`, while the battle is `fighting` or not: it deploys as
    /// it starts, prepares, is ready, scans stage by stage, cools down, and prepares
    /// again. Whether it changed state or stage.
    fn advance(&mut self, now: f64, fighting: bool) -> bool {

        if self.state == InfraredScannerState::Disabled && self.until.is_none() {
            if !fighting {
                return false;
            }
            let deploy_time = f64::from(self.def.deploy_time) - PREPARING_TIME;
            self.enter(InfraredScannerState::Disabled, now, Some(deploy_time.max(0.0)));
            return true;
        }

        let Some(until) = self.until.filter(|&until| now >= until) else {
            return self.state == InfraredScannerState::Active && self.next_stage(now);
        };

        // The next state starts as this one ends, however late the step.
        match self.state {
            InfraredScannerState::Disabled |
            InfraredScannerState::Cooldown => {
                self.enter(InfraredScannerState::Preparing, until, Some(PREPARING_TIME));
            }
            InfraredScannerState::Preparing => {
                self.enter(InfraredScannerState::Ready, until, None);
            }
            InfraredScannerState::Active => {
                self.cool_down(until);
            }
            InfraredScannerState::Ready => {
                return false;
            }
        }
        true

    }

    /// Move its scan to the stage it is at at game time `now`, each lasting its
    /// duration from its start. Whether it moved.
    fn next_stage(&mut self, now: f64) -> bool {

        let elapsed = now - self.since;
        let mut end = 0.0;
        let mut stage = self.def.stage_defs.len() - 1;
        for (index, stage_def) in self.def.stage_defs.iter().enumerate() {
            end += f64::from(stage_def.duration);
            if elapsed < end {
                stage = index;
                break;
            }
        }

        let moved = stage != self.stage;
        self.stage = stage;
        moved

    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends.
    fn enter(&mut self, state: InfraredScannerState, now: f64, time: Option<f64>) {
        self.state = state;
        self.since = now;
        self.until = time.map(|time| now + time);
        self.stage = 0;
    }

    /// Start cooling down at game time `now`: its reload time, its last
    /// [`PREPARING_TIME`] preparing.
    fn cool_down(&mut self, now: f64) {
        let cooldown = f64::from(self.def.reload_time) - PREPARING_TIME;
        self.enter(InfraredScannerState::Cooldown, now, Some(cooldown.max(0.0)));
    }

    /// Start scanning at game time `now`, if it is ready: it scans all its stages. Whether
    /// it did.
    fn start_scan(&mut self, now: f64) -> bool {

        if self.state != InfraredScannerState::Ready {
            return false;
        }

        self.enter(InfraredScannerState::Active, now, Some(f64::from(self.def.duration())));
        true

    }

    /// Stop scanning at game time `now`, if it has for [`MIN_SCAN_TIME`]: it cools down.
    /// Whether it did.
    fn stop_scan(&mut self, now: f64) -> bool {

        if self.state != InfraredScannerState::Active || now - self.since < MIN_SCAN_TIME {
            return false;
        }

        self.cool_down(now);
        true

    }

    /// Put it out of use at game time `now`, its vehicle destroyed. Whether it changed
    /// state.
    fn disable(&mut self, now: f64) -> bool {

        if self.state == InfraredScannerState::Disabled && self.until.is_none() {
            return false;
        }

        self.enter(InfraredScannerState::Disabled, now, None);
        true

    }

    /// The sector it scans, while it does, from `origin` towards `heading`, on the
    /// ground plane, its vehicle seeing as far as `view_range`, see [`ScanSector`].
    pub fn sector(&self, origin: Vec3, heading: Vec3, view_range: f32) -> Option<ScanSector> {
        let stage_def = self.stage_def()?;
        Some(ScanSector {
            origin: origin.with_y(0.0),
            forward: heading.with_y(0.0).normalize_or(Vec3::Z),
            half_angle: stage_def.angle / 2.0,
            range: (view_range * stage_def.view_range_factor).min(VIEW_RANGE),
            foliage_factor: stage_def.foliage_factor,
            moving_factor: stage_def.moving_factor,
            self_reveal_time: self.def.self_reveal_time,
        })
    }

    /// Where it is as the clients see it: its state, the next one, and the game times
    /// it started and ends at.
    fn status(&self) -> SightPointerStatus {
        let next_state = match self.state {
            InfraredScannerState::Disabled |
            InfraredScannerState::Cooldown => InfraredScannerState::Preparing,
            InfraredScannerState::Preparing => InfraredScannerState::Ready,
            InfraredScannerState::Ready => InfraredScannerState::Active,
            InfraredScannerState::Active => InfraredScannerState::Cooldown,
        };

        SightPointerStatus {
            state: self.state as u8,
            nextState: next_state as u8,
            baseTime: self.since as f32,
            endTime: self.until.unwrap_or(0.0) as f32,
        }
    }

    /// Its scan as the clients see it, its vehicle seeing as far as `view_range`: its
    /// stage, its sector's angle and reach, and whether some enemy is within it; all
    /// none while it doesn't scan.
    fn ability_info(&self, view_range: f32) -> SightPointerAbilityInfo {
        let Some(stage_def) = self.stage_def() else {
            return SightPointerAbilityInfo {
                vehiclesUnderScan: false,
                angle: 0.0,
                distance: 0.0,
                stage: 0,
            };
        };
        SightPointerAbilityInfo {
            vehiclesUnderScan: self.under_scan,
            angle: stage_def.angle.to_degrees(),
            distance: (view_range * stage_def.view_range_factor).min(VIEW_RANGE),
            stage: self.stage as u8,
        }
    }

}

impl ScanSector {

    /// Whether a point is within it, on the ground plane.
    pub fn covers(&self, point: Vec3) -> bool {
        let offset = point.with_y(0.0) - self.origin;
        let distance = offset.length();
        distance <= self.range && (distance == 0.0 || offset.angle_between(self.forward) <= self.half_angle)
    }

}

script_dict! {
    /// `SIGHT_POINTER_STATUS`: where a vehicle's infrared scanner is.
    #[derive(Debug, Clone)]
    pub struct SightPointerStatus {
        /// A `SIGHT_POINTER_STATE`.
        pub state: u8,
        /// The `SIGHT_POINTER_STATE` after this one.
        pub nextState: u8,
        /// The game time its state started at, 0 for none.
        pub baseTime: f32,
        /// The game time its state ends at, 0 for one that doesn't, those its clients
        /// animate after short of their `ANIMATION_DELAY`.
        pub endTime: f32,
    }
}

script_dict! {
    /// `SIGHT_POINTER_ABILITY_INFO`: a vehicle's infrared scanner's scan.
    #[derive(Debug, Clone)]
    pub struct SightPointerAbilityInfo {
        /// Some enemy is within its sector.
        pub vehiclesUnderScan: bool,
        /// How wide its sector is, side to side, in degrees.
        pub angle: f32,
        /// How far its sector reaches, in metres.
        pub distance: f32,
        /// The stage it is at, from 0.
        pub stage: u8,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A WZ-219's scanner, cut to 3 stages of 1 s.
    fn scanner() -> InfraredScanner {
        let stage_def = SightPointerStageDef {
            duration: 1.0,
            angle: 15.0f32.to_radians(),
            view_range_factor: 1.2,
            foliage_factor: 0.7,
            moving_factor: 0.9,
            turret_rotation_speed: 0.5,
        };
        InfraredScanner::new(SightPointerDef {
            deploy_time: 40.0,
            reload_time: 40.0,
            stage_defs: vec![stage_def.clone(), stage_def.clone(), stage_def],
            self_reveal_time: Some(6.0),
        })
    }

    #[test]
    fn it_deploys_scans_by_stage_and_cools_down() {

        let mut scanner = scanner();
        assert!(!scanner.advance(1.0, false));
        assert!(scanner.advance(10.0, true));
        assert_eq!(scanner.status().endTime, 47.0);
        assert!(!scanner.start_scan(20.0));

        assert!(scanner.advance(47.5, true));
        assert_eq!(scanner.state, InfraredScannerState::Preparing);
        assert_eq!(scanner.status().endTime, 50.0);
        assert!(scanner.advance(50.0, true));
        assert_eq!(scanner.state, InfraredScannerState::Ready);

        assert!(scanner.start_scan(60.0));
        assert!(!scanner.advance(60.5, true));
        assert!(!scanner.stop_scan(61.0));
        assert!(scanner.advance(61.2, true));
        assert_eq!(scanner.ability_info(400.0).stage, 1);
        assert!(scanner.advance(62.0, true));
        assert_eq!(scanner.ability_info(400.0).stage, 2);
        assert!(scanner.advance(63.1, true));
        assert_eq!(scanner.state, InfraredScannerState::Cooldown);
        assert_eq!(scanner.status().endTime, 100.0);

    }

    #[test]
    fn its_sector_narrows_ahead_of_it() {

        let mut scanner = scanner();
        scanner.advance(0.0, true);
        scanner.advance(37.0, true);
        scanner.advance(40.0, true);
        scanner.start_scan(40.0);

        let sector = scanner.sector(Vec3::ZERO, Vec3::Z, 400.0).unwrap();
        assert_eq!(sector.range, VIEW_RANGE);
        assert!(sector.covers(Vec3::new(10.0, 5.0, 200.0)));
        assert!(!sector.covers(Vec3::new(40.0, 0.0, 200.0)));
        assert!(!sector.covers(Vec3::new(0.0, 0.0, -100.0)));
        assert!(!sector.covers(Vec3::new(0.0, 0.0, 450.0)));

    }

}
