//! Arena definitions, read from the game's `scripts/arena_defs`: `_list_.xml` gives each
//! map's geometry id and name, `<name>.xml` its definition.

use std::io;

use glam::Vec2;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::Element;

use super::item_defs::{invalid, read_xml, VehicleClass};


/// The gameplay type of standard battles, capture the flag.
pub const STANDARD_GAMEPLAY: &str = "ctf";

/// Each map's spawn slots, where the real server starts the vehicles of its random
/// standard battles, as `wot tool spawns` extracts them from the game's replays: rows
/// of `map,team,x,z,yaw`, then how many battles started a vehicle of each class on it,
/// in the order of [`VehicleClass::ALL`].
const SPAWN_SLOTS: &str = include_str!("../../data/spawn_slots.csv");


/// A map, with what standard battles on it need.
#[derive(Debug, Clone)]
pub struct ArenaTypeDef {
    /// Its name, `08_ruinberg` say.
    pub name: String,
    /// The arena type id of its standard battles: its geometry id, in the low 16 bits,
    /// with the `ctf` gameplay's, 0, in the high ones.
    pub type_id: i32,
    /// Its geometry's resource path, `spaces/08_ruinberg` say.
    pub geometry: String,
    /// Its playable area, on the ground plane: its bottom left and upper right corners.
    pub bounds: (Vec2, Vec2),
    /// Where each team spawns in standard battles, on the ground plane: its spawn point
    /// if the map has one, else its base.
    pub spawns: [Spawn; 2],
    /// Each team's spawn slots in standard battles, where the real server starts its
    /// vehicles, with the classes it starts on each: none on a map no replay showed.
    pub spawn_slot_defs: [Vec<SpawnSlotDef>; 2],
}

/// Where a team spawns.
#[derive(Debug, Clone, Copy)]
pub enum Spawn {
    Point(Vec2),
    Base(Vec2),
}

/// A spot where the real server starts one of a team's vehicles, of the classes it
/// starts there.
#[derive(Debug, Clone)]
pub struct SpawnSlotDef {
    /// Where, on the ground plane.
    pub position: Vec2,
    /// The yaw its vehicle starts with, in radians.
    pub yaw: f32,
    /// How many replayed battles started a vehicle of each class on it, by class.
    pub class_battles: [u32; VehicleClass::ALL.len()],
}

impl SpawnSlotDef {

    /// How many replayed battles started a vehicle of this class on it.
    pub fn battles_of(&self, class: VehicleClass) -> u32 {
        self.class_battles[class as usize]
    }

    /// How many replayed battles started a vehicle on it.
    pub fn battles(&self) -> u32 {
        self.class_battles.iter().sum()
    }

}

impl ArenaTypeDef {

    /// Load a map by its name.
    pub fn load(fs: &ResFilesystem, name: &str) -> io::Result<Self> {

        let list = read_xml(fs, "scripts/arena_defs/_list_.xml")?;
        let geometry_id = list.iter_children("map")
            .filter_map(|map| map.as_element())
            .find(|map| map.get_child_string("name") == Some(name))
            .and_then(|map| map.get_child_integer("id"))
            .ok_or_else(|| invalid(format!("no map {name} in the arena list")))?;

        let def = read_xml(fs, &format!("scripts/arena_defs/{name}.xml"))?;
        let geometry = def.get_child_string("geometry")
            .ok_or_else(|| invalid(format!("map {name} has no geometry")))?;
        let bounds = read_bounds(&def, name)?;

        let spawn = |team| {
            let point = def.get_child_value_at(&["gameplayTypes", STANDARD_GAMEPLAY, "teamSpawnPoints", team, "position"]);
            let base = def.get_child_value_at(&["gameplayTypes", STANDARD_GAMEPLAY, "teamBasePositions", team, "position1"]);
            point.and_then(|value| value.as_vec2()).map(Spawn::Point)
                .or_else(|| base.and_then(|value| value.as_vec2()).map(Spawn::Base))
                .ok_or_else(|| invalid(format!("map {name} has no standard battle spawn for {team}")))
        };
        let spawns = [spawn("team1")?, spawn("team2")?];
        let spawn_slot_defs = read_spawn_slots(name)?;

        Ok(Self {
            name: name.to_string(),
            type_id: geometry_id as i32,
            geometry: geometry.to_string(),
            bounds,
            spawns,
            spawn_slot_defs,
        })

    }

}

/// A map's playable area from its definition, as [`ArenaTypeDef::bounds`] gives it:
/// every map has one, those without standard battles too, story mode's say.
pub fn read_bounds(def: &Element, name: &str) -> io::Result<(Vec2, Vec2)> {
    let corner = |key| def.get_child_value_at(&["boundingBox", key]).and_then(|value| value.as_vec2())
        .ok_or_else(|| invalid(format!("map {name} has no bounding box")));
    Ok((corner("bottomLeft")?, corner("upperRight")?))
}

/// A map's spawn slots in standard battles, each team's, from [`SPAWN_SLOTS`].
fn read_spawn_slots(name: &str) -> io::Result<[Vec<SpawnSlotDef>; 2]> {

    let mut slot_defs = [Vec::new(), Vec::new()];
    for line in SPAWN_SLOTS.lines().skip(1) {

        let fields = line.split(',').collect::<Vec<_>>();
        let [map, team, x, z, yaw, ref class_battles @ ..] = fields[..] else {
            return Err(invalid(format!("malformed spawn slot: {line}")));
        };
        if map != name {
            continue;
        }

        let team_index = match team {
            "1" => 0,
            "2" => 1,
            _ => return Err(invalid(format!("spawn slot of no team: {line}"))),
        };
        let [Ok(x), Ok(z), Ok(yaw)] = [x, z, yaw].map(str::parse::<f32>) else {
            return Err(invalid(format!("malformed spawn slot: {line}")));
        };
        let class_battles = class_battles.iter()
            .map(|battles| battles.parse::<u32>().ok())
            .collect::<Option<Vec<_>>>()
            .and_then(|class_battles| class_battles.try_into().ok())
            .ok_or_else(|| invalid(format!("malformed spawn slot: {line}")))?;
        slot_defs[team_index].push(SpawnSlotDef {
            position: Vec2::new(x, z),
            yaw,
            class_battles,
        });

    }

    Ok(slot_defs)

}

#[cfg(test)]
mod tests {

    use super::*;

    /// Every map's spawn slots in the table read.
    #[test]
    fn spawn_slots_read() {
        for line in SPAWN_SLOTS.lines().skip(1) {
            let map = line.split(',').next().unwrap();
            read_spawn_slots(map).unwrap();
        }
    }

}
