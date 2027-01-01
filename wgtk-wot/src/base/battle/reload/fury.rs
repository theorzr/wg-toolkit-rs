//! A vehicle's semi-automatic loading, a T803's, see [`BattleFury`].

use wgtk::app::entity::{Audience, EntityRef, Property};
use wgtk::app::base::{Component, Ctx, Registration};
use wgtk::script_dict;

use crate::base::battle::modifier::VehicleModifiers;
use crate::base::battle::gun::TimeInterval;
use crate::base::battle::vehicle::Vehicle;
use crate::res::item_def::BattleFuryDef;
use crate::base::battle::Battle;


/// A vehicle's semi-automatic loading, see [`BattleFuryDef`]: each enemy it hits raises
/// its level, each it destroys more, up to its highest, each level reloading its gun
/// faster; it loses a level each time its definition's duration passes without a hit.
///
/// It is a component of a vehicle of `mechanics/battleFury`: its clients show its level
/// and how long it lasts from it.
#[derive(Debug, Clone)]
pub struct BattleFury {
    /// How it gains, keeps and uses its levels.
    def: BattleFuryDef,
    /// Its level, from 0 to its definition's highest.
    level: u8,
    /// The game time it last gained or lost a level at, its level lasting its
    /// definition's duration from then.
    since: f64,
}

impl Component<Vehicle> for BattleFury {

    const NAME: &'static str = "BattleFuryController";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::ABILITY_STATE);
    }

}

impl BattleFury {

    /// Its level and how long it lasts, see [`BattleFuryState`].
    pub const ABILITY_STATE: Property<Self, BattleFuryState> = Property::new("abilityState");

    /// One of this definition, at level 0.
    pub fn new(def: BattleFuryDef) -> Self {
        Self { def, level: 0, since: 0.0 }
    }

    /// The client driving its `vehicle` has it: it is given it.
    pub fn appear(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {
        ctx.show_component::<Self>(vehicle, Audience::AllClients);
        self.show(ctx, vehicle);
    }

    /// Tell the clients its level, and when it ends, if a client drives its `vehicle`.
    fn show(&self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>) {

        if !ctx.is_component_shown::<Self>(vehicle) {
            return;
        }

        ctx.set(vehicle, Self::ABILITY_STATE, BattleFuryState {
            currentLevel: self.level,
            maxLevel: self.def.max_level,
            timeInterval: TimeInterval::new(self.since, self.ends_at()),
        });

    }

    /// Step it at game time `now`: it loses a level once its level's duration ends, the
    /// next lasting from then, and the clients of its `vehicle` are told. Whether its
    /// level changed, and its gun's reload with it.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64) -> bool {

        if self.level == 0 || now < self.ends_at() {
            return false;
        }

        self.since = self.ends_at();
        self.level -= 1;
        self.show(ctx, vehicle);
        true

    }

    /// The game time its level ends at, without a hit.
    fn ends_at(&self) -> f64 {
        self.since + f64::from(self.def.duration)
    }

    /// Its `vehicle` hit an enemy at game time `now`, destroying it if `killed`: it gains
    /// its definition's levels for a hit, and for a kill, up to its highest, its level
    /// lasting from now, and its clients are told.
    pub fn hit(&mut self, ctx: &mut Ctx<Battle>, vehicle: EntityRef<Vehicle>, now: f64, killed: bool) {
        let kill_gain = if killed { self.def.gain_per_kill } else { 0 };
        let gain = self.def.gain_per_hit.saturating_add(kill_gain);
        self.level = self.level.saturating_add(gain).min(self.def.max_level);
        self.since = now;
        self.show(ctx, vehicle);
    }

    /// Its gun reloads faster at its level, its definition's bonus taken off for each.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {
        modifiers.reload_factor *= 1.0 - self.def.reload_bonus * f32::from(self.level);
    }

}

script_dict! {
    /// `BATTLE_FURY_STATE`: a semi-automatic loading's level, and how long it lasts.
    #[derive(Debug, Clone)]
    pub struct BattleFuryState {
        /// Its level.
        pub currentLevel: u8,
        /// Its highest level.
        pub maxLevel: u8,
        /// When its level started and ends, see [`TimeInterval`].
        pub timeInterval: TimeInterval,
    }
}
