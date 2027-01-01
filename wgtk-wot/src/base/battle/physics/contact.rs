//! Where a hull touches the space, in its own frame ([`contacts_of`]): a spring under
//! each road wheel, spheres along its tracks around the wheels at their ends, and boxes,
//! its hull's and its turret's. Its body asks the space where each touches it, the
//! terrain and the static models alike, see the `body` module.
//!
//! ```text
//!   seen from the side, front to the right:
//!
//!                 ┌───────────┐                   its turret's box
//!   ┌───────────────────────────────┐             its hull's boxes: all its length over
//!   └──┬─────────────────────────┬──┘               its tracks' ends' wheels' centres,
//!      └─────────────────────────┘                  its belly between its road wheels
//!    (O)·  o   o   o   o   o   o  ·(O)            spheres: around the idler and the
//!      ·.  |   |   |   |   |   |  .·                sprocket (O), and two between each
//!        ··s···s···s···s···s···s··                  and its nearest road wheel o
//!     ==============================   ground     springs s: a ray down from each
//!                                                   road wheel's centre
//! ```
//!
//! Its tracks' spheres meet what its road wheels would run into: a rock, a step, a
//! kerb, which lift its nose as its track's front climbs onto them. Those between a
//! track's end and its nearest road wheel rise with that wheel, by their share of the
//! way to it, as the track between them does: on flat ground, its springs giving, they
//! stay as high over it as at rest, see [`HullContactShape::Sphere`], rather than
//! meeting it as a wheel without a spring. Its hull's boxes leave its tracks to them
//! and its springs: its belly, between its road wheels, is as high as their centres,
//! and its nose and its tail are over its tracks' ends' wheels' centres, so that they
//! touch the ground only when the hull rolls, or on what is higher than its tracks.
//!
//! A wheeled hull, its chassis' general wheels known, has no tracks: each of its wheels
//! is its tyre, on a spring of its own, see [`general_wheel_contacts`]: what the tyre
//! touches, the ground under it or a step's edge ahead, its spring holds it off, and it
//! reaches out of its sides only as far as its tyre is wide, see [`tyre_reach`].

use smallvec::SmallVec;
use glam::Vec3;

use crate::res::item_def::{GeneralWheels, MobilityDef, Wheels, MAX_GENERAL_WHEELS, MAX_ROAD_WHEELS, MAX_TRACK_ENDS};

use super::drive::TrackSide;


/// How many springs its suspension has along each track when its chassis' wheels
/// aren't known. Our choice: about one a metre.
const SPRINGS_PER_TRACK: usize = 6;
/// How high a road wheel's centre is over where its track touches the ground, in
/// metres, its wheels unknown. Our choice, about a real one's.
const WHEEL_HEIGHT: f32 = 0.35;
/// How high its hull's belly is, in metres, and its nose and its tail over its tracks'
/// ends, its wheels unknown. Our choice, about a real one's.
const CLEARANCE: f32 = 0.4;
const ENDS_HEIGHT: f32 = 0.8;
/// How many spheres there are around each wheel at its tracks' ends and down toward the
/// nearest road wheel: the wheel's, and those between.
const END_SPHERES: usize = 3;
/// How high the cuts off a tracked hull's belly's front and rear lower edges are, as a
/// share of its height, see [`HullContactShape::Box`]: the game's defaults,
/// `terrFrontChamferFraction` and `terrAftChamferFraction`, in
/// `getDefaultVehicleXPhysicsShapeCfg` of `physics_shared.pyc`, its hull's shape against
/// the terrain and the static models. That they are cut at 45°, as deep as high, and no
/// higher than its nose and its tail, over its tracks' ends, is our reading: higher, a
/// heavy tank would climb steps over its idlers.
const BELLY_CHAMFERS: [f32; 2] = [0.5, 0.5];
/// The most contacts a hull has, a size `SmallVec` takes: a spring under each road
/// wheel, [`END_SPHERES`] at each of its tracks' ends, and its three boxes; or a tyre
/// for each of its general wheels, and its boxes.
pub const MAX_CONTACTS: usize = 64;
const _: () = assert!(MAX_ROAD_WHEELS + END_SPHERES * MAX_TRACK_ENDS + 3 <= MAX_CONTACTS);
const _: () = assert!(MAX_GENERAL_WHEELS + 3 <= MAX_CONTACTS);

/// A hull's contacts, in their order, see [`contacts_of`].
pub type HullContacts = SmallVec<[HullContact; MAX_CONTACTS]>;

/// Where a hull touches the space, in its own frame, for its mobility: they never
/// change, and its body keeps how deep each spring was from a step to the next, by its
/// place in them. Its springs first: its general wheels' tyres, see
/// [`general_wheel_contacts`], else its road wheels' springs, see
/// [`track_wheel_contacts`], else, its wheels unknown, [`SPRINGS_PER_TRACK`] along each
/// track, see [`even_track_contacts`]. Then its boxes.
pub fn contacts_of(mobility_def: &MobilityDef) -> HullContacts {

    let mut contacts = SmallVec::new();
    let [min, max] = mobility_def.bounds;
    let hull =
        if let Some(wheels) = &mobility_def.general_wheels {
            general_wheel_contacts(wheels, &mut contacts)
        } else if let Some(wheels) = &mobility_def.wheels {
            track_wheel_contacts(wheels, &mut contacts)
        } else {
            even_track_contacts(mobility_def, &mut contacts)
        };

    // Its hull: its belly between its road wheels, from its clearance up, its lower
    // front and rear edges cut up to its nose and its tail, then all its length over
    // its tracks' ends; and its turret, as it faces ahead.
    let top = max.y - 0.1;
    let clearance = hull.clearance.clamp(min.y, top);
    let ends = hull.ends.clamp(min.y, top);
    let belly_chamfers = BELLY_CHAMFERS.map(|share| (share * (max.y - clearance)).min(ends - clearance));
    let boxes = [
        (
            Vec3::new(min.x, clearance, hull.belly[0].max(min.z)),
            Vec3::new(max.x, max.y, hull.belly[1].min(max.z)),
            belly_chamfers,
        ),
        (min.with_y(ends), max, [0.0; 2]),
        (mobility_def.turret_bounds[0], mobility_def.turret_bounds[1], [0.0; 2]),
    ];

    for (low, high, chamfers) in boxes {
        contacts.push(HullContact {
            shape: HullContactShape::Box {
                center: (low + high) / 2.0,
                half: (high - low) / 2.0,
                chamfers,
            },
            side: None,
        });
    }

    contacts

}

/// What of its hull its tracks leave to its boxes, see [`contacts_of`]: how high its
/// belly is, and its nose and its tail over its tracks' ends, and how far back and
/// forward its belly goes, between its road wheels.
struct HullShape {
    clearance: f32,
    ends: f32,
    belly: [f32; 2],
}

/// A wheeled hull's contacts on its general wheels, and what of its hull they leave to
/// its boxes: all of it, from its own bottom up, see [`contacts_of`]. Each wheel is its
/// tyre, on a spring of its own: the ground under it, a step's edge ahead of it, its
/// spring holds it off, the wheel rising to clear it, see the `body` module.
///
/// ```text
///   seen from the side, front to the right:
///
///     ( o )     ( o )     ( o )     tyres, each on its spring, about its centre o
///   ___________________________     ground
/// ```
fn general_wheel_contacts(wheels: &GeneralWheels, contacts: &mut HullContacts) -> HullShape {

    for wheel in wheels.all() {
        contacts.push(HullContact {
            shape: HullContactShape::Tyre {
                center: wheel.center,
                radius: wheel.radius,
                half_width: wheel.width / 2.0,
                rises: wheel.rises,
            },
            side: Some(TrackSide::of(wheel.center.x)),
        });
    }

    let mut belly = [f32::INFINITY, f32::NEG_INFINITY];
    for wheel in wheels.all() {
        belly = [belly[0].min(wheel.center.z), belly[1].max(wheel.center.z)];
    }

    HullShape {
        clearance: f32::NEG_INFINITY,
        ends: f32::NEG_INFINITY,
        belly,
    }

}

/// Its tracks' contacts on its wheels, and what of its hull they leave to its boxes:
/// its belly from as high as its road wheels' centres, between them, below which its
/// tracks are their springs', and over its tracks' ends from as high as their wheels'
/// centres. Under each of its road wheels, a spring, its ray down from the wheel's
/// centre to where its track rests on the ground. Around each wheel at its tracks'
/// ends, its idlers and sprockets, which have no spring of their own, a sphere as wide
/// as the wheel and its track around it, and [`END_SPHERES`] less one between it and the
/// road wheel nearest it, along the track's slope from one to the other: the wheel's
/// own, on the hull, doesn't give, and those between give as much as they are of the
/// way to the road wheel, as the track between them does.
///
/// ```text
///   around the idler, front to the right:
///
///                    (O)    the idler's sphere: its radius and the track's thickness
///               ( )         those between, as wide as the wheels they are between
///          ( )
///     o     o               road wheels, each a spring
///   __s_____s_______        ground
/// ```
fn track_wheel_contacts(wheels: &Wheels, contacts: &mut HullContacts) -> HullShape {

    for wheel in wheels.road() {
        contacts.push(HullContact {
            shape: HullContactShape::Spring {
                point: Vec3::new(wheel.center.x, 0.0, wheel.center.z),
                height: wheel.center.y,
            },
            side: Some(TrackSide::of(wheel.center.x)),
        });
    }

    let mut hull = HullShape {
        clearance: 0.0,
        ends: 0.0,
        belly: [f32::INFINITY, f32::NEG_INFINITY],
    };

    for wheel in wheels.road() {
        hull.clearance = hull.clearance.max(wheel.center.y);
        hull.belly = [hull.belly[0].min(wheel.center.z), hull.belly[1].max(wheel.center.z)];
    }

    for end in wheels.ends() {

        hull.ends = hull.ends.max(end.center.y);

        // Its nearest road wheel, by its spring's place among the contacts: the road
        // wheels' springs come first, in their order.
        let out = end.center.z.signum();
        let nearest = wheels.road().iter()
            .enumerate()
            .filter(|(_, wheel)| wheel.center.x.signum() == end.center.x.signum())
            .max_by(|(_, a), (_, b)| (a.center.z * out).total_cmp(&(b.center.z * out)));

        let toward = nearest.map_or((end.center, end.radius), |(_, wheel)| (wheel.center, wheel.radius));
        for index in 0..END_SPHERES {
            let share = index as f32 / END_SPHERES as f32;
            let center = end.center.lerp(toward.0, share);
            let radius = end.radius + (toward.1 - end.radius) * share + wheels.track_thickness;
            contacts.push(HullContact {
                shape: HullContactShape::Sphere {
                    center,
                    radius,
                    follows: nearest.map(|(spring, _)| (spring, share)).filter(|&(_, share)| share > 0.0),
                },
                side: Some(TrackSide::of(end.center.x)),
            });
        }

    }

    hull

}

/// Its tracks' contacts, its wheels unknown: [`SPRINGS_PER_TRACK`] springs along each
/// track, evenly over the length its tracks carry it on, see
/// `MobilityDef::carrying_point`; and what of its hull they leave to its boxes: its
/// belly over that length, [`CLEARANCE`] high, and over its tracks' ends from
/// [`ENDS_HEIGHT`].
fn even_track_contacts(mobility_def: &MobilityDef, contacts: &mut HullContacts) -> HullShape {

    let carrying = mobility_def.carrying_point;
    for index in 0..2 * SPRINGS_PER_TRACK {
        let side = if index < SPRINGS_PER_TRACK { 1.0 } else { -1.0 };
        let share = (index % SPRINGS_PER_TRACK) as f32 / (SPRINGS_PER_TRACK - 1) as f32;
        contacts.push(HullContact {
            shape: HullContactShape::Spring {
                point: Vec3::new(side * carrying.x, 0.0, (share * 2.0 - 1.0) * carrying.y),
                height: WHEEL_HEIGHT,
            },
            side: Some(TrackSide::of(side)),
        });
    }

    HullShape {
        clearance: CLEARANCE,
        ends: ENDS_HEIGHT,
        belly: [-carrying.y, carrying.y],
    }

}

/// A part of a hull that touches the space, see [`contacts_of`], in its own frame, and
/// which of its tracks it is of, if any: those grip the ground.
#[derive(Debug, Clone, Copy)]
pub struct HullContact {
    pub shape: HullContactShape,
    pub side: Option<TrackSide>,
}

/// The shape of a [`HullContact`], in its hull's frame.
#[derive(Debug, Clone, Copy)]
pub enum HullContactShape {
    /// A spring under a road wheel: where its track rests on the ground, at the hull's
    /// origin's height, and how high its wheel's centre is over it, where its ray down
    /// to the ground starts.
    Spring {
        point: Vec3,
        height: f32,
    },
    /// A general wheel's tyre, on a spring of its own: at rest, its wheel's centre where
    /// it is in the hull, its spring sunk as far as it sags under the hull's weight;
    /// hanging, that much lower. What it touches, its spring holds it off, its wheel
    /// rising to clear it, see the `body` module. Out of its sides along its axle, it
    /// reaches only half its tyre's width, see [`tyre_reach`], and toward what is too
    /// small to be under its edge, a trunk say, only to its tread or its side, see
    /// [`tyre_reach_toward`].
    Tyre {
        /// Its wheel's centre at rest.
        center: Vec3,
        /// Its radius.
        radius: f32,
        /// Half its width.
        half_width: f32,
        /// Whether its wheel rises off the ground in its vehicle's speed mode, resting
        /// `Hull::wheels_risen` higher.
        rises: bool,
    },
    /// Around a wheel at its track's end, or between it and a road wheel. Between, it
    /// rises with that road wheel as its spring gives, and gives up its hull, by its
    /// share of the way to it: the spring's place among the contacts, and that share,
    /// see the `body` module. The wheel at a track's end, on the hull, follows none, and
    /// doesn't give.
    Sphere {
        /// Its centre.
        center: Vec3,
        /// Its radius.
        radius: f32,
        /// The road wheel's spring it rises with, and its share of the way to it.
        follows: Option<(usize, f32)>,
    },
    /// Rigid: its hull's or its turret's. A tracked hull's belly has its lower front
    /// and rear edges cut at 45°, as the game's hull shape has, so that what is low
    /// between its tracks lifts it, as a slope would, rather than stopping it; a wall,
    /// rising past the cut, it doesn't climb, see the `body` module.
    ///
    /// ```text
    ///   seen from the side, front to the right:
    ///
    ///     ┌─────────────────┐
    ///     │                 │
    ///      ╲               ╱   ┬ chamfers
    ///       └─────────────┘    ┴
    /// ```
    Box {
        /// Its centre, in its hull's frame.
        center: Vec3,
        /// Half its size along each axis of its hull's frame.
        half: Vec3,
        /// How high the cuts off its lower front and rear edges are, in that order, in
        /// metres, each as deep as high: 0 for none.
        chamfers: [f32; 2],
    },
}

impl HullContactShape {

    /// Whether it is on a spring of its own, which bears its share of its hull's weight:
    /// a road wheel's spring, or a general wheel's tyre.
    pub fn is_sprung(&self) -> bool {
        matches!(self, Self::Spring { .. } | Self::Tyre { .. })
    }

    /// Its lowest and its highest corners, in its hull's frame, where it is at rest: a
    /// tyre's out to its sides, a sphere's its radius every way; none for a spring.
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let (center, reach) = match *self {
            Self::Spring { .. } => return None,
            Self::Tyre { center, radius, half_width, .. } => (center, Vec3::new(half_width, radius, radius)),
            Self::Sphere { center, radius, .. } => (center, Vec3::splat(radius)),
            Self::Box { center, half, .. } => (center, half),
        };
        Some((center - reach, center + reach))
    }

}

/// How far a tyre of `radius`, as wide as twice its `half_width` about its hull's x
/// axis, its axle, reaches from its centre along a way out of it, `across` the share of
/// that way along that axis, as a cylinder's outline: its radius toward its rim, its half
/// width out of its sides.
pub fn tyre_reach(radius: f32, half_width: f32, across: f32) -> f32 {
    let across = across.abs().min(1.0);
    radius * (1.0 - across * across).sqrt() + half_width * across
}

/// How far a tyre, as [`tyre_reach`] has it, reaches from its centre toward a point along
/// a way out of it, `across` the share of that way along its axle: to its tread, else to
/// its side, where the way leaves the cylinder.
pub fn tyre_reach_toward(radius: f32, half_width: f32, across: f32) -> f32 {
    let across = across.abs().min(1.0);
    let to_tread = radius / (1.0 - across * across).sqrt().max(f32::MIN_POSITIVE);
    let to_side = if across > 0.0 { half_width / across } else { f32::INFINITY };
    to_tread.min(to_side)
}

/// The point of a tyre, as [`tyre_reach`] has it, that reaches furthest along a way out
/// of it, `way`, from its centre, in its hull's frame: on its tread's edge, on the side
/// of its axle the way goes, or the middle of its side for a way along its axle.
pub fn tyre_edge(radius: f32, half_width: f32, way: Vec3) -> Vec3 {
    let side = Vec3::X * half_width * way.x.signum();
    let tread = Vec3::new(0.0, way.y, way.z).normalize_or_zero() * radius;
    side + tread
}

#[cfg(test)]
mod tests {

    use super::super::fixture::chieftain_mobility;
    use super::*;

    #[test]
    fn track_ends_follow_their_nearest_road_wheel() {

        // Of each track's end's spheres, its wheel's own follows nothing; those toward
        // its nearest road wheel follow that wheel's spring, by their share of the way.
        let contacts = contacts_of(&chieftain_mobility());
        let mut followed = 0;
        for contact in &contacts {
            let HullContactShape::Sphere { center, follows, .. } = contact.shape else { continue };
            let Some((spring, share)) = follows else { continue };
            let HullContactShape::Spring { point, .. } = contacts[spring].shape else { panic!("{spring} isn't a spring") };
            assert_eq!(point.x.signum(), center.x.signum(), "another track's wheel");
            assert_eq!(point.z.signum(), center.z.signum(), "the other end's wheel");
            assert!((point.z.abs() - 2.4).abs() < 1e-3, "not the nearest road wheel: {point}");
            assert!(share > 0.0 && share < 1.0, "{share}");
            followed += 1;
        }
        assert_eq!(followed, 2 * 4, "two spheres following, at each of four ends");

    }

}
