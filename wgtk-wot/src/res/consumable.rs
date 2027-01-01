//! What the consumables of the vehicles do, as the game's `common/equipments.xml` has them, see [`ConsumableDef`].

use std::io;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::Element;

use super::item_descr::{IntCompactDescr, ItemType};
use super::item_def::{self, NATIONS};


/// The file of the consumables, with the game's other equipment.
const EQUIPMENTS_PATH: &str = "scripts/item_defs/vehicles/common/equipments.xml";

/// The nation of the consumables, `nations.NONE_INDEX`: they are of none.
const NO_NATION: u8 = 15;

/// What a consumable does, as it is used or as long as it is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumableKind {
    /// It repairs all the damaged modules, tagged `repairkit`.
    RepairKit,
    /// It heals the crew, ending its stun, tagged `medkit`.
    FirstAidKit,
    /// It puts out a fire, tagged `extinguisher`.
    Extinguisher,
    /// It is never used: its engine is stronger and its turret faster, tagged `fuel`.
    Fuel,
    /// It is never used: its crew is better, tagged `stimulator`.
    CrewBonus,
}

/// Which vehicles may carry a consumable, its `vehicleFilter`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsumableFilter {
    /// Any of them.
    Any,
    /// Those with this tag.
    WithTag(String),
    /// Those without this tag.
    WithoutTag(String),
    /// Those of this nation, by its index in [`NATIONS`].
    OfNation(u8),
}

/// A consumable.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsumableDef {
    /// Which one: its id is what a client asks to use it by.
    pub compact_descr: IntCompactDescr,
    /// What it does.
    pub kind: ConsumableKind,
    /// Which vehicles may carry it.
    pub filter: ConsumableFilter,
    /// Whether it comes with its vehicles, tagged `builtin`: it is free, never used up nor kept in the depot.
    pub builtin: bool,
    /// How long after being used it can be again, `cooldownSeconds`, 0 for one that is never used.
    pub cooldown: f32,
    /// What the speed of the crew's repairs is multiplied by as long as it is carried, 1 for most: a large
    /// repair kit's `bonusValue` more.
    pub repair_speed_factor: f32,
    /// What the length of the crew's stuns is multiplied by as long as it is carried, 1 for most: a large first
    /// aid kit's `stunResistanceDuration` less.
    pub stun_duration_factor: f32,
    /// What the chance of a crew member to be injured is multiplied by as long as it is carried, 1 for most: less for a
    /// large first aid kit, by what its `kpi` shows that it protects them, `crewHitChance`.
    pub crew_hit_chance_factor: f32,
    /// What the chance of the engine to catch fire is multiplied by as long as it is carried, 1 but for an automatic
    /// extinguisher's `fireStartingChanceFactor`.
    pub fire_chance_factor: f32,
    /// Whether it is used on its own as soon as it has something to do, an extinguisher's `autoactivate`.
    pub automatic: bool,
    /// What the engine's power is multiplied by as long as it is carried, 1 but for a fuel's `enginePowerFactor`.
    pub engine_power_factor: f32,
    /// What the turret's speed is multiplied by as long as it is carried, 1 but for a fuel's
    /// `turretRotationSpeedFactor`.
    pub turret_speed_factor: f32,
    /// The levels that the whole crew has more as long as it is carried, 0 but for a crew bonus'
    /// `crewLevelIncrease`.
    pub crew_level_increase: f32,
}

impl ConsumableKind {

    /// That of a consumable with these tags, if it is one of these.
    fn of_tags(tags: &str) -> Option<Self> {
        tags.split_whitespace().find_map(|tag| match tag {
            "repairkit" => Some(Self::RepairKit),
            "medkit" => Some(Self::FirstAidKit),
            "extinguisher" => Some(Self::Extinguisher),
            "fuel" => Some(Self::Fuel),
            "stimulator" => Some(Self::CrewBonus),
            _ => None,
        })
    }

    /// Whether it works by being carried alone, for a whole battle, which uses it up: it is never used by hand.
    pub fn is_passive(self) -> bool {
        matches!(self, Self::Fuel | Self::CrewBonus)
    }

}

impl ConsumableFilter {

    /// Read it from the section of its consumable, none if its nation is unknown.
    fn read(equipment: &Element) -> Option<Self> {
        if let Some(tag) = Self::read_tag(equipment, "include") {
            Some(Self::WithTag(tag))
        } else if let Some(tag) = Self::read_tag(equipment, "exclude") {
            Some(Self::WithoutTag(tag))
        } else if let Some(nations) = equipment.get_child_value_at(&["vehicleFilter", "include", "nations"]) {
            let nation_name = nations.as_string()?.trim();
            let nation = NATIONS.iter().position(|&name| name == nation_name)?;
            Some(Self::OfNation(nation as u8))
        } else {
            Some(Self::Any)
        }
    }

    /// The tag of the vehicles that this side of the filter is about, if any.
    fn read_tag(equipment: &Element, side: &str) -> Option<String> {
        equipment.get_child_value_at(&["vehicleFilter", side, "vehicle", "tags"])?
            .as_string()
            .map(|tag| tag.trim().to_string())
    }

    /// Whether a vehicle of this nation, by its index in [`NATIONS`], with these tags may carry it.
    pub fn allows(&self, vehicle_nation: u8, vehicle_tags: &[String]) -> bool {
        match self {
            Self::Any => true,
            Self::WithTag(tag) => vehicle_tags.contains(tag),
            Self::WithoutTag(tag) => !vehicle_tags.contains(tag),
            Self::OfNation(nation) => *nation == vehicle_nation,
        }
    }

}

impl ConsumableDef {

    /// Load all those of the random battles that do something on this server, of a [`ConsumableKind`].
    pub fn load_all(fs: &ResFilesystem) -> io::Result<Vec<Self>> {
        Ok(item_def::read_xml(fs, EQUIPMENTS_PATH)?
            .iter_child_elements()
            .filter_map(|(_, equipment)| Self::read(equipment))
            .collect())
    }

    /// Read one from its section, if it is one of these. The equipment of the other modes has a `type`, or isn't in the
    /// shop.
    fn read(equipment: &Element) -> Option<Self> {

        if equipment.get_child("type").is_some() || equipment.get_child_boolean("notInShop") == Some(true) {
            return None;
        }

        let tags = equipment.get_child_string("tags")?;
        let kind = ConsumableKind::of_tags(tags)?;
        let script = equipment.get_child_element("script")?;
        let repair_speed_bonus = match kind {
            ConsumableKind::RepairKit => script.get_child_float("bonusValue")?,
            ConsumableKind::FirstAidKit |
            ConsumableKind::Extinguisher |
            ConsumableKind::Fuel |
            ConsumableKind::CrewBonus => 0.0,
        };

        let cooldown = if kind.is_passive() { 0.0 } else { script.get_child_float("cooldownSeconds")? };

        Some(Self {
            compact_descr: IntCompactDescr {
                item_type: ItemType::Equipment,
                nation: NO_NATION,
                id: equipment.get_child_integer("id")?.try_into().ok()?,
            },
            kind,
            filter: ConsumableFilter::read(equipment)?,
            builtin: tags.split_whitespace().any(|tag| tag == "builtin"),
            cooldown,
            repair_speed_factor: 1.0 + repair_speed_bonus,
            stun_duration_factor: 1.0 - script.get_child_float("stunResistanceDuration").unwrap_or(0.0),
            crew_hit_chance_factor: 2.0 - Self::read_shown_factor(equipment, "crewHitChance").unwrap_or(1.0),
            fire_chance_factor: script.get_child_float("fireStartingChanceFactor").unwrap_or(1.0),
            automatic: script.get_child_boolean("autoactivate").unwrap_or(false),
            engine_power_factor: script.get_child_float("enginePowerFactor").unwrap_or(1.0),
            turret_speed_factor: script.get_child_float("turretRotationSpeedFactor").unwrap_or(1.0),
            crew_level_increase: script.get_child_float("crewLevelIncrease").unwrap_or(0.0),
        })

    }

    /// What one multiplies this by, as the players are shown it, `kpi`, if it does.
    fn read_shown_factor(equipment: &Element, name: &str) -> Option<f32> {
        equipment.get_child_element("kpi")?
            .iter_child_elements()
            .find(|(operation, shown)| *operation == "mul" && shown.get_child_string("name").map(str::trim) == Some(name))
            .and_then(|(_, shown)| shown.get_child_float("value"))
    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// With the game's `res` directory in `WGT_RES_PATH`: the consumables to use are these, and the large repair kit is for
    /// the vehicles without a built-in one.
    #[test]
    fn real_consumables() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let mut defs = ConsumableDef::load_all(&fs).unwrap();
        defs.retain(|def| !def.kind.is_passive());
        let expected = [
            (0, ConsumableKind::Extinguisher, 90.0, 1.0, 1.0),
            (1, ConsumableKind::Extinguisher, 60.0, 1.0, 1.0),
            (2, ConsumableKind::FirstAidKit, 90.0, 1.0, 1.0),
            (3, ConsumableKind::FirstAidKit, 60.0, 1.0, 0.95),
            (4, ConsumableKind::RepairKit, 90.0, 1.0, 1.0),
            (5, ConsumableKind::RepairKit, 60.0, 1.1, 1.0),
            (180, ConsumableKind::RepairKit, 60.0, 1.15, 1.0),
        ];

        assert_eq!(defs.len(), expected.len(), "{defs:?}");
        for (def, (id, kind, cooldown, repair_speed_factor, stun_duration_factor)) in defs.iter().zip(expected) {
            assert_eq!((def.compact_descr.id, def.kind, def.cooldown, def.builtin), (id, kind, cooldown, id == 180));
            assert_eq!((def.repair_speed_factor, def.stun_duration_factor), (repair_speed_factor, stun_duration_factor));
            assert!((def.crew_hit_chance_factor - if id == 3 { 0.85 } else { 1.0 }).abs() < 1e-6);
            assert_eq!((def.automatic, def.fire_chance_factor), if id == 1 { (true, 0.9) } else { (false, 1.0) });
        }

        let builtin_user = ["builtinRepairkit_user".to_string()];
        assert_eq!(defs[5].compact_descr.to_int(), 1531);
        assert!(defs[4].filter.allows(0, &builtin_user) && defs[4].filter.allows(0, &[]));
        assert!(!defs[5].filter.allows(0, &builtin_user) && defs[5].filter.allows(0, &[]));
        assert!(defs[6].filter.allows(0, &builtin_user) && !defs[6].filter.allows(0, &[]));

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: there are two fuels, for any vehicle, and a crew bonus for each
    /// nation.
    #[test]
    fn real_passive_consumables() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let defs = ConsumableDef::load_all(&fs).unwrap();

        let fuels = defs.iter()
            .filter(|def| def.kind == ConsumableKind::Fuel)
            .map(|def| (def.compact_descr.id, def.engine_power_factor, def.turret_speed_factor, def.filter.clone()))
            .collect::<Vec<_>>();
        assert_eq!(fuels, [(65, 1.05, 1.05, ConsumableFilter::Any), (66, 1.1, 1.1, ConsumableFilter::Any)]);

        for nation in 0..NATIONS.len() as u8 {
            let bonuses = defs.iter()
                .filter(|def| def.kind == ConsumableKind::CrewBonus && def.filter.allows(nation, &[]))
                .map(|def| (def.crew_level_increase, def.cooldown, def.builtin))
                .collect::<Vec<_>>();
            assert_eq!(bonuses, [(10.0, 0.0, false)], "{}", NATIONS[usize::from(nation)]);
        }

    }

}
