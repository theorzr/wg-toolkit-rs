//! What a client's vehicle is in a battle, see [`VehicleLoadout`].

use std::sync::Arc;
use std::io;

use tracing::info;

use wgtk::pickle::Value as PickleValue;
use wgtk::res::fs::ResFilesystem;

use crate::res::item_def::{
    AimingDef, BattleFuryDef, MagazineDef, MobilityDef, RechargeableNitroDef, RocketAccelerationDef, SecondaryGunDef, ShotDef,
    SiegeDef, SightPointerDef, TargetDesignatorDef, VehicleClass, VehicleDef, VehicleModulesDef, VisionDef,
};
use crate::res::item_descr::{IntCompactDescr, TankmanDescr};
use crate::base::garage::account::CrewedVehicle;
use crate::res::collision::VehicleCollision;
use crate::res::device::{DeviceDef, DeviceEffects};
use crate::res::consumable::ConsumableDef;
use crate::res::crew::CrewMemberDef;


/// The configuration of the vehicle a client went to battle with: what the battle tells
/// about it, and what the server simulates it with.
#[derive(Debug, Clone)]
pub struct VehicleLoadout {
    /// Its inventory id in the garage of its player.
    pub vehicle_id: i64,
    /// Its compact descriptor: its type and modules, which the clients show it by.
    pub descr: Vec<u8>,
    /// Its class, which its team's spawn slots start it by.
    pub class: VehicleClass,
    /// Its health in full.
    pub max_health: u32,
    /// Its crew's compact descriptors, in crew order.
    pub crew: Vec<Vec<u8>>,
    /// Its loadouts, see `GarageVehicle::setups`.
    pub setups: PickleValue,
    /// The loadouts selected, of each kind.
    pub setup_indexes: PickleValue,
    /// How it moves: its speeds, engine power, weight, rolling friction and bounds.
    pub mobility_def: MobilityDef,
    /// Its crew members, in crew order.
    pub crew_defs: Vec<CrewMemberDef>,
    /// How much damage its modules take.
    pub modules_def: VehicleModulesDef,
    /// How its turret and gun aim: their speeds, limits, dispersion and reload.
    pub aiming_def: AimingDef,
    /// How its gun's shells come beyond one per reload: its magazine and bursts.
    pub magazine_def: MagazineDef,
    /// Its type's integer compact descriptor.
    pub type_descr: IntCompactDescr,
    /// Its gun's CGF prefab, if it has one.
    pub gun_prefab: Option<String>,
    /// How far it sees and how hard it is to see.
    pub vision_def: VisionDef,
    /// Its shells, by integer descriptor, and how many of each.
    pub ammo: Vec<(i64, u32)>,
    /// How its gun fires each of its shells, in the order of `ammo`.
    pub shot_defs: Vec<ShotDef>,
    /// Its parts' collision models and armour, which shells hit.
    pub collision: Arc<VehicleCollision>,
    /// Its consumables, in the order of its slots.
    pub consumable_defs: Vec<ConsumableDef>,
    /// What its optional devices do together, its health in full aside, which has it already.
    pub device_effects: DeviceEffects,
    /// The slot for optional devices that its player chose for it, if any.
    pub chosen_slot_id: Option<u8>,
    /// Its siege mode, if it has one.
    pub siege_def: Option<SiegeDef>,
    /// Its rocket boosters, if it has some.
    pub rocket_acceleration_def: Option<RocketAccelerationDef>,
    /// Its liquid fuel boosters, if it has some.
    pub rechargeable_nitro_def: Option<RechargeableNitroDef>,
    /// Its semi-automatic loading, if it has one.
    pub battle_fury_def: Option<BattleFuryDef>,
    /// Its gun's secondary gun, if it has one.
    pub secondary_gun_def: Option<SecondaryGunDef>,
    /// Its infrared scanner, if it has one.
    pub sight_pointer_def: Option<SightPointerDef>,
    /// Its laser target designator, if it has one.
    pub target_designator_def: Option<TargetDesignatorDef>,
}

impl VehicleLoadout {

    /// The configuration of this vehicle of an account and its crew, the rest from the game's
    /// definitions.
    pub fn of_garage(crewed: &CrewedVehicle, fs: &ResFilesystem) -> io::Result<Self> {

        let vehicle = &crewed.vehicle;
        let def = VehicleDef::load_by_id(fs, vehicle.descr.nation, vehicle.descr.type_id)?;
        info!("Read the battle vehicle: {}, {} health", def.name, def.max_health);

        let device_effects = DeviceEffects::of_vehicle(&def, &vehicle.descr, vehicle.chosen_slot_id, &DeviceDef::load_all(fs)?);
        let device_slot_count = def.device_slot_defs.len();

        // In the order its player has them, its gun loading the first one it has.
        let mut shot_defs = def.shot_defs;
        shot_defs.sort_by_key(|shot_def| {
            vehicle.shells.iter()
                .position(|&(shell_descr, _)| shell_descr == shot_def.compact_descr)
                .unwrap_or(usize::MAX)
        });

        let ammo = shot_defs.iter()
            .map(|shot_def| (shot_def.compact_descr.to_int(), vehicle.shell_count(shot_def.compact_descr)))
            .collect();

        let all_consumable_defs = ConsumableDef::load_all(fs)?;
        let consumable_defs = vehicle.consumables.iter()
            .flatten()
            .filter(|consumable| consumable.carried)
            .filter_map(|consumable| all_consumable_defs.iter().find(|def| def.compact_descr == consumable.descr))
            .cloned()
            .collect();

        let mut collision = def.collision;
        Arc::make_mut(&mut collision).explosion_absorption_factor = device_effects.explosion_absorption_factor;

        Ok(Self {
            vehicle_id: crewed.vehicle_id,
            descr: vehicle.descr.encode(),
            class: def.class,
            max_health: device_effects.max_health(def.max_health),
            crew: crewed.crew_descrs.iter().map(TankmanDescr::encode).collect(),
            setups: vehicle.setups(device_slot_count),
            setup_indexes: wgtk::pickle!({}),
            mobility_def: def.mobility_def,
            crew_defs: def.crew_defs,
            modules_def: def.modules_def,
            ammo,
            shot_defs,
            aiming_def: def.aiming_def,
            magazine_def: def.magazine_def,
            type_descr: vehicle.descr.int_descr(),
            gun_prefab: def.gun_prefab,
            vision_def: def.vision_def,
            collision,
            consumable_defs,
            device_effects,
            chosen_slot_id: vehicle.chosen_slot_id,
            siege_def: def.siege_def,
            rocket_acceleration_def: def.rocket_acceleration_def,
            rechargeable_nitro_def: def.rechargeable_nitro_def,
            battle_fury_def: def.battle_fury_def,
            secondary_gun_def: def.secondary_gun_def,
            sight_pointer_def: def.sight_pointer_def,
            target_designator_def: def.target_designator_def,
        })

    }

}
