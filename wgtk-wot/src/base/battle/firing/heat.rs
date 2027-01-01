//! A gun that heats as it fires, as the server runs it, see [`GunHeat`]: each shell
//! heats it, it cools once it stopped firing a while, and it disperses more in its hotter
//! thermal states; one that overheats fires not until cooled down again, as the client's
//! `TemperatureGunController` and `OverheatGunComponent` expect it.
//!
//! ```text
//!   a shell         heats it at once by its share, up to its highest temperature
//!   after it        it stays as hot for its cooling delay
//!   then            it cools down to none, slower while overheated
//!   too hot         overheated: it fires not until cooled to its off temperature
//! ```

use tracing::debug;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::GunHeatDef;
use crate::base::battle::Battle;


/// The client's `SERVER_TICK_LENGTH`, in seconds: a gun temperature's `directionFactor`
/// is its change over one.
const SERVER_TICK_LENGTH: f32 = 0.1;


/// A gun that heats as it fires, see the module's documentation.
///
/// It is a component of its vehicle, whose temperature its clients show on its gun and in their
/// reticle, which has [`OverheatGunComponent`] too for one that overheats.
#[derive(Debug, Clone)]
pub struct GunHeat {
    /// How it heats, cools and overheats.
    def: GunHeatDef,
    /// Whether it cools, as its clients are told.
    state: GunHeatState,
    /// Its temperature at game time `since`, in degrees, falling from there while it
    /// cools, see [`Self::at`].
    temperature: f32,
    /// The game time its temperature is as of: its last shell's, while it stays as hot,
    /// the start of its cooling while it cools.
    since: f64,
    /// Its thermal state, an index in its definition's.
    thermal: usize,
    /// Whether it is overheated, for a gun that overheats.
    overheat: GunOverheatState,
    /// Whether what its clients are told changed since last told.
    changed: bool,
    /// Whether its thermal state, and its dispersion with it, changed since last stepped.
    thermal_changed: bool,
}

/// Whether a heating gun cools, as `TEMPERATURE_GUN_STATE`. Its `HEATING` is not used:
/// each shell heats it at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GunHeatState {
    /// Cold.
    Idle = 0,
    /// Cooling down, at its cooling rate.
    Cooling = 2,
    /// As hot as its last shell left it, until its cooling delay since is over.
    CoolingDelay = 3,
}

/// Whether a gun that overheats is, as `OVERHEAT_GUN_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GunOverheatState {
    /// Cool enough.
    Idle = 0,
    /// As hot as its client warns from.
    Warning = 1,
    /// It fires not until cooled down to its off temperature.
    Overheated = 2,
}

impl Component<Vehicle> for GunHeat {

    const NAME: &'static str = "TemperatureGunController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::STATE_STATUS);
    }

}

impl GunHeat {

    /// Its temperature, as of a time, and how it changes from there.
    pub const STATE_STATUS: Property<Self, Option<TemperatureGunStateStatus>> = Property::new("stateStatus");

    /// The heating gun of this definition, cold.
    pub fn new(def: GunHeatDef) -> Self {
        Self {
            def,
            state: GunHeatState::Idle,
            temperature: 0.0,
            since: 0.0,
            thermal: 0,
            overheat: GunOverheatState::Idle,
            changed: false,
            thermal_changed: false,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        if self.def.overheat_def.is_some() {
            ctx.show_component::<OverheatGunComponent>(vehicle, Audience::AllClients);
        }
        self.show(ctx, vehicle);
    }

    /// Tell the clients its temperature, and whether it is overheated, for a gun that
    /// overheats, if a client drives its `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        if !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        let status = self.temperature_status();
        debug!(entity_id = %vehicle.entity_id(), overheat = ?self.overheat, "Gave the gun's temperature: {status:?}");
        ctx.set(vehicle, Self::STATE_STATUS, Some(status));
        if ctx.is_component_shown::<OverheatGunComponent>(vehicle) {
            ctx.set(vehicle, OverheatGunComponent::STATE, self.overheat as u8);
        }

    }

    /// Its temperature as its clients show it: its change over a [`SERVER_TICK_LENGTH`], and
    /// its time in server time, the battle's game time.
    fn temperature_status(&self) -> TemperatureGunStateStatus {
        TemperatureGunStateStatus {
            state: self.state as u8,
            thermalStateID: self.thermal as u8,
            updateTime: self.since as f32,
            directionFactor: self.rate() * SERVER_TICK_LENGTH,
            currentTemperature: self.temperature,
            coolingPerSecFactor: self.cooling_factor(),
        }
    }

    /// Step it, see [`Self::settle`]: it cools, its dispersion follows its thermal state, and
    /// the clients are told, once they changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {
        self.settle(step.now);
        if std::mem::take(&mut self.thermal_changed) {
            step.modifiers_changed = true;
        }
        if std::mem::take(&mut self.changed) {
            self.show(ctx, step.vehicle);
        }
    }

    /// It fired a shell at game time `now`: it heats by the shell's share, overheating
    /// once hot enough, and stays as hot for its cooling delay.
    pub fn fired(&mut self, now: f64) {

        self.settle(now);
        let temperature = self.at(now) + self.def.heating_per_shot;

        self.temperature = temperature.min(self.def.max_temperature());
        self.since = now;
        self.state = GunHeatState::CoolingDelay;
        self.changed = true;
        self.update(self.temperature);

    }

    /// Settle it at game time `now`: once its cooling delay is over, it cools; cooled to
    /// its off temperature, an overheated gun fires again, cooling as fast as it does
    /// otherwise from there; cooled down, it is cold.
    pub fn settle(&mut self, now: f64) {

        if self.state == GunHeatState::CoolingDelay {
            let cools_at = self.since + f64::from(self.def.cooling_delay);
            if now >= cools_at {
                self.state = GunHeatState::Cooling;
                self.since = cools_at;
                self.changed = true;
            }
        }

        if self.state == GunHeatState::Cooling {

            let off = self.def.overheat_def.as_ref()
                .filter(|_| self.overheat == GunOverheatState::Overheated)
                .map(|overheat| overheat.off_temperature);

            if let Some(off) = off {
                let fires_at = self.time_at(off);
                if now >= fires_at {
                    self.temperature = off.min(self.temperature);
                    self.since = fires_at;
                    self.overheat = GunOverheatState::Idle;
                    self.changed = true;
                }
            }

            let cold_at = self.time_at(0.0);
            if now >= cold_at {
                self.state = GunHeatState::Idle;
                self.temperature = 0.0;
                self.since = cold_at;
                self.changed = true;
            }

        }

        self.update(self.at(now));

    }

    /// Its temperature at game time `now`.
    fn at(&self, now: f64) -> f32 {
        match self.state {
            GunHeatState::Cooling => {
                let cooled = (now - self.since).max(0.0) as f32 * self.cooling_speed();
                (self.temperature - cooled).max(0.0)
            }
            _ => self.temperature,
        }
    }

    /// The game time it cools down to this temperature at, cooling from its own; never
    /// without cooling.
    fn time_at(&self, temperature: f32) -> f64 {
        let speed = self.cooling_speed();
        if speed > 0.0 {
            self.since + f64::from((self.temperature - temperature).max(0.0) / speed)
        } else {
            f64::INFINITY
        }
    }

    /// How fast it cools, in degrees a second, slower while overheated.
    fn cooling_speed(&self) -> f32 {
        self.def.cooling_per_sec * self.cooling_factor()
    }

    /// What its cooling is multiplied by: its overheat's factor while overheated, else 1.
    fn cooling_factor(&self) -> f32 {
        match (&self.def.overheat_def, self.overheat) {
            (Some(overheat), GunOverheatState::Overheated) => overheat.cooling_factor,
            _ => 1.0,
        }
    }

    /// Have its thermal state and its overheat follow its temperature, `temperature`
    /// now: hot enough, it overheats, and it stays so until [`Self::settle`] has it
    /// cooled down to its off temperature; it falls back to a cooler thermal state once
    /// its hysteresis under that state's top.
    fn update(&mut self, temperature: f32) {

        let states = &self.def.thermal_state_defs;
        let mut thermal = self.thermal;
        while thermal + 1 < states.len() && temperature > states[thermal].max_temperature {
            thermal += 1;
        }
        while thermal > 0 && temperature <= states[thermal - 1].max_temperature - self.def.hysteresis {
            thermal -= 1;
        }
        if thermal != self.thermal {
            self.thermal = thermal;
            self.changed = true;
            self.thermal_changed = true;
        }

        let Some(overheat) = &self.def.overheat_def else { return };
        let state = if self.overheat == GunOverheatState::Overheated || temperature >= overheat.on_temperature {
            GunOverheatState::Overheated
        } else if temperature >= overheat.warn_temperature {
            GunOverheatState::Warning
        } else {
            GunOverheatState::Idle
        };

        if state != self.overheat {
            self.overheat = state;
            self.changed = true;
        }

    }

    /// Its gun disperses more in its hotter thermal states.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        modifiers.disperse(self.dispersion_factor());
    }

    /// Whether it fires: not while overheated.
    pub fn fires(&self) -> bool {
        self.overheat != GunOverheatState::Overheated
    }

    /// How fast its temperature changes, in degrees a second: down while it cools.
    fn rate(&self) -> f32 {
        match self.state {
            GunHeatState::Cooling => -self.cooling_speed(),
            _ => 0.0,
        }
    }

    /// What its thermal state multiplies its dispersion by.
    fn dispersion_factor(&self) -> f32 {
        self.def.thermal_state_defs.get(self.thermal).map_or(1.0, |state| state.dispersion_factor)
    }

}

script_dict! {
    /// `TEMPERATURE_GUN_STATE_STATUS`: whether a gun cools, a `TEMPERATURE_GUN_STATE`,
    /// its thermal state, and its temperature as of `updateTime` in server time,
    /// changing by `directionFactor` a `SERVER_TICK_LENGTH` while it heats or cools, as
    /// fast as `coolingPerSecFactor` has its cooling.
    #[derive(Debug, Clone)]
    pub struct TemperatureGunStateStatus {
        /// A `TEMPERATURE_GUN_STATE`: idle, heating, cooling, or waiting to cool.
        pub state: u8,
        /// Its thermal state, an index in its gun's, coolest first.
        pub thermalStateID: u8,
        /// The server time `currentTemperature` is as of.
        pub updateTime: f32,
        /// How much its temperature changes by a `SERVER_TICK_LENGTH` from there, while
        /// it heats or cools: negative while it cools.
        pub directionFactor: f32,
        /// Its temperature at `updateTime`, in degrees.
        pub currentTemperature: f32,
        /// What its cooling is multiplied by: less than 1 while overheated.
        pub coolingPerSecFactor: f32,
    }
}

/// Whether a vehicle's heating gun is overheated, an `OVERHEAT_GUN_STATE`: its
/// client fires it not while it is.
#[derive(Debug)]
pub enum OverheatGunComponent {}

impl Component<Vehicle> for OverheatGunComponent {

    const NAME: &'static str = "OverheatGunComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::STATE);
    }

}

impl OverheatGunComponent {
    /// An `OVERHEAT_GUN_STATE`: idle, warned, or overheated.
    pub const STATE: Property<Self, u8> = Property::new("state");
}


#[cfg(test)]
mod tests {

    use crate::res::item_def::{GunOverheatDef, GunThermalStateDef};

    use super::*;

    /// A gun heated 11° a shell, cooling 10° a second 2 s after, up to 100°, more
    /// dispersed from 50° and 88°, overheating at 100° until cold again, cooling half
    /// as fast meanwhile: the Ares 90's.
    fn ares() -> GunHeat {
        let def = GunHeatDef {
            heating_per_shot: 11.0,
            cooling_delay: 2.0,
            cooling_per_sec: 10.0,
            hysteresis: 1.0,
            thermal_state_defs: vec![
                GunThermalStateDef { max_temperature: 50.0, dispersion_factor: 1.0 },
                GunThermalStateDef { max_temperature: 88.0, dispersion_factor: 1.25 },
                GunThermalStateDef { max_temperature: 100.0, dispersion_factor: 1.5 },
            ],
            overheat_def: Some(GunOverheatDef {
                cooling_factor: 0.5,
                on_temperature: 100.0,
                off_temperature: 0.0,
                warn_temperature: 89.0,
            }),
        };
        GunHeat::new(def)
    }

    #[test]
    fn overheats_on_its_tenth_shell() {

        let mut gun = ares();
        for shot in 0..9 {
            gun.fired(shot as f64 * 0.3);
            assert!(gun.fires());
        }
        assert!((gun.at(2.4) - 99.0).abs() < 1e-4);
        assert_eq!(gun.overheat, GunOverheatState::Warning);
        assert_eq!(gun.thermal, 2);
        assert_eq!(gun.dispersion_factor(), 1.5);

        gun.fired(2.7);
        assert!(!gun.fires());
        assert_eq!(gun.at(2.7), 100.0);

        // Its delay, then 20 s at half its cooling.
        gun.settle(4.6);
        assert_eq!(gun.state, GunHeatState::CoolingDelay);
        gun.settle(14.7);
        assert_eq!(gun.state, GunHeatState::Cooling);
        assert!((gun.at(14.7) - 50.0).abs() < 1e-3);
        assert!(!gun.fires());
        gun.settle(24.8);
        assert!(gun.fires());
        assert_eq!(gun.state, GunHeatState::Idle);
        assert_eq!(gun.thermal, 0);

    }

    #[test]
    fn cools_after_its_delay() {

        let mut gun = ares();
        gun.fired(0.0);
        gun.fired(0.3);
        assert!(std::mem::take(&mut gun.changed));

        gun.settle(2.2);
        assert_eq!(gun.state, GunHeatState::CoolingDelay);
        assert!(!std::mem::take(&mut gun.changed));
        gun.settle(2.3);
        assert_eq!(gun.state, GunHeatState::Cooling);
        assert!(std::mem::take(&mut gun.changed));
        assert_eq!(gun.rate(), -10.0);
        assert!((gun.at(3.3) - 12.0).abs() < 1e-4);

        gun.settle(4.6);
        assert_eq!(gun.state, GunHeatState::Idle);
        assert_eq!(gun.at(4.6), 0.0);

    }

    #[test]
    fn falls_back_a_thermal_state_past_its_hysteresis() {

        let mut gun = ares();
        for shot in 0..5 {
            gun.fired(shot as f64 * 0.3);
        }
        assert_eq!(gun.thermal, 1);
        assert!(std::mem::take(&mut gun.thermal_changed));

        // 55° at 1.2 s, cooling from 3.2 s: 50° at 3.7 s, 49° at 3.8 s.
        gun.settle(3.75);
        assert_eq!(gun.thermal, 1);
        gun.settle(3.85);
        assert_eq!(gun.thermal, 0);
        assert!(std::mem::take(&mut gun.thermal_changed));

    }

}
