//! The consumables of a vehicle in a battle, see [`Consumables`].

use tracing::info;

use wgtk::app::entity::EntityRef;
use wgtk::app::base::Ctx;

use crate::res::consumable::{ConsumableDef, ConsumableKind};
use crate::res::item_descr::IntCompactDescr;

use super::own_vehicle::{OwnVehicle, VehicleAmmo};
use super::modifier::VehicleModifiers;
use super::step::VehicleStep;
use super::vehicle::Vehicle;
use super::gun::Gun;
use super::Battle;


/// How many times a consumable can be used in a battle, each use taking one: as many as the client is told when it has
/// no limit, as captured.
const UNLIMITED_USES: u16 = u16::MAX;

/// The level of a crew member fully trained, `MAX_SKILL_LEVEL`, which our crews all fight as.
const TRAINED_LEVEL: f32 = 100.0;

/// The share of its commander's level that the rest of a crew has more, from `COMMANDER_ADDITION_RATIO`.
const COMMANDER_ADDITION: f32 = 0.1;

/// What a crew member does of its vehicle's own at no level, then what each whole training adds to it, as
/// `VehicleDescrCrew` has them.
const CREW_EFFICIENCY: [f32; 2] = [0.57, 0.43];

/// Where a consumable is, numbered as the client knows it, `EQUIPMENT_STAGES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumableStage {
    /// It can be used.
    Ready = 3,
    /// It was used, and can't be again yet.
    Cooldown = 6,
}

/// The consumables that a vehicle carries, each used as many times as its player wants, but for its cooldown after each.
/// Its own client has them in its `vehicleAmmoList`, after its shells, and is told of the one that changed alone.
///
/// ```text
///   Ready ──used──▶ Cooldown ──its cooldown later──▶ Ready
/// ```
///
/// What using one does is its vehicle's, see [`Vehicle::use_consumable`]. The passive ones, its fuel and its crew's bonus,
/// stay ready: they change their vehicle for the whole battle, see [`Self::modify`], which uses them as it starts, see
/// [`Self::use_passive`]. Those used are only taken from its garage once the battle is over, see [`Self::used_descrs`].
#[derive(Debug, Default)]
pub struct Consumables {
    /// Each of them, in the order of its slots.
    consumables: Vec<Consumable>,
}

/// A consumable that a vehicle carries, see [`Consumables`].
#[derive(Debug)]
pub struct Consumable {
    /// Which one, and what it does.
    def: ConsumableDef,
    /// How many uses of it are left.
    uses_left: u16,
    /// Whether it was used in this battle, once or more.
    used: bool,
    /// The game time its cooldown ends at, if it was used.
    cooldown_end: Option<f64>,
}

impl Consumables {

    /// Those of these definitions, ready.
    pub fn new(defs: Vec<ConsumableDef>) -> Self {
        Self {
            consumables: defs.into_iter()
                .map(Consumable::new)
                .collect(),
        }
    }

    /// Each of them, in the order of its slots.
    pub fn iter(&self) -> impl Iterator<Item = &Consumable> {
        self.consumables.iter()
    }

    /// What the speed of the crew's repairs is multiplied by, its vehicle carrying them.
    pub fn repair_speed_factor(&self) -> f32 {
        self.iter().map(|consumable| consumable.def.repair_speed_factor).product()
    }

    /// What the length of the crew's stuns is multiplied by, its vehicle carrying them.
    pub fn stun_duration_factor(&self) -> f32 {
        self.iter().map(|consumable| consumable.def.stun_duration_factor).product()
    }

    /// What the chance of the engine to catch fire is multiplied by, its vehicle carrying them.
    pub fn fire_chance_factor(&self) -> f32 {
        self.iter().map(|consumable| consumable.def.fire_chance_factor).product()
    }

    /// What the view range is multiplied by, the commander seeing farther with a crew bonus.
    pub fn view_range_factor(&self) -> f32 {
        crew_efficiency(TRAINED_LEVEL + self.crew_level_increase()) / crew_efficiency(TRAINED_LEVEL)
    }

    /// Their vehicle has a stronger engine and a faster turret with a fuel, and its crew does everything better with a
    /// crew bonus: its driver turns it faster, the ground holding it back less, its gunner aims faster and better, and its
    /// loader reloads faster. Each member is taken to have a single role.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        // The commander's own bonus adds to the others' too.
        let own_level = TRAINED_LEVEL * (1.0 + COMMANDER_ADDITION);
        let level_increase = self.crew_level_increase() * (1.0 + COMMANDER_ADDITION);
        let crew_factor = crew_efficiency(own_level + level_increase) / crew_efficiency(own_level);

        for consumable in self.iter() {
            modifiers.mobility_def.engine_power *= consumable.def.engine_power_factor;
            modifiers.aiming_def.turret_rotation_speed *= consumable.def.turret_speed_factor;
        }

        for speed in &mut modifiers.mobility_def.rotation_speed {
            *speed *= crew_factor;
        }
        
        for friction in &mut modifiers.mobility_def.rolling_friction {
            *friction /= crew_factor;
        }

        modifiers.aiming_def.turret_rotation_speed *= crew_factor;
        modifiers.aiming_def.gun_rotation_speed *= crew_factor;
        modifiers.aiming_def.aiming_time /= crew_factor;
        modifiers.disperse(1.0 / crew_factor);
        modifiers.reload_factor /= crew_factor;

    }

    /// The levels that the whole crew has more, its vehicle carrying them.
    fn crew_level_increase(&self) -> f32 {
        self.iter().map(|consumable| consumable.def.crew_level_increase).sum()
    }

    /// Their battle starts fighting: the passive ones are used.
    pub fn use_passive(&mut self) {
        for consumable in &mut self.consumables {
            consumable.used |= consumable.def.kind.is_passive();
        }
    }

    /// Those that their battle used up, to be taken from the garage of their vehicle: each once however many times it was
    /// used, and never those built in it.
    pub fn used_descrs(&self) -> impl Iterator<Item = IntCompactDescr> {
        self.iter()
            .filter(|consumable| consumable.used && !consumable.def.builtin)
            .map(|consumable| consumable.def.compact_descr)
    }

    /// What using the one with this id does, if its vehicle carries it and it is ready.
    pub fn ready_kind(&self, consumable_id: u16) -> Option<ConsumableKind> {
        self.iter()
            .find(|consumable| consumable.def.compact_descr.id == consumable_id)
            .filter(|consumable| consumable.stage() == ConsumableStage::Ready)
            .map(|consumable| consumable.def.kind)
    }

    /// The id of the extinguisher that puts out a fire on its own, if its vehicle carries one and it is ready.
    pub fn ready_automatic_extinguisher_id(&self) -> Option<u16> {
        self.iter()
            .find(|consumable| {
                let def = &consumable.def;
                def.kind == ConsumableKind::Extinguisher && def.automatic && consumable.stage() == ConsumableStage::Ready
            })
            .map(|consumable| consumable.def.compact_descr.id)
    }

    /// The one with this id was used: its cooldown starts, as the client of its vehicle, with this `gun`, is told.
    pub fn used(&mut self, ctx: &mut Ctx<Battle>, step: &VehicleStep, gun: &Gun, consumable_id: u16) {
        for (slot_index, consumable) in self.consumables.iter_mut().enumerate() {
            if consumable.def.compact_descr.id == consumable_id {
                consumable.start_cooldown(step.now);
                show(ctx, step.vehicle, gun, slot_index, consumable, ConsumableStage::Ready);
            }
        }
    }

    /// Step them: those whose cooldown is over are ready again, as the client of their vehicle, with this `gun`, is told.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, step: &VehicleStep, gun: &Gun) {
        for (slot_index, consumable) in self.consumables.iter_mut().enumerate() {
            if consumable.end_cooldown(step.now) {
                let entity_id = step.vehicle.entity_id();
                info!(%entity_id, consumable = ?consumable.def.kind, "Readied a vehicle's consumable");
                show(ctx, step.vehicle, gun, slot_index, consumable, ConsumableStage::Cooldown);
            }
        }
    }

}

impl Consumable {

    /// One of this definition, ready.
    fn new(def: ConsumableDef) -> Self {
        Self {
            def,
            uses_left: UNLIMITED_USES,
            used: false,
            cooldown_end: None,
        }
    }

    /// Which one it is, and what it does.
    pub fn def(&self) -> &ConsumableDef {
        &self.def
    }

    /// How many uses of it are left.
    pub fn uses_left(&self) -> u16 {
        self.uses_left
    }

    /// The game time its cooldown ends at, if it was used.
    pub fn cooldown_end(&self) -> Option<f64> {
        self.cooldown_end
    }

    /// Where it is.
    pub fn stage(&self) -> ConsumableStage {
        if self.cooldown_end.is_some() { ConsumableStage::Cooldown } else { ConsumableStage::Ready }
    }

    /// It is used at game time `now`.
    fn start_cooldown(&mut self, now: f64) {
        self.uses_left = self.uses_left.saturating_sub(1);
        self.used = true;
        self.cooldown_end = Some(now + f64::from(self.def.cooldown));
    }

    /// End its cooldown if it is over at game time `now`. Whether it just was.
    fn end_cooldown(&mut self, now: f64) -> bool {
        self.cooldown_end.take_if(|end| *end <= now).is_some()
    }

}

/// What a crew member of this level does of its vehicle's own, 1 once fully trained.
fn crew_efficiency(level: f32) -> f32 {
    let [untrained, training] = CREW_EFFICIENCY;
    untrained + training * level / TRAINED_LEVEL
}

/// Tell the client driving this `vehicle`, with this `gun`, if one does, how the consumable of this slot is, coming from
/// this stage.
fn show(
    ctx: &mut Ctx<Battle>,
    vehicle: EntityRef<Vehicle>,
    gun: &Gun,
    slot_index: usize,
    consumable: &Consumable,
    previous_stage: ConsumableStage,
) {
    if ctx.is_component_shown::<OwnVehicle>(vehicle) {
        let ammo_index = gun.ammo_state().count() + slot_index;
        let ammo = VehicleAmmo::of_consumable(consumable, previous_stage);
        ctx.set(vehicle, OwnVehicle::VEHICLE_AMMO_LIST.at(ammo_index), ammo);
    }
}

#[cfg(test)]
mod tests {

    use crate::base::battle::physics::fixture::{chieftain_aiming, chieftain_mobility};
    use crate::res::consumable::ConsumableFilter;

    use super::*;

    /// A consumable of this kind and descriptor that does nothing by being carried.
    fn plain_def(descr: i64, kind: ConsumableKind) -> ConsumableDef {
        ConsumableDef {
            compact_descr: IntCompactDescr::from_int(descr).unwrap(),
            kind,
            filter: ConsumableFilter::Any,
            builtin: false,
            cooldown: 0.0,
            repair_speed_factor: 1.0,
            stun_duration_factor: 1.0,
            fire_chance_factor: 1.0,
            automatic: false,
            engine_power_factor: 1.0,
            turret_speed_factor: 1.0,
            crew_level_increase: 0.0,
        }
    }

    /// A large repair kit is ready until used, then again a minute later, one use less, told as the captured server does.
    #[test]
    fn cooldown() {

        let mut consumables = Consumables::new(vec![ConsumableDef {
            cooldown: 60.0,
            repair_speed_factor: 1.1,
            ..plain_def(1531, ConsumableKind::RepairKit)
        }]);

        assert_eq!(consumables.ready_kind(5), Some(ConsumableKind::RepairKit));
        assert_eq!(consumables.ready_kind(3), None);
        assert_eq!(consumables.used_descrs().count(), 0);
        assert_eq!((consumables.repair_speed_factor(), consumables.stun_duration_factor()), (1.1, 1.0));

        let consumable = &mut consumables.consumables[0];
        consumable.start_cooldown(100.0);
        assert!(!consumable.end_cooldown(159.9));
        let ammo = VehicleAmmo::of_consumable(consumable, ConsumableStage::Ready);
        assert_eq!((ammo.compactDescr, ammo.quantity, ammo.quantityInClip, ammo.previousStage), (1531, 65534, 6, 3));
        assert_eq!((ammo.endTime, ammo.totalTime), (160.0, 60));
        assert_eq!(consumables.ready_kind(5), None);

        let consumable = &mut consumables.consumables[0];
        assert!(consumable.end_cooldown(160.0) && !consumable.end_cooldown(160.1));
        let ammo = VehicleAmmo::of_consumable(consumable, ConsumableStage::Cooldown);
        assert_eq!((ammo.quantity, ammo.quantityInClip, ammo.previousStage), (65534, 3, 6));
        assert_eq!((ammo.endTime, ammo.totalTime), (0.0, 60));
        assert_eq!(consumables.ready_kind(5), Some(ConsumableKind::RepairKit));

        // Used again, it is still taken once from the garage, but one built in its vehicle never is.
        consumables.consumables[0].start_cooldown(170.0);
        assert_eq!(consumables.used_descrs().collect::<Vec<_>>(), [IntCompactDescr::from_int(1531).unwrap()]);
        consumables.consumables[0].def.builtin = true;
        assert_eq!(consumables.used_descrs().count(), 0);

    }

    /// An automatic extinguisher is the one used on its own, while it is ready, a manual one never, and the engine catches
    /// fire less often with it.
    #[test]
    fn automatic_extinguisher() {

        let manual_def = plain_def(251, ConsumableKind::Extinguisher);
        let automatic_def = ConsumableDef {
            cooldown: 60.0,
            fire_chance_factor: 0.9,
            automatic: true,
            ..plain_def(507, ConsumableKind::Extinguisher)
        };

        let manual = Consumables::new(vec![manual_def.clone()]);
        assert_eq!((manual.ready_automatic_extinguisher_id(), manual.fire_chance_factor()), (None, 1.0));

        let mut both = Consumables::new(vec![manual_def, automatic_def]);
        assert_eq!((both.ready_automatic_extinguisher_id(), both.fire_chance_factor()), (Some(1), 0.9));
        both.consumables[1].start_cooldown(100.0);
        assert_eq!((both.ready_automatic_extinguisher_id(), both.fire_chance_factor()), (None, 0.9));

    }

    /// An excellent fuel makes the engine and the turret 10 % better, and a crew bonus of 10 levels all that the crew
    /// does about 4.5 %, its commander's view 4.3 %. Both are used up by a battle, a repair kit isn't.
    #[test]
    fn passive() {

        let own = VehicleModifiers::new(chieftain_mobility(), chieftain_aiming());
        let fuel_def = ConsumableDef {
            engine_power_factor: 1.1,
            turret_speed_factor: 1.1,
            ..plain_def(17147, ConsumableKind::Fuel)
        };
        let bonus_def = ConsumableDef { crew_level_increase: 10.0, ..plain_def(2555, ConsumableKind::CrewBonus) };
        let kit_def = plain_def(1531, ConsumableKind::RepairKit);

        let mut unchanged = own.clone();
        let kits = Consumables::new(vec![kit_def.clone()]);
        kits.modify(&mut unchanged);
        assert_eq!((unchanged.reload_factor, unchanged.client_dispersion_factor), (1.0, 1.0));
        assert_eq!(kits.view_range_factor(), 1.0);

        let mut modified = own.clone();
        let mut consumables = Consumables::new(vec![fuel_def, kit_def, bonus_def]);
        consumables.modify(&mut modified);

        let crew_factor = 1.0903 / 1.043;
        for (factor, expected) in [
            (modified.mobility_def.engine_power / own.mobility_def.engine_power, 1.1),
            (modified.mobility_def.rotation_speed[0] / own.mobility_def.rotation_speed[0], crew_factor),
            (modified.mobility_def.rolling_friction[1] / own.mobility_def.rolling_friction[1], 1.0 / crew_factor),
            (modified.aiming_def.turret_rotation_speed / own.aiming_def.turret_rotation_speed, 1.1 * crew_factor),
            (modified.aiming_def.gun_rotation_speed / own.aiming_def.gun_rotation_speed, crew_factor),
            (modified.aiming_def.aiming_time / own.aiming_def.aiming_time, 1.0 / crew_factor),
            (modified.aiming_def.dispersion_angle / own.aiming_def.dispersion_angle, 1.0 / crew_factor),
            (modified.client_dispersion_factor, 1.0 / crew_factor),
            (modified.reload_factor, 1.0 / crew_factor),
            (consumables.view_range_factor(), 1.043),
        ] {
            assert!((factor - expected).abs() < 1e-4, "{factor} instead of {expected}");
        }

        assert_eq!(consumables.used_descrs().count(), 0);
        consumables.use_passive();
        let used_descrs = consumables.used_descrs().map(|descr| descr.to_int()).collect::<Vec<_>>();
        assert_eq!(used_descrs, [17147, 2555]);

    }

}
