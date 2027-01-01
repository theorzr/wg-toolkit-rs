//! What the optional devices mounted on the vehicles do, as the game's `common/optional_devices.xml` has them, see
//! [`DeviceDef`].

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::io;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::{Element, Value};

use super::item_descr::{IntCompactDescr, ItemType, VehicleDescr, NO_NATION};
use super::item_def::{self, VehicleDef};


/// The file of the optional devices.
const DEVICES_PATH: &str = "scripts/item_defs/vehicles/common/optional_devices.xml";
/// The file of the slots that vehicles have for what they carry.
const SLOTS_PATH: &str = "scripts/item_defs/vehicles/common/supply_slot_types.xml";
/// The file of the trees of field modifications.
const TREES_PATH: &str = "scripts/item_defs/vehicles/common/post_progression/trees.xml";

/// The levels of the vehicles that a filter giving none is about, from `MIN_VEHICLE_LEVEL` to `MAX_VEHICLE_LEVEL`.
const ALL_LEVELS: RangeInclusive<i64> = 1..=11;

/// An optional device, mounted on a vehicle for as long as its player wants.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceDef {
    /// Which one.
    pub compact_descr: IntCompactDescr,
    /// Its name without its tier, `camouflageNet` say, which vehicles name it by to change what it does on them.
    name: String,
    /// Its tags, `rammer` say.
    tags: Vec<String>,
    /// The tags of the devices that can't be mounted with it, `incompatibleTags`: those doing the same.
    incompatible_tags: Vec<String>,
    /// What it is about, `firepower` say: it does more in a slot about one of these.
    categories: Vec<String>,
    /// Which vehicles it can be mounted on.
    filter: DeviceFilter,
    /// Whether it is taken off for free.
    pub removable: bool,
    /// Whether the shop sells it.
    pub sold: bool,
    /// What it does in most slots, then in one of its categories.
    effects: [DeviceEffects; 2],
}

/// Which vehicles an optional device can be mounted on, its `vehicleFilter`.
#[derive(Debug, Clone, PartialEq)]
struct DeviceFilter {
    /// Those it can be, all of them if none is given.
    include: Option<DeviceFilterPattern>,
    /// Those it can't be, even so.
    exclude: Option<DeviceFilterPattern>,
}

/// Vehicles that a [`DeviceFilter`] is about.
#[derive(Debug, Clone, PartialEq)]
struct DeviceFilterPattern {
    /// They have one of these tags, if there are some.
    tags: Vec<String>,
    /// They have all these tags.
    mandatory_tags: Vec<String>,
    /// Their levels.
    levels: RangeInclusive<i64>,
}

/// A slot of a vehicle for an optional device.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceSlotDef {
    /// Its number, as the vehicles' `supplySlots` and `customRoleSlotOptions` give it.
    pub id: u8,
    /// What it is about, `firepower` say: the devices of one of these do more in it. None for most.
    categories: Vec<String>,
}

/// What the vehicles have slots for, by the numbers of their `supplySlots`.
#[derive(Debug, Clone)]
pub struct SupplySlotDefs {
    /// Those for optional devices.
    device_slot_defs: HashMap<u8, DeviceSlotDef>,
}

/// What an optional device does to its vehicle, or all those mounted on it together. The names of the game are those of its
/// `miscAttrs`.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceEffects {
    /// What they weigh, in kg.
    pub weight: f32,
    /// The levels that the whole crew has more, `crewLevelIncrease`.
    pub crew_level_increase: f32,
    /// What the gun's reload time is multiplied by, `gunReloadTimeFactor`.
    pub reload_factor: f32,
    /// What the gun's aiming time is multiplied by, `gunAimingTimeFactor`.
    pub aiming_time_factor: f32,
    /// What the gun's dispersion is multiplied by, `multShotDispersionFactor`.
    pub dispersion_factor: f32,
    /// What the dispersion that moving, turning and firing add is multiplied by, `additiveShotDispersionFactor`.
    pub added_dispersion_factor: f32,
    /// What the turret's speed is multiplied by, `turretRotationSpeed`.
    pub turret_speed_factor: f32,
    /// What the engine's power is multiplied by, `enginePowerFactor`.
    pub engine_power_factor: f32,
    /// The top speed that it has more forward, in m/s, `forwardMaxSpeedKMHTerm`.
    pub speed_forward_increase: f32,
    /// The top speed that it has more backward, in m/s, `backwardMaxSpeedKMHTerm`.
    pub speed_backward_increase: f32,
    /// What the speed its hull turns at is multiplied by, `onMoveRotationSpeedFactor` and `onStillRotationSpeedFactor`, which
    /// each device has the same.
    pub rotation_speed_factor: f32,
    /// What its rolling friction is multiplied by, `rollingFrictionFactors`.
    pub rolling_friction_factor: f32,
    /// What its health is multiplied by, `healthFactor`.
    pub health_factor: f32,
    /// What its tracks' health is multiplied by, `chassisHealthFactor`.
    pub track_health_factor: f32,
    /// What its engine's health is multiplied by, `engineHealthFactor`.
    pub engine_health_factor: f32,
    /// What its ammunition racks' health is multiplied by, `ammoBayHealthFactor`.
    pub ammo_bay_health_factor: f32,
    /// What its fuel tanks' health is multiplied by, `fuelTankHealthFactor`.
    pub fuel_tank_health_factor: f32,
    /// What the speed of the crew's repairs is multiplied by, `repairSpeedFactor`.
    pub repair_speed_factor: f32,
    /// What the speed of the repairs of its tracks is multiplied by besides, `chassisRepairSpeedFactor`.
    pub track_repair_speed_factor: f32,
    /// Whether its tracks get their whole health back once repaired, `isSetChassisMaxHealthAfterHysteresis`.
    pub repairs_tracks_in_full: bool,
    /// What the chance of its engine to catch fire is multiplied by, `fireStartingChanceFactor`.
    pub fire_chance_factor: f32,
    /// How much of its usual penalty its engine has once damaged, `engineReduceFineFactor`.
    pub engine_penalty_factor: f32,
    /// How much of its usual penalty its ammunition rack has once damaged, `ammoBayReduceFineFactor`.
    pub ammo_bay_penalty_factor: f32,
    /// What its armour absorbs of explosions is multiplied by, `antifragmentationLiningFactor`.
    pub explosion_absorption_factor: f32,
    /// What the chance of a crew member to be injured is multiplied by, `crewChanceToHitFactor`.
    pub crew_hit_chance_factor: f32,
    /// What the length of the crew's stuns is multiplied by, `stunResistanceDuration` less.
    pub stun_duration_factor: f32,
    /// What the length of a stun is multiplied by besides if the crew is stunned already, `repeatedStunDurationFactor`.
    pub repeated_stun_duration_factor: f32,
    /// What its view range is multiplied by, `circularVisionRadiusFactor`.
    pub view_range_factor: f32,
    /// What its view range is multiplied by instead once it stands still, a stereoscope's.
    pub still_view_range_factor: Option<StillEffect>,
    /// The camouflage that it has more, from 0 to 1, `invisibilityAdditiveTerm`.
    pub camouflage_increase: f32,
    /// The camouflage that it has more instead once it stands still, if it is higher, a camouflage net's.
    pub still_camouflage_increase: Option<StillEffect>,
    /// How much longer the enemies it spots stay so, in seconds, `increaseEnemySpottingTime`.
    pub enemy_spotting_increase: f32,
    /// How much shorter it stays spotted, in seconds, `decreaseOwnSpottingTime`.
    pub own_spotting_decrease: f32,
    /// What the camouflage that the foliage gives the enemies it looks at is multiplied by, `demaskFoliageFactor`.
    pub enemy_foliage_factor: f32,
    /// What the camouflage of the moving enemies it looks at is multiplied by, `demaskMovingFactor`.
    pub enemy_moving_factor: f32,
}

/// What an optional device does once its vehicle stands still for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct StillEffect {
    /// The id of the device, which its client is told is on or off by.
    pub device_id: u16,
    /// How long its vehicle is to stand still, in seconds, `activateWhenStillSec`.
    pub delay: f32,
    /// Its value, a factor or what is added.
    pub value: f32,
}

impl DeviceDef {

    /// Load them all.
    pub fn load_all(fs: &ResFilesystem) -> io::Result<Vec<Self>> {
        item_def::read_xml(fs, DEVICES_PATH)?
            .iter_child_elements()
            .map(|(name, device)| {
                Self::read(name, device).ok_or_else(|| item_def::invalid(format!("the optional device {name} is invalid")))
            })
            .collect()
    }

    /// Read one from its section, by its full name.
    fn read(name: &str, device: &Element) -> Option<Self> {

        let id = device.get_child_integer("id")?.try_into().ok()?;
        let script = device.get_child_element("script")?;

        Some(Self {
            compact_descr: IntCompactDescr { item_type: ItemType::OptionalDevice, nation: NO_NATION, id },
            name: name.split("_tier").next()?.to_string(),
            tags: read_words(device, "tags"),
            incompatible_tags: device.get_child_element("incompatibleTags")
                .map(|incompatible| read_words(incompatible, "installed"))
                .unwrap_or_default(),
            categories: read_words(device, "categories"),
            filter: DeviceFilter::read(device),
            removable: device.get_child_boolean("removable") == Some(true),
            sold: device.get_child_boolean("notInShop") != Some(true),
            effects: [
                DeviceEffects::read(script, id, 0)?,
                DeviceEffects::read(script, id, 1)?,
            ],
        })

    }

    /// Whether it has this tag.
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|own_tag| own_tag == tag)
    }

    /// Whether it can be mounted on this vehicle, whatever else is.
    pub fn suits(&self, vehicle_def: &VehicleDef) -> bool {
        self.filter.allows(&vehicle_def.tags, vehicle_def.level)
    }

    /// Whether it can be mounted on the same vehicle as this other one.
    pub fn suits_device(&self, other: &Self) -> bool {
        self.compact_descr != other.compact_descr
            && !self.incompatible_tags.iter().any(|tag| other.has_tag(tag))
            && !other.incompatible_tags.iter().any(|tag| self.has_tag(tag))
    }

    /// What it does mounted in this slot of this vehicle.
    fn effects_in(&self, slot_def: &DeviceSlotDef, vehicle_def: &VehicleDef) -> DeviceEffects {

        let specialized = self.categories.iter().any(|category| slot_def.categories.contains(category));
        let level = usize::from(specialized);
        let mut effects = self.effects[level].clone();

        // Only one of the two is there, and each vehicle has its own value for it.
        if let Some(increases) = vehicle_def.camouflage_increases.get(&self.name) {
            match &mut effects.still_camouflage_increase {
                Some(still) => still.value = increases[level],
                None => effects.camouflage_increase = increases[level],
            }
        }

        effects

    }

}

impl DeviceFilter {

    /// Read it from the section of its device.
    fn read(device: &Element) -> Self {
        Self {
            include: DeviceFilterPattern::read(device, "include"),
            exclude: DeviceFilterPattern::read(device, "exclude"),
        }
    }

    /// Whether the device can be mounted on a vehicle with these tags, of this level.
    fn allows(&self, vehicle_tags: &[String], vehicle_level: i64) -> bool {
        self.include.as_ref().is_none_or(|pattern| pattern.matches(vehicle_tags, vehicle_level))
            && !self.exclude.as_ref().is_some_and(|pattern| pattern.matches(vehicle_tags, vehicle_level))
    }

}

impl DeviceFilterPattern {

    /// Read that of this side of the filter of a device, if it has one.
    fn read(device: &Element, side: &str) -> Option<Self> {
        let vehicle = device.get_child_element("vehicleFilter")?
            .get_child_element(side)?
            .get_child_element("vehicle")?;
        let min_level = vehicle.get_child_integer("minLevel").unwrap_or(*ALL_LEVELS.start());
        let max_level = vehicle.get_child_integer("maxLevel").unwrap_or(*ALL_LEVELS.end());
        Some(Self {
            tags: read_words(vehicle, "tags"),
            mandatory_tags: read_words(vehicle, "mandatoryTags"),
            levels: min_level..=max_level,
        })
    }

    /// Whether a vehicle with these tags, of this level, is one of them.
    fn matches(&self, vehicle_tags: &[String], vehicle_level: i64) -> bool {
        self.levels.contains(&vehicle_level)
            && (self.tags.is_empty() || self.tags.iter().any(|tag| vehicle_tags.contains(tag)))
            && self.mandatory_tags.iter().all(|tag| vehicle_tags.contains(tag))
    }

}

impl SupplySlotDefs {

    /// Load them.
    pub fn load(fs: &ResFilesystem) -> io::Result<Self> {

        let file = item_def::read_xml(fs, SLOTS_PATH)?;
        let slots = file.get_child_element("slots")
            .ok_or_else(|| item_def::invalid("no supply slots".to_string()))?;

        Ok(Self {
            device_slot_defs: slots.iter_child_elements()
                .filter(|(_, slot)| slot.get_child_string("type").map(str::trim) == Some("optionalDevice"))
                .filter_map(|(_, slot)| {
                    let id = slot.get_child_integer("id")?.try_into().ok()?;
                    Some((id, DeviceSlotDef { id, categories: read_words(slot, "categories") }))
                })
                .collect(),
        })

    }

    /// The slots for optional devices of a vehicle, by its section, in their order.
    pub fn device_slots<'a>(&'a self, vehicle: &'a Element) -> impl Iterator<Item = &'a DeviceSlotDef> {
        self.listed_slots(vehicle, "supplySlots")
    }

    /// The slots that its player can choose one of in place of the first slot of a vehicle about nothing, by its section.
    pub fn slot_options<'a>(&'a self, vehicle: &'a Element) -> impl Iterator<Item = &'a DeviceSlotDef> {
        self.listed_slots(vehicle, "customRoleSlotOptions")
    }

    /// The slots for optional devices whose numbers are in this list of a vehicle, by its section.
    fn listed_slots<'a>(&'a self, vehicle: &'a Element, list: &str) -> impl Iterator<Item = &'a DeviceSlotDef> {
        vehicle.get_child_string(list)
            .unwrap_or_default()
            .split_whitespace()
            .filter_map(|slot_id| self.device_slot_defs.get(&slot_id.parse().ok()?))
    }

}

impl DeviceSlotDef {

    /// Whether it is about nothing, every device doing the least in it.
    pub fn is_universal(&self) -> bool {
        self.categories.is_empty()
    }

}

impl DeviceEffects {

    /// What no device does.
    pub const NONE: Self = Self {
        weight: 0.0,
        crew_level_increase: 0.0,
        reload_factor: 1.0,
        aiming_time_factor: 1.0,
        dispersion_factor: 1.0,
        added_dispersion_factor: 1.0,
        turret_speed_factor: 1.0,
        engine_power_factor: 1.0,
        speed_forward_increase: 0.0,
        speed_backward_increase: 0.0,
        rotation_speed_factor: 1.0,
        rolling_friction_factor: 1.0,
        health_factor: 1.0,
        track_health_factor: 1.0,
        engine_health_factor: 1.0,
        ammo_bay_health_factor: 1.0,
        fuel_tank_health_factor: 1.0,
        repair_speed_factor: 1.0,
        track_repair_speed_factor: 1.0,
        repairs_tracks_in_full: false,
        fire_chance_factor: 1.0,
        engine_penalty_factor: 1.0,
        ammo_bay_penalty_factor: 1.0,
        explosion_absorption_factor: 1.0,
        crew_hit_chance_factor: 1.0,
        stun_duration_factor: 1.0,
        repeated_stun_duration_factor: 1.0,
        view_range_factor: 1.0,
        still_view_range_factor: None,
        camouflage_increase: 0.0,
        still_camouflage_increase: None,
        enemy_spotting_increase: 0.0,
        own_spotting_decrease: 0.0,
        enemy_foliage_factor: 1.0,
        enemy_moving_factor: 1.0,
    };

    /// What the devices mounted on a vehicle of this definition and descriptor do together, its player having chosen this slot
    /// if any, all the devices there are being these.
    pub fn of_vehicle(
        vehicle_def: &VehicleDef,
        vehicle_descr: &VehicleDescr,
        chosen_slot_id: Option<u8>,
        device_defs: &[DeviceDef],
    ) -> Self {

        let mut effects = Self::NONE;
        let mounted_descrs = vehicle_descr.device_int_descrs(vehicle_def.device_slot_defs.len());
        for (slot_def, mounted_descr) in vehicle_def.chosen_device_slots(chosen_slot_id).zip(mounted_descrs) {
            if let Some(def) = device_defs.iter().find(|def| Some(def.compact_descr) == mounted_descr) {
                effects.add(def.effects_in(slot_def, vehicle_def));
            }
        }

        effects

    }

    /// Read what the device of this id does from its `script` section, in most slots at `level` 0, or in one of its
    /// categories at 1. None if something of it is unknown.
    fn read(script: &Element, device_id: u16, level: usize) -> Option<Self> {

        let mut effects = Self {
            weight: script.get_child_float("weight").unwrap_or(0.0),
            repairs_tracks_in_full: script.value.as_string()?.contains("ExtraHealthReserve"),
            ..Self::NONE
        };

        let factors = script.get_child_element("factors");
        for (_, factor) in factors.into_iter().flat_map(Element::iter_child_elements) {
            let attribute = factor.get_child_string("attribute")?.trim().strip_prefix("miscAttrs/")?;
            let value = read_level(factor.get_child_value("valueByLevel")?, level)?;
            effects.set_attribute(attribute, value)?;
        }

        let delay = script.get_child_float("activateWhenStillSec");
        for (name, value) in script.iter_children_all() {
            match name.as_str() {
                "engineReduceFineFactor" |
                "ammoBayReduceFineFactor" => {
                    effects.set_attribute(name, read_level(value, level)?)?;
                }
                // The resistance of the ground to turning, which the speed is in inverse proportion to.
                "rotationFactor" => {
                    effects.rotation_speed_factor /= read_level(value, level)?;
                }
                "trackMoveSpeedFactor" => {
                    effects.rotation_speed_factor *= read_level(value, level)?;
                }
                "rollingFrictionFactor" => {
                    effects.rolling_friction_factor *= read_level(value, level)?;
                }
                "circularVisionRadius" => {
                    effects.still_view_range_factor = Some(StillEffect { device_id, delay: delay?, value: read_level(value, level)? });
                }
                "overridableFactors" => {
                    let increase = read_level(value.as_element()?.get_child_value("invisibilityBonus")?, level)?;
                    match delay {
                        Some(delay) => effects.still_camouflage_increase = Some(StillEffect { device_id, delay, value: increase }),
                        None => effects.camouflage_increase = increase,
                    }
                }
                _ => {}
            }
        }

        Some(effects)

    }

    /// Have this value of one of the vehicle's `miscAttrs`, none if it is unknown.
    fn set_attribute(&mut self, attribute: &str, value: f32) -> Option<()> {
        match attribute {
            "crewLevelIncrease" => self.crew_level_increase = value,
            "gunReloadTimeFactor" => self.reload_factor = value,
            "gunAimingTimeFactor" => self.aiming_time_factor = value,
            "multShotDispersionFactor" => self.dispersion_factor = value,
            "additiveShotDispersionFactor" => self.added_dispersion_factor = value,
            "turretRotationSpeed" => self.turret_speed_factor = value,
            "enginePowerFactor" => self.engine_power_factor = value,
            "forwardMaxSpeedKMHTerm" => self.speed_forward_increase = value / 3.6,
            "backwardMaxSpeedKMHTerm" => self.speed_backward_increase = value / 3.6,
            "healthFactor" => self.health_factor = value,
            "chassisHealthFactor" => self.track_health_factor = value,
            "engineHealthFactor" => self.engine_health_factor = value,
            "ammoBayHealthFactor" => self.ammo_bay_health_factor = value,
            "fuelTankHealthFactor" => self.fuel_tank_health_factor = value,
            "repairSpeedFactor" => self.repair_speed_factor = value,
            "chassisRepairSpeedFactor" => self.track_repair_speed_factor = value,
            "fireStartingChanceFactor" => self.fire_chance_factor = value,
            "engineReduceFineFactor" => self.engine_penalty_factor = value,
            "ammoBayReduceFineFactor" => self.ammo_bay_penalty_factor = value,
            "antifragmentationLiningFactor" => self.explosion_absorption_factor = value,
            "crewChanceToHitFactor" => self.crew_hit_chance_factor = value,
            "stunResistanceDuration" => self.stun_duration_factor = 1.0 - value,
            "repeatedStunDurationFactor" => self.repeated_stun_duration_factor = value,
            "circularVisionRadiusFactor" => self.view_range_factor = value,
            "increaseEnemySpottingTime" => self.enemy_spotting_increase = value,
            "decreaseOwnSpottingTime" => self.own_spotting_decrease = value,
            "demaskFoliageFactor" => self.enemy_foliage_factor = value,
            "demaskMovingFactor" => self.enemy_moving_factor = value,
            // The damage of falls, which no vehicle takes yet.
            "vehicleByChassisDamageFactor" => {}
            _ => return None,
        }
        Some(())
    }

    /// Another device does this too.
    fn add(&mut self, other: Self) {
        self.weight += other.weight;
        self.crew_level_increase += other.crew_level_increase;
        self.reload_factor *= other.reload_factor;
        self.aiming_time_factor *= other.aiming_time_factor;
        self.dispersion_factor *= other.dispersion_factor;
        self.added_dispersion_factor *= other.added_dispersion_factor;
        self.turret_speed_factor *= other.turret_speed_factor;
        self.engine_power_factor *= other.engine_power_factor;
        self.speed_forward_increase += other.speed_forward_increase;
        self.speed_backward_increase += other.speed_backward_increase;
        self.rotation_speed_factor *= other.rotation_speed_factor;
        self.rolling_friction_factor *= other.rolling_friction_factor;
        self.health_factor *= other.health_factor;
        self.track_health_factor *= other.track_health_factor;
        self.engine_health_factor *= other.engine_health_factor;
        self.ammo_bay_health_factor *= other.ammo_bay_health_factor;
        self.fuel_tank_health_factor *= other.fuel_tank_health_factor;
        self.repair_speed_factor *= other.repair_speed_factor;
        self.track_repair_speed_factor *= other.track_repair_speed_factor;
        self.repairs_tracks_in_full |= other.repairs_tracks_in_full;
        self.fire_chance_factor *= other.fire_chance_factor;
        self.engine_penalty_factor *= other.engine_penalty_factor;
        self.ammo_bay_penalty_factor *= other.ammo_bay_penalty_factor;
        self.explosion_absorption_factor *= other.explosion_absorption_factor;
        self.crew_hit_chance_factor *= other.crew_hit_chance_factor;
        self.stun_duration_factor *= other.stun_duration_factor;
        self.repeated_stun_duration_factor *= other.repeated_stun_duration_factor;
        self.view_range_factor *= other.view_range_factor;
        self.still_view_range_factor = self.still_view_range_factor.take().or(other.still_view_range_factor);
        self.camouflage_increase += other.camouflage_increase;
        self.still_camouflage_increase = self.still_camouflage_increase.take().or(other.still_camouflage_increase);
        self.enemy_spotting_increase += other.enemy_spotting_increase;
        self.own_spotting_decrease += other.own_spotting_decrease;
        self.enemy_foliage_factor *= other.enemy_foliage_factor;
        self.enemy_moving_factor *= other.enemy_moving_factor;
    }

    /// The health in full of a vehicle of this one, to a whole point as its clients count it.
    pub fn max_health(&self, max_health: u32) -> u32 {
        if self.health_factor == 1.0 {
            return max_health;
        }
        let tenths = (max_health as f32 * self.health_factor * 10.0).ceil();
        (tenths / 10.0) as u32
    }

}

/// The camouflage that each device gives a vehicle, by its section, instead of its own, in most slots then in one of its
/// categories, `optDevsOverrides`: by the device's name without its tier.
pub fn read_camouflage_increases(vehicle: &Element) -> HashMap<String, [f32; 2]> {
    vehicle.get_child_element("optDevsOverrides")
        .into_iter()
        .flat_map(Element::iter_child_elements)
        .filter_map(|(name, device)| {
            let increase = device.get_child_value("invisibilityBonus")?;
            Some((name.to_string(), [read_level(increase, 0)?, read_level(increase, 1)?]))
        })
        .collect()
}

/// The step of each tree of field modifications, by its name, a vehicle's `postProgressionTree`, that lets a player choose a slot
/// of the vehicle, its feature `roleSlot`.
pub fn read_slot_choice_steps(fs: &ResFilesystem) -> io::Result<HashMap<String, u16>> {
    Ok(item_def::read_xml(fs, TREES_PATH)?
        .iter_child_elements()
        .filter_map(|(name, tree)| {
            let step = tree.get_child_element("steps")?
                .iter_child_elements()
                .map(|(_, step)| step)
                .find(|step| {
                    step.get_child_element("action")
                        .and_then(|action| action.get_child_string("value"))
                        .is_some_and(|value| value.trim() == "roleSlot")
                })?;
            Some((name.to_string(), step.get_child_integer("id")?.try_into().ok()?))
        })
        .collect())
}

/// The value at this level of one given for each, or for both at once.
fn read_level(value: &Value, level: usize) -> Option<f32> {
    if let Some(value) = value.as_float() {
        Some(value)
    } else {
        value.as_vec2().map(|levels| levels[level])
    }
}

/// The words of a section's text, none if it has none.
fn read_words(section: &Element, key: &str) -> Vec<String> {
    section.get_child_string(key)
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The Chieftain and the devices of the game, with its `res` directory in `WGT_RES_PATH`.
    fn chieftain() -> Option<(VehicleDef, Vec<DeviceDef>)> {
        let fs = ResFilesystem::new(std::env::var("WGT_RES_PATH").ok()?).unwrap();
        let vehicle_def = VehicleDef::load_by_full_name(&fs, "uk:GB84_Chieftain_Mk6").unwrap();
        Some((vehicle_def, DeviceDef::load_all(&fs).unwrap()))
    }

    /// The effects of the devices of these ids on this vehicle, in its slots.
    fn effects(vehicle_def: &VehicleDef, device_defs: &[DeviceDef], ids: [Option<u16>; 3]) -> DeviceEffects {
        let descrs = ids.map(|id| Some(IntCompactDescr { item_type: ItemType::OptionalDevice, nation: NO_NATION, id: id? }));
        let mut vehicle_descr = vehicle_def.descr.clone();
        vehicle_descr.set_devices(&descrs);
        DeviceEffects::of_vehicle(vehicle_def, &vehicle_descr, None, device_defs)
    }

    /// Every device is read, and the Chieftain's slots, its first about survivability.
    #[test]
    fn real_devices() {

        let Some((vehicle_def, device_defs)) = chieftain() else { return };
        assert_eq!(device_defs.len(), 89);
        assert_eq!(vehicle_def.device_slot_defs.len(), 3);
        assert_eq!(vehicle_def.device_slot_defs[0].categories, ["survivability"]);
        assert!(vehicle_def.device_slot_defs[1].is_universal());
        assert_eq!(effects(&vehicle_def, &device_defs, [None; 3]), DeviceEffects::NONE);

    }

    /// A rammer, a vertical stabilizer and a ventilation, this one better in the slot of a category of its own.
    #[test]
    fn real_effects() {

        let Some((vehicle_def, device_defs)) = chieftain() else { return };
        assert_eq!(effects(&vehicle_def, &device_defs, [Some(77), Some(82), Some(87)]), DeviceEffects {
            weight: 800.0,
            crew_level_increase: 6.0,
            reload_factor: 0.9,
            added_dispersion_factor: 0.8,
            ..DeviceEffects::NONE
        });

        let hardening = effects(&vehicle_def, &device_defs, [Some(93), None, None]);
        assert!(hardening.repairs_tracks_in_full && hardening.track_health_factor == 1.65);
        assert_eq!(hardening.max_health(2400), 2640);
        assert_eq!(effects(&vehicle_def, &device_defs, [None, Some(93), None]).max_health(2200), 2376);

    }

    /// The Chieftain's second slot is about mobility or firepower as its player chooses, a stabilizer then doing more in it, but
    /// not in the third one.
    #[test]
    fn real_slot_choice() {

        let Some((vehicle_def, device_defs)) = chieftain() else { return };
        let options = vehicle_def.slot_option_defs.iter()
            .map(|def| (def.id, &def.categories[0][..]))
            .collect::<Vec<_>>();
        assert_eq!(options, [(2, "mobility"), (4, "firepower")]);

        let stabilizer = Some(IntCompactDescr { item_type: ItemType::OptionalDevice, nation: NO_NATION, id: 87 });
        for (device_descrs, chosen_slot_id, factor) in [
            ([None, stabilizer, None], None, 0.8),
            ([None, stabilizer, None], Some(4), 0.77),
            ([None, stabilizer, None], Some(2), 0.8),
            ([None, None, stabilizer], Some(4), 0.8),
        ] {
            let mut vehicle_descr = vehicle_def.descr.clone();
            vehicle_descr.set_devices(&device_descrs);
            let effects = DeviceEffects::of_vehicle(&vehicle_def, &vehicle_descr, chosen_slot_id, &device_defs);
            assert_eq!(effects.added_dispersion_factor, factor);
        }

    }

    /// What works once standing still does, a heavy tank hidden less by a net than by what the net gives most.
    #[test]
    fn real_still_effects() {

        let Some((vehicle_def, device_defs)) = chieftain() else { return };
        let effects = effects(&vehicle_def, &device_defs, [None, Some(74), Some(69)]);
        assert_eq!(effects.still_camouflage_increase, Some(StillEffect { device_id: 74, delay: 3.0, value: 0.05 }));
        assert_eq!(effects.still_view_range_factor, Some(StillEffect { device_id: 69, delay: 3.0, value: 1.25 }));
        assert_eq!((effects.camouflage_increase, effects.view_range_factor), (0.0, 1.0));

    }

    /// Devices are for the vehicles of their level and tags, and two doing the same can't be together.
    #[test]
    fn real_filters() {

        let Some((vehicle_def, device_defs)) = chieftain() else { return };
        let device = |id| device_defs.iter().find(|def| def.compact_descr.id == id).unwrap();
        assert!(device(82).suits(&vehicle_def) && !device(81).suits(&vehicle_def));
        assert!(device(99).suits(&vehicle_def) && !device(94).suits(&vehicle_def));
        assert!(!device(82).suits_device(device(45)) && device(82).suits_device(device(77)));
        assert!(!device(82).suits_device(device(82)));
        assert!(device(82).sold && !device(82).removable && device(93).sold && !device(52).sold);

    }

}
