//! The maps battles are on: every map of the game with standard battles, its definition
//! read once as the base app starts, the modes it is played in, its spawn slots, and its
//! spaces, each gameplay's loaded on a thread of its own once a battle gathers on it, and
//! unloaded once no battle uses it, but the last few.
//!
//! A map is played in a mode if its [`MapModes`] say so. By the game's own data, a map
//! is played in random battles and in training rooms unless battles are only on it when
//! asked for by name, as on the game's event maps
//! ([`ArenaTypeDef::explicit_request_only`]), which its client doesn't offer for
//! training rooms either. Given `--map`, random battles are on those maps only.

use std::thread::{self, JoinHandle};
use std::collections::HashMap;
use std::cmp::Reverse;
use std::time::Instant;
use std::sync::Arc;
use std::io;

use rand::seq::IteratorRandom;
use tracing::{info, warn};
use bitflags::bitflags;
use glam::Vec2;

use wgtk::res::fs::ResFilesystem;
use wgtk::space::Space;

use crate::game::arena_def::{ArenaGameplay, ArenaTypeDef};
use crate::game::item_def::{invalid, VehicleClass};
use crate::CliResult;

use super::battle::Team;


/// Each map's spawn slots, where the real server starts the vehicles of its random
/// standard battles, as `wot tool spawns` extracts them from the game's replays: rows
/// of `map,team,x,z,yaw`, then how many battles started a vehicle of each class on it,
/// in the order of [`VehicleClass::ALL`].
const SPAWN_SLOTS: &str = include_str!("../../data/map/spawn_slots.csv");

/// How many spaces no battle uses stay loaded, the last used, for the next battles on
/// them not to wait: our choice, a space taking about 300 MB.
const KEPT_UNUSED_SPACES: usize = 2;

/// Every map with standard battles, by its [`MapId`].
#[derive(Debug)]
pub struct MapRegistry {
    /// Every map with standard battles, in the order of the game's arena list, by the
    /// index of its [`MapId`].
    maps: Vec<Map>,
    /// The game's resources, the spaces' files.
    fs: ResFilesystem,
}

/// A map of the [`MapRegistry`], its index in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapId(usize);

/// A map of the registry: its definition, the modes it is played in, its spawn slots,
/// and its spaces once battles needed them.
#[derive(Debug)]
pub struct Map {
    /// Its definition, as the game has it.
    def: ArenaTypeDef,
    /// Each team's spawn slots in standard battles, by [`Team::index`], see
    /// [`Map::spawn_slots`].
    spawn_slots: [Vec<SpawnSlot>; 2],
    /// The modes it is played in.
    modes: MapModes,
    /// Its spaces, each gameplay's, loading or loaded once asked for, see
    /// [`MapRegistry::load_space`].
    spaces: HashMap<ArenaGameplay, MapSpace>,
}

/// Where the loading of a map's space is at, see [`MapRegistry::load_space`].
#[derive(Debug)]
enum MapSpace {
    /// Being loaded on this thread of its own.
    Loading(JoinHandle<io::Result<Space>>),
    /// Loaded.
    Loaded {
        /// The space, its battles holding it too.
        space: Arc<Space>,
        /// When it was last seen used, by a battle or a gathering.
        used: Instant,
    },
}

/// A loaded space no battle uses, which [`MapRegistry::unload_unused_spaces`] may unload.
#[derive(Debug)]
struct UnusedSpace {
    /// Its map.
    map: MapId,
    /// Its gameplay.
    gameplay: ArenaGameplay,
    /// When it was last used.
    used: Instant,
}

/// A spot where the real server starts one of a team's vehicles, of the classes it
/// starts there, see [`SPAWN_SLOTS`].
#[derive(Debug, Clone)]
pub struct SpawnSlot {
    /// Where, on the ground plane.
    position: Vec2,
    /// The yaw its vehicle starts with, in radians.
    yaw: f32,
    /// How many replayed battles started a vehicle of each class on it, by class.
    class_battles: [u32; VehicleClass::ALL.len()],
}

bitflags! {

    /// The modes of battle a map is played in, see [`MapRegistry::draw`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct MapModes: u8 {
        /// The random battles of the random queue.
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
                spaces: HashMap::new(),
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

        Ok(Self {
            maps,
            fs: fs.clone(),
        })

    }

    /// A map drawn at random among those played in this mode, for a battle.
    pub fn draw(&self, mode: MapModes) -> MapId {
        self.maps.iter()
            .enumerate()
            .filter(|(_, map)| map.modes.contains(mode))
            .map(|(index, _)| MapId(index))
            .choose(&mut rand::thread_rng())
            .expect("a map for each mode, see MapRegistry::load")
    }

    /// The map of this arena type id, of its standard battles, if it is played in this
    /// mode.
    pub fn played(&self, type_id: i32, mode: MapModes) -> Option<MapId> {
        self.maps.iter()
            .position(|map| map.def.type_id == type_id && map.modes.contains(mode))
            .map(MapId)
    }

    /// The map of this arena type id, in whatever mode, if it has it.
    pub fn of_type(&self, type_id: i32) -> Option<MapId> {
        self.maps.iter()
            .position(|map| map.def.type_id == type_id)
            .map(MapId)
    }

    /// This map.
    pub fn map(&self, map: MapId) -> &Map {
        &self.maps[map.0]
    }

    /// The definition of this map.
    pub fn def(&self, map: MapId) -> &ArenaTypeDef {
        &self.maps[map.0].def
    }

    /// Have the space of this map, of this gameplay, loaded on a thread of its own, unless
    /// it is loaded or loading, until [`Self::join_loaded_spaces`] joins it.
    pub fn load_space(&mut self, map: MapId, gameplay: ArenaGameplay) {

        let registered = &mut self.maps[map.0];
        if registered.spaces.contains_key(&gameplay) {
            return;
        }

        let fs = self.fs.clone();
        let name = registered.def.name.clone();
        let geometry = registered.def.geometry.clone();
        let res = thread::Builder::new()
            .name("map-loader".to_string())
            .spawn(move || {
                let start = Instant::now();
                let space = Space::load(&fs, &geometry, gameplay.name())?;
                info!(map = %name, ?gameplay, "Loaded a map's space in {:.1?}", start.elapsed());
                Ok(space)
            });

        match res {
            Ok(thread) => {
                registered.spaces.insert(gameplay, MapSpace::Loading(thread));
            }
            Err(e) => warn!(map = %registered.def.name, ?gameplay, "Failed to start loading a map's space: {e}"),
        }

    }

    /// Whether the space of this map, of this gameplay, is loading.
    pub fn is_space_loading(&self, map: MapId, gameplay: ArenaGameplay) -> bool {
        matches!(self.maps[map.0].spaces.get(&gameplay), Some(MapSpace::Loading(_)))
    }

    /// The space of this map, of this gameplay, if loaded.
    pub fn space(&self, map: MapId, gameplay: ArenaGameplay) -> Option<Arc<Space>> {
        match self.maps[map.0].spaces.get(&gameplay) {
            Some(MapSpace::Loaded { space, .. }) => Some(space.clone()),
            _ => None,
        }
    }

    /// Join the threads done loading their map's space.
    pub fn join_loaded_spaces(&mut self) {
        for registered in &mut self.maps {

            let finished = registered.spaces.iter()
                .filter(|(_, space)| matches!(space, MapSpace::Loading(thread) if thread.is_finished()))
                .map(|(&gameplay, _)| gameplay)
                .collect::<Vec<_>>();

            for gameplay in finished {
                let Some(MapSpace::Loading(thread)) = registered.spaces.remove(&gameplay) else { continue };
                let loaded = thread.join()
                    .unwrap_or_else(|_| Err(io::Error::other("its thread panicked")));
                match loaded {
                    Ok(space) => {
                        registered.spaces.insert(gameplay, MapSpace::Loaded {
                            space: Arc::new(space),
                            used: Instant::now(),
                        });
                    }
                    Err(e) => warn!(map = %registered.def.name, ?gameplay, "Failed to load a map's space: {e}"),
                }
            }

        }
    }


    /// Unload the spaces no battle uses, nor a gathering waits on, as `gathered` tells by
    /// map and gameplay, but the [`KEPT_UNUSED_SPACES`] last used.
    pub fn unload_unused_spaces(&mut self, gathered: impl Fn(MapId, ArenaGameplay) -> bool) {

        let now = Instant::now();
        let mut unused = Vec::new();
        for (index, registered) in self.maps.iter_mut().enumerate() {
            for (&gameplay, space) in &mut registered.spaces {

                let MapSpace::Loaded { space, used } = space else { continue };
                let map = MapId(index);
                if Arc::strong_count(space) > 1 || gathered(map, gameplay) {
                    *used = now;
                } else {
                    unused.push(UnusedSpace { map, gameplay, used: *used });
                }

            }
        }

        unused.sort_by_key(|unused| Reverse(unused.used));
        for unloaded in unused.iter().skip(KEPT_UNUSED_SPACES) {
            let registered = &mut self.maps[unloaded.map.0];
            registered.spaces.remove(&unloaded.gameplay);
            info!(map = %registered.def.name, gameplay = ?unloaded.gameplay, "Unloaded a map's space");
        }

    }

}

impl Map {

    /// Its definition, as the game has it.
    pub fn def(&self) -> &ArenaTypeDef {
        &self.def
    }

    /// The spawn slots of this team in standard battles, where the real server starts its
    /// vehicles, with the classes it starts on each: none on a map no replay showed.
    pub fn spawn_slots(&self, team: Team) -> &[SpawnSlot] {
        &self.spawn_slots[team.index()]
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

    /// Where, on the ground plane.
    pub fn position(&self) -> Vec2 {
        self.position
    }

    /// The yaw its vehicle starts with, in radians.
    pub fn yaw(&self) -> f32 {
        self.yaw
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
