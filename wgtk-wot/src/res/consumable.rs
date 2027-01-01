//! What the consumables of the vehicles do, as the game's `common/equipments.xml` has them, see [`ConsumableDef`].

use std::io;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::Element;

use super::item_descr::{IntCompactDescr, ItemType};
use super::item_def;


/// The file of the consumables, with the game's other equipment.
const EQUIPMENTS_PATH: &str = "scripts/item_defs/vehicles/common/equipments.xml";

/// The nation of the consumables, `nations.NONE_INDEX`: they are of none.
const NO_NATION: u8 = 15;

/// What using a consumable does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumableKind {
    /// It repairs all the damaged modules, tagged `repairkit`.
    RepairKit,
    /// It heals the crew, ending its stun, tagged `medkit`.
    FirstAidKit,
    /// It puts out a fire, tagged `extinguisher`.
    Extinguisher,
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
}

/// A consumable.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsumableDef {
    /// Which one: its id is what a client asks to use it by.
    pub compact_descr: IntCompactDescr,
    /// What using it does.
    pub kind: ConsumableKind,
    /// Which vehicles may carry it.
    pub filter: ConsumableFilter,
    /// Whether it comes with its vehicles, tagged `builtin`: it is free, never used up nor kept in the depot.
    pub builtin: bool,
    /// How long after being used it can be again, `cooldownSeconds`.
    pub cooldown: f32,
    /// What the speed of the crew's repairs is multiplied by as long as it is carried, 1 for most: a large
    /// repair kit's `bonusValue` more.
    pub repair_speed_factor: f32,
    /// What the length of the crew's stuns is multiplied by as long as it is carried, 1 for most: a large first
    /// aid kit's `stunResistanceDuration` less.
    pub stun_duration_factor: f32,
}

impl ConsumableKind {

    /// That of a consumable with these tags, if it is one of these.
    fn of_tags(tags: &str) -> Option<Self> {
        tags.split_whitespace().find_map(|tag| match tag {
            "repairkit" => Some(Self::RepairKit),
            "medkit" => Some(Self::FirstAidKit),
            "extinguisher" => Some(Self::Extinguisher),
            _ => None,
        })
    }

}

impl ConsumableFilter {

    /// Read it from the section of its consumable.
    fn read(equipment: &Element) -> Self {
        if let Some(tag) = Self::read_tag(equipment, "include") {
            Self::WithTag(tag)
        } else if let Some(tag) = Self::read_tag(equipment, "exclude") {
            Self::WithoutTag(tag)
        } else {
            Self::Any
        }
    }

    /// The tag of the vehicles that this side of the filter is about, if any.
    fn read_tag(equipment: &Element, side: &str) -> Option<String> {
        equipment.get_child_value_at(&["vehicleFilter", side, "vehicle", "tags"])?
            .as_string()
            .map(|tag| tag.trim().to_string())
    }

    /// Whether a vehicle with these tags may carry it.
    pub fn allows(&self, vehicle_tags: &[String]) -> bool {
        match self {
            Self::Any => true,
            Self::WithTag(tag) => vehicle_tags.contains(tag),
            Self::WithoutTag(tag) => !vehicle_tags.contains(tag),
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
            ConsumableKind::Extinguisher => 0.0,
        };

        Some(Self {
            compact_descr: IntCompactDescr {
                item_type: ItemType::Equipment,
                nation: NO_NATION,
                id: equipment.get_child_integer("id")?.try_into().ok()?,
            },
            kind,
            filter: ConsumableFilter::read(equipment),
            builtin: tags.split_whitespace().any(|tag| tag == "builtin"),
            cooldown: script.get_child_float("cooldownSeconds")?,
            repair_speed_factor: 1.0 + repair_speed_bonus,
            stun_duration_factor: 1.0 - script.get_child_float("stunResistanceDuration").unwrap_or(0.0),
        })

    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// With the game's `res` directory in `WGT_RES_PATH`: the consumables are these, and the large repair kit is for the
    /// vehicles without a built-in one.
    #[test]
    fn real_consumables() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let defs = ConsumableDef::load_all(&fs).unwrap();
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
        }

        let builtin_user = ["builtinRepairkit_user".to_string()];
        assert_eq!(defs[5].compact_descr.to_int(), 1531);
        assert!(defs[4].filter.allows(&builtin_user) && defs[4].filter.allows(&[]));
        assert!(!defs[5].filter.allows(&builtin_user) && defs[5].filter.allows(&[]));
        assert!(defs[6].filter.allows(&builtin_user) && !defs[6].filter.allows(&[]));

    }

}
