//! The consumables of a vehicle in a battle, see [`Consumables`].

use tracing::info;

use wgtk::app::entity::EntityRef;
use wgtk::app::base::Ctx;

use crate::res::consumable::{ConsumableDef, ConsumableKind};
use crate::res::item_descr::IntCompactDescr;

use super::own_vehicle::{OwnVehicle, VehicleAmmo};
use super::step::VehicleStep;
use super::vehicle::Vehicle;
use super::gun::Gun;
use super::Battle;


/// How many times a consumable can be used in a battle, each use taking one: as many as the client is told when it has
/// no limit, as captured.
const UNLIMITED_USES: u16 = u16::MAX;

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
/// What using one does is its vehicle's, see [`Vehicle::use_consumable`].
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
    /// The game time its cooldown ends at, if it was used.
    cooldown_end: Option<f64>,
}

impl Consumables {

    /// Those of these definitions, ready.
    pub fn new(defs: Vec<ConsumableDef>) -> Self {
        Self {
            consumables: defs.into_iter()
                .map(|def| Consumable { def, uses_left: UNLIMITED_USES, cooldown_end: None })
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

    /// What using the one with this id does, if its vehicle carries it and it is ready.
    pub fn ready_kind(&self, consumable_id: u16) -> Option<ConsumableKind> {
        self.iter()
            .find(|consumable| consumable.def.compact_descr.id == consumable_id)
            .filter(|consumable| consumable.stage() == ConsumableStage::Ready)
            .map(|consumable| consumable.def.kind)
    }

    /// What using the one with this id up takes from the garage of its vehicle, if it does: only its first use of the battle
    /// does, and never that of one built in its vehicle.
    pub fn spent_descr(&self, consumable_id: u16) -> Option<IntCompactDescr> {
        self.iter()
            .find(|consumable| consumable.def.compact_descr.id == consumable_id)
            .filter(|consumable| consumable.uses_left == UNLIMITED_USES && !consumable.def.builtin)
            .map(|consumable| consumable.def.compact_descr)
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
        self.cooldown_end = Some(now + f64::from(self.def.cooldown));
    }

    /// End its cooldown if it is over at game time `now`. Whether it just was.
    fn end_cooldown(&mut self, now: f64) -> bool {
        self.cooldown_end.take_if(|end| *end <= now).is_some()
    }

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

    use crate::res::consumable::ConsumableFilter;

    use super::*;

    /// A large repair kit is ready until used, then again a minute later, one use less, told as the captured server does.
    #[test]
    fn cooldown() {

        let mut consumables = Consumables::new(vec![ConsumableDef {
            compact_descr: IntCompactDescr::from_int(1531).unwrap(),
            kind: ConsumableKind::RepairKit,
            filter: ConsumableFilter::Any,
            builtin: false,
            cooldown: 60.0,
            repair_speed_factor: 1.1,
            stun_duration_factor: 1.0,
        }]);

        assert_eq!(consumables.ready_kind(5), Some(ConsumableKind::RepairKit));
        assert_eq!(consumables.ready_kind(3), None);
        assert_eq!(consumables.spent_descr(5), IntCompactDescr::from_int(1531));
        assert_eq!((consumables.repair_speed_factor(), consumables.stun_duration_factor()), (1.1, 1.0));

        let consumable = &mut consumables.consumables[0];
        consumable.start_cooldown(100.0);
        assert!(!consumable.end_cooldown(159.9));
        let ammo = VehicleAmmo::of_consumable(consumable, ConsumableStage::Ready);
        assert_eq!((ammo.compactDescr, ammo.quantity, ammo.quantityInClip, ammo.previousStage), (1531, 65534, 6, 3));
        assert_eq!((ammo.endTime, ammo.totalTime), (160.0, 60));
        assert_eq!((consumables.ready_kind(5), consumables.spent_descr(5)), (None, None));

        let consumable = &mut consumables.consumables[0];
        assert!(consumable.end_cooldown(160.0) && !consumable.end_cooldown(160.1));
        let ammo = VehicleAmmo::of_consumable(consumable, ConsumableStage::Cooldown);
        assert_eq!((ammo.quantity, ammo.quantityInClip, ammo.previousStage), (65534, 3, 6));
        assert_eq!((ammo.endTime, ammo.totalTime), (0.0, 60));
        assert_eq!(consumables.ready_kind(5), Some(ConsumableKind::RepairKit));

    }

}
