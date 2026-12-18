//! Destructibles: what a hull rams and breaks ([`Hull::ram`]), what shells break
//! ([`Rubble::shoot`]), and what of them still stands ([`Rubble`]).
//!
//! The [`Statics`] is the map as built and never changes. What broke during the
//! battle is the world's [`Rubble`]. A [`DestructiblePiece`] is what the client
//! numbers: a destructible by its chunk's id and its index there, and for a house, which
//! module, by its material kind. A house can be placed as several models, all of them
//! the same piece, so breaking one breaks the others with it.
//!
//! ```text
//!   a triangle the hull touches, of kind Destructible
//!     │ triangle.instance
//!     ▼
//!   statics.destructible(instance) ──▶ DestructibleModel { chunk_id, index, kind, … }
//!     │                                   │ a house: its module by triangle.material_kind
//!     ▼                                   ▼
//!   DestructiblePiece                 ──▶ in rubble.broken?  yes: it is gone, ignored
//!     { chunk_id, index, module }                            no:  it stands
//! ```
//!
//! What a piece still standing does depends on its kind:
//!
//! - A **house's module** blocks like a wall ([`Rubble::blocks`], see the `walls`
//!   module) until it breaks.
//! - A **tree** does too, by its trunk, which the statics give it, see
//!   [`StaticTriangle::trunk`](wgtk::space::statics::StaticTriangle::trunk). A bush is
//!   one, of 3 health: it barely slows the hull.
//! - A **car, fence, post or barrel** never blocks. The hull drives into it, damaging
//!   it on each tick it overlaps it, until it breaks.
//! - A destructible body of a model the client doesn't number is ignored altogether.
//!   Nobody could tell the client it broke.
//!
//! What a piece leaves once broken (`StaticBodyKind::Remains`), a car's ramp, what is
//! left of it crushed, is nothing until then, and ground driven over after, see
//! [`Rubble::blocks`]. Its wreck (`StaticBodyKind::Wreck`), a carriage's, stops shells
//! and vehicles once it broke, see [`Rubble::left`], but those it broke around, the one
//! that rammed it say: they drive out through its walls, held up by its flatter faces,
//! onto which they rise, see [`Hull::find_wrecks`].
//!
//! # Ramming
//!
//! [`Hull::ram`] runs before its body moves, looking ahead: the pieces it rams are those
//! its collision box, around its wheels too, will be in by the end of the tick, as its
//! speeds take it, grown by
//! [`RAM_REACH`], so that one it presses against counts. Its body's walls would stop
//! it against a house's module before it could see how fast it hit it. For each piece
//! it is closing on, or its controls drive it into, its damage grows by, with `m` the
//! hull's weight in kg and `v` the speed of its point of contact, turning included:
//!
//! ```text
//!   damage += KINETIC_DAMAGE · ½ · m · v²     the energy of the hit, as the game's
//!                                             client reckons it
//!           + RAM_PRESS · F · dt              pressing, so a stopped hull still breaks it,
//!                                             F the force its engine pushes with
//! ```
//!
//! The force a hull presses with is its engine's power spread over [`PRESS_SPEED`],
//! at most what its drive gives at a standstill, see [`press_force`]: a light tank,
//! light but powerful, presses nearly as hard as a heavy one.
//!
//! The damage adds up from tick to tick in `rubble.damage`. Once it reaches the piece's
//! health, the piece breaks: it goes into `rubble.broken` with the modules it brings
//! down
//! ([`DestructibleModuleDef::depends`](wgtk::space::destructibles::DestructibleModuleDef::depends)),
//! and into `rubble.fresh` for the battle to tell its clients. The hull keeps its
//! speed, less what [`RAM_IMPULSE`] for each point of the health it took takes of its
//! weight's: a light vehicle loses more through a house than a heavy one, but as much
//! at any speed. Since the broken module no longer blocks, its body drives on through
//! it in the same tick.
//!
//! What it breaks falls halfway between the way it goes and the way from its middle to
//! where it hit it, as the real server's trees do, see [`fall_yaw`]: never onto it.
//!
//! # Shells
//!
//! Shells break pieces too, see `fly` in `gun.rs`. A body whose collision flags say
//! shells pass it, every light fence's, is ignored by them altogether. A piece of no more
//! than 19 health is flown through, and breaks whole when the shell gets there
//! ([`Rubble::break_shot`]), but for an HE or HESH shell, which explodes on it. A
//! stronger one stops the shell, and takes its damage ([`Rubble::shoot`]). That damage
//! adds up in `rubble.damage` with the rams', and a house's module (10 to 80 health)
//! breaks at the first shell. The breakage is marked `shot`, and the client plays its
//! hit effect rather than its ram effect.
//!
//! An HE shell exploding on the ground or a static model damages every piece still
//! standing within its splash radius too ([`Rubble::standing_within`]), as far as the
//! client's explosion pushes what it broke, wider than the reach it damages vehicles
//! in, and with no armour to absorb it: one shell can break a house's roof, or knock
//! down the trees around it. Each falls away from the explosion.
//!
//! # Telling the clients
//!
//! The battle takes the fresh breakages ([`Rubble::take_breakages`]) at the end of the
//! tick, after the shells landed, and lists them in the `AreaDestructibles` entity of
//! their chunk, one list per kind, each sent once a tick (see `show_rubble` in
//! `battle.rs`). The explosion of a shell that broke pieces lists them as well,
//! `explodeProjectile`'s `damagedDestructibles`. The client waits up to 0.11 s for one
//! to come with the other, then breaks the piece as the shell explodes.

use std::collections::{HashMap, HashSet};
use std::vec::Drain;

use glam::{Vec2, Vec3, Vec3Swizzles};
use smallvec::SmallVec;

use wgtk::space::statics::{StaticBodyKind, DestructibleModel, Statics, StaticTriangle};
use wgtk::space::destructibles::DestructibleKind;
use wgtk::space::contact::SpaceCuboid;
use wgtk::space::Space;

use crate::game::item_defs::MobilityDef;

use super::drive::{MAX_ACCELERATION, POWER_FACTOR};
use super::walls::wall_contact;
use super::{Footprint, Hull};


/// How much a ram damages a destructible: this share of the vehicle's kinetic energy as
/// it closes on it, `½ · m · v²` of its weight in kg and its speed in m/s, adding up
/// from a tick to the next; it breaks once that reaches its health, and keeps the
/// energy left. From the game's client, which reckons so whether a vehicle's hit may
/// break one (`Vehicle._isDestructibleMayBeBroken`): a house's module against its
/// health, anything else first scaled by the vehicle's weight against the game's
/// `unitVehicleMass`, 35 t, to the power of its `kineticDamageCorrection`, 0 unless set,
/// and no destructible sets it. A 15 t light tank breaks a house's module of 50 health
/// at 6.7 m/s. The captured drives' breaks are all well past it: the Type 64, 23 t,
/// drove through modules of 50 health at 13 m/s, 290.
const KINETIC_DAMAGE: f32 = 0.00015;
/// The impulse breaking a destructible takes from the vehicle, in N·s for each point of
/// the health it took. Fitted: the real EBR 105, 13.4 t, lost 7 to 9 m/s through each
/// house of 300 to 400 health it rammed on Prokhorovka, from 15 m/s as from 25 m/s.
const RAM_IMPULSE: f32 = 270.0;
/// How much a vehicle damages a destructible it presses against, its tracks driving it
/// in, per second, for each newton it presses with, see [`press_force`], on top of
/// [`KINETIC_DAMAGE`]: one stopped by a tree or a house's wall breaks it in time. Our
/// choice, by feel: a 16 t light tank of 550 hp fells a big maple, 173 health, in 4 s,
/// a 55 t Chieftain breaks a house's module of 50 health in under 1 s.
const RAM_PRESS: f32 = 2e-4;
/// The speed a vehicle pressing against a destructible spreads its engine's power over,
/// in m/s, see [`press_force`]. Our choice.
const PRESS_SPEED: f32 = 2.0;
/// How much further than its collision box a hull rams, in metres: one pressing
/// against a piece, stopped by it, still damages it. Our choice, as far as a wall
/// touches it from, `WALL_MARGIN`.
const RAM_REACH: f32 = 0.05;
/// How far from a hull's collision box a wreck it broke around still counts as holding
/// it, in metres, see [`Hull::find_wrecks`]: the one that rammed it is at its edge
/// as it breaks. Our choice.
const WRECK_MARGIN: f32 = 0.3;
/// The steepest face of a wreck that holds up a vehicle it broke around, see
/// [`Hull::find_wrecks`]: it rises onto the flatter ones, what is left of a flatcar's
/// deck say, and drives out through the steeper ones, its walls. Our choice.
const WRECK_FLOOR: f32 = 45.0f32.to_radians();
/// How fast a vehicle must go, in m/s, for the way it goes to count fully in which way
/// what it breaks falls, less below, as its share of it, see [`fall_yaw`]: pressing
/// from a standstill, it pushes it away from itself. Our choice.
const FALL_TRAVEL_SPEED: f32 = 1.0;

impl Hull {

    /// Damage the destructibles it is about to drive into, in a tick of `dt` seconds,
    /// see [`KINETIC_DAMAGE`], and break those whose health it took: it goes on through,
    /// less the speed their health took; those still standing stop it as walls do, see
    /// the `walls` module. Its damage adds up from a tick to the next, so a crawl through a fence
    /// takes a few, and so does pressing against one, see [`RAM_PRESS`].
    pub fn ram(&mut self, dt: f32, space: &Space, rubble: &mut Rubble) {

        // 1. The pieces it will be in, each once, its first triangle telling the way into
        //    it, else, a small one it drives onto within the tick having no way out of
        //    it, the way from its middle to the triangle's.
        let footprint = self.footprint();
        let middle = footprint.middle;
        let mut hits: SmallVec<[(DestructiblePiece, &DestructibleModel, Vec2, Vec2); 8]> = SmallVec::new();
        let statics = &space.statics;
        for (triangle, against) in self.rammed(dt, RAM_REACH, space, rubble) {
            let Some((piece, destructible)) = rubble.standing(statics, triangle) else { continue };
            let center = (triangle.vertices[0] + triangle.vertices[1] + triangle.vertices[2]).xz() / 3.0;
            if !hits.iter().any(|&(hit, _, _, _)| hit == piece) {
                hits.push((piece, destructible, against, center - middle));
            }
        }

        let (heading, _) = self.axes();
        let asked = heading.xz() * self.target_speed();
        for (piece, destructible, against, center) in hits {

            // 2. How fast it hits it where it touches it, turning on the spot swinging it
            //    in too: nothing if it isn't closing on it, nor driven into it, pressing.
            let velocity = self.velocity();
            let arm = ram_contact(&footprint, against, center);
            let point = self.point_velocity(arm);
            let closing = [against, center].into_iter()
                .filter_map(Vec2::try_normalize)
                .any(|toward| point.dot(toward) > 0.0 || asked.dot(toward) > 0.0);
            if !closing {
                continue;
            }

            // 3. Damaged by the energy of the hit and by its pressing. Grazing one breaks
            //    it too: the real T110E4 drove on along a fence.
            let speed = point.length();
            let energy = KINETIC_DAMAGE * self.mobility_def.weight * speed * speed / 2.0;
            let pressing = RAM_PRESS * press_force(&self.mobility_def) * dt;
            let Some((health, done)) = rubble.damage(destructible, piece, energy + pressing) else { continue };
            if done < health {
                continue;
            }

            // 4. Broken, it loses the impulse its health took: see `RAM_IMPULSE`.
            let left = (health - (done - energy)).max(0.0);
            let kept = (speed - RAM_IMPULSE * left / self.mobility_def.weight).max(0.0);
            if speed > 0.0 {
                self.set_velocity(velocity * (kept / speed));
            }
            rubble.break_piece(destructible, piece, fall_yaw(velocity.xz(), center), speed, false);

        }

    }

    /// Find the wrecks it drives out of, see [`Self::wrecks`]: those of the pieces broken
    /// since the clients were last told that its collision box is in, rammed through
    /// say, and those it was in still. It drives out through their walls, but rises onto
    /// their flatter faces, see [`DestructiblePiece::wreck_wall_of`]. The others stop it,
    /// see [`Rubble::blocks`].
    pub fn find_wrecks(&mut self, space: &Space, rubble: &Rubble) {

        if self.wrecks.is_empty() && rubble.fresh().is_empty() {
            return;
        }

        let cuboid = self.hull_box(self.position, self.orientation);
        for breakage in rubble.fresh() {
            if !self.wrecks.contains(&breakage.piece) {
                self.wrecks.push(breakage.piece);
            }
        }
        self.wrecks.retain(|&piece| piece.wreck_holds(space, &cuboid));

    }

}

/// Which way what a vehicle broke falls, its yaw: halfway between the way it goes, at
/// `velocity`, counting less below [`FALL_TRAVEL_SPEED`], and the way from its middle
/// to where it hit it, `center`.
fn fall_yaw(velocity: Vec2, center: Vec2) -> f32 {
    let way = (velocity / FALL_TRAVEL_SPEED).clamp_length_max(1.0) + center.normalize_or_zero();
    way.x.atan2(way.y)
}

/// The force a vehicle presses against a destructible with, in newtons: its engine's
/// power spread over [`PRESS_SPEED`], as its drive spreads it over its speed, at most
/// what its drive gives at a standstill, see the `drive` module.
fn press_force(mobility_def: &MobilityDef) -> f32 {
    (POWER_FACTOR * mobility_def.engine_power / PRESS_SPEED).min(mobility_def.weight * MAX_ACCELERATION)
}

/// Where a hull's footprint touches a piece it rams, from its middle: its corner deepest
/// in it, the way `against` it, else, one it drove onto, its point nearest the
/// triangle's middle, at `center` from its middle.
fn ram_contact(footprint: &Footprint, against: Vec2, center: Vec2) -> Vec2 {
    match against.try_normalize() {
        Some(against) => wall_contact(&footprint.corners(), -against) - footprint.middle,
        None => {
            let local = Vec2::new(center.dot(footprint.right), center.dot(footprint.heading));
            let local = local.clamp(-footprint.half, footprint.half);
            footprint.right * local.x + footprint.heading * local.y
        }
    }
}

/// A destructible piece, as the client numbers it: all of a destructible, or one of a
/// structure's modules by its material kind. A destructible can be placed as several
/// models, a house's walls and roof say, each a piece of it alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DestructiblePiece {
    /// Its chunk's id and its index in it, see [`DestructibleModel`].
    pub chunk_id: u16,
    pub index: u16,
    pub module: Option<u8>,
}

impl DestructiblePiece {

    /// The piece a static triangle is of, standing or not, and its destructible, if the
    /// client numbers it: a structure's by the module of the triangle's material kind.
    pub fn of<'a>(statics: &'a Statics, triangle: &StaticTriangle) -> Option<(Self, &'a DestructibleModel)> {
        let destructible = statics.destructible(triangle.instance)?;
        let module = match destructible.kind {
            DestructibleKind::Structure => Some(destructible.module(triangle.material_kind as u8)?.material_kind),
            _ => None,
        };
        let piece = Self {
            chunk_id: destructible.chunk_id,
            index: destructible.index,
            module,
        };
        Some((piece, destructible))
    }

    /// The piece whose wreck a static triangle is, standing or not, see
    /// [`StaticBodyKind::Wreck`].
    pub fn wreck_of(statics: &Statics, triangle: &StaticTriangle) -> Option<Self> {
        if triangle.kind != StaticBodyKind::Wreck {
            return None;
        }
        Self::of(statics, triangle).map(|(piece, _)| piece)
    }

    /// The piece of whose wreck a static triangle is a wall, standing or not: a face of
    /// it steeper than [`WRECK_FLOOR`], which the vehicles that broke around it drive out
    /// through, see [`Hull::find_wrecks`].
    pub fn wreck_wall_of(statics: &Statics, triangle: &StaticTriangle) -> Option<Self> {
        if triangle.normal.y >= WRECK_FLOOR.cos() {
            return None;
        }
        Self::wreck_of(statics, triangle)
    }

    /// Whether its wreck reaches into a box, within [`WRECK_MARGIN`]: the terrain the box
    /// stands on left out.
    fn wreck_holds(self, space: &Space, cuboid: &SpaceCuboid) -> bool {
        let touched = space.static_cuboid(cuboid, WRECK_MARGIN, &|triangle: &StaticTriangle| {
            Self::wreck_of(&space.statics, triangle) == Some(self)
        });
        !touched.is_empty()
    }

}

/// A destructible a vehicle or a shell broke, as its clients are told of it.
#[derive(Debug, Clone, Copy)]
pub struct DestructibleBreakage {
    pub piece: DestructiblePiece,
    pub kind: DestructibleKind,
    /// Which way it falls, in radians: the shell's, or away from the vehicle, see
    /// [`fall_yaw`].
    pub yaw: f32,
    /// How fast the vehicle went, in m/s.
    pub speed: f32,
    /// Whether a shell broke it, flying through it or hitting it, not a vehicle.
    pub shot: bool,
}

/// The destructibles broken in a world, and those broken since last taken, and the
/// damage those still standing took.
#[derive(Debug, Default)]
pub struct Rubble {
    broken: HashSet<DestructiblePiece>,
    fresh: Vec<DestructibleBreakage>,
    damage: HashMap<DestructiblePiece, f32>,
}

impl Rubble {

    /// Whether a static triangle stops what drives into it, as what broke left the map:
    /// what isn't destructible always; a structure's module or a tree's trunk until it
    /// breaks, while a fence or a post is driven into as it breaks, see [`Hull::ram`];
    /// the remains of a piece, what is left of a car crushed, and its wreck, a
    /// carriage's, once it broke.
    pub fn blocks(&self, statics: &Statics, triangle: &StaticTriangle) -> bool {
        match triangle.kind {
            StaticBodyKind::Solid |
            StaticBodyKind::Ramp => true,
            StaticBodyKind::Destructible => self.standing(statics, triangle).is_some_and(|(piece, destructible)| {
                piece.module.is_some() || destructible.kind == DestructibleKind::Tree
            }),
            StaticBodyKind::Remains |
            StaticBodyKind::Wreck => self.left(statics, triangle),
        }
    }

    /// The piece a static triangle is of, if it is destructible and still stands.
    pub fn standing<'a>(&self, statics: &'a Statics, triangle: &StaticTriangle) -> Option<(DestructiblePiece, &'a DestructibleModel)> {
        DestructiblePiece::of(statics, triangle).filter(|(piece, _)| !self.broken.contains(piece))
    }

    /// Whether a static triangle is of the remains or the wreck of a piece that broke,
    /// see [`StaticBodyKind::Remains`] and [`StaticBodyKind::Wreck`]: nothing until then.
    pub fn left(&self, statics: &Statics, triangle: &StaticTriangle) -> bool {
        matches!(triangle.kind, StaticBodyKind::Remains | StaticBodyKind::Wreck)
            && DestructiblePiece::of(statics, triangle).is_some_and(|(piece, _)| self.broken.contains(&piece))
    }

    /// Break a piece a shell flew through, with the modules it brings down, the shell
    /// going `yaw`: its placed model by its index in `Bsmi`, of the triangle it met.
    /// Nothing if it is already broken.
    pub fn break_shot(&mut self, statics: &Statics, instance: u32, piece: DestructiblePiece, yaw: f32) {
        let Some(destructible) = statics.destructible(instance) else { return };
        self.break_piece(destructible, piece, yaw, 0.0, true);
    }

    /// Break a piece, a module the others it brings down with it, each told of.
    fn break_piece(&mut self, destructible: &DestructibleModel, piece: DestructiblePiece, yaw: f32, speed: f32, shot: bool) {
        let depends = piece.module
            .and_then(|module| destructible.module(module))
            .map(|module| module.depends.as_slice())
            .unwrap_or_default();
        let brought = depends.iter().map(|&module| DestructiblePiece {
            module: Some(module),
            ..piece
        });
        for piece in std::iter::once(piece).chain(brought) {
            if self.broken.insert(piece) {
                self.fresh.push(DestructibleBreakage {
                    piece,
                    kind: destructible.kind,
                    yaw,
                    speed,
                    shot,
                });
            }
        }
    }

    /// Damage a piece a shell hit and stopped on, a house's module say, the shell going
    /// `yaw`: it breaks once the damage of all the shells that hit it is its health,
    /// with the modules it brings down. What broke.
    pub fn shoot(&mut self, statics: &Statics, instance: u32, piece: DestructiblePiece, damage: f32, yaw: f32) -> &[DestructibleBreakage] {
        let fresh = self.fresh.len();
        if let Some(destructible) = statics.destructible(instance)
            && !self.broken.contains(&piece)
            && let Some((health, done)) = self.damage(destructible, piece, damage)
            && done >= health
        {
            self.break_piece(destructible, piece, yaw, 0.0, true);
        }
        &self.fresh[fresh..]
    }

    /// Damage a piece: its health, and the damage it took in all.
    fn damage(&mut self, destructible: &DestructibleModel, piece: DestructiblePiece, damage: f32) -> Option<(f32, f32)> {
        let health = destructible.health_of(piece.module)?;
        let done = self.damage.entry(piece).or_default();
        *done += damage;
        Some((health, *done))
    }

    /// The pieces still standing within `radius` of `center`, an explosion's, each once:
    /// its placed model, by its index in `Bsmi`, and its point nearest the centre.
    pub fn standing_within(&self, statics: &Statics, center: Vec3, radius: f32) -> SmallVec<[(u32, DestructiblePiece, Vec3); 8]> {

        let reach = Vec3::splat(radius);
        let mut within: SmallVec<[(u32, DestructiblePiece, Vec3); 8]> = SmallVec::new();
        for triangle in statics.triangles_in(StaticBodyKind::Destructible, center - reach, center + reach) {

            let Some((piece, _)) = self.standing(statics, triangle) else { continue };
            let nearest = triangle.nearest(center);
            if nearest.distance(center) > radius {
                continue;
            }

            match within.iter_mut().find(|(_, other, _)| *other == piece) {
                Some((_, _, known)) if known.distance(center) <= nearest.distance(center) => {}
                Some((instance, _, known)) => {
                    *instance = triangle.instance;
                    *known = nearest;
                }
                None => within.push((triangle.instance, piece, nearest)),
            }

        }

        within

    }

    /// How many pieces are broken: once more are, what was learnt of the map is stale.
    pub fn broken_count(&self) -> usize {
        self.broken.len()
    }

    /// The destructibles broken since last taken.
    pub fn fresh(&self) -> &[DestructibleBreakage] {
        &self.fresh
    }

    /// The destructibles broken since last taken, for the battle to tell its clients.
    pub fn take_breakages(&mut self) -> Drain<'_, DestructibleBreakage> {
        self.fresh.drain(..)
    }

}


#[cfg(test)]
mod tests {

    use std::f32::consts::FRAC_PI_2;

    use glam::{Affine3A, Vec3};

    use wgtk::space::destructibles::DestructibleModuleDef;
    use wgtk::space::statics::StaticBodyKind;
    use wgtk::space::bin::SpeedTreeId;
    use wgtk::speedtree::SpeedTree;
    use wgtk::space::Space;

    use super::super::fixtures::{blocks, chieftain, ebr, nose, quad, wall};
    use super::super::MovementFlags;
    use super::*;

    /// A fence across the way at z = 10, 3 m high, destructible whole with this health,
    /// the 4th of its chunk; or a house's wall, its module of this health.
    fn fence(health: f32, house: bool) -> Space {
        let mut space = wall(3.0);
        let material_kind = if house { 73 } else { 0 };
        let triangles = space.statics.triangles_in(StaticBodyKind::Solid, Vec3::splat(-30.0), Vec3::splat(30.0))
            .map(|triangle| StaticTriangle::new(triangle.vertices, 0, material_kind, StaticBodyKind::Destructible))
            .collect();
        space.statics = Statics::from_triangles(triangles);
        let modules = if house {
            vec![DestructibleModuleDef {
                material_kind: 73,
                health,
                depends: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        space.statics.add_destructible(0, DestructibleModel {
            chunk_id: 0x7f7f,
            index: 3,
            kind: if house { DestructibleKind::Structure } else { DestructibleKind::Fragile },
            health,
            modules,
        });
        space
    }

    #[test]
    fn breaks_through_what_it_rams_hard_enough() {
        // A fence it rams at 20 km/h, it breaks, once, and drives on through, slowed by
        // what its health took.
        let space = fence(10.0, false);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        // Its speed before the tick it broke it, and after.
        let mut broke = None;
        for _ in 0..30 {
            let before = hull.speed;
            hull.advance(0.1, &space, None, &mut rubble);
            if broke.is_none() && !rubble.fresh.is_empty() {
                broke = Some((before, hull.speed));
            }
        }
        assert!(hull.position.z > 12.0, "{}", hull.position.z);
        // It lost the impulse its health took, its engine winning a little back within
        // the tick.
        let (before, after) = broke.unwrap();
        let kept = before - RAM_IMPULSE * 10.0 / hull.mobility_def.weight;
        assert!(after > kept && after < kept + 0.2, "{after} for {kept}");
        let broken: Vec<DestructibleBreakage> = rubble.take_breakages().collect();
        assert_eq!(broken.len(), 1);
        assert_eq!((broken[0].piece.chunk_id, broken[0].piece.index, broken[0].kind), (0x7f7f, 3, DestructibleKind::Fragile));
        // Turning on the spot with its nose against one, its corner swings into it and
        // breaks it.
        let space = fence(10.0, false);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.position.z = 10.0 - hull.mobility_def.bounds[1].z - 0.05;
        hull.flags = MovementFlags::ROTATE_LEFT;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        assert_eq!(rubble.fresh.len(), 1);
        // A house's wall too strong for it stops it as a wall would.
        let space = fence(1000.0, true);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        let front = nose(&hull);
        assert!((front - 10.0).abs() < 2e-3 && rubble.fresh.is_empty(), "front at {front}");
        // One it starts against, stopped, it presses until it breaks it.
        let space = fence(50.0, true);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.position.z = 10.0 - hull.mobility_def.bounds[1].z - 0.01;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..40 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        assert_eq!(rubble.fresh.len(), 1);
        assert!(hull.position.z > 12.0, "{}", hull.position.z);
    }


    #[test]
    fn pushes_a_tree_down_from_a_standstill() {

        // Against a big maple, 173 health, stopped: a 16 t light tank of 550 hp pushes it
        // down in about 4 s, as a 55 t heavy does in about 3 s.
        for (weight, horsepower, within) in [(16_000.0, 550.0, 45), (55_000.0, 750.0, 35)] {
            let space = tree(173.0, 0.0);
            let mut rubble = Rubble::default();
            let mut hull = chieftain();
            hull.mobility_def.weight = weight;
            hull.mobility_def.engine_power = horsepower * 735.5;
            hull.position.z = 9.4 - hull.mobility_def.bounds[1].z;
            hull.flags = MovementFlags::FORWARD;
            let broken = (0..60).position(|_| {
                hull.advance(0.1, &space, None, &mut rubble);
                !rubble.fresh.is_empty()
            });
            assert!(broken.is_some_and(|tick| tick < within), "{weight} kg broke it at {broken:?}");
            // It falls away from it, ahead, however it rocked pressing it.
            let yaw = rubble.fresh[0].yaw;
            assert!(yaw.abs() < 0.2, "{weight} kg: fell at {yaw}");
        }

    }

    #[test]
    fn breaks_a_tree_only_its_wheel_meets() {

        // A tree 1.5 m right of its way, out of its hull's sides but in its wheels' way,
        // rammed at 20 km/h too slowly to break it: it stops at its trunk, and pushes it
        // down, then drives on.
        let space = tree(60.0, 1.5);
        let mut rubble = Rubble::default();
        let mut hull = ebr();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        let broken = (0..40).position(|_| {
            hull.advance(0.1, &space, None, &mut rubble);
            !rubble.fresh.is_empty()
        });
        assert!(broken.is_some_and(|tick| tick < 30), "broke it at {broken:?}");
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        assert!(hull.position.z > 12.0, "{}", hull.position.z);

        // Rammed fast enough to break it at once, it falls ahead and right, away from it.
        let space = tree(10.0, 1.5);
        let mut rubble = Rubble::default();
        let mut hull = ebr();
        hull.speed = 40.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..20 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        let broken: Vec<DestructibleBreakage> = rubble.take_breakages().collect();
        assert_eq!(broken.len(), 1);
        assert!(broken[0].yaw > 0.1 && broken[0].yaw < FRAC_PI_2, "fell at {}", broken[0].yaw);

    }

    /// A tree of this health standing at z = 10, `x` aside of the way, the 4th of its
    /// chunk, on flat ground.
    fn tree(health: f32, x: f32) -> Space {
        let instance = SpeedTreeId(12).instance();
        let mut triangles = Vec::new();
        quad(&mut triangles, -50.0, 100.0, 0.0, 0.0);
        let transform = Affine3A::from_translation(Vec3::new(x, 0.0, 10.0));
        triangles.extend(StaticTriangle::trunk(&SpeedTree::default(), transform, instance));
        let mut space = Space {
            statics: Statics::from_triangles(triangles),
            ..Space::default()
        };
        space.statics.add_destructible(instance, DestructibleModel {
            chunk_id: 0x7f7f,
            index: 3,
            kind: DestructibleKind::Tree,
            health,
            modules: Vec::new(),
        });
        space
    }

    #[test]
    fn stops_at_a_tree_too_strong_and_breaks_a_bush() {

        // A tree too strong for it, rammed at 20 km/h, stops it at its trunk.
        let space = tree(1000.0, 0.0);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        let front = nose(&hull);
        assert!(front > 9.5 && front < 10.0 && rubble.fresh.is_empty(), "front at {front}");

        // A bush, it breaks, falling the way it went, and drives on through.
        let space = tree(3.0, 0.0);
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        assert!(hull.position.z > 12.0, "{}", hull.position.z);
        let broken: Vec<DestructibleBreakage> = rubble.take_breakages().collect();
        assert_eq!(broken.len(), 1);
        assert_eq!((broken[0].piece.chunk_id, broken[0].piece.index, broken[0].kind), (0x7f7f, 3, DestructibleKind::Tree));
        assert!(broken[0].yaw.abs() < 0.05, "fell at {}", broken[0].yaw);

    }

    /// A car across the way from z = 10 to 14, 1.5 m high, destructible whole, the 4th of
    /// its chunk, of 10 health, and what is left of it crushed, 0.35 m high, its remains.
    fn car() -> Space {
        let mut space = blocks(&[
            (Vec3::new(-3.0, 0.0, 10.0), Vec3::new(3.0, 1.5, 14.0)),
            (Vec3::new(-3.0, 0.0, 10.0), Vec3::new(3.0, 0.35, 14.0)),
        ]);
        // Its body is the first block, its remains the second, both its own instance, 1.
        let triangles = space.statics.triangles_in(StaticBodyKind::Solid, Vec3::splat(-200.0), Vec3::splat(200.0))
            .map(|triangle| match triangle.instance {
                0 => triangle.clone(),
                1 => StaticTriangle::new(triangle.vertices, 1, 0, StaticBodyKind::Destructible),
                _ => StaticTriangle::new(triangle.vertices, 1, 0, StaticBodyKind::Remains),
            })
            .collect();
        space.statics = Statics::from_triangles(triangles);
        space.statics.add_destructible(1, DestructibleModel {
            chunk_id: 0x7f7f,
            index: 3,
            kind: DestructibleKind::Fragile,
            health: 10.0,
            modules: Vec::new(),
        });
        space
    }

    #[test]
    fn drives_over_what_a_crushed_car_leaves() {

        // Its remains are nothing until it breaks, then they stand.
        let space = car();
        let statics = &space.statics;
        let remains = statics.triangles_in(StaticBodyKind::Remains, Vec3::splat(-200.0), Vec3::splat(200.0)).next().unwrap();
        let mut rubble = Rubble::default();
        assert!(!rubble.blocks(statics, remains));
        let (piece, destructible) = DestructiblePiece::of(statics, remains).unwrap();
        rubble.break_piece(destructible, piece, 0.0, 0.0, false);
        assert!(rubble.blocks(statics, remains) && rubble.standing(statics, remains).is_none());

        // Rammed at 20 km/h, the car breaks, and it rides over what is left of it.
        let space = car();
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        let mut highest = 0.0f32;
        for _ in 0..50 {
            hull.advance(0.1, &space, None, &mut rubble);
            highest = highest.max(hull.position.y);
        }
        assert_eq!(rubble.take_breakages().count(), 1);
        assert!(highest > 0.25 && hull.position.z > 20.0 && hull.position.y.abs() < 0.05, "{highest} {}", hull.position);

    }

    /// A carriage across the way from z = 10 to 14, 4 m high, destructible whole, the 4th
    /// of its chunk, of 10 health, and its wreck, as high.
    fn carriage() -> Space {
        let mut space = blocks(&[
            (Vec3::new(-3.0, 0.0, 10.0), Vec3::new(3.0, 4.0, 14.0)),
            (Vec3::new(-3.0, 0.0, 10.0), Vec3::new(3.0, 4.0, 14.0)),
        ]);
        // Its body is the first block, its wreck the second, both its own instance, 1.
        let triangles = space.statics.triangles_in(StaticBodyKind::Solid, Vec3::splat(-200.0), Vec3::splat(200.0))
            .map(|triangle| match triangle.instance {
                0 => triangle.clone(),
                1 => StaticTriangle::new(triangle.vertices, 1, 0, StaticBodyKind::Destructible),
                _ => StaticTriangle::new(triangle.vertices, 1, 0, StaticBodyKind::Wreck),
            })
            .collect();
        space.statics = Statics::from_triangles(triangles);
        space.statics.add_destructible(1, DestructibleModel {
            chunk_id: 0x7f7f,
            index: 3,
            kind: DestructibleKind::Fragile,
            health: 10.0,
            modules: Vec::new(),
        });
        space
    }

    #[test]
    fn drives_out_of_a_carriage_it_rams_but_not_into_its_wreck() {

        // Its wreck is nothing until it breaks, then it is left, and it stops vehicles.
        let space = carriage();
        let statics = &space.statics;
        let wreck = statics.triangles_in(StaticBodyKind::Wreck, Vec3::splat(-200.0), Vec3::splat(200.0)).next().unwrap();
        let mut rubble = Rubble::default();
        assert!(!rubble.left(statics, wreck));
        let (piece, destructible) = DestructiblePiece::of(statics, wreck).unwrap();
        rubble.break_piece(destructible, piece, 0.0, 0.0, false);
        assert!(rubble.left(statics, wreck) && rubble.blocks(statics, wreck));

        // Rammed at 20 km/h, the carriage breaks, and it drives on out of its wreck.
        let space = carriage();
        let mut rubble = Rubble::default();
        let mut hull = chieftain();
        hull.speed = 20.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..50 {
            hull.advance(0.1, &space, None, &mut rubble);
        }
        assert_eq!(rubble.take_breakages().count(), 1);
        assert!(hull.position.z > 20.0 && hull.position.y.abs() < 0.05, "{}", hull.position);
        assert!(hull.wrecks.is_empty());

        // Another driving into the wreck after is stopped by it.
        let mut other = chieftain();
        other.speed = 20.0 / 3.6;
        other.flags = MovementFlags::FORWARD;
        for _ in 0..50 {
            other.advance(0.1, &space, None, &mut rubble);
        }
        assert!(other.position.z < 10.0, "{}", other.position);

    }

    #[test]
    fn an_explosion_reaches_what_stands_within_its_radius() {

        // 2 m before the car: out of reach of a 1.5 m explosion, within a 2.5 m one, once
        // for all its triangles, at its nearest point.
        let space = car();
        let statics = &space.statics;
        let mut rubble = Rubble::default();
        let center = Vec3::new(0.0, 0.5, 8.0);
        assert!(rubble.standing_within(statics, center, 1.5).is_empty());
        let within = rubble.standing_within(statics, center, 2.5);
        assert_eq!(within.len(), 1);
        let (instance, piece, nearest) = within[0];
        assert!(instance == 1 && nearest.distance(Vec3::new(0.0, 0.5, 10.0)) < 1e-4, "{instance} {nearest}");

        // Broken, nothing is left to reach: its remains aren't of what stands.
        rubble.shoot(statics, instance, piece, 10.0, 0.0);
        assert!(rubble.standing_within(statics, center, 2.5).is_empty());

    }

}
