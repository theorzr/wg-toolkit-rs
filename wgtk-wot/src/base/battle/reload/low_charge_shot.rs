//! A gun firing early during its reload, as the server runs it, see
//! [`GunLowChargeShot`]: past a share of its reload, a low-charge shot, until its last
//! seconds, then a full one once loaded. Each shot starts its whole reload again.
//!
//! ```text
//!   initial reload   its reload's first share: it fires nothing
//!   low charge       a low-charge shot on demand, its siege mode's shells, more dispersed
//!   almost finished  its reload's last seconds: it fires nothing
//!   full charge      loaded: a full shot
//!   empty            no shell left, or none loading yet
//! ```

use tracing::debug;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::modifier::VehicleModifiers;
use crate::res::item_def::LowChargeShotDef;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::gun::GunReload;
use crate::base::battle::Battle;


/// A gun firing early during its reload, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/lowChargeShot`: its own client fires it from it,
/// and takes its gun's reload time from it. The vehicle has [`LowChargeShotPublicController`] too.
#[derive(Debug, Clone)]
pub struct GunLowChargeShot {
    /// When it fires early, and how dispersed.
    def: LowChargeShotDef,
    /// Where it is in its gun's reload.
    stage: LowChargeShotStage,
    /// Its gun's reload going on, none once over.
    reload: Option<GunReload>,
    /// The game time its gun last started or stopped showing its full shot at, see
    /// [`LowChargeShotVisual::FullShot`].
    full_shot_change: f64,
    /// Whether its stage or its reload changed since its clients were last told.
    changed: bool,
    /// Whether its gun aims as for a low-charge shot, as when last stepped.
    aimed_low_charged: bool,
}

/// `LowChargeShotReloadingState`: where a gun firing early is in its reload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LowChargeShotStage {
    /// Its reload's first share, firing nothing: `INITIAL_RELOAD`.
    InitialReload = 1,
    /// Firing a low-charge shot on demand: `LOW_CHARGE`.
    LowCharge = 2,
    /// Its reload's last seconds, firing nothing: `ALMOST_FINISHED`.
    AlmostFinished = 3,
    /// Loaded, firing a full shot: `FULL_CHARGE`.
    FullCharge = 4,
    /// No shell left, or none loading yet: `EMPTY`.
    Empty = 6,
}

/// `LowChargeShotVisualState`: how every client shows a gun firing early, its gun's
/// `lowChargeShot` variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum LowChargeShotVisual {
    /// Neither, reloading: `NONE`.
    None = 0,
    /// Its low-charge shot ready: `QUICK_SHOT`.
    QuickShot = 1,
    /// Its full shot coming, then loaded: `FULL_SHOT`.
    FullShot = 2,
}

impl Component<Vehicle> for GunLowChargeShot {

    const NAME: &'static str = "LowChargeShotController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::STATE_STATUS);
    }

}

impl GunLowChargeShot {

    /// Where it is in its reload, see [`LowChargeShotState`].
    pub const STATE_STATUS: Property<Self, Option<LowChargeShotState>> = Property::new("stateStatus");

    /// A gun of this definition firing early, empty.
    pub fn new(def: LowChargeShotDef) -> Self {
        Self {
            def,
            stage: LowChargeShotStage::Empty,
            reload: None,
            full_shot_change: 0.0,
            changed: false,
            aimed_low_charged: false,
        }
    }

    /// The client driving its `vehicle` has it at game time `now`, its gun's whole reload taking
    /// `reload_time` seconds: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, reload_time: f32, now: f64) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.show_component::<LowChargeShotPublicController>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle, reload_time, now);
    }

    /// Tell the clients of its `vehicle` it as it is at game time `now`, its gun's whole reload
    /// taking `reload_time` seconds, if a client drives it: where it is in its reload, and how
    /// its gun shows it.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, reload_time: f32, now: f64) {

        if !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        let state = self.low_charge_state(reload_time, now);
        debug!(entity_id = %vehicle.entity_id(), "Gave the low-charge shot: {state:?}");
        ctx.set(vehicle, Self::STATE_STATUS, Some(state));
        ctx.set(vehicle, LowChargeShotPublicController::STATE_STATUS, Some(LowChargeShotPublicState {
            visualState: self.visual() as u8,
            fullShotChangeTime: self.full_shot_change as f32,
        }));

    }

    /// Where it is at game time `now`, as its own client shows it, its gun's whole reload taking
    /// `reload_time` seconds once loaded.
    fn low_charge_state(&self, reload_time: f32, now: f64) -> LowChargeShotState {
        let base_time = self.reload.map_or(reload_time, |reload| reload.base_time);
        LowChargeShotState {
            reloadingState: self.stage as u8,
            baseTime: base_time,
            timeLeft: self.reload.map_or(0.0, |reload| (reload.end - now).max(0.0) as f32),
            endTime: self.reload.map_or(0.0, |reload| reload.end as f32),
            lowChargeTime: self.low_charge_time(base_time),
        }
    }

    /// Step it, settled, its gun's whole reload taking `reload_time` seconds: its gun aims as
    /// its next shot has it, and the clients are told, once it changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, reload_time: f32) {

        if !std::mem::take(&mut self.changed) {
            return;
        }

        if self.aimed_low_charged != self.low_charged() {
            self.aimed_low_charged = self.low_charged();
            step.modifiers_changed = true;
        }
        self.show(ctx, step.vehicle, reload_time, step.now);

    }

    /// Bring it to game time `now`, its gun reloading so, or else `loaded` or not.
    pub fn settle(&mut self, now: f64, reload: Option<GunReload>, loaded: bool) {

        let reload = reload.filter(|reload| !reload.over(now));
        let stage = match reload {
            Some(reload) => self.reload_stage(now, reload),
            None if loaded => LowChargeShotStage::FullCharge,
            None => LowChargeShotStage::Empty,
        };

        let full_shot = self.visual() == LowChargeShotVisual::FullShot;
        if stage != self.stage || reload != self.reload {
            self.stage = stage;
            self.reload = reload;
            self.changed = true;
        }
        if full_shot != (self.visual() == LowChargeShotVisual::FullShot) {
            self.full_shot_change = now;
        }

    }

    /// Where it is at game time `now` in this reload of its gun, going on.
    fn reload_stage(&self, now: f64, reload: GunReload) -> LowChargeShotStage {

        let started = reload.end - f64::from(reload.base_time);
        if now - started < f64::from(self.low_charge_time(reload.base_time)) {
            LowChargeShotStage::InitialReload
        } else if reload.end - now > f64::from(self.def.almost_finished_time) {
            LowChargeShotStage::LowCharge
        } else {
            LowChargeShotStage::AlmostFinished
        }

    }

    /// How long into a reload of this length it fires early from, in seconds.
    fn low_charge_time(&self, reload_time: f32) -> f32 {
        reload_time * self.def.reload_time_factor
    }

    /// Whether it fires a low-charge shot now, as last settled.
    pub fn fires_early(&self) -> bool {
        self.stage == LowChargeShotStage::LowCharge
    }

    /// Whether its next shot is a low-charge one, as last settled: from the start of its
    /// reload until its last seconds.
    pub fn low_charged(&self) -> bool {
        matches!(self.stage, LowChargeShotStage::InitialReload | LowChargeShotStage::LowCharge)
    }

    /// What its gun's dispersion is multiplied by, as last settled: its low-charge
    /// shot's factor while its next shot is one.
    fn dispersion_factor(&self) -> f32 {
        if self.low_charged() { self.def.dispersion_factor } else { 1.0 }
    }

    /// Its gun disperses as its next shot has it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        modifiers.disperse(self.dispersion_factor());
    }

    /// How every client shows it, as last settled.
    fn visual(&self) -> LowChargeShotVisual {
        match self.stage {
            LowChargeShotStage::LowCharge => LowChargeShotVisual::QuickShot,
            LowChargeShotStage::AlmostFinished |
            LowChargeShotStage::FullCharge => LowChargeShotVisual::FullShot,
            _ => LowChargeShotVisual::None,
        }
    }

}

script_dict! {
    /// `LOW_CHARGE_SHOT_STATE`: where a gun firing early is in its reload, its progress
    /// run on by its client from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LowChargeShotState {
        /// Its `LowChargeShotReloadingState`.
        pub reloadingState: u8,
        /// The length of its reload, in seconds.
        pub baseTime: f32,
        /// How long is left of its reload, in seconds, 0 once loaded.
        pub timeLeft: f32,
        /// The server time its reload ends at, 0 once loaded.
        pub endTime: f32,
        /// How long into its reload it fires early from, in seconds.
        pub lowChargeTime: f32,
    }
}

/// How every client shows the gun of a vehicle firing early during its reload, its
/// `lowChargeShot` variables.
#[derive(Debug)]
pub enum LowChargeShotPublicController {}

impl Component<Vehicle> for LowChargeShotPublicController {

    const NAME: &'static str = "LowChargeShotPublicController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::STATE_STATUS);
    }

}

impl LowChargeShotPublicController {
    /// What it shows, see [`LowChargeShotPublicState`].
    pub const STATE_STATUS: Property<Self, Option<LowChargeShotPublicState>> = Property::new("stateStatus");
}

script_dict! {
    /// `LOW_CHARGE_SHOT_PUBLIC_STATE`: whether a gun firing early shows its low-charge
    /// shot ready or its full shot.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LowChargeShotPublicState {
        /// Its `LowChargeShotVisualState`.
        pub visualState: u8,
        /// The server time it last started or stopped showing its full shot at.
        pub fullShotChangeTime: f32,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A gun firing early from half its reload, not in its last 2 s.
    fn low_charge_shot() -> GunLowChargeShot {
        GunLowChargeShot::new(LowChargeShotDef {
            reload_time_factor: 0.5,
            almost_finished_time: 2.0,
            dispersion_factor: 1.3,
        })
    }

    #[test]
    fn goes_through_its_reload_stages() {

        let mut low_charge_shot = low_charge_shot();
        let reload = Some(GunReload { base_time: 20.0, end: 30.0 });

        let stages = [
            (9.0, LowChargeShotStage::InitialReload),
            (20.0, LowChargeShotStage::LowCharge),
            (28.5, LowChargeShotStage::AlmostFinished),
        ];
        for (now, stage) in stages {
            low_charge_shot.settle(now, reload, false);
            assert_eq!(low_charge_shot.stage, stage);
            assert!(std::mem::take(&mut low_charge_shot.changed));
        }
        assert_eq!(low_charge_shot.full_shot_change, 28.5);

        low_charge_shot.settle(30.0, reload, true);
        assert_eq!(low_charge_shot.stage, LowChargeShotStage::FullCharge);
        assert_eq!(low_charge_shot.dispersion_factor(), 1.0);
        assert!(std::mem::take(&mut low_charge_shot.changed));
        low_charge_shot.settle(31.0, None, true);
        assert!(!std::mem::take(&mut low_charge_shot.changed));

    }

}
