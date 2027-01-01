//! A vehicle's laser target designator, see [`TargetDesignator`].
//!
//! ```text
//! state      ends at                                          then
//! (none)     the battle fighting                              Cooldown, its deploy time
//! Cooldown   its deploy or cooldown time over                 Ready
//! Ready      its client switches it on                        Active
//! Active     its vehicle fires                                Cooldown, its cooldown time
//! ```
//!
//! The shot fired while it is active marks the enemy it hits, see the battle's `hit`:
//! one its team spots then is marked and kept spotted, and takes more damage from shells,
//! see [`TargetDesignatorMark`]; a hidden one is shown to its team where it was hit, see
//! the `team_info` module.

use tracing::{debug, info};

use wgtk::app::entity::{Audience, CellMethod, EntityId, EntityRef, Method, Property};
use wgtk::app::base::{Component, ComponentGuard, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::ballistics::shot::Shot;
use crate::res::item_def::TargetDesignatorDef;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


/// Where a vehicle's laser target designator is, numbered as the clients know them,
/// `TARGET_DESIGNATOR_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetDesignatorStage {
    /// Ready to be switched on.
    Ready = 0,
    /// Switched on: its vehicle's next shot marks the enemy it hits.
    Active = 1,
    /// Deploying as the battle starts, or cooling down after its shot.
    Cooldown = 2,
}

/// A vehicle's laser target designator, see the module's documentation.
///
/// It is a component of a vehicle of `mechanics/targetDesignator`: its client switches it
/// on through it, and its clients show it from it.
#[derive(Debug, Clone)]
pub struct TargetDesignator {
    /// What it is.
    def: TargetDesignatorDef,
    /// Where it is, none before the battle fights.
    state: Option<TargetDesignatorStage>,
    /// The game time its state started at.
    since: f64,
    /// The game time its state ends at, if it does.
    until: Option<f64>,
}

impl Component<Vehicle> for TargetDesignator {

    const NAME: &'static str = "TargetDesignatorController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::ABILITY_STATE)
            .on_entity(Self::TRY_ACTIVATE, Self::switch_on);
    }

}

impl TargetDesignator {

    /// Where it is, none before the battle starts, see
    /// [`TargetDesignatorState`].
    pub const ABILITY_STATE: Property<Self, Option<TargetDesignatorState>> = Property::new("abilityState");
    /// The designator is to mark the next shot's target, sent while it is
    /// ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");

    /// The client driving its vehicle switches it on.
    fn switch_on(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| self.try_activate(ctx, step));
    }

    /// Switch it on, if it is ready, see [`Self::activate`]: its vehicle's clients are told.
    fn try_activate(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        let entity_id = step.vehicle.entity_id();
        if !step.fights() {
            debug!(%entity_id, "Refused a laser target designator: the battle is not on, or the vehicle is destroyed");
            return;
        }

        if !self.activate(step.now) {
            debug!(%entity_id, state = ?self.state, "Refused a laser target designator: not ready");
            return;
        }

        info!(%entity_id, "Switched the laser target designator on");
        self.show(ctx, step.vehicle);

    }

    /// A designator of this definition, not deployed before the battle fights.
    pub fn new(def: TargetDesignatorDef) -> Self {
        Self {
            def,
            state: None,
            since: 0.0,
            until: None,
        }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle);
    }

    /// Tell the clients where it is, if a client drives its `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::ABILITY_STATE, self.ability_state());
        }
    }

    /// Step it, its vehicle alive, see [`Self::advance`]: its clients are told once it changes
    /// state.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {
        if step.alive && self.advance(step.now, step.fighting) {
            debug!(entity_id = %step.vehicle.entity_id(), state = ?self.state, "Changed the laser target designator's state");
            self.show(ctx, step.vehicle);
        }
    }

    /// Its `vehicle` fired these shells at game time `now`: if it was on, they mark the enemy
    /// they hit, see [`Self::fired`], and its clients are told it cools down.
    pub fn mark_shots(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, shots: &mut [Shot], now: f64) {

        if !self.fired(now) {
            return;
        }

        for shot in shots.iter_mut() {
            shot.designating = true;
        }
        info!(entity_id = %vehicle.entity_id(), "Fired a designating shell");
        self.show(ctx, vehicle);

    }

    /// How long its shot shows its team an enemy it hits hidden, in seconds.
    pub fn unspotted_mark_time(&self) -> f32 {
        self.def.unspotted_mark_time
    }

    /// Bring it to game time `now`, while the battle is `fighting` or not: it deploys as
    /// it starts, then is ready once cooled down. Whether it changed state.
    fn advance(&mut self, now: f64, fighting: bool) -> bool {

        if self.state.is_none() {
            if !fighting {
                return false;
            }
            self.enter(TargetDesignatorStage::Cooldown, now, Some(f64::from(self.def.deploy_time)));
            return true;
        }

        let Some(until) = self.until.filter(|&until| now >= until) else {
            return false;
        };

        // Only a cooldown ends on its own: ready as it ends, however late the step.
        self.enter(TargetDesignatorStage::Ready, until, None);
        true

    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends.
    fn enter(&mut self, state: TargetDesignatorStage, now: f64, time: Option<f64>) {
        self.state = Some(state);
        self.since = now;
        self.until = time.map(|time| now + time);
    }

    /// Switch it on at game time `now`, if it is ready: its vehicle's next shot marks.
    /// Whether it did.
    fn activate(&mut self, now: f64) -> bool {

        if self.state != Some(TargetDesignatorStage::Ready) {
            return false;
        }

        self.enter(TargetDesignatorStage::Active, now, None);
        true

    }

    /// Its vehicle fired at game time `now`: if it was on, the shot marks, and it cools
    /// down. Whether the shot marks.
    fn fired(&mut self, now: f64) -> bool {

        if self.state != Some(TargetDesignatorStage::Active) {
            return false;
        }

        self.enter(TargetDesignatorStage::Cooldown, now, Some(f64::from(self.def.cooldown_time)));
        true

    }

    /// Where it is as the clients see it, none before the battle fights: its state, and
    /// the game times it started and ends at.
    fn ability_state(&self) -> Option<TargetDesignatorState> {
        let state = self.state?;
        Some(TargetDesignatorState {
            state: state as u8,
            startTime: self.since as f32,
            endTime: self.until.unwrap_or(0.0) as f32,
        })
    }

    /// The mark its shot leaves at game time `now` on an enemy spotted as it hits, by
    /// its vehicle `creator_id`, see [`TargetDesignatorMark`].
    pub fn spotted_mark(&self, creator_id: EntityId, now: f64) -> TargetDesignatorMark {
        TargetDesignatorMark {
            creator_id,
            since: now,
            until: now + f64::from(self.def.spotted_mark_time),
            damage_income_factor: self.def.damage_income_factor,
        }
    }

}

script_dict! {
    /// `TARGET_DESIGNATOR_STATE`: where a vehicle's laser target designator is.
    #[derive(Debug, Clone)]
    pub struct TargetDesignatorState {
        /// A `TARGET_DESIGNATOR_STATE`.
        pub state: u8,
        /// The game time its state started at.
        pub startTime: f32,
        /// The game time its state ends at, 0 for one that doesn't.
        pub endTime: f32,
    }
}

/// A vehicle's mark by a laser target designator's shot, which hit it spotted: its
/// enemies keep spotting it, and it takes more damage from shells, until it ends.
#[derive(Debug, Clone, Copy)]
pub struct TargetDesignatorMark {
    /// The vehicle whose shot marked it.
    pub creator_id: EntityId,
    /// The game time it was marked at.
    pub since: f64,
    /// The game time its mark ends at.
    pub until: f64,
    /// What the damage of the shells it takes is multiplied by meanwhile.
    pub damage_income_factor: f32,
}

/// A vehicle as enemy laser target designators' shots marked it: by the last that hit it
/// spotted, and by the last that hit it hidden.
///
/// It is a component of the vehicle from the first one on: every client shows the marker
/// of a spotted one, and the vehicle's own client a hidden one's warning.
#[derive(Debug, Default)]
pub struct DesignatedTarget {
    /// Its mark by a shot that hit it spotted, while it lasts.
    mark: Option<TargetDesignatorMark>,
    /// The game time its enemies stop being shown where a shot hit it hidden, while they
    /// are shown it.
    unspotted_until: Option<f64>,
}

impl Component<Vehicle> for DesignatedTarget {

    const NAME: &'static str = "TargetDesignatorTargetController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::SPOTTED_MARKER)
            .property(Self::HAS_UNSPOTTED_INDICATOR);
    }

}

impl DesignatedTarget {

    /// Its mark as a spotted vehicle, none once over, see
    /// [`TargetDesignatorSpottedMarker`].
    pub const SPOTTED_MARKER: Property<Self, Option<TargetDesignatorSpottedMarker>> = Property::new("spottedMarker");
    /// Whether it is shown to its enemies where a shot hit it hidden, which its
    /// own client warns of, as its `MY_VEHICLE` level of detail.
    pub const HAS_UNSPOTTED_INDICATOR: Property<Self, bool> = Property::new("hasUnspottedIndicator");

    /// A shot hit the `vehicle` spotted: it is marked, its clients told.
    pub fn mark_spotted(ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, mark: TargetDesignatorMark) {

        let Some(mut designated_target) = Self::of(ctx, vehicle) else { return };
        designated_target.mark = Some(mark);

        ctx.set(vehicle, Self::SPOTTED_MARKER, Some(TargetDesignatorSpottedMarker {
            creatorID: mark.creator_id,
            startTime: mark.since as f32,
            endTime: mark.until as f32,
        }));

    }

    /// A shot hit the `vehicle` hidden: its enemies are shown where until game time `until`,
    /// which its own client warns of.
    pub fn mark_hidden(ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, until: f64) {

        let Some(mut designated_target) = Self::of(ctx, vehicle) else { return };
        designated_target.unspotted_until = Some(until);

        ctx.set(vehicle, Self::HAS_UNSPOTTED_INDICATOR, true);

    }

    /// That of the `vehicle`, which is given it the first time it is marked.
    fn of(ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) -> Option<ComponentGuard<Self>> {

        if !ctx.is_component_shown::<Self>(vehicle) {
            ctx.add_component(vehicle, Self::default());
            ctx.show_component::<Self>(vehicle, Audience::AllClients);
            ctx.set(vehicle, Self::SPOTTED_MARKER, None);
            ctx.set(vehicle, Self::HAS_UNSPOTTED_INDICATOR, false);
        }

        ctx.component::<Self>(vehicle)

    }

    /// Step it: its marks end once over, or once its vehicle is destroyed, its clients told.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {
        if self.mark.take_if(|mark| !step.alive || step.now >= mark.until).is_some() {
            ctx.set(step.vehicle, Self::SPOTTED_MARKER, None);
        }
        if self.unspotted_until.take_if(|until| !step.alive || step.now >= *until).is_some() {
            ctx.set(step.vehicle, Self::HAS_UNSPOTTED_INDICATOR, false);
        }
    }

    /// What the damage of the shells it takes at game time `now` is multiplied by: its
    /// mark's factor while it lasts, else 1.
    pub fn damage_income_factor(&self, now: f64) -> f32 {
        self.mark
            .filter(|mark| now < mark.until)
            .map_or(1.0, |mark| mark.damage_income_factor)
    }

}

script_dict! {
    /// `TARGET_DESIGNATOR_SPOTTED_MARKER`: a vehicle's mark as a spotted vehicle.
    #[derive(Debug, Clone)]
    pub struct TargetDesignatorSpottedMarker {
        /// The vehicle whose shot marked it.
        pub creatorID: EntityId,
        /// The game time it was marked at.
        pub startTime: f32,
        /// The game time its mark ends at.
        pub endTime: f32,
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A Borkenkäfer's designator.
    fn designator() -> TargetDesignator {
        TargetDesignator::new(TargetDesignatorDef {
            deploy_time: 60.0,
            cooldown_time: 25.0,
            spotted_mark_time: 10.0,
            unspotted_mark_time: 7.0,
            damage_income_factor: 1.1,
        })
    }

    #[test]
    fn it_deploys_marks_its_next_shot_and_cools_down() {

        let mut designator = designator();
        assert!(!designator.advance(1.0, false));
        assert!(designator.ability_state().is_none());
        assert!(designator.advance(10.0, true));
        assert_eq!(designator.ability_state().unwrap().endTime, 70.0);
        assert!(!designator.activate(20.0));
        assert!(!designator.fired(21.0));

        assert!(designator.advance(70.5, true));
        assert_eq!(designator.ability_state().unwrap().state, TargetDesignatorStage::Ready as u8);
        assert!(designator.activate(80.0));
        assert!(!designator.advance(200.0, true));
        assert!(designator.fired(200.0));
        assert!(!designator.fired(201.0));
        assert_eq!(designator.ability_state().unwrap().endTime, 225.0);

    }

}
