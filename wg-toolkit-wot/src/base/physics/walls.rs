//! What stops a hull besides what its body holds it off, see the `body` module: the
//! map's edge ([`Hull::keep_within`]). And what it is about to ram ([`Hull::rammed`]),
//! see the `rubble` module.
//!
//! # Walls
//!
//! A wall is no different from the ground: what the hull's body touches of the space,
//! its terrain and its static models alike, holds it off along its normal, see the
//! `body` module, and its tracks grip only what is flat enough. Another vehicle shoving
//! it into one is held by both, in the same passes, see the `collision` module.
//!
//! # The map's edge
//!
//! The map's edge is 4 planes, on the ground plane: the centre stays [`BOUNDS_MARGIN`]
//! inside, the speed into the edge is removed, and the rest slows by [`EDGE_FRICTION`].

use glam::{Mat3, Quat, Vec2, Vec3, Vec3Swizzles};
use smallvec::SmallVec;

use wgtk::space::statics::{StaticBodyKind, StaticTriangle};
use wgtk::space::contact::{SpaceCuboid, SpaceSurface};
use wgtk::space::Space;

use super::{Hull, Rubble};


/// How far inside the map's bounds the hull's centre stays, in metres. Fitted: the real
/// server holds it 0.3 m inside driven square on, 0.0 to 0.1 m inside at 30°.
const BOUNDS_MARGIN: f32 = 0.2;
/// How much of the speed an edge stops it also takes along it: their friction. Fitted
/// on the real server's drag along an edge driven into at 30°.
const EDGE_FRICTION: f32 = 0.25;
/// How far apart along its way through a tick the places its collision box is looked
/// at for what it rams are at most, in metres, see [`Hull::rammed`]: well under its
/// width, so that one driving or sliding fast doesn't jump over a trunk between two of
/// them. Our choice.
const RAM_SPACING: f32 = 0.5;

impl Hull {

    /// The destructible triangles still standing it will be in over a tick of `dt`
    /// seconds, as its speeds on the ground plane take it, its collision box grown by
    /// `reach`: what it rams, see `Hull::ram`, with which way it goes into each on the
    /// ground plane. Its box is looked at all along its way, [`RAM_SPACING`] apart at
    /// most, to the tick's end, each piece where it first meets it: its speeds along its
    /// heading and across it turning with it, it curves as it turns.
    pub fn rammed<'a>(&self, dt: f32, reach: f32, space: &'a Space, rubble: &Rubble) -> SmallVec<[(&'a StaticTriangle, Vec2); 8]> {

        let velocity = self.velocity();
        let places = (velocity.length() * dt / RAM_SPACING).ceil().max(1.0) as usize;
        let step = dt / places as f32;
        let mut position = self.position;
        let mut pieces: SmallVec<[(u32, u32); 8]> = SmallVec::new();
        let mut rammed = SmallVec::new();
        for place in 1..=places {

            let time = step * place as f32;
            position += Quat::from_rotation_y(self.yaw_rate * (time - step / 2.0)) * velocity * step;
            let orientation = (Quat::from_rotation_y(self.yaw_rate * time) * self.orientation).normalize();
            let cuboid = self.hull_box(position, orientation);

            // The pieces whose triangles' bounds it overlaps there, each model's and each
            // of its modules on its own, the terrain left out: a box keeps its deepest
            // contacts only, and those of a fence it breaks through would take the room
            // of the tree just behind, those of a house's module the room of its next one.
            let axes = Mat3::from_quat(cuboid.rotation);
            let bounds = Vec3::splat(reach) + Vec3::new(
                cuboid.half.dot(axes.row(0).abs()),
                cuboid.half.dot(axes.row(1).abs()),
                cuboid.half.dot(axes.row(2).abs()),
            );
            let mut near: SmallVec<[(u32, u32); 8]> = SmallVec::new();
            for triangle in space.statics.triangles_in(StaticBodyKind::Destructible, cuboid.center - bounds, cuboid.center + bounds) {
                let piece = (triangle.instance, triangle.material_kind);
                if rammable(triangle, space, rubble) && !pieces.contains(&piece) && !near.contains(&piece) {
                    near.push(piece);
                }
            }

            // Those of them it touches there, met from then on.
            for (instance, material_kind) in near {
                let contacts = space.static_cuboid(&cuboid, reach, &|triangle: &StaticTriangle| {
                    triangle.instance == instance
                        && triangle.material_kind == material_kind
                        && rammable(triangle, space, rubble)
                });
                let touched = contacts.iter()
                    .filter_map(|contact| match contact.surface {
                        SpaceSurface::Static(triangle) => Some((triangle, -contact.normal.xz())),
                        SpaceSurface::Terrain => None,
                    })
                    .collect::<SmallVec<[_; 8]>>();
                if !touched.is_empty() {
                    pieces.push((instance, material_kind));
                    rammed.extend(touched);
                }
            }

        }

        rammed

    }

    /// Its collision box, were it at `position` turned by `orientation`: around all it
    /// touches with but its springs, its boxes, its belly's, its upper hull's and its
    /// turret's, and its tracks' ends' spheres, or a wheeled hull's tyres sticking out of
    /// its sides, each where it is at rest, see `HullContactShape::bounds`.
    pub fn hull_box(&self, position: Vec3, orientation: Quat) -> SpaceCuboid {
        let (low, high) = self.contacts.iter()
            .filter_map(|contact| contact.shape.bounds())
            .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(low, high), (min, max)| (low.min(min), high.max(max)));
        SpaceCuboid {
            center: position + orientation * ((low + high) / 2.0),
            rotation: orientation,
            half: (high - low) / 2.0,
        }
    }

    // -- The map's edge --

    /// Keep its centre within the map's bounds, [`BOUNDS_MARGIN`] inside them: what of
    /// its velocity goes into an edge stops, and slows the rest by [`EDGE_FRICTION`].
    /// Driven into an edge at an angle, it drags along it: its tracks keep pushing it in,
    /// and lose that share again each step.
    pub fn keep_within(&mut self, (min, max): (Vec2, Vec2)) {

        // Back inside on each axis, what of its velocity went out stopped.
        let mut velocity = self.velocity();
        let mut stopped = Vec3::ZERO;
        for (axis, (least, most)) in [(0, (min.x, max.x)), (2, (min.y, max.y))] {
            let least = least + BOUNDS_MARGIN;
            let most = most - BOUNDS_MARGIN;
            let into = if self.position[axis] < least {
                self.position[axis] = least;
                velocity[axis].min(0.0)
            } else if self.position[axis] > most {
                self.position[axis] = most;
                velocity[axis].max(0.0)
            } else {
                continue;
            };
            stopped[axis] = into;
            velocity[axis] -= into;
        }
        if stopped == Vec3::ZERO {
            return;
        }

        // Along the edges, slowed as much as their friction takes of what they stopped.
        let along = velocity - velocity.project_onto(stopped);
        velocity -= along.clamp_length_max(EDGE_FRICTION * stopped.length());
        self.set_velocity(velocity);

    }

}

/// Where a hull's footprint, its `corners`, touches a wall it goes into against
/// `normal`: its corner furthest into the wall, or the middle of those as far, within
/// 5 cm, when an edge lies flat against it.
pub fn wall_contact(corners: &[Vec2; 4], normal: Vec2) -> Vec2 {
    let deepest = corners.iter()
        .map(|corner| corner.dot(normal))
        .fold(f32::INFINITY, f32::min);
    let mut sum = Vec2::ZERO;
    let mut count = 0.0;
    for &corner in corners {
        if corner.dot(normal) < deepest + 0.05 {
            sum += corner;
            count += 1.0;
        }
    }
    sum / count
}


/// Whether a hull rams a triangle, see [`Hull::rammed`]: a destructible's still
/// standing, which vehicles don't pass through.
fn rammable(triangle: &StaticTriangle, space: &Space, rubble: &Rubble) -> bool {
    !triangle.vehicles_pass
        && triangle.kind == StaticBodyKind::Destructible
        && rubble.standing(&space.statics, triangle).is_some()
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use super::super::fixtures::{chieftain, nose, slope, wall};
    use super::super::MovementFlags;
    use super::*;

    #[test]
    fn stops_against_walls_it_cannot_drive_over() {
        // Square on at full speed, it stops with its front against the wall.
        let space = wall(3.0);
        let mut hull = chieftain();
        hull.speed = 40.0 / 3.6;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        // Its tracks still pushing at the ground, the wall holding it higher, it leans back
        // a little, its nose's bottom forward.
        let front = nose(&hull);
        assert!((front - 10.0).abs() < 2e-3 && hull.speed.abs() < 2e-2, "front at {front}, {} m/s", hull.speed);
        // A kerb lower than its tracks' front, it drives over.
        let space = wall(0.3);
        let mut hull = chieftain();
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        assert!(hull.position.z > 12.0, "{}", hull.position.z);
    }

    #[test]
    fn stops_at_the_map_edge() {
        let space = slope(0.0);
        let bounds = Some((Vec2::splat(-100.0), Vec2::splat(100.0)));
        let edge = 100.0 - BOUNDS_MARGIN;
        // Square on at full speed, it stops dead, still pushing.
        let mut hull = chieftain();
        hull.position.z = 90.0;
        hull.speed = 40.0 / 3.6;
        hull.match_tracks();
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..20 {
            hull.advance(0.1, &space, bounds, &mut Rubble::default());
        }
        assert_eq!(hull.position.z, edge);
        assert!(hull.speed.abs() < 1e-4 && hull.position.x.abs() < 1e-4, "{} {}", hull.speed, hull.position.x);
        // At 30°, it drags along it, slower and slower, then crawls as its tracks push it
        // on: the real server's went 2.6, 1.8, 0.7 then 0.2 m/s once against it, ours
        // 1.8, 0.5 then 0.5.
        let mut hull = chieftain();
        hull.position.z = edge;
        hull.set_direction(Vec3::new(0.0, 0.0, -30f32.to_radians()));
        hull.speed = 40.0 / 3.6;
        hull.match_tracks();
        hull.flags = MovementFlags::FORWARD;
        let mut along = Vec::new();
        for _ in 0..6 {
            let x = hull.position.x;
            hull.advance(0.1, &space, bounds, &mut Rubble::default());
            along.push((x - hull.position.x) / 0.1);
        }
        assert_eq!(hull.position.z, edge);
        let slowing = along[..3].windows(2).all(|pair| pair[1] <= pair[0]);
        assert!(slowing && (1.5..3.0).contains(&along[1]) && along[4] < 1.0 && along[5] < 0.6, "{along:?}");
    }

}
