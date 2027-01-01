//! A gun whose shot heats up the longer its vehicle stays slow, as the server runs it,
//! see [`GunOverheatStacks`]: from its battle's start, with a shell loaded, a delay
//! spent slow enough fills, then its levels climb a step after each gain time, each
//! dealing more damage, less dispersed. Too fast, the delay drains, then its levels
//! drop. A shot, or a shell change, drops them all, until its next shell is loaded.
//!
//! ```text
//!   slow enough   DelayGain until its delay is full, StackGain a step each gain time,
//!                 ChargeMax at its top level
//!   too fast      DelayLoss until its delay is empty, StackLoss a step each gain time,
//!                 ChargeMin at none
//!   no shell      NoShellInChamber, all dropped: reloading after a shot or a change
//! ```
//!
//! Its clients run its delay and its step's progress on from where they were told,
//! by its state.

use tracing::debug;

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};

use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::gun::{Gun, TimeInterval};
use crate::base::battle::ballistics::shot::Shot;
use crate::res::item_def::OverheatStacksDef;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


/// `OVERHEAT_GAIN_STATE`: what a heated shot does, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OverheatGainState {
    /// Before its battle fights.
    Null = 1,
    /// No shell loaded: its levels dropped.
    NoShellInChamber = 2,
    /// Slow enough, its delay filling.
    DelayGain = 4,
    /// Too fast, its delay draining.
    DelayLoss = 8,
    /// Slow enough, its delay full: its levels climbing.
    StackGain = 16,
    /// Too fast, its delay empty: its levels dropping.
    StackLoss = 32,
    /// Too fast, its delay empty and its levels all dropped.
    ChargeMin = 64,
    /// Slow enough, at its top level.
    ChargeMax = 128,
}

/// A gun's heated shot, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/overheatStacks`: every client shows its
/// state and level from it, and its own client runs its delay and step's progress on from it.
#[derive(Debug, Clone)]
pub struct GunOverheatStacks {
    /// Its levels, how they are gained and lost, and what they do.
    def: OverheatStacksDef,
    /// What it does since [`Self::since`].
    state: OverheatGainState,
    /// The game time its values hold at, and its state started or last stepped at.
    since: f64,
    /// Whether its vehicle was last slow enough.
    slow: bool,
    /// Its level, of its top one, at [`Self::since`]: a step climbs or drops it by a
    /// share of a level too.
    level: f32,
    /// How full its delay is, in seconds, at [`Self::since`].
    delay: f32,
    /// Its progress toward its next step, in seconds, at [`Self::since`]: kept while it
    /// pauses climbing, lost once its levels drop.
    step_time: f32,
    /// Whether it changed since its clients were last told.
    changed: bool,
}

impl Component<Vehicle> for GunOverheatStacks {

    const NAME: &'static str = "OverheatStacksController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::GAIN_STATE)
            .property(Self::CUR_LEVEL)
            .property(Self::DELAY_TIMER_ELAPSED)
            .property(Self::TIME_ELAPSED)
            .property(Self::TIME_NEXT_GAIN);
    }

}

impl GunOverheatStacks {

    /// Its `OVERHEAT_GAIN_STATE`.
    pub const GAIN_STATE: Property<Self, u8> = Property::new("gainState");
    /// Its level, of 255.
    pub const CUR_LEVEL: Property<Self, u8> = Property::new("curLevel");
    /// How full its delay was at `timeNextGain`'s start, in seconds.
    pub const DELAY_TIMER_ELAPSED: Property<Self, f32> = Property::new("delayTimerElapsed");
    /// Its progress toward its next step at `timeNextGain`'s start, in seconds.
    pub const TIME_ELAPSED: Property<Self, f32> = Property::new("timeElapsed");
    /// When its state started or last stepped, and when its next step or end is
    /// due, see [`TimeInterval`]: its end 0 while none is.
    pub const TIME_NEXT_GAIN: Property<Self, TimeInterval> = Property::new("timeNextGain");

    /// A heated shot of this definition, cold, heating once its battle fights, see
    /// [`Self::start`].
    pub fn new(def: OverheatStacksDef) -> Self {
        Self {
            def,
            state: OverheatGainState::Null,
            since: 0.0,
            slow: true,
            level: 0.0,
            delay: 0.0,
            step_time: 0.0,
            changed: true,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle);
    }

    /// Tell the clients its state and level, and its delay and step's progress at the start of
    /// its state, if a client drives its `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        if !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        let end = self.state_end().unwrap_or(0.0);
        ctx.set(vehicle, Self::GAIN_STATE, self.state as u8);
        ctx.set(vehicle, Self::CUR_LEVEL, self.level());
        ctx.set(vehicle, Self::DELAY_TIMER_ELAPSED, self.delay);
        ctx.set(vehicle, Self::TIME_ELAPSED, self.step_time);
        ctx.set(vehicle, Self::TIME_NEXT_GAIN, TimeInterval::new(self.since, end));

    }

    /// Step it, on its `gun`, see [`Self::settle`]: its gun aims as its level has it, and the
    /// clients are told, once it changed.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, gun: &Gun) {

        self.settle(step.now, step.speed_kmh(), gun.is_loaded(step.now));
        if !std::mem::take(&mut self.changed) {
            return;
        }

        debug!(entity_id = %step.vehicle.entity_id(), state = ?self.state, level = self.level(), "Changed the gun's heated shot");
        step.modifiers_changed = true;
        self.show(ctx, step.vehicle);

    }

    /// Its battle fights at game time `now`: it heats from its next settle on, its shell
    /// loading yet.
    pub fn start(&mut self, now: f64) {
        self.drop_all(now);
    }

    /// Drop its delay and levels at game time `now`, waiting for a shell.
    fn drop_all(&mut self, now: f64) {
        self.state = OverheatGainState::NoShellInChamber;
        self.since = now;
        self.level = 0.0;
        self.delay = 0.0;
        self.step_time = 0.0;
        self.changed = true;
    }

    /// Bring it to game time `now`, its vehicle going this fast, in km/h, a shell
    /// `loaded` or not: what was due under its state is done, then it fills or drains as
    /// its speed has it; without a shell, its levels drop at once.
    fn settle(&mut self, now: f64, speed_kmh: f32, loaded: bool) {

        if self.state == OverheatGainState::Null {
            return;
        }
        if !loaded {
            if self.state != OverheatGainState::NoShellInChamber {
                self.drop_all(now);
            }
            return;
        }

        while let Some(end) = self.state_end().filter(|&end| end <= now) {
            self.advance(end);
            // Its clients are told each step, its levels as they climb or drop.
            self.changed = true;
            self.enter(self.wanted_state());
        }

        let slow = speed_kmh <= self.def.max_gain_speed;
        if slow != self.slow || self.state == OverheatGainState::NoShellInChamber {
            self.advance(now);
            self.slow = slow;
            self.enter(self.wanted_state());
        }

    }

    /// The game time what its state does next is due at: its delay full or empty, or its
    /// next step. None while it waits.
    fn state_end(&self) -> Option<f64> {
        let left = match self.state {
            OverheatGainState::DelayGain => self.def.delay_time - self.delay,
            OverheatGainState::DelayLoss => self.delay,
            OverheatGainState::StackGain |
            OverheatGainState::StackLoss => self.def.gain_time - self.step_time,
            _ => return None,
        };

        Some(self.since + f64::from(left.max(0.0)))
    }

    /// Bring its values to game time `at`, under its state, a step done once due.
    fn advance(&mut self, at: f64) {

        let elapsed = (at - self.since).max(0.0) as f32;
        self.since = at;
        let max_level = f32::from(self.def.max_level);

        match self.state {
            OverheatGainState::DelayGain => {
                self.delay = (self.delay + elapsed).min(self.def.delay_time);
            }
            OverheatGainState::DelayLoss => {
                self.delay = (self.delay - elapsed).max(0.0);
            }
            OverheatGainState::StackGain |
            OverheatGainState::StackLoss => {
                self.step_time += elapsed;
                if self.step_time < self.def.gain_time - f32::EPSILON {
                    return;
                }
                self.step_time = 0.0;
                self.level = if self.state == OverheatGainState::StackGain {
                    self.level + self.def.level_gain()
                } else {
                    self.level - self.def.level_loss()
                };
                // A step's share of a level is lost at either end.
                if self.level > max_level - 0.01 {
                    self.level = max_level;
                } else if self.level < 0.01 {
                    self.level = 0.0;
                }
            }
            _ => {}
        }

    }

    /// What it is to do with its values now, its vehicle slow or not.
    fn wanted_state(&self) -> OverheatGainState {
        if self.slow {
            if self.delay < self.def.delay_time {
                OverheatGainState::DelayGain
            } else if self.level < f32::from(self.def.max_level) {
                OverheatGainState::StackGain
            } else {
                OverheatGainState::ChargeMax
            }
        } else if self.delay > 0.0 {
            OverheatGainState::DelayLoss
        } else if self.level > 0.0 {
            OverheatGainState::StackLoss
        } else {
            OverheatGainState::ChargeMin
        }
    }

    /// Do as this state does from its values now: its progress toward its next step is
    /// lost once its levels start or stop dropping.
    fn enter(&mut self, state: OverheatGainState) {

        if state == self.state {
            return;
        }

        if state == OverheatGainState::StackLoss || self.state == OverheatGainState::StackLoss {
            self.step_time = 0.0;
        }
        self.state = state;
        self.changed = true;

    }

    /// Its gun fired this shot at game time `now`: it deals as its level has it, decisive at its
    /// top one, and it is cooled whole.
    pub fn fired(&mut self, shot: &mut Shot, now: f64) {
        let damage_factor = self.damage_factor();
        shot.def.damage_near *= damage_factor;
        shot.def.damage_far *= damage_factor;
        shot.decisive = self.at_max_level();
        self.cool(now);
    }

    /// Drop its levels all at game time `now`, waiting for its next shell, once its battle fights.
    fn cool(&mut self, now: f64) {
        if self.state != OverheatGainState::Null {
            self.drop_all(now);
        }
    }

    /// Its gun disperses less at its level.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        modifiers.disperse(self.dispersion_factor());
    }

    /// Its level, as its clients are told it.
    fn level(&self) -> u8 {
        self.level.round() as u8
    }

    /// Whether it is at its top level: its shot's damage is decisive, see
    /// [`Shot::decisive`].
    fn at_max_level(&self) -> bool {
        self.level() >= self.def.max_level
    }

    /// What its gun's shot's damage is multiplied by at its level.
    fn damage_factor(&self) -> f32 {
        self.def.damage_factor(self.level())
    }

    /// What its gun's dispersion is multiplied by at its level.
    fn dispersion_factor(&self) -> f32 {
        self.def.dispersion_factor(self.level())
    }

}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::base::battle::ballistics::fixture::shot;
    use crate::res::item_def::ShellKind;

    use super::*;

    /// A Hirschkäfer's: 2 s of delay, then 14 s of heating below 10 km/h, 10 s of
    /// cooling.
    fn stacks() -> GunOverheatStacks {
        GunOverheatStacks::new(OverheatStacksDef {
            max_level: 255,
            gain_time: 1.0,
            heating_time: 14.0,
            cooling_time: 10.0,
            damage_bonus: 1.25,
            aim_bonus: 1.1,
            max_gain_speed: 10.0,
            delay_time: 2.0,
        })
    }

    #[test]
    fn heats_up_while_slow_with_a_shell() {

        let mut stacks = stacks();
        stacks.settle(0.0, 0.0, true);
        assert_eq!(stacks.state, OverheatGainState::Null);

        stacks.start(0.0);
        stacks.settle(1.0, 0.0, false);
        assert_eq!(stacks.state, OverheatGainState::NoShellInChamber);

        // Loaded at 1 s: the delay fills until 3 s, then a step each second.
        stacks.settle(1.0, 0.0, true);
        assert_eq!(stacks.state, OverheatGainState::DelayGain);
        stacks.settle(5.5, 0.0, true);
        assert_eq!(stacks.state, OverheatGainState::StackGain);
        assert_eq!(stacks.level(), (2.0 * 255.0 / 14.0f32).round() as u8);
        assert_eq!(stacks.state_end(), Some(6.0));

        stacks.settle(20.0, 5.0, true);
        assert_eq!(stacks.state, OverheatGainState::ChargeMax);
        assert!(stacks.at_max_level());
        assert!((stacks.damage_factor() - 1.25).abs() < 1e-6);

        let mut shot = Shot::new(1, shot(ShellKind::ArmorPiercing, 120.0, 300.0), Vec3::ZERO, Vec3::X);
        let damage = shot.def.damage_near;
        stacks.fired(&mut shot, 20.0);
        assert!((shot.def.damage_near - damage * 1.25).abs() < 1e-3);
        assert!(shot.decisive);
        assert_eq!((stacks.state, stacks.level()), (OverheatGainState::NoShellInChamber, 0));

    }

    #[test]
    fn cools_down_once_too_fast() {

        let mut stacks = stacks();
        stacks.start(0.0);
        stacks.settle(0.0, 0.0, true);
        stacks.settle(20.0, 0.0, true);
        assert!(stacks.at_max_level());

        // Too fast at 20 s: the delay drains until 22 s, then a step lost each second.
        stacks.settle(20.0, 30.0, true);
        assert_eq!(stacks.state, OverheatGainState::DelayLoss);
        stacks.settle(24.5, 30.0, true);
        assert_eq!(stacks.state, OverheatGainState::StackLoss);
        assert_eq!(stacks.level(), (255.0 - 2.0 * 25.5f32).round() as u8);
        stacks.settle(40.0, 30.0, true);
        assert_eq!((stacks.state, stacks.level()), (OverheatGainState::ChargeMin, 0));

        // Slow again: the delay fills before it heats.
        stacks.settle(40.0, 0.0, true);
        assert_eq!(stacks.state, OverheatGainState::DelayGain);

    }

}
