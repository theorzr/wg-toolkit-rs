//! A dual gun's two barrels as the server runs them, see [`DualGun`]: each fires on its
//! own, in turn, or both at once in a volley that charges while the trigger is held, as
//! the client's `DualGunController` and `DualGunHelper` expect them.
//!
//! ```text
//!   single shot    the active barrel, loaded: it reloads, and the other one becomes
//!                  the active one, which fires once switched to, after the rate time
//!   trigger held   past the charge threshold, both barrels loaded: the volley charges
//!   charged        both barrels fire, wait the reload lock time, then reload
//!   let go         before charged: no volley
//! ```

use crate::game::item_defs::DualGunDef;


/// A dual gun, see the module's documentation.
#[derive(Debug, Clone)]
pub struct DualGun {
    def: DualGunDef,
    /// The barrel that fires next, 0 the left one, 1 the right one.
    active: usize,
    /// Each barrel's reload going on.
    reloads: [Option<DualGunCooldown>; 2],
    /// The switch to the active barrel going on, after a single shot.
    switch: Option<DualGunCooldown>,
    /// The wait after a volley before both barrels reload.
    lock: Option<DualGunCooldown>,
    /// Its volley, while the trigger is held.
    charge: DualGunCharge,
    /// What its barrels' reloads take as long as, see [`Self::set_pace`].
    reload_factor: f32,
    /// How long its reloads, switches and locks take instead of their own, in seconds,
    /// see [`Self::set_pace`].
    forced_reload: Option<f32>,
    /// Whether its barrels changed since last told, see [`Self::take_changed`].
    changed: bool,
}

/// One of a dual gun's waits: its length, in seconds, and the game time it ends at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DualGunCooldown {
    pub base_time: f32,
    pub end: f64,
}

/// Where a dual gun is in charging its volley.
#[derive(Debug, Clone, Copy, PartialEq)]
enum DualGunCharge {
    /// Not charging.
    Idle,
    /// Its trigger held, until the game time it starts charging at.
    Held { charges_at: f64 },
    /// Charging, until the game time both barrels fire at.
    Charging { fires_at: f64 },
}

/// What a dual gun's barrel is doing, as `DUAL_GUN.GUN_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualGunBarrelState {
    /// Waiting to reload after a volley.
    Empty = 0,
    Reloading = 1,
    Ready = 2,
}

/// What a client asks of its dual gun's volley, `DUALGUN_CHARGER_ACTION_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualGunChargerAction {
    /// Its trigger let go.
    Cancel,
    /// Its fire trigger held: charging once past the charge threshold.
    StartWithDelay,
    /// Its volley trigger held: charging now.
    StartImmediately,
}

/// Where a dual gun's volley is, as its client is told, `DUALGUN_CHARGER_STATUS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualGunChargerStatus {
    /// Fired.
    Applied = 0,
    Canceled = 1,
    /// Charging.
    Preparing = 2,
    /// Not both barrels loaded.
    Unavailable = 3,
}

impl DualGunChargerAction {

    /// The action of this `DUALGUN_CHARGER_ACTION_TYPE`, if one.
    pub fn from_wire(action: u8) -> Option<Self> {
        match action {
            0 => Some(Self::Cancel),
            1 => Some(Self::StartWithDelay),
            2 => Some(Self::StartImmediately),
            _ => None,
        }
    }

}

impl DualGunCooldown {

    /// A wait of this many seconds from game time `now`.
    fn new(now: f64, time: f32) -> Self {
        Self {
            base_time: time,
            end: now + f64::from(time),
        }
    }

    /// A wait of this many seconds not going on, as its client is told: ended at 0.
    fn idle(time: f32) -> Self {
        Self { base_time: time, end: 0.0 }
    }

    /// Its seconds left at game time `now`.
    pub fn left(&self, now: f64) -> f32 {
        (self.end - now).max(0.0) as f32
    }

}

impl DualGun {

    /// The dual gun of this definition, both barrels loaded, the left one active.
    pub fn new(def: DualGunDef) -> Self {
        Self {
            def,
            active: 0,
            reloads: [None, None],
            switch: None,
            lock: None,
            charge: DualGunCharge::Idle,
            reload_factor: 1.0,
            forced_reload: None,
            changed: false,
        }
    }

    /// Have its barrels' reloads take this factor of their own, and its reloads,
    /// switches and locks this many seconds instead of their own, if forced, from now on.
    pub fn set_pace(&mut self, reload_factor: f32, forced_reload: Option<f32>) {
        self.reload_factor = reload_factor;
        self.forced_reload = forced_reload;
    }

    // -- Firing --

    /// Fire its active barrel at game time `now`, if loaded, switched to, and no volley
    /// charging: it reloads, and the other one becomes active, see the module's
    /// documentation. The barrel fired, 0 the left one, 1 the right one.
    pub fn fire(&mut self, now: f64) -> Option<u8> {

        self.settle(now);
        let switched = self.switch.is_none_or(|switch| now >= switch.end);
        if self.charge != DualGunCharge::Idle || !switched || self.barrel_state(self.active) != DualGunBarrelState::Ready {
            return None;
        }

        let fired = self.active;
        self.reloads[fired] = Some(DualGunCooldown::new(now, self.reload_time(fired)));
        self.active = 1 - fired;
        self.switch = Some(DualGunCooldown::new(now, self.forced_reload.unwrap_or(self.def.rate_time)));
        self.changed = true;
        Some(fired as u8)

    }

    /// A client asks this of its volley at game time `now`, see the module's
    /// documentation. What its client is told, if anything.
    pub fn charge(&mut self, now: f64, action: DualGunChargerAction) -> Option<DualGunChargerStatus> {

        self.settle(now);
        match action {
            DualGunChargerAction::Cancel => {
                let charging = matches!(self.charge, DualGunCharge::Charging { .. });
                self.charge = DualGunCharge::Idle;
                charging.then_some(DualGunChargerStatus::Canceled)
            }
            DualGunChargerAction::StartWithDelay |
            DualGunChargerAction::StartImmediately if !self.both_ready() => {
                Some(DualGunChargerStatus::Unavailable)
            }
            DualGunChargerAction::StartWithDelay => {
                self.charge = DualGunCharge::Held { charges_at: now + f64::from(self.def.charge_threshold) };
                None
            }
            DualGunChargerAction::StartImmediately => {
                self.charge = DualGunCharge::Charging { fires_at: now + f64::from(self.def.charge_time) };
                Some(DualGunChargerStatus::Preparing)
            }
        }

    }

    /// Whether its trigger, held long enough by game time `now`, starts charging its
    /// volley.
    pub fn starts_charging(&mut self, now: f64) -> bool {
        let DualGunCharge::Held { charges_at } = self.charge else { return false };
        if now < charges_at {
            return false;
        }
        self.charge = DualGunCharge::Charging { fires_at: charges_at + f64::from(self.def.charge_time) };
        true
    }

    /// Whether its volley, charged by game time `now`, fires: both barrels then wait
    /// the reload lock time, and reload after it.
    pub fn take_volley(&mut self, now: f64) -> bool {

        let DualGunCharge::Charging { fires_at } = self.charge else { return false };
        if now < fires_at {
            return false;
        }

        self.charge = DualGunCharge::Idle;
        self.reloads = [None, None];
        self.switch = None;
        self.lock = Some(DualGunCooldown::new(now, self.forced_reload.unwrap_or(self.def.reload_lock_time)));
        self.changed = true;
        true

    }

    // -- Its barrels --

    /// Whether its barrels changed by game time `now` since last asked: a reload or a
    /// lock ending, a barrel fired.
    pub fn take_changed(&mut self, now: f64) -> bool {
        self.settle(now);
        std::mem::take(&mut self.changed)
    }

    /// The barrel that fires next, 0 the left one, 1 the right one.
    pub fn active(&self) -> u8 {
        self.active as u8
    }

    /// What each barrel is doing, the left one first, as last settled.
    pub fn barrel_states(&self) -> [DualGunBarrelState; 2] {
        [self.barrel_state(0), self.barrel_state(1)]
    }

    /// Its waits, by `DUAL_GUN.COOLDOWNS` id: each barrel's reload, the switch between
    /// them, the lock after a volley. Those not going on end at 0, and last as long as
    /// they would.
    pub fn cooldowns(&self) -> [DualGunCooldown; 4] {
        [
            self.reloads[0].unwrap_or(DualGunCooldown::idle(self.reload_time(0))),
            self.reloads[1].unwrap_or(DualGunCooldown::idle(self.reload_time(1))),
            self.switch.unwrap_or(DualGunCooldown::idle(self.def.rate_time)),
            self.lock.unwrap_or(DualGunCooldown::idle(self.def.reload_lock_time)),
        ]
    }

    /// The length of its volley's charge, in seconds.
    pub fn charge_time(&self) -> f32 {
        self.def.charge_time
    }

    /// The game time its volley fires at, while it charges.
    pub fn fires_at(&self) -> Option<f64> {
        match self.charge {
            DualGunCharge::Charging { fires_at } => Some(fires_at),
            DualGunCharge::Idle |
            DualGunCharge::Held { .. } => None,
        }
    }

    /// End the waits over by game time `now`: the barrels start reloading once their
    /// lock ends, and are loaded once their reload does.
    fn settle(&mut self, now: f64) {

        if self.lock.is_some_and(|lock| now >= lock.end) {
            self.lock = None;
            self.reloads = [
                Some(DualGunCooldown::new(now, self.reload_time(0))),
                Some(DualGunCooldown::new(now, self.reload_time(1))),
            ];
            self.changed = true;
        }

        for reload in &mut self.reloads {
            if reload.take_if(|reload| now >= reload.end).is_some() {
                self.changed = true;
            }
        }

        if self.switch.is_some_and(|switch| now >= switch.end) {
            self.switch = None;
            self.changed = true;
        }

    }

    /// What a barrel is doing, as last settled.
    fn barrel_state(&self, barrel: usize) -> DualGunBarrelState {
        if self.lock.is_some() {
            DualGunBarrelState::Empty
        } else if self.reloads[barrel].is_some() {
            DualGunBarrelState::Reloading
        } else {
            DualGunBarrelState::Ready
        }
    }

    /// Whether both barrels are loaded, as last settled.
    fn both_ready(&self) -> bool {
        self.barrel_states() == [DualGunBarrelState::Ready; 2]
    }

    /// The length of a barrel's reload, in seconds, as long as its factor has it, unless
    /// forced.
    fn reload_time(&self, barrel: usize) -> f32 {
        self.forced_reload.unwrap_or(self.def.reload_times[barrel] * self.reload_factor)
    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// The ST-II's dual gun.
    fn st_ii() -> DualGun {
        DualGun::new(DualGunDef {
            reload_times: [11.2, 11.2],
            rate_time: 4.0,
            charge_threshold: 0.5,
            charge_time: 2.5,
            reload_lock_time: 3.0,
        })
    }

    #[test]
    fn fires_its_barrels_in_turn() {

        let mut gun = st_ii();
        assert_eq!(gun.fire(0.0), Some(0));
        assert_eq!(gun.active(), 1);
        assert_eq!(gun.barrel_states(), [DualGunBarrelState::Reloading, DualGunBarrelState::Ready]);

        // The other barrel once switched to, the first one once reloaded.
        assert_eq!(gun.fire(3.9), None);
        assert_eq!(gun.fire(4.0), Some(1));
        assert_eq!(gun.fire(11.1), None);
        assert_eq!(gun.fire(11.2), Some(0));

    }

    #[test]
    fn fires_a_volley_once_charged_then_reloads_after_its_lock() {

        let mut gun = st_ii();
        assert_eq!(gun.charge(0.0, DualGunChargerAction::StartWithDelay), None);
        assert!(!gun.starts_charging(0.4));
        assert!(gun.starts_charging(0.5));
        assert_eq!(gun.fires_at(), Some(3.0));
        assert_eq!(gun.fire(1.0), None);

        assert!(!gun.take_volley(2.9));
        assert!(gun.take_volley(3.0));
        assert_eq!(gun.barrel_states(), [DualGunBarrelState::Empty; 2]);

        assert!(gun.take_changed(6.0));
        assert_eq!(gun.barrel_states(), [DualGunBarrelState::Reloading; 2]);
        assert_eq!(gun.fire(17.1), None);
        assert_eq!(gun.fire(17.2), Some(0));

    }

    #[test]
    fn cancels_its_volley_when_let_go() {

        let mut gun = st_ii();
        assert_eq!(gun.charge(0.0, DualGunChargerAction::StartImmediately), Some(DualGunChargerStatus::Preparing));
        assert_eq!(gun.charge(1.0, DualGunChargerAction::Cancel), Some(DualGunChargerStatus::Canceled));
        assert!(!gun.take_volley(5.0));

        // Let go before charging, it fires a single barrel.
        assert_eq!(gun.charge(5.0, DualGunChargerAction::StartWithDelay), None);
        assert_eq!(gun.charge(5.2, DualGunChargerAction::Cancel), None);
        assert_eq!(gun.fire(5.2), Some(0));
        assert_eq!(gun.charge(5.3, DualGunChargerAction::StartWithDelay), Some(DualGunChargerStatus::Unavailable));

    }

}
