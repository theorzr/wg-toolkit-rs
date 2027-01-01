//! The crews of the vehicles, see [`CrewMemberDef`].

use wgtk::pxml::Element;

use super::module::VehicleModuleKind;


/// What a crew member does in its vehicle, numbered as the index of its skill in the game's `SKILL_NAMES`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrewRole {
    /// It sees, and makes the others better.
    Commander = 1,
    /// It uses the radio.
    Radioman = 2,
    /// It drives.
    Driver = 3,
    /// It aims.
    Gunner = 4,
    /// It loads.
    Loader = 5,
}

/// A place in a vehicle's crew.
#[derive(Debug, Clone, PartialEq)]
pub struct CrewMemberDef {
    /// Which one it is inside of its vehicle, by its main role, and how many of the same come before.
    pub kind: VehicleModuleKind,
    /// Its roles, its main one first: it also has those that nobody else would do.
    pub roles: Vec<CrewRole>,
    /// The chance that a shell meeting it injures it, up to 1, `chanceToHitByProjectile`.
    pub hit_chance: f32,
    /// The chance that an explosion reaching it does, `chanceToHitByExplosion`.
    pub explosion_hit_chance: f32,
}

impl CrewRole {

    /// That of this name in the game's files.
    fn of_name(name: &str) -> Option<Self> {
        match name {
            "commander" => Some(Self::Commander),
            "radioman" => Some(Self::Radioman),
            "driver" => Some(Self::Driver),
            "gunner" => Some(Self::Gunner),
            "loader" => Some(Self::Loader),
            _ => None,
        }
    }

}

impl CrewMemberDef {

    /// Read those of a vehicle, in its crew's order, with the common `materials`.
    pub fn read_all(materials: &Element, vehicle: &Element) -> Vec<Self> {

        let crew = vehicle.get_child_element("crew");
        let mut member_defs = Vec::<Self>::new();
        for (role_name, other_role_names) in crew.into_iter().flat_map(|crew| crew.iter_children_all()) {

            let Some(role) = CrewRole::of_name(role_name) else { continue };
            let index = member_defs.iter().filter(|member_def| member_def.roles[0] == role).count() + 1;
            let material_name = match role {
                CrewRole::Commander |
                CrewRole::Driver => role_name.to_string(),
                CrewRole::Radioman |
                CrewRole::Gunner |
                CrewRole::Loader => format!("{role_name}_{index}"),
            };

            let Some(kind) = VehicleModuleKind::of_internal_material(&material_name) else { continue };
            let material = materials.get_child_element(&material_name);
            let [hit_chance, explosion_hit_chance] = ["chanceToHitByProjectile", "chanceToHitByExplosion"]
                .map(|name| material.and_then(|material| material.get_child_float(name)).unwrap_or(0.0));

            let other_roles = other_role_names.as_string().into_iter()
                .flat_map(str::split_whitespace)
                .filter_map(CrewRole::of_name);

            member_defs.push(Self {
                kind,
                roles: [role].into_iter().chain(other_roles).collect(),
                hit_chance,
                explosion_hit_chance,
            });

        }

        member_defs

    }

    /// What it mainly does.
    pub fn main_role(&self) -> CrewRole {
        self.roles[0]
    }

}


#[cfg(test)]
mod tests {

    use wgtk::res::fs::ResFilesystem;

    use crate::res::item_def::VehicleDef;

    use super::*;

    /// With the game's `res` directory in `WGT_RES_PATH`: the Chieftain Mk. 6's loader uses its radio, the AMX 50 B's gunner
    /// loads, and a Maus has two loaders, all hit by the same chances.
    #[test]
    fn real_crews() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();

        let chieftain = VehicleDef::load(&fs, "uk", "GB84_Chieftain_Mk6").unwrap().crew_defs;
        let kinds = chieftain.iter().map(|member_def| member_def.kind).collect::<Vec<_>>();
        assert_eq!(kinds, [
            VehicleModuleKind::Commander,
            VehicleModuleKind::Gunner1,
            VehicleModuleKind::Driver,
            VehicleModuleKind::Loader1,
        ]);
        assert_eq!(chieftain[3].roles, [CrewRole::Loader, CrewRole::Radioman]);
        assert!(chieftain.iter().all(|member_def| (member_def.hit_chance, member_def.explosion_hit_chance) == (0.33, 0.15)));

        let amx_50_b = VehicleDef::load_by_full_name(&fs, "france:F10_AMX_50B").unwrap().crew_defs;
        assert!(amx_50_b.iter().any(|member_def| member_def.roles == [CrewRole::Gunner, CrewRole::Loader]));

        let maus = VehicleDef::load_by_full_name(&fs, "germany:G42_Maus").unwrap().crew_defs;
        assert!(maus.iter().any(|member_def| member_def.kind == VehicleModuleKind::Loader2));

    }

}
