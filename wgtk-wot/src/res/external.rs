//! What is outside of the vehicles that a shell can damage, their tracks, their gun and their optics, as their
//! collision models have it. See [`ExternalModule`].

use glam::Vec3;

use super::collision::{CollisionModel, VehiclePart};
use super::module::VehicleModuleKind;


/// How close two boxes of the triangles of a module are for them to be of the same piece of it, in metres,
/// see [`ExternalModule::of_model`]. Our choice.
const SAME_PIECE: f32 = 0.01;

/// `WHEEL_SIZE_COEF`: how long the end of a track is, of its driving wheel's radius, see [`TrackZones`].
const TRACK_END_SIZE: f32 = 2.2;

/// A module outside of a vehicle, or one of its pieces if it has several, optics here and there say, as the
/// box around it.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalModule {
    /// What it is.
    pub kind: VehicleModuleKind,
    /// The part whose model has it, which it moves with.
    pub part: VehiclePart,
    /// Its box in its part's frame, minimum then maximum.
    pub bounds: [Vec3; 2],
}

/// Where a shell damages the tracks of a chassis most: in full at their ends, around their driving wheels, and
/// less in between, on their bulk. They are as long as all their pieces together: a vehicle whose suspension tilts its
/// hull has its road wheels in its chassis' model, and its driving wheels in its hull's.
///
/// ```text
///   seen from its side, front to the right:
///
///      rear_end          front_start
///      ____|_________________|____
///     /    |                 |    \
///     \_O__|___o___o___o___o_|__O_/
///      full       less        full
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TrackZones {
    /// Where their rear end stops, along the vehicle, in its frame, in metres.
    pub rear_end: f32,
    /// Where their front end starts, along the vehicle, in its frame, in metres.
    pub front_start: f32,
    /// How many times less damage they take in between, the chassis' `bulkHealthFactor`.
    pub bulk_health_factor: f32,
}

impl ExternalModule {

    /// Those of the collision model of this part of a vehicle: each piece of a group that is a module, apart
    /// from the others of its group.
    pub fn of_model(part: VehiclePart, model: &CollisionModel) -> Vec<Self> {

        let mut modules = Vec::new();
        for group in &model.groups {

            let Some(kind) = VehicleModuleKind::of_group(part, &group.name) else { continue };
            let mut pieces = Vec::new();
            for &[a, b, c] in &group.triangles {
                add_to_pieces(&mut pieces, [a.min(b).min(c), a.max(b).max(c)]);
            }

            modules.extend(pieces.into_iter().map(|bounds| Self { kind, part, bounds }));

        }

        modules

    }

}

impl TrackZones {

    /// Those of the tracks among these modules, its outer ones or the others, of a vehicle with its hull there, with
    /// driving wheels of these radii, front then rear, in metres. None if there are no such tracks.
    pub fn new(
        modules: &[ExternalModule],
        outer: bool,
        hull_position: Vec3,
        wheel_radii: [f32; 2],
        bulk_health_factor: f32,
    ) -> Option<Self> {

        let [min, max] = modules.iter()
            .filter(|module| module.kind.is_track() && module.kind.is_outer_track() == outer)
            .filter_map(|module| match module.part {
                VehiclePart::Chassis |
                VehiclePart::OuterTracks => Some(module.bounds),
                VehiclePart::Hull => Some(module.bounds.map(|corner| corner + hull_position)),
                VehiclePart::Turret |
                VehiclePart::Gun => None,
            })
            .reduce(|[min, max], [other_min, other_max]| [min.min(other_min), max.max(other_max)])?;

        let [front_radius, rear_radius] = wheel_radii;
        Some(Self {
            rear_end: min.z + rear_radius * TRACK_END_SIZE,
            front_start: max.z - front_radius * TRACK_END_SIZE,
            bulk_health_factor,
        })

    }

    /// The share of its damage that a track takes from a shell meeting it at `point`, in the vehicle's frame.
    pub fn damage_factor(&self, point: Vec3) -> f32 {
        if point.z <= self.rear_end || point.z >= self.front_start { 1.0 } else { 1.0 / self.bulk_health_factor }
    }

}

/// Add a box to these pieces, each the box around its own: it is one with those that it touches, see
/// [`SAME_PIECE`], and with those that they then touch together.
fn add_to_pieces(pieces: &mut Vec<[Vec3; 2]>, [mut min, mut max]: [Vec3; 2]) {

    while let Some(touched_index) = pieces.iter().position(|&[piece_min, piece_max]| {
        (piece_min - SAME_PIECE).cmple(max).all() && (min - SAME_PIECE).cmple(piece_max).all()
    }) {
        let [piece_min, piece_max] = pieces.swap_remove(touched_index);
        min = min.min(piece_min);
        max = max.max(piece_max);
    }

    pieces.push([min, max]);

}

#[cfg(test)]
mod tests {

    use super::*;

    /// Two boxes apart are two pieces, until one between them touches both.
    #[test]
    fn pieces_touching() {

        let mut pieces = Vec::new();
        add_to_pieces(&mut pieces, [Vec3::ZERO, Vec3::ONE]);
        add_to_pieces(&mut pieces, [Vec3::splat(3.0), Vec3::splat(4.0)]);
        assert_eq!(pieces.len(), 2);

        add_to_pieces(&mut pieces, [Vec3::ONE, Vec3::splat(3.0)]);
        assert_eq!(pieces, [[Vec3::ZERO, Vec3::splat(4.0)]]);

    }

    /// A track of 6 m takes its damage in full at its ends, 2.2 times as long as their wheels' radii, a third of it
    /// in between.
    #[test]
    fn track_zones() {

        let track = ExternalModule {
            kind: VehicleModuleKind::LeftTrack,
            part: VehiclePart::Chassis,
            bounds: [Vec3::new(-2.0, 0.0, -3.0), Vec3::new(-1.0, 1.0, 3.0)],
        };
        let zones = TrackZones::new(&[track.clone()], false, Vec3::ZERO, [0.5, 0.25], 3.0).unwrap();

        for (z, factor) in [(-2.9, 1.0), (-2.5, 1.0), (-2.4, 1.0 / 3.0), (0.0, 1.0 / 3.0), (1.8, 1.0 / 3.0), (2.0, 1.0)] {
            assert_eq!(zones.damage_factor(Vec3::new(-2.0, 0.5, z)), factor, "{z}");
        }

        assert_eq!(TrackZones::new(&[], false, Vec3::ZERO, [0.5, 0.25], 3.0), None);
        assert_eq!(TrackZones::new(&[track.clone()], true, Vec3::ZERO, [0.5, 0.25], 3.0), None);

        // Its driving wheels in its hull's model, a metre in front of the chassis' origin.
        let hull_track = ExternalModule {
            kind: VehicleModuleKind::LeftTrack,
            part: VehiclePart::Hull,
            bounds: [Vec3::new(-2.0, 0.0, -5.0), Vec3::new(-1.0, 1.0, 3.0)],
        };
        let zones = TrackZones::new(&[track, hull_track], false, Vec3::new(0.0, 1.0, 1.0), [0.5, 0.25], 3.0).unwrap();
        assert!((zones.rear_end + 3.45).abs() < 1e-5 && (zones.front_start - 2.9).abs() < 1e-5, "{zones:?}");

    }

}
