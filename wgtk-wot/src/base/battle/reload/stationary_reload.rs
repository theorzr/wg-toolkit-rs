//! Reloading a magazine only with its turret locked, as the server runs it, see
//! [`GunStationaryReload`]: once its magazine is empty, or on demand, its turret turns to
//! fixed angles and locks there, waits, loads its shells one at a time until full, then
//! waits again before its gun fires. On demand again, holding a shell, it stops loading
//! and only waits.
//!
//! ```text
//!   idle         its gun fires, its turret free
//!   fixing gun   its turret turning to its fixed angles
//!   preparing    locked there, waiting its preparing delay
//!   reloading    loading a shell after another, until full
//!   finishing    loaded or stopped, waiting its finishing delay
//! ```

use tracing::info;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::own_vehicle::{GunRotatorFixAngles, OwnVehicle};
use crate::res::item_def::StationaryReloadDef;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::gun::GunReload;
use crate::base::battle::Battle;


/// How far off its stationary reload's fixed angles a gun points, in radians, for its
/// turret to count as fixed there, see [`GunStationaryReload::step`]. Our choice.
const FIX_TOLERANCE: f32 = 0.5f32.to_radians();


/// A magazine reloading only with its turret locked, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/stationaryReload`: every client shows it
/// from it, and its own client fires only while it is idle.
#[derive(Debug, Clone)]
pub struct GunStationaryReload {
    /// Its turret's fixed angles and its delays.
    def: StationaryReloadDef,
    /// Where it is.
    state: StationaryReloadState,
    /// The game time its preparing or finishing delay ends at, while it waits one.
    delay_end: f64,
    /// Its reload while it reloads: how long the shells it loads take in all, and when
    /// the last one is loaded.
    reload: Option<GunReload>,
    /// The shell loading while it reloads.
    loading: Option<GunReload>,
    /// Whether its state changed since its clients were last told.
    changed: bool,
    /// Whether a shell got loaded since its client was last told, see
    /// [`Self::take_shell_loaded`].
    shell_loaded: bool,
}

/// `STATIONARY_RELOAD_STATE`: where a stationary reload is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum StationaryReloadState {
    /// Its gun fires, its turret free.
    Idle = 0,
    /// Its turret turning to its fixed angles.
    FixingGun = 1,
    /// Its turret locked, waiting its preparing delay.
    Preparing = 2,
    /// Loading a shell after another.
    Reloading = 3,
    /// Loaded or stopped, waiting its finishing delay.
    Finishing = 4,
}

impl Component<Vehicle> for GunStationaryReload {

    const NAME: &'static str = "StationaryReloadController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::STATUS);
    }

}

impl GunStationaryReload {

    /// Where it is, see [`StationaryReloadStatus`].
    pub const STATUS: Property<Self, Option<StationaryReloadStatus>> = Property::new("status");

    /// A stationary reload of this definition, idle.
    pub fn new(def: StationaryReloadDef) -> Self {
        Self {
            def,
            state: StationaryReloadState::Idle,
            delay_end: 0.0,
            reload: None,
            loading: None,
            changed: false,
            shell_loaded: false,
        }
    }

    /// The client driving its `vehicle` has it at game time `now`: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::STATUS, Some(self.status(now)));
    }

    /// Tell the clients of its `vehicle` its state at game time `now`, and its own client the
    /// angles its gun is held at, if a client drives it.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::STATUS, Some(self.status(now)));
        }
        if ctx.is_component_shown::<OwnVehicle>(vehicle) {
            let fix_angles = self.fix_angles().map(|(yaw, pitch)| GunRotatorFixAngles {
                turretYaw: yaw,
                gunPitch: pitch,
            });
            ctx.set(vehicle, OwnVehicle::FIX_ANGLES, fix_angles);
        }
    }

    /// Its state at game time `now`, as its clients show it: its reload's times while it
    /// reloads, and when its delay ends while it waits one.
    fn status(&self, now: f64) -> StationaryReloadStatus {

        let (base_time, time_left) = match self.reload {
            Some(reload) => (reload.base_time, (reload.end - now).max(0.0) as f32),
            None => (0.0, 0.0),
        };

        StationaryReloadStatus {
            state: self.state as u8,
            baseTime: base_time,
            timeLeft: time_left,
            gunLockMask: 0,
            sequenceEndTime: self.delay_end().unwrap_or(0.0) as f32,
        }

    }

    /// Step it, settled: its vehicle's turret is held at its fixed angles unless idle, its
    /// reload waiting its preparing delay once it is there, see [`Self::gun_fixed`], and the
    /// clients are told its state once it changed. Whether it did, its magazine's shell loading
    /// too.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) -> bool {

        let driven = &mut *step.driven;
        driven.turret.fix(self.fix_angles());
        if self.is_fixing_gun() && driven.turret.aim_error(&driven.hull) < FIX_TOLERANCE {
            self.gun_fixed(step.now);
        }

        if !std::mem::take(&mut self.changed) {
            return false;
        }

        info!(entity_id = %step.vehicle.entity_id(), state = ?self.state, "Changed the stationary reload's state");
        self.show(ctx, step.vehicle, step.now);
        true

    }

    /// Whether its turret turns to its fixed angles.
    pub fn is_fixing_gun(&self) -> bool {
        self.state == StationaryReloadState::FixingGun
    }

    /// Whether its reload is over, full or stopped: its gun is loaded.
    pub fn ended(&self) -> bool {
        matches!(
            self.state,
            StationaryReloadState::Finishing |
            StationaryReloadState::Idle
        )
    }

    /// Start reloading, if idle: its turret turns to its fixed angles.
    pub fn start(&mut self) {
        if self.state == StationaryReloadState::Idle {
            self.state = StationaryReloadState::FixingGun;
            self.changed = true;
        }
    }

    /// Stop reloading at game time `now`, its magazine holding `held` shells: it only
    /// waits its finishing delay, the shell loading lost. Whether it stopped: not
    /// without a shell held, nor idle or finishing already.
    pub fn stop(&mut self, now: f64, held: u32) -> bool {

        let reloading = matches!(
            self.state,
            StationaryReloadState::FixingGun |
            StationaryReloadState::Preparing |
            StationaryReloadState::Reloading
        );
        if !reloading || held == 0 {
            return false;
        }

        self.finish(now);
        true

    }

    /// Wait its finishing delay from game time `at`, loading nothing.
    fn finish(&mut self, at: f64) {
        self.state = StationaryReloadState::Finishing;
        self.delay_end = at + f64::from(self.def.finishing_delay);
        self.reload = None;
        self.loading = None;
        self.changed = true;
    }

    /// Its turret reached its fixed angles at game time `now`: it waits its preparing
    /// delay, if it was turning to them.
    pub fn gun_fixed(&mut self, now: f64) {
        if self.state == StationaryReloadState::FixingGun {
            self.state = StationaryReloadState::Preparing;
            self.delay_end = now + f64::from(self.def.preparing_delay);
            self.changed = true;
        }
    }

    /// How many shells it loaded by game time `now` into its magazine holding `held` of
    /// the `full` it holds once full, each in `shell_time` seconds: its delays end
    /// meanwhile, its shells loading from its preparing delay's end on, its finishing
    /// delay from its last one's.
    pub fn settle(&mut self, now: f64, held: u32, full: u32, shell_time: f32) -> u32 {

        let mut loaded = 0;
        loop {
            match self.state {
                StationaryReloadState::Preparing if now >= self.delay_end => {
                    let at = self.delay_end;
                    let shells = full.saturating_sub(held);
                    if shells == 0 {
                        self.finish(at);
                    } else {
                        let time = shells as f32 * shell_time;
                        self.state = StationaryReloadState::Reloading;
                        self.reload = Some(GunReload { base_time: time, end: at + f64::from(time) });
                        self.loading = Some(GunReload { base_time: shell_time, end: at + f64::from(shell_time) });
                        self.changed = true;
                    }
                }
                StationaryReloadState::Reloading => {
                    let Some(loading) = self.loading.filter(|loading| loading.over(now)) else { break };
                    loaded += 1;
                    self.shell_loaded = true;
                    if held + loaded >= full {
                        self.finish(loading.end);
                    } else {
                        self.loading = Some(GunReload {
                            base_time: shell_time,
                            end: loading.end + f64::from(shell_time),
                        });
                    }
                }
                StationaryReloadState::Finishing if now >= self.delay_end => {
                    self.state = StationaryReloadState::Idle;
                    self.changed = true;
                }
                _ => break,
            }
        }
        loaded

    }

    /// Whether its gun may fire: idle.
    pub fn fires(&self) -> bool {
        self.state == StationaryReloadState::Idle
    }

    /// The angles its turret is held at, on the hull, yaw then pitch, in radians: its
    /// fixed ones unless idle.
    fn fix_angles(&self) -> Option<(f32, f32)> {
        if self.fires() { None } else { Some((self.def.fix_yaw, self.def.fix_pitch)) }
    }

    /// The game time its preparing or finishing delay ends at, while it waits one.
    fn delay_end(&self) -> Option<f64> {
        match self.state {
            StationaryReloadState::Preparing |
            StationaryReloadState::Finishing => Some(self.delay_end),
            _ => None,
        }
    }

    /// The shell loading while it reloads.
    pub fn loading(&self) -> Option<GunReload> {
        self.loading
    }

    /// Whether a shell got loaded since last asked, which its client is to be told.
    pub fn take_shell_loaded(&mut self) -> bool {
        std::mem::take(&mut self.shell_loaded)
    }

}

script_dict! {
    /// `STATIONARY_RELOAD_STATUS`: a stationary reload as its clients show it.
    #[derive(Debug, Clone)]
    pub struct StationaryReloadStatus {
        /// Its `STATIONARY_RELOAD_STATE`.
        pub state: u8,
        /// How long the shells it loads take in all, in seconds, while it reloads, else
        /// 0.
        pub baseTime: f32,
        /// How long they take still, in seconds, while it reloads, else 0.
        pub timeLeft: f32,
        /// Its `GUN_LOCK_REASONS` flags.
        pub gunLockMask: u8,
        /// The game time its preparing or finishing delay ends at, while it waits one,
        /// else 0.
        pub sequenceEndTime: f32,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The AS XX 40 t's: 4.5 s before it loads, 3 s after, straight ahead.
    fn stationary_reload() -> GunStationaryReload {
        GunStationaryReload::new(StationaryReloadDef {
            preparing_delay: 4.5,
            finishing_delay: 3.0,
            fix_yaw: 0.0,
            fix_pitch: 0.0,
        })
    }

    #[test]
    fn locks_waits_loads_then_waits_again() {

        let mut reload = stationary_reload();
        reload.start();
        assert_eq!(reload.state, StationaryReloadState::FixingGun);
        assert_eq!(reload.fix_angles(), Some((0.0, 0.0)));
        assert_eq!(reload.settle(100.0, 0, 5, 6.6), 0);

        // Fixed at 1 s, loading from 5.5 s, a shell every 6.6 s.
        reload.gun_fixed(1.0);
        assert_eq!(reload.settle(5.0, 0, 5, 6.6), 0);
        assert_eq!(reload.state, StationaryReloadState::Preparing);
        assert_eq!(reload.settle(5.5, 0, 5, 6.6), 0);
        assert_eq!(reload.state, StationaryReloadState::Reloading);
        assert!((reload.reload.unwrap().base_time - 33.0).abs() < 1e-4);
        assert_eq!(reload.settle(12.2, 0, 5, 6.6), 1);
        assert!(reload.take_shell_loaded());
        assert_eq!(reload.settle(38.5, 1, 5, 6.6), 4);

        // Full at 38.5 s, free to fire at 41.5 s.
        assert_eq!(reload.state, StationaryReloadState::Finishing);
        assert!((reload.delay_end().unwrap() - 41.5).abs() < 1e-4);
        assert!(!reload.fires());
        reload.settle(41.5, 5, 5, 6.6);
        assert!(reload.fires());
        assert_eq!(reload.fix_angles(), None);

    }

    #[test]
    fn stops_once_it_holds_a_shell() {

        let mut reload = stationary_reload();
        reload.start();
        assert!(!reload.stop(0.5, 0));

        reload.gun_fixed(0.0);
        reload.settle(4.5, 0, 5, 6.6);
        assert_eq!(reload.settle(12.0, 0, 5, 6.6), 1);
        assert!(reload.stop(12.0, 1));
        assert_eq!(reload.state, StationaryReloadState::Finishing);
        assert_eq!(reload.settle(14.9, 1, 5, 6.6), 0);
        reload.settle(15.0, 1, 5, 6.6);
        assert!(reload.fires());
        assert!(!reload.stop(16.0, 1));

    }

}
