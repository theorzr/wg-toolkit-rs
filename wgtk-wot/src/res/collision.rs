//! Vehicle collision models, the client's: each module's
//! `hitTester/collisionModelClient`, a [`Collision`] with one body per armour group,
//! `armor_3` say, its material kind the armour's index.

use std::fmt;
use std::io;

use glam::{Affine3A, Vec3};

use wgtk::havok::collision::Collision;
use wgtk::res::fs::ResFilesystem;

use super::external::{ExternalModule, TrackZones};
use super::module::VehicleModuleKind;
use super::internal::InternalModule;


/// How close two crossings of the same group are the same one, in metres: through an
/// edge or a vertex its triangles share.
const SAME_HIT: f32 = 0.001;

/// The parts of a vehicle, each with its own model, in the order of
/// `TankPartIndexes`, then its outer tracks, as the client numbers its parts' models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VehiclePart {
    Chassis = 0,
    Hull = 1,
    Turret = 2,
    Gun = 3,
    /// The outer pair of tracks of a chassis that has two, which its own model, `Chassis`, doesn't have.
    OuterTracks = 4,
}

impl VehiclePart {

    /// Those that every vehicle has, in the order of a vehicle's `parts`.
    pub const ALL: [Self; 4] = [Self::Chassis, Self::Hull, Self::Turret, Self::Gun];

    /// The index of the transform that places it, among those of a vehicle's `parts`: its outer tracks are placed as its
    /// chassis is.
    pub fn transform_index(self) -> usize {
        match self {
            Self::OuterTracks => Self::Chassis as usize,
            part => part as usize,
        }
    }

}

/// The models of a vehicle's parts, in [`VehiclePart`] order.
#[derive(Debug, Clone)]
pub struct VehicleCollision {
    pub parts: [CollisionModel; 4],
    /// The model of its outer tracks, [`VehiclePart::OuterTracks`], if it has two pairs of them.
    pub outer_tracks: Option<CollisionModel>,
    /// Where the hull sits from the vehicle's origin, the chassis' `hullPosition`.
    pub hull_position: Vec3,
    /// Its modules and its crew inside of it, which its models don't have.
    pub internal_modules: Vec<InternalModule>,
    /// Its modules outside of it, as its models have them: its tracks, its gun and its optics.
    pub external_modules: Vec<ExternalModule>,
    /// Where its tracks take the most damage: none if it has no tracks, but wheels.
    pub track_zones: Option<TrackZones>,
    /// Where its outer tracks do, if it has some.
    pub outer_track_zones: Option<TrackZones>,
    /// What its armour absorbs of explosions is multiplied by, 1 without a spall liner.
    pub explosion_absorption_factor: f32,
}

/// A part's collision model, in the part's own frame.
#[derive(Clone)]
pub struct CollisionModel {
    pub groups: Vec<ArmorGroup>,
    /// The radius of a sphere around the part's origin holding all its triangles.
    pub radius: f32,
    /// The part's bounding box, minimum then maximum, as the client knows it: hit
    /// points are encoded over it.
    pub bounds: [Vec3; 2],
}

/// A part's triangles of the same material.
#[derive(Debug, Clone)]
pub struct ArmorGroup {
    /// Its name, its collision body's in the part's model.
    pub name: String,
    /// Its material kind: the armour index, 1 for `armor_1`, or a device's kind.
    pub material_kind: u32,
    /// What it is made of, as the vehicle's definitions give it, see
    /// [`super::item_def::VehicleDef::load`]: none for a group they don't armour.
    pub material: Option<ArmorMaterial>,
    pub triangles: Vec<[Vec3; 3]>,
}

/// What an armour group is made of: a material of the game's common `materials`, as
/// the vehicle's part sets it, see `_readArmor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArmorMaterial {
    /// Its thickness, in millimetres.
    pub armor: f32,
    /// The share of a piercing shell's damage the vehicle takes behind it: 0 for
    /// screens, tracks and the gun, which only stop shells.
    pub vehicle_damage_factor: f32,
    /// Whether a shell meets it at its angle, else as if square on.
    pub use_hit_angle: bool,
    pub may_ricochet: bool,
    /// Whether a caliber of 3 times its thickness or more never ricochets off it.
    pub check_caliber_for_ricochet: bool,
    /// Whether a caliber of more than twice its thickness turns more toward its normal.
    pub check_caliber_for_hit_angle_norm: bool,
    /// Whether a shell only meets it once, whichever of its faces it crosses.
    pub collide_once_only: bool,
}

impl ArmorMaterial {

    /// Whether the vehicle takes damage behind it: its main armour, not a screen.
    pub fn is_main_armor(&self) -> bool {
        self.vehicle_damage_factor > 0.0
    }

}

/// Where a segment first hits a model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelIntersection {
    /// The fraction of the segment it goes before hitting.
    pub fraction: f32,
    /// The index of the group hit.
    pub group: usize,
    /// The triangle's normal, facing the segment's start.
    pub normal: Vec3,
}

/// Where a segment hits a vehicle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleIntersection {
    /// How far along the segment, as a share of its length, from 0 at its start to 1
    /// at its end.
    pub fraction: f32,
    /// How far along the segment, in metres.
    pub distance: f32,
    /// The part hit, whose model the group is of.
    pub part: VehiclePart,
    /// The index of the group hit in its part's model.
    pub group: usize,
    /// The group's material kind, see [`ArmorGroup::material_kind`].
    pub material_kind: u32,
    /// What the group is made of, see [`ArmorGroup::material`]: none for a group the
    /// vehicle's definitions don't armour.
    pub material: Option<ArmorMaterial>,
    /// Where it hits, in the part's frame.
    pub local_point: Vec3,
    /// The way the segment goes, in the part's frame.
    pub local_direction: Vec3,
    /// The surface's normal there, in the world.
    pub normal: Vec3,
}

impl CollisionModel {

    /// Load a model from the game's resources, its groups its collision's bodies.
    pub fn load(fs: &ResFilesystem, path: &str) -> io::Result<Self> {

        let collision = Collision::load(fs, path)?;
        let groups: Vec<_> = collision.bodies.into_iter()
            .map(|body| ArmorGroup {
                name: body.name,
                material_kind: body.material_kind,
                material: None,
                triangles: body.triangles,
            })
            .collect();

        let radius = groups.iter()
            .flat_map(|group| group.triangles.iter().flatten())
            .map(|vertex| vertex.length())
            .fold(0.0, f32::max);

        Ok(Self { groups, radius, bounds: collision.bounds })

    }

    /// Everywhere a segment, in the model's frame, crosses one of its triangles, in no
    /// order.
    pub fn hits(&self, from: Vec3, to: Vec3) -> impl Iterator<Item = ModelIntersection> + '_ {
        let delta = to - from;
        // Whether the segment passes the bounding sphere at all.
        let closest = from + delta * (-from.dot(delta) / delta.length_squared()).clamp(0.0, 1.0);
        let near = closest.length() <= self.radius;
        self.groups.iter().enumerate()
            .filter(move |_| near)
            .flat_map(move |(index, group)| group.triangles.iter()
                .filter_map(move |triangle| segment_triangle(from, delta, triangle))
                .map(move |(fraction, normal)| ModelIntersection { fraction, group: index, normal }))
    }

    /// The point of its groups that `filter` keeps closest to `point`, in the model's
    /// frame, and its distance.
    pub fn closest_point(&self, point: Vec3, filter: impl Fn(&ArmorGroup) -> bool) -> Option<(Vec3, f32)> {
        self.groups.iter()
            .filter(|group| filter(group))
            .flat_map(|group| group.triangles.iter())
            .map(|triangle| {
                let closest = closest_on_triangle(point, triangle);
                (closest, closest.distance(point))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

}

impl VehicleCollision {

    /// The model of each part that it has.
    pub fn models(&self) -> impl Iterator<Item = (VehiclePart, &CollisionModel)> {
        let outer_tracks = self.outer_tracks.as_ref().map(|model| (VehiclePart::OuterTracks, model));
        VehiclePart::ALL.into_iter()
            .zip(&self.parts)
            .chain(outer_tracks)
    }

    /// The model of a part that it has.
    pub fn model(&self, part: VehiclePart) -> &CollisionModel {
        match part {
            VehiclePart::OuterTracks => self.outer_tracks.as_ref().expect("a vehicle with outer tracks"),
            part => &self.parts[part as usize],
        }
    }

    /// Where the tracks of this kind take the most damage, if it is a track that it has.
    pub fn track_zones(&self, kind: VehicleModuleKind) -> Option<&TrackZones> {
        if kind.is_outer_track() {
            self.outer_track_zones.as_ref()
        } else if kind.is_track() {
            self.track_zones.as_ref()
        } else {
            None
        }
    }

    /// Where a segment first hits the vehicle, its parts placed in the world by
    /// `transforms`, in [`VehiclePart`] order.
    pub fn first_hit(&self, transforms: &[Affine3A; 4], from: Vec3, to: Vec3) -> Option<VehicleIntersection> {
        self.unordered_hits(transforms, from, to).min_by(|a, b| a.fraction.total_cmp(&b.fraction))
    }

    /// Everywhere a segment crosses the vehicle, nearest first, as [`Self::first_hit`]
    /// finds the first: what a shell meets on its way through. A crossing through the
    /// edge two triangles of a group share is one, see [`SAME_HIT`].
    pub fn hits(&self, transforms: &[Affine3A; 4], from: Vec3, to: Vec3) -> Vec<VehicleIntersection> {
        let mut hits: Vec<_> = self.unordered_hits(transforms, from, to).collect();
        hits.sort_by(|a, b| a.fraction.total_cmp(&b.fraction));
        let mut unique: Vec<VehicleIntersection> = Vec::with_capacity(hits.len());
        for hit in hits {
            let same = unique.iter().rev()
                .take_while(|seen| hit.distance - seen.distance < SAME_HIT)
                .any(|seen| (seen.part, seen.group) == (hit.part, hit.group));
            if !same {
                unique.push(hit);
            }
        }
        unique
    }

    /// The point of the vehicle's groups that `filter` keeps, given the part of each, closest to `point`, both in
    /// the world, and its distance.
    pub fn closest_point(
        &self,
        transforms: &[Affine3A; 4],
        point: Vec3,
        filter: impl Fn(VehiclePart, &ArmorGroup) -> bool,
    ) -> Option<(Vec3, f32)> {
        self.models()
            .filter_map(|(part, model)| {
                let transform = &transforms[part.transform_index()];
                let local_point = transform.inverse().transform_point3(point);
                let (local, _) = model.closest_point(local_point, |group| filter(part, group))?;
                let world = transform.transform_point3(local);
                Some((world, world.distance(point)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The modules and the crew inside of the vehicle that a segment crosses, its parts placed in the world by
    /// `transforms`, each with how far along the segment it enters it, in metres, and where, in its part's frame.
    pub fn crossed_internal_modules(
        &self,
        transforms: &[Affine3A; 4],
        from: Vec3,
        to: Vec3,
    ) -> impl Iterator<Item = (&InternalModule, f32, Vec3)> {
        let length = from.distance(to);
        self.internal_modules.iter().filter_map(move |module| {
            let inverse = transforms[module.part.transform_index()].inverse();
            let local_from = inverse.transform_point3(from);
            let local_to = inverse.transform_point3(to);
            let [min, max] = module.bounds;
            let (enter, _) = clip_to_box(local_from, local_to, min, max)?;
            Some((module, enter * length, local_from.lerp(local_to, enter)))
        })
    }

    fn unordered_hits<'a>(&'a self, transforms: &'a [Affine3A; 4], from: Vec3, to: Vec3) -> impl Iterator<Item = VehicleIntersection> + 'a {
        let length = from.distance(to);
        self.models()
            .flat_map(move |(part, model)| {
                let transform = &transforms[part.transform_index()];
                let inverse = transform.inverse();
                let local_from = inverse.transform_point3(from);
                let local_to = inverse.transform_point3(to);
                model.hits(local_from, local_to).map(move |hit| {
                    let group = &model.groups[hit.group];
                    VehicleIntersection {
                        fraction: hit.fraction,
                        distance: hit.fraction * length,
                        part,
                        group: hit.group,
                        material_kind: group.material_kind,
                        material: group.material,
                        local_point: local_from.lerp(local_to, hit.fraction),
                        local_direction: (local_to - local_from).normalize(),
                        normal: transform.transform_vector3(hit.normal).normalize(),
                    }
                })
            })
    }

}

impl VehicleIntersection {

    /// The hit as a `VEHICLE_HIT_POINT`'s `segment`, see `encodeSegment` in the client's
    /// `helpers_common`: the line of the shell through the hit point, clipped to the
    /// part's bounding box, each end's coordinates as 8-bit fractions of the box, then
    /// the part's index and `context`, a `VEHICLE_HIT_EFFECT` for a hit point.
    pub fn encode_segment(&self, [min, max]: [Vec3; 2], context: u8) -> u64 {
        let reach = (max - min).length();
        let from = self.local_point - self.local_direction * reach;
        let to = self.local_point + self.local_direction * reach;
        let header = (self.part as u64) << 8 | u64::from(context);
        let Some((enter, exit)) = clip_to_box(from, to, min, max) else { return header };
        let a = quantize(from.lerp(to, enter), min, max);
        let b = quantize(from.lerp(to, exit), min, max);
        (b.z as u64) << 56 | (b.y as u64) << 48 | (b.x as u64) << 40
            | (a.z as u64) << 32 | (a.y as u64) << 24 | (a.x as u64) << 16
            | header
    }

}

/// The fractions of a segment where it enters and leaves a box, if it crosses it.
fn clip_to_box(from: Vec3, to: Vec3, min: Vec3, max: Vec3) -> Option<(f32, f32)> {
    let delta = to - from;
    let mut enter = 0.0f32;
    let mut exit = 1.0f32;
    for axis in 0..3 {
        if delta[axis].abs() < 1e-9 {
            if from[axis] < min[axis] || from[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let a = (min[axis] - from[axis]) / delta[axis];
        let b = (max[axis] - from[axis]) / delta[axis];
        enter = enter.max(a.min(b));
        exit = exit.min(a.max(b));
        if enter > exit {
            return None;
        }
    }
    Some((enter, exit))
}

/// A point of a box as fractions of it, from 0 to 255 on each axis.
fn quantize(point: Vec3, min: Vec3, max: Vec3) -> Vec3 {
    ((point - min) * 255.0 / (max - min)).round().clamp(Vec3::ZERO, Vec3::splat(255.0))
}

impl fmt::Debug for CollisionModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CollisionModel")
            .field("groups", &self.groups.iter().map(|g| (&g.name, g.triangles.len())).collect::<Vec<_>>())
            .field("radius", &self.radius)
            .field("bounds", &self.bounds)
            .finish()
    }
}

/// The point of a triangle closest to `point` (Ericson, Real-Time Collision Detection).
fn closest_on_triangle(point: Vec3, &[a, b, c]: &[Vec3; 3]) -> Vec3 {
    let ab = b - a;
    let ac = c - a;
    let ap = point - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = point - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = point - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// Where a segment from `from` along `delta` crosses a triangle, either face, as a
/// fraction of it, with the triangle's normal facing `from` (Möller–Trumbore).
pub fn segment_triangle(from: Vec3, delta: Vec3, [a, b, c]: &[Vec3; 3]) -> Option<(f32, Vec3)> {
    let ab = *b - *a;
    let ac = *c - *a;
    let p = delta.cross(ac);
    let det = ab.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = from - *a;
    let u = s.dot(p) / det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(ab);
    let v = delta.dot(q) / det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = ac.dot(q) / det;
    if !(0.0..=1.0).contains(&t) {
        return None;
    }
    let normal = ab.cross(ac).normalize();
    Some((t, if normal.dot(delta) > 0.0 { -normal } else { normal }))
}


#[cfg(test)]
mod tests {

    use crate::res::item_def::VehicleDef;
    use super::*;

    /// The end of an encoded segment at this bit, as `decodeSegment` reads it, in a box
    /// from -1 to 1.
    fn segment_end(segment: u64, shift: u32) -> Vec3 {
        let fractions = Vec3::new(
            (segment >> shift & 255) as f32,
            (segment >> (shift + 8) & 255) as f32,
            (segment >> (shift + 16) & 255) as f32,
        );
        fractions * 2.0 / 255.0 - Vec3::ONE
    }

    #[test]
    fn encodes_a_hit_as_the_client_decodes_it() {
        let hit = VehicleIntersection {
            fraction: 0.5,
            distance: 1.0,
            part: VehiclePart::Hull,
            group: 0,
            material_kind: 1,
            material: None,
            local_point: Vec3::new(0.0, 0.0, 1.0),
            local_direction: -Vec3::Z,
            normal: Vec3::Z,
        };
        let bounds = [Vec3::splat(-1.0), Vec3::splat(1.0)];
        let segment = hit.encode_segment(bounds, 4);
        assert_eq!((segment >> 8 & 255, segment & 255), (1, 4));
        assert!((segment_end(segment, 16) - Vec3::new(0.0, 0.0, 1.0)).length() < 0.01, "{}", segment_end(segment, 16));
        assert!((segment_end(segment, 40) - Vec3::new(0.0, 0.0, -1.0)).length() < 0.01, "{}", segment_end(segment, 40));
    }

    #[test]
    fn segment_crosses_a_triangle() {
        let triangle = [Vec3::new(-1.0, -1.0, 5.0), Vec3::new(1.0, -1.0, 5.0), Vec3::new(0.0, 1.0, 5.0)];
        let (t, normal) = segment_triangle(Vec3::ZERO, Vec3::Z * 10.0, &triangle).unwrap();
        assert!((t - 0.5).abs() < 1e-6);
        assert_eq!(normal, -Vec3::Z);
        assert!(segment_triangle(Vec3::ZERO, Vec3::Z * 4.0, &triangle).is_none());
        assert!(segment_triangle(Vec3::X * 2.0, Vec3::Z * 10.0, &triangle).is_none());
    }

    #[test]
    fn finds_the_closest_point_of_a_triangle() {
        let triangle = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 0.0, 0.0), Vec3::new(0.0, 2.0, 0.0)];
        // Over its face, past an edge, past a vertex.
        assert_eq!(closest_on_triangle(Vec3::new(0.5, 0.5, 3.0), &triangle), Vec3::new(0.5, 0.5, 0.0));
        assert_eq!(closest_on_triangle(Vec3::new(1.0, -1.0, 0.0), &triangle), Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(closest_on_triangle(Vec3::new(-1.0, -1.0, 1.0), &triangle), Vec3::ZERO);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Chieftain's models, hit
    /// from the front and from above.
    #[test]
    fn hits_the_chieftain() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        // Turret and gun straight ahead.
        let aiming = &def.aiming_def;
        let transforms = [
            Vec3::ZERO, def.collision.hull_position, aiming.turret_position, aiming.turret_position + aiming.gun_position,
        ].map(Affine3A::from_translation);
        assert!(def.shot_defs.iter().all(|shot| shot.pierced_sticker.is_some()), "{:?}", def.shot_defs);
        assert!(def.shot_defs.iter().all(|shot| shot.resisted_sticker.is_some()), "{:?}", def.shot_defs);
        // Its APDS shells get the APCR prefab effects (3), its HESH the HE ones (1).
        assert_eq!(def.shot_defs.iter().map(|shot| shot.prefab_effects_index).collect::<Vec<_>>(), [Some(3), Some(3), Some(1)]);
        let collision = &def.collision;
        for model in &collision.parts {
            assert!(model.groups.iter().any(|group| !group.triangles.is_empty()), "{model:?}");
            // Every armour group has its thickness: only modules, the surveying device
            // say, may have none, which a shell only damages.
            let bare: Vec<_> = model.groups.iter()
                .filter(|group| group.material.is_none() && group.name.starts_with("armor_"))
                .map(|group| &group.name)
                .collect();
            assert!(bare.is_empty(), "{bare:?}");
        }
        // Its upper front plate is its thickest, the gun mantlet aside.
        let hull = &collision.parts[VehiclePart::Hull as usize];
        let thickest = hull.groups.iter().filter_map(|group| group.material).map(|material| material.armor).fold(0.0, f32::max);
        assert!(thickest >= 100.0, "{thickest}");
        // The upper front plate, 1.2 m up, from 50 m ahead.
        let front = collision.first_hit(&transforms, Vec3::new(0.0, 1.2, 50.0), Vec3::new(0.0, 1.2, 0.0)).unwrap();
        assert_eq!(front.part, VehiclePart::Hull, "{front:?}");
        assert!(front.normal.z > 0.0 && front.material_kind != 0, "{front:?}");
        // The turret roof, from above.
        let top = collision.first_hit(&transforms, Vec3::new(0.5, 10.0, -0.5), Vec3::new(0.5, 0.0, -0.5)).unwrap();
        assert_eq!(top.part, VehiclePart::Turret, "{top:?}");
        assert!(top.normal.y > 0.5, "{top:?}");
    }

}
