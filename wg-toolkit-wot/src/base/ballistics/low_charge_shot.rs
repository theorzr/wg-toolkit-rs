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

use crate::game::item_defs::LowChargeShotDef;

use super::gun::GunReload;


/// A gun firing early during its reload, see the module's documentation.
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
    /// Whether its stage or its reload changed since its clients were last told, see
    /// [`Self::take_changed`].
    changed: bool,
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

impl GunLowChargeShot {

    /// A gun of this definition firing early, empty.
    pub fn new(def: LowChargeShotDef) -> Self {
        Self {
            def,
            stage: LowChargeShotStage::Empty,
            reload: None,
            full_shot_change: 0.0,
            changed: false,
        }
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
    pub fn low_charge_time(&self, reload_time: f32) -> f32 {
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
    pub fn dispersion_factor(&self) -> f32 {
        if self.low_charged() { self.def.dispersion_factor } else { 1.0 }
    }

    /// Where it is in its gun's reload, as last settled.
    pub fn stage(&self) -> LowChargeShotStage {
        self.stage
    }

    /// How every client shows it, as last settled.
    pub fn visual(&self) -> LowChargeShotVisual {
        match self.stage {
            LowChargeShotStage::LowCharge => LowChargeShotVisual::QuickShot,
            LowChargeShotStage::AlmostFinished |
            LowChargeShotStage::FullCharge => LowChargeShotVisual::FullShot,
            _ => LowChargeShotVisual::None,
        }
    }

    /// The game time its gun last started or stopped showing its full shot at.
    pub fn full_shot_change(&self) -> f64 {
        self.full_shot_change
    }

    /// Its gun's reload going on, as last settled, none once over.
    pub fn reload(&self) -> Option<GunReload> {
        self.reload
    }

    /// Whether its stage or its gun's reload changed since this was last called.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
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
            assert_eq!(low_charge_shot.stage(), stage);
            assert!(low_charge_shot.take_changed());
        }
        assert_eq!(low_charge_shot.full_shot_change(), 28.5);

        low_charge_shot.settle(30.0, reload, true);
        assert_eq!(low_charge_shot.stage(), LowChargeShotStage::FullCharge);
        assert_eq!(low_charge_shot.dispersion_factor(), 1.0);
        assert!(low_charge_shot.take_changed());
        low_charge_shot.settle(31.0, None, true);
        assert!(!low_charge_shot.take_changed());

    }

}
