//! A vehicle's liquid fuel boosters, see [`LiquidBoosters`].
//!
//! ```text
//! state        their fuel                 ends at                      then
//! NotRunning   full                       the battle fighting          Deploying
//! Deploying    full                       deployTime                   Ready
//! Ready        full                       their client lights them     Active
//! Active       burning, over threshold    under it                     Depleting
//! Depleting    burning, under threshold   burnt out                    Preparing (overheated)
//! Preparing    refilling                  cooldown, and threshold      Primed
//! Primed       refilling                  full                         Ready
//! ```
//!
//! Put out while burning, they are preparing; lit while primed, they burn what they
//! hold.

use crate::game::item_defs::RechargeableNitroDef;
use crate::game::schema;


/// Where a vehicle's liquid fuel boosters are, numbered as the clients know them,
/// `RECHARGEABLE_NITRO_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiquidBoostersState {
    /// Before the battle starts.
    NotRunning = 0,
    /// Deploying as the battle starts.
    Deploying = 1,
    /// Cooling down once put out, refilling, until they can light again.
    Preparing = 2,
    /// Full, ready to light.
    Ready = 3,
    /// Burning, holding at least the fuel they need to light again.
    Active = 4,
    /// Out of use, the vehicle destroyed.
    Disabled = 5,
    /// Refilling, holding enough to light again.
    Primed = 7,
    /// Burning, holding less than the fuel they need to light again.
    Depleting = 8,
}

/// A vehicle's liquid fuel boosters, see [`RechargeableNitroDef`]: deployed as the
/// battle starts, then lit and put out at will, burning their fuel, refilling it once
/// put out. Burnt out, they overheat, and refill from empty.
#[derive(Debug, Clone)]
pub struct LiquidBoosters {
    /// What they are.
    pub def: RechargeableNitroDef,
    /// Where they are.
    state: LiquidBoostersState,
    /// The game time their state started at.
    since: f64,
    /// The game time their state ends at, if it does.
    until: Option<f64>,
    /// How long their fuel burnt as their state started, in seconds.
    fuel: f64,
}

impl LiquidBoosters {

    /// Boosters of this definition, full, not running before the battle starts.
    pub fn new(def: RechargeableNitroDef) -> Self {
        let fuel = f64::from(def.duration);
        Self {
            def,
            state: LiquidBoostersState::NotRunning,
            since: 0.0,
            until: None,
            fuel,
        }
    }

    /// Where they are.
    pub fn state(&self) -> LiquidBoostersState {
        self.state
    }

    /// Whether they burn, which makes their vehicle stronger and faster forward, but
    /// slower backward and turning.
    pub fn burning(&self) -> bool {
        matches!(self.state, LiquidBoostersState::Active | LiquidBoostersState::Depleting)
    }

    /// Whether they push their vehicle at game time `now`: as they light, for their
    /// push's duration, see [`RocketPushDef`](crate::game::item_defs::RocketPushDef).
    pub fn pushing(&self, now: f64) -> bool {
        self.burning() && now < self.since + f64::from(self.def.push_def.duration)
    }

    /// Step them at game time `now`, while the battle is `fighting` or not: they deploy
    /// as it starts, are ready once deployed, fall under their threshold as they burn,
    /// overheat burnt out, and are primed then ready as they refill. Whether they
    /// changed state.
    pub fn step(&mut self, now: f64, fighting: bool) -> bool {

        if self.state == LiquidBoostersState::NotRunning {
            if !fighting {
                return false;
            }
            self.enter(LiquidBoostersState::Deploying, now, Some(f64::from(self.def.deploy_time)));
            return true;
        }

        if self.state == LiquidBoostersState::Active && self.fuel_at(now) < self.threshold_fuel() {
            self.enter(LiquidBoostersState::Depleting, now, self.until.map(|until| until - now));
            return true;
        }

        let Some(until) = self.until.filter(|&until| now >= until) else {
            return false;
        };

        // The next state starts as this one ends, however late the step.
        match self.state {
            LiquidBoostersState::Deploying => self.enter(LiquidBoostersState::Ready, until, None),
            LiquidBoostersState::Active |
            LiquidBoostersState::Depleting |
            LiquidBoostersState::Preparing => self.refill(until),
            LiquidBoostersState::Primed => self.enter(LiquidBoostersState::Ready, until, None),
            _ => return false,
        }
        true

    }

    /// How long their fuel burns at game time `now`, in seconds: less as they burn,
    /// more as they refill, at their whole fuel over their reload time.
    fn fuel_at(&self, now: f64) -> f64 {
        let elapsed = (now - self.since).max(0.0);
        let duration = f64::from(self.def.duration);
        match self.state {
            LiquidBoostersState::Active |
            LiquidBoostersState::Depleting => (self.fuel - elapsed).max(0.0),
            LiquidBoostersState::Preparing |
            LiquidBoostersState::Primed => (self.fuel + elapsed * self.refill_rate()).min(duration),
            _ => self.fuel,
        }
    }

    /// How fast their fuel refills, in seconds of burning per second.
    fn refill_rate(&self) -> f64 {
        f64::from(self.def.duration) / f64::from(self.def.reload_time)
    }

    /// The fuel they need to light again once put out, in seconds of burning.
    fn threshold_fuel(&self) -> f64 {
        f64::from(self.def.duration * self.def.threshold)
    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends, their
    /// fuel as it is then.
    fn enter(&mut self, state: LiquidBoostersState, now: f64, time: Option<f64>) {
        self.fuel = self.fuel_at(now);
        self.state = state;
        self.since = now;
        self.until = time.map(|time| now + time);
    }

    /// Refill them from game time `now`: preparing until their cooldown is over and
    /// they hold the fuel they need, then primed until full, as `RechargeableNitroState`
    /// counts them, then ready.
    fn refill(&mut self, now: f64) {

        let fuel = self.fuel_at(now);
        let duration = f64::from(self.def.duration);
        let rate = self.refill_rate();

        if self.burning() {
            let threshold_time = (self.threshold_fuel() - fuel) / rate;
            let cooldown = f64::from(self.def.cooldown).max(threshold_time);
            self.enter(LiquidBoostersState::Preparing, now, Some(cooldown));
        } else if fuel < duration {
            self.enter(LiquidBoostersState::Primed, now, Some((duration - fuel) / rate));
        } else {
            self.enter(LiquidBoostersState::Ready, now, None);
        }

    }

    /// Light them at game time `now`, if they are ready or primed: they burn what they
    /// hold. Whether they lit.
    pub fn light(&mut self, now: f64) -> bool {

        if !matches!(self.state, LiquidBoostersState::Ready | LiquidBoostersState::Primed) {
            return false;
        }

        let fuel = self.fuel_at(now);
        self.enter(LiquidBoostersState::Active, now, Some(fuel));
        true

    }

    /// Put them out at game time `now`, if they burn: they cool down and refill. Whether
    /// they went out.
    pub fn put_out(&mut self, now: f64) -> bool {

        if !self.burning() {
            return false;
        }

        self.refill(now);
        true

    }

    /// Put them out of use at game time `now`, their vehicle destroyed. Whether they
    /// changed state.
    pub fn disable(&mut self, now: f64) -> bool {

        if self.state == LiquidBoostersState::Disabled {
            return false;
        }

        self.enter(LiquidBoostersState::Disabled, now, None);
        true

    }

    /// Where they are as the clients see it: their state, the time it ends at, their
    /// fuel as it started, whether it was full, burnt out, or under what they need to
    /// light again.
    pub fn status(&self) -> schema::RechargeableNitroStateStatus {
        schema::RechargeableNitroStateStatus {
            status: self.state as u8,
            endTime: self.until.unwrap_or(0.0) as f32,
            remainingTime: self.fuel as f32,
            isCharged: self.fuel >= f64::from(self.def.duration),
            isEmpty: self.fuel <= 0.0,
            isBelowThreshold: self.fuel < self.threshold_fuel(),
        }
    }

}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::game::item_defs::{BoosterMobilityDef, RocketPushDef};

    use super::*;

    /// A BZ-79's boosters: 10 s of fuel refilled in 45 s, lit again from 3 s of fuel
    /// after 5 s.
    fn boosters() -> LiquidBoosters {
        LiquidBoosters::new(RechargeableNitroDef {
            deploy_time: 0.0,
            reload_time: 45.0,
            duration: 10.0,
            threshold: 0.3,
            cooldown: 5.0,
            push_def: RocketPushDef {
                force: 50_000.0,
                point: Vec3::new(0.0, -1.7, -2.1),
                duration: 0.5,
                speed_limits: None,
            },
            boost_def: BoosterMobilityDef {
                engine_power: 2.5,
                speed_forward: 1.4,
                speed_backward: 0.1,
                rotation_speed: 0.2,
            },
        })
    }

    #[test]
    fn they_burn_cool_down_and_refill() {

        let mut boosters = boosters();
        assert!(!boosters.step(1.0, false) && !boosters.light(1.0));
        assert!(boosters.step(10.0, true));
        assert!(boosters.step(10.0, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Ready);

        // Lit 4 s, then put out: 5 s of cooldown, then primed until full, 4 × 4.5 s
        // from the stop.
        assert!(boosters.light(20.0));
        assert!(boosters.pushing(20.4) && !boosters.pushing(20.5));
        assert!(!boosters.step(23.9, true));
        assert!(boosters.put_out(24.0));
        assert_eq!(boosters.state(), LiquidBoostersState::Preparing);
        assert_eq!(boosters.status().endTime, 29.0);
        assert!(!boosters.light(26.0));
        assert!(boosters.step(29.0, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Primed);
        assert!((boosters.status().endTime - 42.0).abs() < 1e-3);

        // Lit again primed at 37.5 s, at 9 s of fuel: under 3 s left they deplete,
        // then overheat, refilling to 3 s in 13.5 s before they are primed, and full
        // 31.5 s later.
        assert!(boosters.light(37.5));
        assert!((boosters.status().endTime - 46.5).abs() < 1e-3);
        assert!(!boosters.step(43.4, true));
        assert!(boosters.step(43.6, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Depleting);
        assert!(boosters.step(46.51, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Preparing);
        assert!(boosters.status().isEmpty);
        assert!((boosters.status().endTime - 60.0).abs() < 1e-3);
        assert!(boosters.step(60.01, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Primed);
        assert!((boosters.status().endTime - 91.5).abs() < 1e-3);
        assert!(boosters.step(91.51, true));
        assert_eq!(boosters.state(), LiquidBoostersState::Ready);
        assert!(boosters.status().isCharged);

    }

}
