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

use tracing::{debug, info};
use glam::Vec3;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::modifier::VehicleModifiers;
use crate::res::item_def::RechargeableNitroDef;
use crate::base::battle::physics::HullThrust;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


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
///
/// They are a component of a vehicle of `mechanics/rechargeableNitro`: its client lights
/// them and puts them out through it, and its clients show them, their fuel and their
/// flames from it.
#[derive(Debug, Clone)]
pub struct LiquidBoosters {
    /// What they are.
    def: RechargeableNitroDef,
    /// Where they are.
    state: LiquidBoostersState,
    /// The game time their state started at.
    since: f64,
    /// The game time their state ends at, if it does.
    until: Option<f64>,
    /// How long their fuel burnt as their state started, in seconds.
    fuel: f64,
}

impl Component<Vehicle> for LiquidBoosters {

    const NAME: &'static str = "RechargeableNitroController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::STATE_STATUS)
            .on_entity(Self::TRY_ACTIVATE, Self::light)
            .on_entity(Self::TRY_DEACTIVATE, Self::put_out);
    }

}

impl LiquidBoosters {

    /// Where the boosters are: deploying, ready, burning, cooling down or
    /// refilling.
    pub const STATE_STATUS: Property<Self, Option<RechargeableNitroStateStatus>> = Property::new("stateStatus");
    /// The boosters are to light, sent while they are ready or primed.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");
    /// The boosters are to go out, sent while they burn.
    pub const TRY_DEACTIVATE: CellMethod<Self, ()> = Method::cell("tryDeactivate");

    /// The client driving their vehicle lights them.
    fn light(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| self.switch(ctx, step, true));
    }

    /// The client driving their vehicle puts them out.
    fn put_out(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| self.switch(ctx, step, false));
    }

    /// Light them, or put them out as `lit` says, see [`Self::start_burning`] and
    /// [`Self::stop_burning`]: their vehicle moves as they have it, pushed from its next step
    /// as they light, and its clients are told.
    fn switch(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, lit: bool) {

        let entity_id = step.vehicle.entity_id();
        if !step.fights() {
            debug!(%entity_id, lit, "Refused liquid fuel boosters: the battle is not on, or the vehicle is destroyed");
            return;
        }

        let switched = if lit { self.start_burning(step.now) } else { self.stop_burning(step.now) };
        if !switched {
            debug!(%entity_id, lit, state = ?self.state, "Refused liquid fuel boosters: not in a state to switch");
            return;
        }

        info!(%entity_id, lit, status = ?self.status(), "Switched the liquid fuel boosters");
        step.modifiers_changed = true;
        self.show(ctx, step.vehicle);

    }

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

    /// The client driving their `vehicle` has it: it is given them.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle);
    }

    /// Tell the clients where they are, if a client drives their `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::STATE_STATUS, Some(self.status()));
        }
    }

    /// Step them, see [`Self::advance`]: out of use once their vehicle is destroyed, they
    /// push it as they light, and its clients are told where they are as that changes, it
    /// moving as they have it.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        let changed = if step.alive {
            self.advance(step.now, step.fighting)
        } else {
            self.disable(step.now)
        };

        step.driven.hull.thrust = self.pushing(step.now).then(|| HullThrust {
            force: Vec3::Z * self.def.push_def.force,
            point: self.def.push_def.point,
        });

        if changed {
            debug!(entity_id = %step.vehicle.entity_id(), state = ?self.state, "Changed the liquid fuel boosters' state");
            step.modifiers_changed = true;
            self.show(ctx, step.vehicle);
        }

    }

    /// Burning, they make their vehicle stronger and faster forward, but slower backward
    /// and turning.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        if self.burning() {
            modifiers.mobility_def = self.def.boost_def.boosted(&modifiers.mobility_def);
        }
    }

    /// Whether they burn.
    fn burning(&self) -> bool {
        matches!(self.state, LiquidBoostersState::Active | LiquidBoostersState::Depleting)
    }

    /// Whether they push their vehicle at game time `now`: as they light, for their
    /// push's duration, see [`RocketPushDef`](crate::res::item_def::RocketPushDef).
    fn pushing(&self, now: f64) -> bool {
        self.burning() && now < self.since + f64::from(self.def.push_def.duration)
    }

    /// Bring them to game time `now`, while the battle is `fighting` or not: they deploy
    /// as it starts, are ready once deployed, fall under their threshold as they burn,
    /// overheat burnt out, and are primed then ready as they refill. Whether they
    /// changed state.
    fn advance(&mut self, now: f64, fighting: bool) -> bool {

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

        // The next state starts as this one ends, however late it is brought there.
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

    /// Start burning at game time `now`, if they are ready or primed: they burn what they
    /// hold. Whether they did.
    fn start_burning(&mut self, now: f64) -> bool {

        if !matches!(self.state, LiquidBoostersState::Ready | LiquidBoostersState::Primed) {
            return false;
        }

        let fuel = self.fuel_at(now);
        self.enter(LiquidBoostersState::Active, now, Some(fuel));
        true

    }

    /// Stop burning at game time `now`, if they do: they cool down and refill. Whether
    /// they did.
    fn stop_burning(&mut self, now: f64) -> bool {

        if !self.burning() {
            return false;
        }

        self.refill(now);
        true

    }

    /// Put them out of use at game time `now`, their vehicle destroyed. Whether they
    /// changed state.
    fn disable(&mut self, now: f64) -> bool {

        if self.state == LiquidBoostersState::Disabled {
            return false;
        }

        self.enter(LiquidBoostersState::Disabled, now, None);
        true

    }

    /// Where they are as the clients see it: their state, the time it ends at, their
    /// fuel as it started, whether it was full, burnt out, or under what they need to
    /// light again.
    fn status(&self) -> RechargeableNitroStateStatus {
        RechargeableNitroStateStatus {
            status: self.state as u8,
            endTime: self.until.unwrap_or(0.0) as f32,
            remainingTime: self.fuel as f32,
            isCharged: self.fuel >= f64::from(self.def.duration),
            isEmpty: self.fuel <= 0.0,
            isBelowThreshold: self.fuel < self.threshold_fuel(),
        }
    }

}

script_dict! {
    /// `RECHARGEABLE_NITRO_STATE_STATUS`: where a vehicle's liquid fuel boosters are.
    #[derive(Debug, Clone)]
    pub struct RechargeableNitroStateStatus {
        /// A `RECHARGEABLE_NITRO_STATE`.
        pub status: u8,
        /// The game time its state ends at: their fuel burnt out while they burn, their
        /// cooldown over while preparing, their fuel full while primed; 0 for a state
        /// that doesn't end.
        pub endTime: f32,
        /// How long their fuel burns still as the state starts, in seconds.
        pub remainingTime: f32,
        /// Their fuel is full.
        pub isCharged: bool,
        /// Their fuel is burnt out: they overheated.
        pub isEmpty: bool,
        /// Their fuel is under the share they need to light again.
        pub isBelowThreshold: bool,
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::res::item_def::{BoosterMobilityDef, RocketPushDef};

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
        assert!(!boosters.advance(1.0, false) && !boosters.start_burning(1.0));
        assert!(boosters.advance(10.0, true));
        assert!(boosters.advance(10.0, true));
        assert_eq!(boosters.state, LiquidBoostersState::Ready);

        // Lit 4 s, then put out: 5 s of cooldown, then primed until full, 4 × 4.5 s
        // from the stop.
        assert!(boosters.start_burning(20.0));
        assert!(boosters.pushing(20.4) && !boosters.pushing(20.5));
        assert!(!boosters.advance(23.9, true));
        assert!(boosters.stop_burning(24.0));
        assert_eq!(boosters.state, LiquidBoostersState::Preparing);
        assert_eq!(boosters.status().endTime, 29.0);
        assert!(!boosters.start_burning(26.0));
        assert!(boosters.advance(29.0, true));
        assert_eq!(boosters.state, LiquidBoostersState::Primed);
        assert!((boosters.status().endTime - 42.0).abs() < 1e-3);

        // Lit again primed at 37.5 s, at 9 s of fuel: under 3 s left they deplete,
        // then overheat, refilling to 3 s in 13.5 s before they are primed, and full
        // 31.5 s later.
        assert!(boosters.start_burning(37.5));
        assert!((boosters.status().endTime - 46.5).abs() < 1e-3);
        assert!(!boosters.advance(43.4, true));
        assert!(boosters.advance(43.6, true));
        assert_eq!(boosters.state, LiquidBoostersState::Depleting);
        assert!(boosters.advance(46.51, true));
        assert_eq!(boosters.state, LiquidBoostersState::Preparing);
        assert!(boosters.status().isEmpty);
        assert!((boosters.status().endTime - 60.0).abs() < 1e-3);
        assert!(boosters.advance(60.01, true));
        assert_eq!(boosters.state, LiquidBoostersState::Primed);
        assert!((boosters.status().endTime - 91.5).abs() < 1e-3);
        assert!(boosters.advance(91.51, true));
        assert_eq!(boosters.state, LiquidBoostersState::Ready);
        assert!(boosters.status().isCharged);

    }

}
