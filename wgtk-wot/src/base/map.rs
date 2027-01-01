//! The maps battles are on: every map of the game with standard battles, its definition
//! read once as the base app starts, the modes it is played in, its spawn slots, and its
//! spaces, each gameplay's loaded once a battle asks for it, and unloaded once none uses
//! it, but the last few. All is shared by the battles, see [`MapSpaceUse`].
//!
//! A map is played in a mode if its [`MapModes`] say so. By the game's own data, a map
//! is played in random battles and in training rooms unless battles are only on it when
//! asked for by name, as on the game's event maps
//! ([`ArenaTypeDef::explicit_request_only`]), which its client doesn't offer for
//! training rooms either. Given `--map`, random battles are on those maps only.

use std::sync::{Arc, Mutex, MutexGuard};
use std::collections::HashMap;
use std::time::Instant;
use std::cmp::Reverse;
use std::io;

use rand::seq::IteratorRandom;
use bitflags::bitflags;
use tracing::info;
use glam::Vec2;

use wgtk::program::ProgramResult;
use wgtk::res::fs::ResFilesystem;
use wgtk::space::Space;

use crate::res::arena_def::{ArenaGameplay, ArenaTypeDef};
use crate::res::item_def::{invalid, VehicleClass};

use super::battle::Team;


/// Each map's spawn slots, where the real server starts the vehicles of its random
/// standard battles, as `wgtk-wot spawns` extracts them from the game's replays: rows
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
    /// The maps' spaces, those in use and the last that were.
    spaces: MapSpaces,
    /// The game's resources, the spaces' files.
    fs: ResFilesystem,
}

/// A map of the [`MapRegistry`], its index in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapId(usize);

/// A map of the registry: its definition, the modes it is played in and its spawn slots.
#[derive(Debug)]
pub struct Map {
    /// Its definition, as the game has it.
    def: ArenaTypeDef,
    /// Each team's spawn slots in standard battles, by [`Team::index`], see
    /// [`Map::spawn_slots`].
    spawn_slots: [Vec<SpawnSlot>; 2],
    /// The modes it is played in.
    modes: MapModes,
}

/// The spaces of the maps, each gameplay's, shared with what uses them, see [`MapSpaceUse`].
#[derive(Debug, Clone, Default)]
struct MapSpaces(Arc<Mutex<HashMap<(MapId, ArenaGameplay), MapSpace>>>);

/// A map's space, loaded or being loaded.
#[derive(Debug)]
struct MapSpace {
    /// The name of its map.
    map_name: String,
    /// The space, none until loaded.
    loaded: LoadedSpace,
    /// How many battles use it, or wait for it to be loaded.
    users: usize,
    /// When a battle last used it.
    used: Instant,
}

/// A space once loaded, locked meanwhile by the battle loading it, for the others to wait for it.
type LoadedSpace = Arc<Mutex<Option<Arc<Space>>>>;

/// The use of a map's space by a battle, see [`MapRegistry::use_space`]: it isn't unloaded until
/// this is dropped.
#[derive(Debug)]
pub struct MapSpaceUse {
    /// The spaces.
    spaces: MapSpaces,
    /// Its map.
    map_id: MapId,
    /// Its gameplay.
    gameplay: ArenaGameplay,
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

    /// The modes of battle a map is played in, see [`MapRegistry::draw_map`].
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
    pub fn load(fs: &ResFilesystem, random: &[String]) -> ProgramResult<Self> {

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
            spaces: MapSpaces::default(),
            fs: fs.clone(),
        })

    }

    /// A map drawn at random among those played in this mode, for a battle.
    pub fn draw_map(&self, mode: MapModes) -> MapId {
        self.maps.iter()
            .enumerate()
            .filter(|(_, map)| map.modes.contains(mode))
            .map(|(index, _)| MapId(index))
            .choose(&mut rand::thread_rng())
            .expect("a map for each mode, see MapRegistry::load")
    }

    /// The definitions of the maps played in this mode.
    pub fn map_defs(&self, mode: MapModes) -> impl Iterator<Item = &ArenaTypeDef> {
        self.maps.iter()
            .filter(move |map| map.modes.contains(mode))
            .map(|map| &map.def)
    }

    /// The map of this arena type id, of its standard battles, if it is played in this
    /// mode.
    pub fn played_map(&self, type_id: i32, mode: MapModes) -> Option<MapId> {
        self.maps.iter()
            .position(|map| map.def.type_id == type_id && map.modes.contains(mode))
            .map(MapId)
    }

    /// The map of this arena type id, in whatever mode, if it has it.
    pub fn map_of_type(&self, type_id: i32) -> Option<MapId> {
        self.maps.iter()
            .position(|map| map.def.type_id == type_id)
            .map(MapId)
    }

    /// This map.
    pub fn map(&self, map_id: MapId) -> &Map {
        &self.maps[map_id.0]
    }

    /// The definition of this map.
    pub fn map_def(&self, map_id: MapId) -> &ArenaTypeDef {
        &self.maps[map_id.0].def
    }

    /// The map of a training room's arena type id, if played in training rooms: of a map
    /// in their pool, in standard battle, the only gameplay its battles have.
    pub fn training_map(&self, arena_type_id: i32) -> Option<MapId> {
        self.played_map(arena_type_id, MapModes::TRAINING)
            .filter(|_| ArenaGameplay::of_arena_type(arena_type_id) == Some(ArenaGameplay::Ctf))
    }

    /// The space of this map, of this gameplay, which stays loaded as long as what comes with it is
    /// kept. It is loaded now if it isn't yet, which takes seconds, or waited for if another battle is
    /// loading it.
    pub fn use_space(&self, map_id: MapId, gameplay: ArenaGameplay) -> io::Result<(MapSpaceUse, Arc<Space>)> {

        let (space_use, loaded) = self.spaces.add_user(map_id, gameplay, &self.map_def(map_id).name);
        let mut loaded = loaded.lock()
            .map_err(|_| io::Error::other("the thread loading the space panicked"))?;

        let space = match &*loaded {
            Some(space) => Arc::clone(space),
            None => {
                let space = Arc::new(self.load_space(map_id, gameplay)?);
                *loaded = Some(Arc::clone(&space));
                space
            }
        };

        Ok((space_use, space))

    }

    /// Load the space of this map, of this gameplay.
    fn load_space(&self, map_id: MapId, gameplay: ArenaGameplay) -> io::Result<Space> {
        let start = Instant::now();
        let map_def = self.map_def(map_id);
        let space = Space::load(&self.fs, &map_def.geometry, gameplay.name())?;
        info!(map = %map_def.name, ?gameplay, "Loaded a map's space in {:.1?}", start.elapsed());
        Ok(space)
    }

}

impl MapSpaces {

    /// One more battle uses this space, of the map of this name.
    fn add_user(&self, map_id: MapId, gameplay: ArenaGameplay, map_name: &str) -> (MapSpaceUse, LoadedSpace) {

        let mut spaces = self.lock();
        let space = spaces.entry((map_id, gameplay)).or_insert_with(|| MapSpace {
            map_name: map_name.to_string(),
            loaded: LoadedSpace::default(),
            users: 0,
            used: Instant::now(),
        });

        space.users += 1;
        (MapSpaceUse { spaces: self.clone(), map_id, gameplay }, Arc::clone(&space.loaded))

    }

    /// One battle less uses this space: those that none uses are unloaded, but the
    /// [`KEPT_UNUSED_SPACES`] last used. Those that failed to load aren't kept, to be tried again.
    fn remove_user(&self, map_id: MapId, gameplay: ArenaGameplay) {

        let mut spaces = self.lock();
        if let Some(space) = spaces.get_mut(&(map_id, gameplay)) {
            space.users -= 1;
            space.used = Instant::now();
        }

        let mut unused = spaces.iter()
            .filter(|(_, space)| space.users == 0)
            .map(|(&key, space)| (space.is_loaded(), space.used, key))
            .collect::<Vec<_>>();

        // The failed ones last.
        unused.sort_by_key(|&(loaded, used, _)| Reverse((loaded, used)));
        for (index, (loaded, _, key)) in unused.into_iter().enumerate() {
            if index >= KEPT_UNUSED_SPACES || !loaded {
                if let Some(space) = spaces.remove(&key) {
                    info!(map = %space.map_name, gameplay = ?key.1, "Unloaded a map's space");
                }
            }
        }

    }

    /// The spaces, for one of the battles.
    fn lock(&self) -> MutexGuard<'_, HashMap<(MapId, ArenaGameplay), MapSpace>> {
        self.0.lock().expect("a battle panicked, using the spaces")
    }

}

impl MapSpace {

    /// Whether it is loaded, none being loading it.
    fn is_loaded(&self) -> bool {
        self.loaded.lock().is_ok_and(|loaded| loaded.is_some())
    }

}

impl Drop for MapSpaceUse {
    fn drop(&mut self) {
        self.spaces.remove_user(self.map_id, self.gameplay);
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

    /// A space is there as long as it is used, then the last used stay, but not those that failed to load.
    #[test]
    fn unused_spaces() {

        let spaces = MapSpaces::default();
        let mut uses = Vec::new();
        for map in 0..5 {
            let (space_use, loaded) = spaces.add_user(MapId(map), ArenaGameplay::Ctf, "map");
            if map != 4 {
                *loaded.lock().unwrap() = Some(Arc::new(Space::default()));
            }
            uses.push(space_use);
        }
        let (again, _) = spaces.add_user(MapId(0), ArenaGameplay::Ctf, "map");

        assert_eq!(kept_maps(&spaces), [0, 1, 2, 3, 4]);
        drop(uses);
        assert_eq!(kept_maps(&spaces), [0, 2, 3]);
        drop(again);
        assert_eq!(kept_maps(&spaces), [0, 3]);

    }

    /// The maps whose spaces are kept, in order.
    fn kept_maps(spaces: &MapSpaces) -> Vec<usize> {
        let mut kept = spaces.lock().keys().map(|(map, _)| map.0).collect::<Vec<_>>();
        kept.sort();
        kept
    }

    /// Every map's spawn slots in the table read.
    #[test]
    fn spawn_slots_read() {
        for line in SPAWN_SLOTS.lines().skip(1) {
            let map = line.split(',').next().unwrap();
            SpawnSlot::of_map(map).unwrap();
        }
    }

}
