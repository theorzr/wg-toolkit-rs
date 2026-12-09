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

use glam::Vec3;

use crate::game::item_defs::{SightPointerDef, SightPointerStageDef};
use crate::game::schema;

use super::VIEW_RANGE;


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
#[derive(Debug, Clone)]
pub struct InfraredScanner {
    /// What it is.
    pub def: SightPointerDef,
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

impl InfraredScanner {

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

    /// Where it is.
    pub fn state(&self) -> InfraredScannerState {
        self.state
    }

    /// The stage its scan is at, while it scans.
    pub fn stage_def(&self) -> Option<&SightPointerStageDef> {
        (self.state == InfraredScannerState::Active).then(|| &self.def.stage_defs[self.stage])
    }

    /// Step it at game time `now`, while the battle is `fighting` or not: it deploys as
    /// it starts, prepares, is ready, scans stage by stage, cools down, and prepares
    /// again. Whether it changed state or stage.
    pub fn step(&mut self, now: f64, fighting: bool) -> bool {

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
            InfraredScannerState::Preparing => self.enter(InfraredScannerState::Ready, until, None),
            InfraredScannerState::Active => self.cool_down(until),
            InfraredScannerState::Ready => return false,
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

    /// Switch it on at game time `now`, if it is ready: it scans all its stages. Whether
    /// it did.
    pub fn switch_on(&mut self, now: f64) -> bool {

        if self.state != InfraredScannerState::Ready {
            return false;
        }

        self.enter(InfraredScannerState::Active, now, Some(f64::from(self.def.duration())));
        true

    }

    /// Switch it off at game time `now`, if it has scanned for [`MIN_SCAN_TIME`]: it
    /// cools down. Whether it did.
    pub fn switch_off(&mut self, now: f64) -> bool {

        if self.state != InfraredScannerState::Active || now - self.since < MIN_SCAN_TIME {
            return false;
        }

        self.cool_down(now);
        true

    }

    /// Put it out of use at game time `now`, its vehicle destroyed. Whether it changed
    /// state.
    pub fn disable(&mut self, now: f64) -> bool {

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

    /// Note whether some enemy is within its sector. Whether that changed since its
    /// clients were last told.
    pub fn set_under_scan(&mut self, under_scan: bool) -> bool {
        let changed = under_scan != self.under_scan;
        self.under_scan = under_scan;
        changed
    }

    /// Where it is as the clients see it: its state, the next one, and the game times
    /// it started and ends at.
    pub fn status(&self) -> schema::SightPointerStatus {
        let next_state = match self.state {
            InfraredScannerState::Disabled |
            InfraredScannerState::Cooldown => InfraredScannerState::Preparing,
            InfraredScannerState::Preparing => InfraredScannerState::Ready,
            InfraredScannerState::Ready => InfraredScannerState::Active,
            InfraredScannerState::Active => InfraredScannerState::Cooldown,
        };
        schema::SightPointerStatus {
            state: self.state as u8,
            nextState: next_state as u8,
            baseTime: self.since as f32,
            endTime: self.until.unwrap_or(0.0) as f32,
        }
    }

    /// Its scan as the clients see it, its vehicle seeing as far as `view_range`: its
    /// stage, its sector's angle and reach, and whether some enemy is within it; all
    /// none while it doesn't scan.
    pub fn ability_info(&self, view_range: f32) -> schema::SightPointerAbilityInfo {
        let Some(stage_def) = self.stage_def() else {
            return schema::SightPointerAbilityInfo {
                vehiclesUnderScan: false,
                angle: 0.0,
                distance: 0.0,
                stage: 0,
            };
        };
        schema::SightPointerAbilityInfo {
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
        assert!(!scanner.step(1.0, false));
        assert!(scanner.step(10.0, true));
        assert_eq!(scanner.status().endTime, 47.0);
        assert!(!scanner.switch_on(20.0));

        assert!(scanner.step(47.5, true));
        assert_eq!(scanner.state(), InfraredScannerState::Preparing);
        assert_eq!(scanner.status().endTime, 50.0);
        assert!(scanner.step(50.0, true));
        assert_eq!(scanner.state(), InfraredScannerState::Ready);

        assert!(scanner.switch_on(60.0));
        assert!(!scanner.step(60.5, true));
        assert!(!scanner.switch_off(61.0));
        assert!(scanner.step(61.2, true));
        assert_eq!(scanner.ability_info(400.0).stage, 1);
        assert!(scanner.step(62.0, true));
        assert_eq!(scanner.ability_info(400.0).stage, 2);
        assert!(scanner.step(63.1, true));
        assert_eq!(scanner.state(), InfraredScannerState::Cooldown);
        assert_eq!(scanner.status().endTime, 100.0);

    }

    #[test]
    fn its_sector_narrows_ahead_of_it() {

        let mut scanner = scanner();
        scanner.step(0.0, true);
        scanner.step(37.0, true);
        scanner.step(40.0, true);
        scanner.switch_on(40.0);

        let sector = scanner.sector(Vec3::ZERO, Vec3::Z, 400.0).unwrap();
        assert_eq!(sector.range, VIEW_RANGE);
        assert!(sector.covers(Vec3::new(10.0, 5.0, 200.0)));
        assert!(!sector.covers(Vec3::new(40.0, 0.0, 200.0)));
        assert!(!sector.covers(Vec3::new(0.0, 0.0, -100.0)));
        assert!(!sector.covers(Vec3::new(0.0, 0.0, 450.0)));

    }

}
