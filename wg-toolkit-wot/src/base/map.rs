//! The maps battles are on: every map of the game with standard battles, its definition
//! read once as the base app starts, the modes it is played in, its spawn slots, and its
//! space loaded once a battle is on it.
//!
//! A map is played in a mode if its [`MapModes`] say so. By the game's own data, a map
//! is played in random battles and in training rooms unless battles are only on it when
//! asked for by name, as on the game's event maps
//! ([`ArenaTypeDef::explicit_request_only`]), which its client doesn't offer for
//! training rooms either. Given `--map`, random battles are on those maps only.

use std::time::Instant;
use std::sync::Arc;
use std::io;

use bitflags::bitflags;
use tracing::info;
use glam::Vec2;
use rand::Rng;

use wgtk::res::fs::ResFilesystem;
use wgtk::space::Space;

use crate::game::arena_defs::{ArenaTypeDef, STANDARD_GAMEPLAY};
use crate::game::item_defs::{invalid, VehicleClass};
use crate::CliResult;


/// Each map's spawn slots, where the real server starts the vehicles of its random
/// standard battles, as `wot tool spawns` extracts them from the game's replays: rows
/// of `map,team,x,z,yaw`, then how many battles started a vehicle of each class on it,
/// in the order of [`VehicleClass::ALL`].
const SPAWN_SLOTS: &str = include_str!("../../data/spawn_slots.csv");

/// Every map with standard battles, by its index.
#[derive(Debug)]
pub struct MapRegistry {
    /// Every map with standard battles, in the order of the game's arena list.
    maps: Vec<Map>,
}

/// A map of the registry: its definition, the modes it is played in, its spawn slots,
/// and its space once a battle needed it.
#[derive(Debug)]
pub struct Map {
    /// Its definition, as the game has it.
    pub def: ArenaTypeDef,
    /// Each team's spawn slots in standard battles, where the real server starts its
    /// vehicles, with the classes it starts on each: none on a map no replay showed.
    pub spawn_slots: [Vec<SpawnSlot>; 2],
    /// The modes it is played in.
    modes: MapModes,
    /// Its space, loaded by [`MapRegistry::space`].
    space: Option<Arc<Space>>,
}

/// A spot where the real server starts one of a team's vehicles, of the classes it
/// starts there, see [`SPAWN_SLOTS`].
#[derive(Debug, Clone)]
pub struct SpawnSlot {
    /// Where, on the ground plane.
    pub position: Vec2,
    /// The yaw its vehicle starts with, in radians.
    pub yaw: f32,
    /// How many replayed battles started a vehicle of each class on it, by class.
    class_battles: [u32; VehicleClass::ALL.len()],
}

bitflags! {

    /// The modes of battle a map is played in, see [`MapRegistry::draw`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct MapModes: u8 {
        /// The random battles of the battle queue.
        const RANDOM = 1;
        /// The battles of training rooms.
        const TRAINING = 2;
    }

}

impl MapRegistry {

    /// Read every map's definition, each played in the modes the game's data say, see
    /// the module's documentation, random battles only on those of the `random` names if
    /// any.
    pub fn load(fs: &ResFilesystem, random: &[String]) -> CliResult<Self> {

        let start = Instant::now();
        let map_defs = ArenaTypeDef::load_all(fs)
            .map_err(|e| format!("Failed to load the maps: {e}"))?;

        let mut maps = Vec::new();
        for def in map_defs {
            let spawn_slots = SpawnSlot::of_map(&def.name)
                .map_err(|e| format!("Failed to read the spawn slots of {}: {e}", def.name))?;
            let modes = if def.explicit_request_only { MapModes::empty() } else { MapModes::all() };
            maps.push(Map {
                def,
                spawn_slots,
                modes,
                space: None,
            });
        }

        if !random.is_empty() {
            for map in &mut maps {
                map.modes.remove(MapModes::RANDOM);
            }
            for name in random {
                let map = maps.iter_mut()
                    .find(|map| map.def.name == *name)
                    .ok_or_else(|| format!("No map {name} with standard battles"))?;
                map.modes.insert(MapModes::RANDOM);
            }
        }

        let random = maps.iter().filter(|map| map.modes.contains(MapModes::RANDOM)).count();
        let training = maps.iter().filter(|map| map.modes.contains(MapModes::TRAINING)).count();
        if random == 0 || training == 0 {
            return Err("No map for random battles or training rooms".to_string());
        }

        info!(
            maps = maps.len(),
            random,
            training,
            "Read the maps with standard battles in {:.1?}",
            start.elapsed(),
        );

        Ok(Self { maps })

    }

    /// A map drawn at random among those played in this mode, for a battle.
    pub fn draw(&self, mode: MapModes) -> usize {

        let played = self.maps.iter()
            .enumerate()
            .filter(|(_, map)| map.modes.contains(mode))
            .map(|(index, _)| index)
            .collect::<Vec<_>>();

        played[rand::thread_rng().gen_range(0..played.len())]

    }

    /// The map of this arena type id, of its standard battles, if it is played in this
    /// mode.
    pub fn played(&self, type_id: i32, mode: MapModes) -> Option<usize> {
        self.maps.iter().position(|map| map.def.type_id == type_id && map.modes.contains(mode))
    }

    /// The map of this index.
    pub fn map(&self, map: usize) -> &Map {
        &self.maps[map]
    }

    /// The definition of the map of this index.
    pub fn def(&self, map: usize) -> &ArenaTypeDef {
        &self.maps[map].def
    }

    /// The space of the map of this index, loaded from the game's resources if it isn't
    /// yet, with its terrain for vehicles to rest on and its static models to collide
    /// with.
    pub fn space(&mut self, fs: &ResFilesystem, map: usize) -> io::Result<Arc<Space>> {

        let registered = &mut self.maps[map];
        if let Some(space) = &registered.space {
            return Ok(space.clone());
        }

        let start = Instant::now();
        let loaded = Arc::new(Space::load(fs, &registered.def.geometry, STANDARD_GAMEPLAY)?);
        info!(
            map = %registered.def.name,
            triangles = loaded.statics.len(),
            trees = loaded.statics.trees().len(),
            plants = loaded.foliage.plants().len(),
            waters = loaded.water.bodies(),
            shoreline = loaded.water.shoreline().len(),
            "Loaded a map's space in {:.1?}",
            start.elapsed(),
        );

        registered.space = Some(loaded.clone());
        Ok(loaded)

    }

}

impl SpawnSlot {

    /// A map's spawn slots in standard battles, each team's, from [`SPAWN_SLOTS`].
    fn of_map(name: &str) -> io::Result<[Vec<Self>; 2]> {

        let mut slots = [Vec::new(), Vec::new()];
        for line in SPAWN_SLOTS.lines().skip(1) {

            let fields = line.split(',').collect::<Vec<_>>();
            if fields.len() < 5 {
                return Err(invalid(format!("malformed spawn slot: {line}")));
            }
            if fields[0] != name {
                continue;
            }

            let team_index = match fields[1] {
                "1" => 0,
                "2" => 1,
                _ => return Err(invalid(format!("spawn slot of no team: {line}"))),
            };
            let place = fields[2..5].iter()
                .map(|field| field.parse::<f32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| invalid(format!("malformed spawn slot: {line}")))?;
            let class_battles = fields[5..].iter()
                .map(|battles| battles.parse::<u32>().ok())
                .collect::<Option<Vec<_>>>()
                .and_then(|class_battles| class_battles.try_into().ok())
                .ok_or_else(|| invalid(format!("malformed spawn slot: {line}")))?;

            slots[team_index].push(Self {
                position: Vec2::new(place[0], place[1]),
                yaw: place[2],
                class_battles,
            });

        }

        Ok(slots)

    }

    /// How many replayed battles started a vehicle of this class on it.
    pub fn battles_of(&self, class: VehicleClass) -> u32 {
        self.class_battles[class as usize]
    }

    /// How many replayed battles started a vehicle on it.
    pub fn battles(&self) -> u32 {
        self.class_battles.iter().sum()
    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// Every map's spawn slots in the table read.
    #[test]
    fn spawn_slots_read() {
        for line in SPAWN_SLOTS.lines().skip(1) {
            let map = line.split(',').next().unwrap();
            SpawnSlot::of_map(map).unwrap();
        }
    }

}
