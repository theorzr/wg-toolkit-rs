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

use crate::game::item_defs::GunHeatDef;


/// A gun that heats as it fires, see the module's documentation.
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
    /// Whether what its clients are told changed since last told, see
    /// [`Self::take_changed`].
    changed: bool,
    /// Whether its thermal state changed since last told, see
    /// [`Self::take_thermal_changed`].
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

impl GunHeat {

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
    pub fn at(&self, now: f64) -> f32 {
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
    pub fn cooling_factor(&self) -> f32 {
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

    // -- What its clients are told --

    /// Whether it fires: not while overheated.
    pub fn fires(&self) -> bool {
        self.overheat != GunOverheatState::Overheated
    }

    /// Whether it cools.
    pub fn state(&self) -> GunHeatState {
        self.state
    }

    /// Its temperature at the game time its clients count from, see [`Self::since`].
    pub fn temperature(&self) -> f32 {
        self.temperature
    }

    /// The game time its clients count its temperature from.
    pub fn since(&self) -> f64 {
        self.since
    }

    /// How fast its temperature changes, in degrees a second: down while it cools.
    pub fn rate(&self) -> f32 {
        match self.state {
            GunHeatState::Cooling => -self.cooling_speed(),
            _ => 0.0,
        }
    }

    /// Its thermal state, an index in its definition's.
    pub fn thermal(&self) -> usize {
        self.thermal
    }

    /// What its thermal state multiplies its dispersion by.
    pub fn dispersion_factor(&self) -> f32 {
        self.def.thermal_state_defs.get(self.thermal).map_or(1.0, |state| state.dispersion_factor)
    }

    /// Whether it is overheated, for a gun that overheats.
    pub fn overheat(&self) -> GunOverheatState {
        self.overheat
    }

    /// Whether it overheats at all.
    pub fn overheats(&self) -> bool {
        self.def.overheat_def.is_some()
    }

    /// Whether what its clients are told changed since last asked.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether its thermal state, and its dispersion with it, changed since last asked.
    pub fn take_thermal_changed(&mut self) -> bool {
        std::mem::take(&mut self.thermal_changed)
    }

}


#[cfg(test)]
mod tests {

    use crate::game::item_defs::{GunOverheatDef, GunThermalStateDef};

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
        assert_eq!(gun.overheat(), GunOverheatState::Warning);
        assert_eq!(gun.thermal(), 2);
        assert_eq!(gun.dispersion_factor(), 1.5);

        gun.fired(2.7);
        assert!(!gun.fires());
        assert_eq!(gun.at(2.7), 100.0);

        // Its delay, then 20 s at half its cooling.
        gun.settle(4.6);
        assert_eq!(gun.state(), GunHeatState::CoolingDelay);
        gun.settle(14.7);
        assert_eq!(gun.state(), GunHeatState::Cooling);
        assert!((gun.at(14.7) - 50.0).abs() < 1e-3);
        assert!(!gun.fires());
        gun.settle(24.8);
        assert!(gun.fires());
        assert_eq!(gun.state(), GunHeatState::Idle);
        assert_eq!(gun.thermal(), 0);

    }

    #[test]
    fn cools_after_its_delay() {

        let mut gun = ares();
        gun.fired(0.0);
        gun.fired(0.3);
        assert!(gun.take_changed());

        gun.settle(2.2);
        assert_eq!(gun.state(), GunHeatState::CoolingDelay);
        assert!(!gun.take_changed());
        gun.settle(2.3);
        assert_eq!(gun.state(), GunHeatState::Cooling);
        assert!(gun.take_changed());
        assert_eq!(gun.rate(), -10.0);
        assert!((gun.at(3.3) - 12.0).abs() < 1e-4);

        gun.settle(4.6);
        assert_eq!(gun.state(), GunHeatState::Idle);
        assert_eq!(gun.at(4.6), 0.0);

    }

    #[test]
    fn falls_back_a_thermal_state_past_its_hysteresis() {

        let mut gun = ares();
        for shot in 0..5 {
            gun.fired(shot as f64 * 0.3);
        }
        assert_eq!(gun.thermal(), 1);
        assert!(gun.take_thermal_changed());

        // 55° at 1.2 s, cooling from 3.2 s: 50° at 3.7 s, 49° at 3.8 s.
        gun.settle(3.75);
        assert_eq!(gun.thermal(), 1);
        gun.settle(3.85);
        assert_eq!(gun.thermal(), 0);
        assert!(gun.take_thermal_changed());

    }

}
