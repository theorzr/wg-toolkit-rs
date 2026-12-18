//! Where a battle's vehicles start: on their team's spawn slots, where the real server
//! starts their class, then in rows from their team's start, on the map's spawn points
//! or behind its bases.

use std::f32::consts::{PI, TAU};

use glam::{Vec2, Vec3};

use wgtk::space::terrain::Terrain;

use crate::game::arena_defs::{ArenaTypeDef, Spawn};
use crate::game::item_defs::VehicleClass;
use crate::base::map::{Map, SpawnSlot};

use super::team::Team;


/// How far behind its base a team starts, in metres, on maps without spawn points: about
/// as captured.
const SPAWN_BEHIND_BASE: f32 = 40.0;
/// How far inside the map's bounds a team starts at least, in metres.
const SPAWN_MARGIN: f32 = 20.0;

/// How far apart a team's vehicles start side by side, in metres, and its rows of
/// [`SLOT_ROW`] one behind the other.
const SLOT_SPACING: f32 = 12.0;
const ROW_SPACING: f32 = 15.0;
const SLOT_ROW: u32 = 5;


/// Where a team's vehicles start: on its spawn slots, one each, by class, then in rows.
#[derive(Debug, Clone)]
pub struct TeamSpawn {
    /// Its spawn slots no vehicle took yet.
    free_slots: Vec<FreeSlot>,
    /// Where the rows of its vehicles beyond its slots start.
    rows: TeamStart,
    /// How many of its vehicles started in its rows.
    row_count: u32,
}

/// One of a team's spawn slots that no vehicle took yet.
#[derive(Debug, Clone)]
struct FreeSlot {
    /// Where its vehicle starts.
    start: TeamStart,
    /// The slot, with the classes the real server starts there.
    spawn_slot: SpawnSlot,
}

impl TeamSpawn {

    /// Where a team's vehicles start on a map: on its spawn slots, then in rows from its
    /// start, see [`TeamStart::team`].
    pub fn team(map: &Map, terrain: &Terrain, team: Team) -> Self {
        let free_slots = map.spawn_slots[team.index()].iter()
            .map(|spawn_slot| FreeSlot {
                start: TeamStart::at(spawn_slot.position, spawn_slot.yaw, terrain),
                spawn_slot: spawn_slot.clone(),
            })
            .collect();
        Self::new(free_slots, TeamStart::team(&map.def, terrain, team))
    }

    /// A team's vehicles on these slots, then in rows from this start.
    fn new(free_slots: Vec<FreeSlot>, rows: TeamStart) -> Self {
        Self { free_slots, rows, row_count: 0 }
    }

    /// A team's vehicles in rows from this start.
    pub fn rows(start: TeamStart) -> Self {
        Self::new(Vec::new(), start)
    }

    /// Where its next vehicle, of this class, starts: on the free slot the real server
    /// starts its class on most, the one it starts any on most between equals, else in
    /// its rows.
    pub fn next_start(&mut self, class: VehicleClass, terrain: &Terrain) -> TeamStart {

        let best_slot = self.free_slots.iter()
            .enumerate()
            .max_by_key(|(_, slot)| (slot.spawn_slot.battles_of(class), slot.spawn_slot.battles()))
            .map(|(index, _)| index);

        match best_slot {
            Some(index) => self.free_slots.swap_remove(index).start,
            None => {
                self.row_count += 1;
                self.rows.slot(self.row_count - 1, terrain)
            }
        }

    }

    /// Its first vehicle settled at this start: its rows go on from it, if it stood in
    /// them.
    pub fn first_settled(&mut self, start: TeamStart) {
        if self.row_count == 1 {
            self.rows = start;
        }
    }

}

/// Where a vehicle starts.
#[derive(Debug, Clone, Copy)]
pub struct TeamStart {
    /// Where on the ground, in the map's space.
    pub position: Vec3,
    /// Roll, pitch and yaw.
    pub direction: Vec3,
}

impl TeamStart {

    /// Where a team's vehicle starts on a map: at its spawn point, else
    /// [`SPAWN_BEHIND_BASE`] behind its base, facing the enemy's spawn, inside the map and
    /// on the ground.
    pub fn team(map_def: &ArenaTypeDef, terrain: &Terrain, team: Team) -> Self {
        let own = map_def.spawns[team.index()];
        let enemy = map_def.spawns[team.enemy().index()];
        let forward = (spawn_point(enemy) - spawn_point(own)).normalize_or_zero();
        let at = match own {
            Spawn::Point(at) => at,
            Spawn::Base(at) => at - forward * SPAWN_BEHIND_BASE,
        };
        let (min, max) = map_def.bounds;
        let at = at.clamp(min + SPAWN_MARGIN, max - SPAWN_MARGIN);
        let height = terrain.height_at(at.x, at.y).unwrap_or(0.0);
        Self {
            position: Vec3::new(at.x, height, at.y),
            direction: Vec3::new(0.0, 0.0, forward.x.atan2(forward.y)),
        }
    }

    /// A start at the given point and yaw, on the ground.
    pub fn at(at: Vec2, yaw: f32, terrain: &Terrain) -> Self {
        let height = terrain.height_at(at.x, at.y).unwrap_or(0.0);
        Self {
            position: Vec3::new(at.x, height, at.y),
            direction: Vec3::new(0.0, 0.0, packed_yaw(yaw)),
        }
    }

    /// Where a team's vehicle of this slot starts, from this start, its team's: the first
    /// here, the next ones beside it, either side in turn, in rows of [`SLOT_ROW`], each
    /// behind the last, on the ground.
    pub fn slot(self, slot: u32, terrain: &Terrain) -> Self {
        let row = slot / SLOT_ROW;
        let column = slot % SLOT_ROW;
        let side = (column + 1) / 2;
        let side = if column % 2 == 1 { side as f32 } else { -(side as f32) };
        let yaw = self.direction.z;
        let forward = Vec3::new(yaw.sin(), 0.0, yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        let mut position = self.position + right * side * SLOT_SPACING - forward * row as f32 * ROW_SPACING;
        position.y = terrain.height_at(position.x, position.z).unwrap_or(position.y);
        Self {
            position,
            direction: self.direction,
        }
    }

    /// A start `distance` metres in front of this one, facing it, on the ground.
    pub fn facing(self, distance: f32, terrain: &Terrain) -> Self {
        let yaw = self.direction.z;
        let mut position = self.position + Vec3::new(yaw.sin(), 0.0, yaw.cos()) * distance;
        position.y = terrain.height_at(position.x, position.z).unwrap_or(position.y);
        Self {
            position,
            direction: Vec3::new(0.0, 0.0, packed_yaw(yaw + PI)),
        }
    }

}

/// Where a spawn is, a point or a base.
fn spawn_point(spawn: Spawn) -> Vec2 {
    match spawn {
        Spawn::Point(at) |
        Spawn::Base(at) => at,
    }
}

/// A yaw in [-π, π), as angles are packed.
fn packed_yaw(yaw: f32) -> f32 {
    (yaw + PI).rem_euclid(TAU) - PI
}
