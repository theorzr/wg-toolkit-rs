//! A vehicle's rocket boosters, see [`RocketBoosters`].

use tracing::{debug, info};
use glam::Vec3;

use wgtk::app::entity::{Audience, CellMethod, EntityRef, Method, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::replication::{rockets_first_id, ReplicatedRockets};
use crate::base::battle::physics::{HullThrust, MovementFlags};
use crate::base::battle::modifier::VehicleModifiers;
use crate::res::item_def::RocketAccelerationDef;
use crate::res::item_descr::IntCompactDescr;
use crate::base::battle::step::VehicleStep;
use crate::base::battle::vehicle::Vehicle;
use crate::base::battle::Battle;


/// Where a vehicle's rocket boosters are, numbered as the clients know them,
/// `ROCKET_ACCELERATION_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RocketBoostersState {
    /// Before the battle starts.
    NotRunning = 0,
    /// Deploying as the battle starts.
    Deploying = 1,
    /// Reloading, once burnt out.
    Preparing = 2,
    /// Ready to light.
    Ready = 3,
    /// Burning.
    Active = 4,
    /// Out of use, the vehicle destroyed.
    Disabled = 5,
    /// Spent, lit as many times as they light.
    Empty = 6,
}

/// Which rockets of a vehicle's staged jet boosters burn, numbered as the clients know
/// them, `AcceleratorStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JetBoostersSides {
    /// None: they don't burn, or its driver backs or leaves it.
    None = 0,
    /// The left one, which turns it right.
    Left = 1,
    /// The right one, which turns it left.
    Right = 2,
    /// Both, which drive it forward.
    Both = 3,
}

/// A vehicle's rocket boosters, see [`RocketAccelerationDef`]: deployed as the battle
/// starts, then lit, burning a while, reloading, until spent. They can't be put out.
///
/// They are what the vehicle's component runs, [`RocketAccelerationController`], or
/// [`StagedJetBoostersController`] for staged ones, which tells its clients of them.
#[derive(Debug)]
pub struct RocketBoosters {
    /// What they are.
    def: RocketAccelerationDef,
    /// Where they are.
    state: RocketBoostersState,
    /// The game time their state started at.
    since: f64,
    /// The game time their state ends at, if it does.
    until: Option<f64>,
    /// How many times they light still, none for no end.
    uses: Option<u8>,
}

impl RocketBoosters {

    /// Boosters of this definition, not running before the battle starts.
    pub fn new(def: RocketAccelerationDef) -> Self {
        let uses = def.uses;
        Self {
            def,
            state: RocketBoostersState::NotRunning,
            since: 0.0,
            until: None,
            uses,
        }
    }

    /// Light them, if they are ready, see [`Self::light`]: their vehicle moves as they have
    /// it, pushed from its next step. Whether they lit.
    fn try_light(&mut self, step: &mut VehicleStep) -> bool {

        let entity_id = step.vehicle.entity_id();
        if !step.fights() {
            debug!(%entity_id, "Refused rocket boosters: the battle is not on, or the vehicle is destroyed");
            return false;
        }

        if !self.light(step.now) {
            debug!(%entity_id, state = ?self.state, "Refused rocket boosters: they are not ready");
            return false;
        }

        info!(%entity_id, uses = ?self.uses, "Lit the rocket boosters");
        step.modifiers_changed = true;
        true

    }

    /// Step them, see [`Self::advance`]: out of use once their vehicle is destroyed, they
    /// push it as they light, within its speed limits, it moving as they have it once they
    /// change state. Whether they did.
    fn step(&mut self, step: &mut VehicleStep) -> bool {

        let changed = if step.alive {
            self.advance(step.now, step.fighting)
        } else {
            self.disable(step.now)
        };

        let hull = &mut step.driven.hull;
        let push_def = &self.def.push_def;
        let pushing = self.pushing(step.now) && push_def.pushes_at(hull.speed);
        hull.thrust = pushing.then(|| HullThrust {
            force: Vec3::Z * push_def.force,
            point: push_def.point,
        });

        if changed {
            debug!(entity_id = %step.vehicle.entity_id(), state = ?self.state, "Changed the rocket boosters' state");
            step.modifiers_changed = true;
        }
        changed

    }

    /// Burning, they make their vehicle stronger and faster forward, but slower backward
    /// and turning.
    fn modify(&self, modifiers: &mut VehicleModifiers) {
        if self.burning() {
            modifiers.mobility_def = self.def.boost_def.boosted(&modifiers.mobility_def);
        }
    }

    /// Whether they burn.
    fn burning(&self) -> bool {
        self.state == RocketBoostersState::Active
    }

    /// Whether they push their vehicle at game time `now`: as they light, for their
    /// push's duration, see [`RocketPushDef`](crate::res::item_def::RocketPushDef).
    fn pushing(&self, now: f64) -> bool {
        self.burning() && now < self.since + f64::from(self.def.push_def.duration)
    }

    /// Bring them to game time `now`, while the battle is `fighting` or not: they deploy
    /// as it starts, are ready once deployed or reloaded, and reload once burnt out,
    /// unless spent. Whether they changed state.
    fn advance(&mut self, now: f64, fighting: bool) -> bool {

        if self.state == RocketBoostersState::NotRunning {
            if !fighting {
                return false;
            }
            self.enter(RocketBoostersState::Deploying, now, Some(self.def.deploy_time));
            return true;
        }

        if self.until.is_none_or(|until| now < until) {
            return false;
        }

        match self.state {
            RocketBoostersState::Deploying |
            RocketBoostersState::Preparing => self.enter(RocketBoostersState::Ready, now, None),
            RocketBoostersState::Active if self.uses == Some(0) => self.enter(RocketBoostersState::Empty, now, None),
            RocketBoostersState::Active => self.enter(RocketBoostersState::Preparing, now, Some(self.def.reload_time)),
            _ => return false,
        }
        true

    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends.
    fn enter(&mut self, state: RocketBoostersState, now: f64, time: Option<f32>) {
        self.state = state;
        self.since = now;
        self.until = time.map(|time| now + f64::from(time));
    }

    /// Light them at game time `now`, if they are ready: they burn their definition's
    /// duration, one use fewer. Whether they lit.
    fn light(&mut self, now: f64) -> bool {

        if self.state != RocketBoostersState::Ready {
            return false;
        }

        self.uses = self.uses.map(|uses| uses.saturating_sub(1));
        self.enter(RocketBoostersState::Active, now, Some(self.def.duration));
        true

    }

    /// Put them out of use at game time `now`, their vehicle destroyed. Whether they
    /// changed state.
    fn disable(&mut self, now: f64) -> bool {

        if self.state == RocketBoostersState::Disabled {
            return false;
        }

        self.enter(RocketBoostersState::Disabled, now, None);
        true

    }

    /// Where they are as the clients see it: their state, the time it ends at and how
    /// long it lasts, and how many times they light still.
    fn status(&self) -> RocketAccelerationStateStatus {
        let time = self.until.map_or(0.0, |until| until - self.since);
        RocketAccelerationStateStatus {
            status: self.state as u8,
            endTime: self.until.unwrap_or(0.0) as f32,
            timeLeft: time.round() as u16,
            reuseCount: self.uses.map_or(-1, |uses| uses.min(i8::MAX as u8) as i8),
        }
    }

}

/// The rocket boosters of a vehicle tagged `rocketAcceleration`: the client lights
/// them through it, and shows them and their flames from it.
#[derive(Debug)]
pub struct RocketAccelerationController {
    /// The boosters themselves.
    boosters: RocketBoosters,
    /// Its vehicle's type.
    type_descr: IntCompactDescr,
}

impl Component<Vehicle> for RocketAccelerationController {

    const NAME: &'static str = "RocketAccelerationController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::VEH_TYPE_CD)
            .property(Self::STATE_STATUS)
            .on_entity(Self::TRY_ACTIVATE, Self::light);
    }

}

impl RocketAccelerationController {

    /// The vehicle's type, as an integer compact descriptor: the client shows the
    /// boosters' flames, its `mechanicEffects` prefab, only on a vehicle of it.
    pub const VEH_TYPE_CD: Property<Self, u32> = Property::new("vehTypeCD");
    /// Where the boosters are: deploying, ready, burning, reloading or spent.
    pub const STATE_STATUS: Property<Self, Option<RocketAccelerationStateStatus>> = Property::new("stateStatus");
    /// The boosters are to light, sent while they are ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");

    /// The client driving their vehicle lights them.
    fn light(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| {
            if self.boosters.try_light(step) {
                self.show(ctx, step.vehicle);
            }
        });
    }

    /// These boosters, of a vehicle of this type.
    pub fn new(boosters: RocketBoosters, type_descr: IntCompactDescr) -> Self {
        Self { boosters, type_descr }
    }

    /// The client driving their `vehicle` has it: it is given them.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::VEH_TYPE_CD, self.type_descr.to_int() as u32);
        self.show(ctx, vehicle);
    }

    /// Step them, see [`RocketBoosters::step`]: the clients of their vehicle are told where
    /// they are as that changes.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {
        if self.boosters.step(step) {
            self.show(ctx, step.vehicle);
        }
    }

    /// Tell the clients where they are, if a client drives their `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::STATE_STATUS, Some(self.boosters.status()));
        }
    }

    /// Their vehicle moves as they have it, see [`RocketBoosters::modify`].
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        self.boosters.modify(modifiers);
    }

}

/// The staged jet boosters of a vehicle of `mechanics/stagedJetBoosters`: the client
/// lights them through it, and shows them, and which of their rockets burn, from
/// it, on the game object of their replicated prefab it belongs to.
#[derive(Debug)]
pub struct StagedJetBoostersController {
    /// The boosters themselves.
    boosters: RocketBoosters,
    /// Which of their rockets burn, see [`Self::steer`].
    sides: JetBoostersSides,
    /// The network id of the replicated game object it belongs to.
    game_object_id: u32,
    /// Their rockets in their replicated prefab, if they have one.
    replicated_rockets: Option<ReplicatedRockets>,
}

impl Component<Vehicle> for StagedJetBoostersController {

    const NAME: &'static str = "StagedJetBoostersController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .property(Self::GAME_OBJECT_NETWORK_ID)
            .property(Self::STATE_STATUS)
            .property(Self::ACCELERATOR_STATUS)
            .on_entity(Self::TRY_ACTIVATE, Self::light);
    }

}

impl StagedJetBoostersController {

    /// The network id of the replicated game object it belongs to, the
    /// `ReplicableComponent` interface's: their prefab's `normal` one.
    pub const GAME_OBJECT_NETWORK_ID: Property<Self, u32> = Property::new("game_object_network_id");
    /// Where the boosters are: deploying, ready, burning, reloading or spent,
    /// `PHASED_MECHANIC_STATE`, numbered as `ROCKET_ACCELERATION_STATE`.
    pub const STATE_STATUS: Property<Self, Option<RocketAccelerationStateStatus>> = Property::new("stateStatus");
    /// Which of their rockets burn, an `AcceleratorStatus`: none, the left, the
    /// right, or both.
    pub const ACCELERATOR_STATUS: Property<Self, u8> = Property::new("acceleratorStatus");
    /// The boosters are to light, sent while they are ready.
    pub const TRY_ACTIVATE: CellMethod<Self, ()> = Method::cell("tryActivate");

    /// The client driving their vehicle lights them.
    fn light(&mut self, vehicle: &mut Vehicle, ctx: &mut Ctx<Vehicle>) {
        vehicle.command_component(ctx, |_, ctx, step| {
            if self.boosters.try_light(step) {
                self.show(ctx, step.vehicle);
            }
        });
    }

    /// These boosters, of the vehicle of this index in `vehiclesInfo`, with their rockets in
    /// their replicated prefab, if they have one.
    pub fn new(boosters: RocketBoosters, info_index: u32, replicated_rockets: Option<ReplicatedRockets>) -> Self {
        Self {
            boosters,
            sides: JetBoostersSides::None,
            game_object_id: rockets_first_id(info_index) + 2,
            replicated_rockets,
        }
    }

    /// The client driving their `vehicle` has it: it is given them, on their replicated
    /// prefab.
    pub fn appear(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        ctx.set(vehicle, Self::GAME_OBJECT_NETWORK_ID, self.game_object_id);
        self.show(ctx, vehicle);
    }

    /// Step them, see [`RocketBoosters::step`]: their rockets burn as their vehicle is
    /// driven, see [`Self::steer`], and its clients are told where they are, and which
    /// burn, as that changes.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        let changed = self.boosters.step(step);
        let steered = self.steer(step.driven.hull.flags);

        if steered {
            debug!(entity_id = %step.vehicle.entity_id(), sides = ?self.sides, "Changed the burning jet boosters' sides");
        }
        if changed || steered {
            self.show(ctx, step.vehicle);
        }

    }

    /// Have their rockets burn as its driver drives it, by its movement flags: the right one
    /// as it turns left, the left one as it turns right, both as it goes forward, none as it
    /// backs or stands, nor while they don't burn. Whether that changed.
    fn steer(&mut self, flags: MovementFlags) -> bool {

        let sides =
            if !self.boosters.burning() || flags.contains(MovementFlags::BACKWARD) {
                JetBoostersSides::None
            } else if flags.contains(MovementFlags::ROTATE_LEFT) {
                JetBoostersSides::Right
            } else if flags.contains(MovementFlags::ROTATE_RIGHT) {
                JetBoostersSides::Left
            } else if flags.contains(MovementFlags::FORWARD) {
                JetBoostersSides::Both
            } else {
                JetBoostersSides::None
            };

        let changed = sides != self.sides;
        self.sides = sides;
        changed

    }

    /// Tell the clients of their `vehicle` where they are: their rockets active in their
    /// replicated prefab while they burn, and, if a client drives it, their state and which
    /// of their rockets burn.
    fn show(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        let burning = self.boosters.burning();
        if let Some(replicated_rockets) = &mut self.replicated_rockets {
            replicated_rockets.show(ctx, vehicle, burning);
        }

        if ctx.is_component_shown::<Self>(vehicle) {
            ctx.set(vehicle, Self::STATE_STATUS, Some(self.boosters.status()));
            ctx.set(vehicle, Self::ACCELERATOR_STATUS, self.sides as u8);
        }

    }

    /// Their vehicle moves as they have it, see [`RocketBoosters::modify`].
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        self.boosters.modify(modifiers);
    }

}

script_dict! {
    /// `ROCKET_ACCELERATION_STATE_STATUS`: where a vehicle's rocket boosters are.
    #[derive(Debug, Clone)]
    pub struct RocketAccelerationStateStatus {
        /// A `ROCKET_ACCELERATION_STATE`.
        pub status: u8,
        /// The game time its state ends at, 0 for one that doesn't.
        pub endTime: f32,
        /// How long its state lasts in all, in whole seconds, 0 for one that doesn't
        /// end.
        pub timeLeft: u16,
        /// How many times they light still, -1 for no end.
        pub reuseCount: i8,
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::res::item_def::{BoosterMobilityDef, RocketPushDef};

    use super::*;

    /// A BZ-75's boosters: deployed in 5 s, burning 10 s twice, 4 s apart.
    fn boosters() -> RocketBoosters {
        let boosters_def = RocketAccelerationDef {
            staged: false,
            deploy_time: 5.0,
            reload_time: 4.0,
            uses: Some(2),
            duration: 10.0,
            push_def: RocketPushDef {
                force: 70_000.0,
                point: Vec3::new(0.0, -1.7, -2.1),
                duration: 0.5,
                speed_limits: None,
            },
            boost_def: BoosterMobilityDef {
                engine_power: 2.5,
                speed_forward: 1.5,
                speed_backward: 0.1,
                rotation_speed: 0.15,
            },
            prefab: None,
        };
        RocketBoosters::new(boosters_def)
    }

    #[test]
    fn they_deploy_burn_reload_then_are_spent() {

        let mut boosters = boosters();
        assert!(!boosters.advance(1.0, false));
        assert!(!boosters.light(1.0));

        // Deployed 5 s into the battle.
        assert!(boosters.advance(10.0, true));
        assert_eq!(boosters.state, RocketBoostersState::Deploying);
        assert!(!boosters.light(12.0));
        assert!(boosters.advance(15.0, true));
        assert_eq!(boosters.state, RocketBoostersState::Ready);

        // Lit, they push half a second and burn ten, then reload four.
        assert!(boosters.light(20.0));
        assert!(boosters.pushing(20.4) && !boosters.pushing(20.5));
        assert!(boosters.burning() && !boosters.light(21.0));
        assert_eq!(boosters.status().reuseCount, 1);
        assert!(!boosters.advance(29.9, true));
        assert!(boosters.advance(30.0, true));
        assert_eq!(boosters.state, RocketBoostersState::Preparing);
        assert_eq!(boosters.status().timeLeft, 4);
        assert!(boosters.advance(34.0, true));

        // The last use spends them.
        assert!(boosters.light(40.0));
        assert!(boosters.advance(50.0, true));
        assert_eq!(boosters.state, RocketBoostersState::Empty);
        assert!(!boosters.advance(100.0, true) && !boosters.light(100.0));

    }

    #[test]
    fn staged_ones_burn_as_driven() {

        let mut staged = StagedJetBoostersController::new(boosters(), 0, None);
        assert!(staged.boosters.advance(10.0, true) && staged.boosters.advance(15.0, true));
        assert!(!staged.steer(MovementFlags::FORWARD));

        // Burning: forward both, turning the other side, backing none.
        assert!(staged.boosters.light(20.0));
        assert!(staged.steer(MovementFlags::FORWARD));
        assert_eq!(staged.sides, JetBoostersSides::Both);
        assert!(staged.steer(MovementFlags::FORWARD | MovementFlags::ROTATE_LEFT));
        assert_eq!(staged.sides, JetBoostersSides::Right);
        assert!(staged.steer(MovementFlags::ROTATE_RIGHT));
        assert_eq!(staged.sides, JetBoostersSides::Left);
        assert!(staged.steer(MovementFlags::BACKWARD | MovementFlags::ROTATE_RIGHT));
        assert_eq!(staged.sides, JetBoostersSides::None);

        // Burnt out, none.
        assert!(staged.steer(MovementFlags::FORWARD));
        assert!(staged.boosters.advance(30.0, true));
        assert!(staged.steer(MovementFlags::FORWARD));
        assert_eq!(staged.sides, JetBoostersSides::None);

    }

}
