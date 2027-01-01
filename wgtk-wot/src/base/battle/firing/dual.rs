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
//!
//! One barrel reloads at a time: a barrel fired while the other one reloads waits empty
//! for it, then reloads, the active one first after a volley.

use tracing::info;

use wgtk::app::entity::EntityRef;
use wgtk::app::base::Ctx;
use wgtk::script_dict;

use crate::base::battle::own_vehicle::OwnVehicle;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::DualGunDef;
use crate::base::battle::Battle;


/// A dual gun, see the module's documentation. It has no component of its own: the client
/// driving its vehicle knows its barrels and its volley's charge from [`OwnVehicle`].
#[derive(Debug, Clone)]
pub struct DualGun {
    /// Its barrels' reloads, the switch between them, and its volley's charge.
    def: DualGunDef,
    /// The barrel that fires next.
    active: DualGunBarrel,
    /// What each barrel is doing, as last settled.
    states: [DualGunBarrelState; 2],
    /// The reload going on, of one barrel at a time.
    reload: Option<(DualGunBarrel, DualGunCooldown)>,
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
    /// Whether its barrels changed since last told.
    changed: bool,
}

/// One of a dual gun's waits, see [`DualGun::cooldowns`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DualGunCooldown {
    /// Its length, in seconds.
    pub base_time: f32,
    /// The game time it ends at, 0 when not going on.
    pub end: f64,
}

/// One of a dual gun's two barrels, numbered as the clients know them, its `gun_index`
/// in `showTracer`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DualGunBarrel {
    /// The left one, which fires first.
    Left = 0,
    /// The right one.
    Right = 1,
}

impl DualGunBarrel {

    /// The other barrel.
    pub fn opposite(self) -> Self {
        match self {
            DualGunBarrel::Left => DualGunBarrel::Right,
            DualGunBarrel::Right => DualGunBarrel::Left,
        }
    }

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
    /// Waiting to reload: for the other barrel's reload, or the lock after a volley.
    Empty = 0,
    /// Reloading, one barrel at a time.
    Reloading = 1,
    /// Loaded.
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
    /// Let go while charging.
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

    /// The dual gun of this definition, both barrels empty, loading nothing until its
    /// battle starts fighting, see [`Self::start_loading`], the left one active.
    pub fn new(def: DualGunDef) -> Self {
        Self {
            def,
            active: DualGunBarrel::Left,
            states: [DualGunBarrelState::Empty; 2],
            reload: None,
            switch: None,
            lock: None,
            charge: DualGunCharge::Idle,
            reload_factor: 1.0,
            forced_reload: None,
            changed: false,
        }
    }

    /// Step it at game time `now`: the client driving its `vehicle` is told its volley starts
    /// charging, its trigger held long enough, and its barrels once they change.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        if self.starts_charging(now) {
            self.show_volley(ctx, vehicle, DualGunChargerStatus::Preparing, now);
        }

        self.settle(now);
        if std::mem::take(&mut self.changed) {
            self.show(ctx, vehicle, now);
        }

    }

    /// Tell the client driving its `vehicle`, if one does, its barrels at game time `now`.
    pub fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) {

        if !ctx.is_component_shown::<OwnVehicle>(vehicle) {
            return;
        }

        info!(entity_id = %vehicle.entity_id(), active = ?self.active, states = ?self.states, "Gave the dual gun's barrels");
        ctx.set(vehicle, OwnVehicle::DUAL_GUN_STATE, Some(self.barrels_state(now)));

    }

    /// Its barrels at game time `now`, as its client shows them.
    fn barrels_state(&self, now: f64) -> DualGunState {
        DualGunState {
            activeGun: self.active as u8,
            gunStates: self.states.map(|state| state as u8).to_vec(),
            cooldowns: self.cooldowns().iter()
                .enumerate()
                .map(|(id, cooldown)| CooldownInfo {
                    id: id as u8,
                    endTime: cooldown.end as f32,
                    baseTime: cooldown.base_time,
                    leftTime: cooldown.left(now),
                })
                .collect(),
        }
    }

    /// Tell the client driving its `vehicle`, if one does, where its volley is at game time
    /// `now`: charging, with how long is left of it, fired, cancelled or not possible.
    pub fn show_volley(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, status: DualGunChargerStatus, now: f64) {

        if !ctx.is_component_shown::<OwnVehicle>(vehicle) {
            return;
        }

        // Only a charge lasts: a cancel's time would hold the client's next shot as long.
        let times = match (status, self.fires_at()) {
            (DualGunChargerStatus::Preparing, Some(fires_at)) => DualGunStatusTimes {
                baseTime: self.def.charge_time,
                timeLeft: (fires_at - now).max(0.0) as f32,
                endTime: fires_at as f32,
            },
            _ => DualGunStatusTimes { baseTime: 0.0, timeLeft: 0.0, endTime: 0.0 },
        };

        info!(entity_id = %vehicle.entity_id(), ?status, "Gave the volley's charge: {times:?}");
        ctx.set(vehicle, OwnVehicle::DUAL_GUN_STATUS, Some(DualGunStatus { status: status as u8, times }));

    }

    /// Start loading its empty barrels at game time `now`, as its battle starts fighting:
    /// the active one, then the other one.
    pub fn start_loading(&mut self, now: f64) {
        self.reload_next(now);
        self.changed = true;
    }

    /// Load both its barrels at once: as its battle starts fighting with its guns loaded.
    pub fn fill(&mut self) {
        self.states = [DualGunBarrelState::Ready; 2];
        self.reload = None;
        self.changed = true;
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
    /// documentation. The barrel fired.
    pub fn fire(&mut self, now: f64) -> Option<DualGunBarrel> {

        self.settle(now);
        let switched = self.switch.is_none_or(|switch| now >= switch.end);
        if self.charge != DualGunCharge::Idle || !switched || self.states[self.active as usize] != DualGunBarrelState::Ready {
            return None;
        }

        let fired = self.active;
        self.states[fired as usize] = DualGunBarrelState::Empty;
        if self.reload.is_none() {
            self.reload_next(now);
        }

        self.active = fired.opposite();
        self.switch = Some(DualGunCooldown::new(now, self.forced_reload.unwrap_or(self.def.rate_time)));
        self.changed = true;
        Some(fired)

    }

    /// A client asks this of its volley at game time `now`, see the module's
    /// documentation. What its client is told, if anything. The client asks again every
    /// frame while its trigger is held: a volley already held or charging goes on as it
    /// is.
    pub fn charge(&mut self, now: f64, action: DualGunChargerAction) -> Option<DualGunChargerStatus> {

        self.settle(now);
        if action != DualGunChargerAction::Cancel && self.charge != DualGunCharge::Idle {
            return None;
        }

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
    fn starts_charging(&mut self, now: f64) -> bool {
        let DualGunCharge::Held { charges_at } = self.charge else { return false };
        if now < charges_at {
            return false;
        }
        self.charge = DualGunCharge::Charging { fires_at: charges_at + f64::from(self.def.charge_time) };
        true
    }

    /// Whether its volley, charged by game time `now`, fires: both barrels then wait
    /// the reload lock time, and reload in turn after it.
    pub fn take_volley(&mut self, now: f64) -> bool {

        let DualGunCharge::Charging { fires_at } = self.charge else { return false };
        if now < fires_at {
            return false;
        }

        self.charge = DualGunCharge::Idle;
        self.states = [DualGunBarrelState::Empty; 2];
        self.reload = None;
        self.switch = None;
        self.lock = Some(DualGunCooldown::new(now, self.forced_reload.unwrap_or(self.def.reload_lock_time)));
        self.changed = true;
        true

    }

    // -- Its barrels --

    /// Its waits, by `DUAL_GUN.COOLDOWNS` id: each barrel's reload, the switch between
    /// them, the lock after a volley. Those not going on end at 0, and last as long as
    /// they would.
    fn cooldowns(&self) -> [DualGunCooldown; 4] {
        [
            self.barrel_reload(DualGunBarrel::Left),
            self.barrel_reload(DualGunBarrel::Right),
            self.switch.unwrap_or(DualGunCooldown::idle(self.def.rate_time)),
            self.lock.unwrap_or(DualGunCooldown::idle(self.def.reload_lock_time)),
        ]
    }

    /// The game time its volley fires at, while it charges.
    fn fires_at(&self) -> Option<f64> {
        match self.charge {
            DualGunCharge::Charging { fires_at } => Some(fires_at),
            DualGunCharge::Idle |
            DualGunCharge::Held { .. } => None,
        }
    }

    /// A barrel's reload, going on or not.
    fn barrel_reload(&self, barrel: DualGunBarrel) -> DualGunCooldown {
        match self.reload {
            Some((reloading, reload)) if reloading == barrel => reload,
            _ => DualGunCooldown::idle(self.reload_time(barrel)),
        }
    }

    /// End the waits over by game time `now`: the barrels start reloading once their
    /// lock ends, are loaded once their reload does, each then followed by the other
    /// one, empty, from the time it ended.
    fn settle(&mut self, now: f64) {

        if let Some(lock) = self.lock.filter(|lock| now >= lock.end) {
            self.lock = None;
            self.reload_next(lock.end);
            self.changed = true;
        }

        while let Some((barrel, reload)) = self.reload.filter(|(_, reload)| now >= reload.end) {
            self.states[barrel as usize] = DualGunBarrelState::Ready;
            self.reload = None;
            self.reload_next(reload.end);
            self.changed = true;
        }

        if self.switch.is_some_and(|switch| now >= switch.end) {
            self.switch = None;
            self.changed = true;
        }

    }

    /// Start reloading an empty barrel at game time `at`, if one is: the active one
    /// first.
    fn reload_next(&mut self, at: f64) {

        let Some(barrel) = [self.active, self.active.opposite()].into_iter()
            .find(|&barrel| self.states[barrel as usize] == DualGunBarrelState::Empty) else { return };

        self.states[barrel as usize] = DualGunBarrelState::Reloading;
        self.reload = Some((barrel, DualGunCooldown::new(at, self.reload_time(barrel))));

    }

    /// Whether both barrels are loaded, as last settled.
    fn both_ready(&self) -> bool {
        self.states == [DualGunBarrelState::Ready; 2]
    }

    /// The length of a barrel's reload, in seconds, as long as its factor has it, unless
    /// forced.
    fn reload_time(&self, barrel: DualGunBarrel) -> f32 {
        self.forced_reload.unwrap_or(self.def.reload_times[barrel as usize] * self.reload_factor)
    }

}

script_dict! {
    /// `DUAL_GUN_STATUS`: where its own vehicle's dual gun is in charging its volley, a
    /// `DUALGUN_CHARGER_STATUS`, and how long it takes.
    #[derive(Debug, Clone)]
    pub struct DualGunStatus {
        /// Its `DUALGUN_CHARGER_STATUS`.
        pub status: u8,
        /// How long it takes.
        pub times: DualGunStatusTimes,
    }
}

script_dict! {
    /// `DUAL_GUN_STATUS_TIMES`: how long a dual gun's volley charges, in seconds, how
    /// long is left of it, and the time it ends at.
    #[derive(Debug, Clone)]
    pub struct DualGunStatusTimes {
        /// How long it charges in all, in seconds.
        pub baseTime: f32,
        /// How long is left of its charge, in seconds.
        pub timeLeft: f32,
        /// The game time it is charged at.
        pub endTime: f32,
    }
}

script_dict! {
    /// `DUAL_GUN_STATE`: its own vehicle's dual gun's barrels, the one that fires next, a
    /// `DUAL_GUN.ACTIVE_GUN`, each one's `DUAL_GUN.GUN_STATE`, and its cooldowns, by
    /// `DUAL_GUN.COOLDOWNS` id: each barrel's reload, the switch between them, and the
    /// wait after a volley.
    #[derive(Debug, Clone)]
    pub struct DualGunState {
        /// The barrel that fires next, a `DUAL_GUN.ACTIVE_GUN`.
        pub activeGun: u8,
        /// Each barrel's `DUAL_GUN.GUN_STATE`.
        pub gunStates: Vec<u8>,
        /// Its cooldowns.
        pub cooldowns: Vec<CooldownInfo>,
    }
}

script_dict! {
    /// `COOLDOWN_INFO`: one of a dual gun's cooldowns, by `DUAL_GUN.COOLDOWNS` id, the
    /// time it ends at, how long it lasts and how long is left of it, in seconds.
    #[derive(Debug, Clone)]
    pub struct CooldownInfo {
        /// Its `DUAL_GUN.COOLDOWNS` id.
        pub id: u8,
        /// The game time it ends at.
        pub endTime: f32,
        /// How long it lasts in all, in seconds.
        pub baseTime: f32,
        /// How long is left of it, in seconds.
        pub leftTime: f32,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The ST-II's dual gun, both barrels loaded.
    fn st_ii() -> DualGun {
        let mut gun = st_ii_empty();
        gun.fill();
        gun
    }

    /// The ST-II's dual gun, as made: both barrels empty, loading nothing.
    fn st_ii_empty() -> DualGun {
        DualGun::new(DualGunDef {
            reload_times: [11.2, 11.2],
            rate_time: 4.0,
            charge_threshold: 0.5,
            charge_time: 2.5,
            reload_lock_time: 3.0,
        })
    }

    #[test]
    fn starts_loading_its_barrels_in_turn() {

        // Empty, loading nothing until it starts.
        let mut gun = st_ii_empty();
        assert_eq!(gun.fire(100.0), None);
        assert_eq!(gun.states, [DualGunBarrelState::Empty; 2]);

        // The active barrel, then the other one.
        gun.start_loading(100.0);
        assert_eq!(gun.states, [DualGunBarrelState::Reloading, DualGunBarrelState::Empty]);
        assert_eq!(gun.fire(111.1), None);
        let status = gun.charge(111.2, DualGunChargerAction::StartImmediately);
        assert_eq!(status, Some(DualGunChargerStatus::Unavailable));
        assert_eq!(gun.states, [DualGunBarrelState::Ready, DualGunBarrelState::Reloading]);
        gun.settle(122.4);
        assert!(std::mem::take(&mut gun.changed));
        assert_eq!(gun.states, [DualGunBarrelState::Ready; 2]);

    }

    #[test]
    fn fires_its_barrels_in_turn() {

        let mut gun = st_ii();
        assert_eq!(gun.fire(0.0), Some(DualGunBarrel::Left));
        assert_eq!(gun.active, DualGunBarrel::Right);
        assert_eq!(gun.states, [DualGunBarrelState::Reloading, DualGunBarrelState::Ready]);

        // The other barrel once switched to, which waits for the first one's reload.
        assert_eq!(gun.fire(3.9), None);
        assert_eq!(gun.fire(4.0), Some(DualGunBarrel::Right));
        assert_eq!(gun.states, [DualGunBarrelState::Reloading, DualGunBarrelState::Empty]);

        // The first one once reloaded, the other one reloading from then on.
        assert_eq!(gun.fire(11.1), None);
        assert_eq!(gun.fire(11.2), Some(DualGunBarrel::Left));
        assert_eq!(gun.states, [DualGunBarrelState::Empty, DualGunBarrelState::Reloading]);
        assert!((gun.cooldowns()[1].end - 22.4).abs() < 1e-3);

    }

    #[test]
    fn fires_a_volley_once_charged_then_reloads_in_turn_after_its_lock() {

        // Asked again every frame while held, as the client does.
        let mut gun = st_ii();
        assert_eq!(gun.charge(0.0, DualGunChargerAction::StartWithDelay), None);
        assert_eq!(gun.charge(0.3, DualGunChargerAction::StartWithDelay), None);
        assert!(!gun.starts_charging(0.4));
        assert!(gun.starts_charging(0.5));
        assert_eq!(gun.fires_at(), Some(3.0));
        assert_eq!(gun.fire(1.0), None);

        assert!(!gun.take_volley(2.9));
        assert!(gun.take_volley(3.0));
        assert_eq!(gun.states, [DualGunBarrelState::Empty; 2]);

        gun.settle(6.0);
        assert!(std::mem::take(&mut gun.changed));
        assert_eq!(gun.states, [DualGunBarrelState::Reloading, DualGunBarrelState::Empty]);
        assert_eq!(gun.fire(17.1), None);
        assert_eq!(gun.fire(17.2), Some(DualGunBarrel::Left));
        assert_eq!(gun.states, [DualGunBarrelState::Empty, DualGunBarrelState::Reloading]);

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
        assert_eq!(gun.fire(5.2), Some(DualGunBarrel::Left));
        assert_eq!(gun.charge(5.3, DualGunChargerAction::StartWithDelay), Some(DualGunChargerStatus::Unavailable));

    }

}
