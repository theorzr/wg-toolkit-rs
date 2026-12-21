//! Spaces, as the game ships them in `spaces/<name>`: their compiled space, see
//! [`bin`], and what moves in a space needs of it, see [`Space`]. [`Space::load`] opens
//! the compiled space once, see [`files::SpaceFiles`], its parts each reading their
//! sections from it, and each part is found near a point, a box or a line through its
//! own grid of square cells over the ground plane (`grid::SpaceGrid`).
//!
//! # Static models and destructibles, end to end
//!
//! What a vehicle can hit besides the terrain is the space's *static models*: houses,
//! rocks, fences, lamp posts, bridges. Some of them are *destructible*, and so are
//! its trees, which aren't static models. Five sources describe them, and
//! [`statics::Statics::load`] joins them:
//!
//! ```text
//!   spaces/<map>/space.bin                           scripts/destructibles.xml
//!   ├─ BWST  strings, by hash ───────────┐           (every map's destructibles,
//!   ├─ BSMO  models: bounds, .havok hash ┤            by model path: kind, health,
//!   ├─ BSMI  placed models: transform,   │            a house's modules)
//!   │        model index, visibility     │                    │
//!   ├─ SpTr  speed trees: transform,     │                    │
//!   │        .srt hash                   │                    │
//!   └─ WGDE  the client's numbering:     │                    ▼
//!            chunk → index → BSMI ids,   │           destructibles::Destructibles
//!            or a SpTr id                │                    │
//!                    │                   ▼                    │
//!                    │        <model>.havok collision         │
//!                    │        (bodies of triangles, each      │
//!                    │         with a name and material kind) │
//!                    │                   │                    │
//!                    └──────────┬────────┴────────────────────┘
//!                               ▼
//!                    statics::Statics
//!                    ├─ triangles, in the world, each with its BSMI instance,
//!                    │  material kind and StaticBodyKind (solid, ramp, destructible, remains)
//!                    ├─ a grid of 8 m cells per StaticBodyKind, to find them near a box
//!                    ├─ DestructibleModel by BSMI instance: the client's
//!                    │  (chunk id, index), kind, scaled health, modules
//!                    └─ DestructibleSpeedTree: the client's (chunk id, index), where
//!                       it stands, scale, scaled health
//! ```
//!
//! The statics only describe the map as it was built. What breaks during a battle is
//! kept by its physics world, see `Rubble` in `wg-toolkit-wot`'s `base::physics`.
//!
//! Each step, in order:
//!
//! 1. [`bin`] reads the sections of `space.bin`. A string is referenced by its hash
//!    in [`bin::Bwst`]. A model of [`bin::Bsmo`] gives its `.havok` collision's path
//!    that way, or none for decor nothing collides with. A placed model of
//!    [`bin::Bsmi`] is one of those models, with a transform and the gameplay types
//!    it exists in, see [`visibility_mask`].
//! 2. [`crate::havok::collision::Collision`] reads each model's `.havok` once: its
//!    *bodies*, each a set of triangles with a name (`s_wall_1`, `n_wood0_1`,
//!    `s_ramp_0`) and a material kind.
//! 3. [`destructibles::DestructibleDefs`] reads `scripts/destructibles.xml`: which
//!    models are destructible, of which kind, with which health, and a house's modules.
//! 4. [`statics::StaticBodyKind::of`] sorts each body by its name and its model's entry.
//!    Every triangle of every placed model visible in the battle goes into the statics,
//!    in the world's frame.
//! 5. [`bin::Wgde`] gives each destructible the number the client knows it by, which
//!    the server must use to say it broke: its 100 m chunk's id and its index there.
//!    One destructible can be several placed models, all numbered the same, or one
//!    speed tree of [`bin::Sptr`], its kind its `.srt` file's in `destructibles.xml`.
//! 6. [`bin::Gobj`] places CGF prefabs whole, a map's scenario, and [`prefab::Prefab`]
//!    reads each `.prefab` file and those it refers to: its active objects that are
//!    static obstacles each give a model's `.havok` collision, in the prefab's frame.
//!    Their triangles go into the statics too, solid ones in the usual case. Mountain
//!    Pass's bridge is one.
//!
//! # Foliage
//!
//! What hides a vehicle, besides the terrain and the static models, is the foliage of
//! the space's speed trees, trees and bushes alike, see [`foliage`]. Each kind's hull
//! is read once, for all the plants of its kind:
//!
//! ```text
//!   SpTr  each tree: transform, .srt hash ──▶ BWST: vegetation/…/Maple_25m.srt
//!                                                        │
//!            ┌───────────────────────────────────────────┤
//!            ▼                                           ▼
//!   speedtree::SpeedTree                       destructibles.xml:
//!   its COLLISION hull, what it draws          its density
//!            │                                           │
//!            ▼                                           │
//!   foliage::FoliageHull: its own hull, or,              │
//!   if only a box, carved from what it draws             │
//!            └─────────────────────┬─────────────────────┘
//!                                  ▼
//!                   foliage::Plant { tree, transform, hull, density }
//! ```
//!
//! A tree the client numbers is also a [`statics::DestructibleSpeedTree`], with its
//! model's trunk, see [`statics::StaticTriangle::trunk`]; a bush only a plant.
//!
//! # Contacts
//!
//! What moves in a space touches its surfaces, its terrain and its static models, as one.
//! It asks where it touches them for a ray ([`Space::ray`]), a sphere ([`Space::sphere`])
//! or a box ([`Space::cuboid`]), see [`contact`].

pub mod bin;
pub mod terrain;
pub mod statics;
pub mod destructibles;
pub mod foliage;
pub mod contact;
pub mod water;
pub mod files;
pub mod prefab;
mod grid;

use std::io;

use glam::{Mat3, Vec3, Vec3Swizzles};
use smallvec::SmallVec;

use crate::res::fs::ResFilesystem;
use crate::pxml;

use contact::{box_triangle, keep_deepest, ray_triangle, spanning, sphere_triangle, SphereTouch};
use contact::{SpaceContact, SpaceContacts, SpaceCuboid, SpaceHit, SpaceSurface};
use statics::{StaticBodyKind, StaticTriangle, Statics};
use destructibles::DestructibleDefs;
use files::SpaceFiles;
use foliage::Foliage;
use terrain::Terrain;
use water::Water;


/// The gameplay types, `ARENA_GAMEPLAY_NAMES` in the game's `constants.py`: a type's id
/// is its index.
pub const GAMEPLAY_NAMES: &[&str] = &[
    "ctf", "domination", "assault", "nations", "ctf2", "domination2", "assault2", "fallout",
    "fallout2", "fallout3", "fallout4", "ctf30x30", "domination30x30", "sandbox", "bootcamp",
    "epic", "maps_training", "rts", "rts_1x1", "rts_bootcamp", "comp7",
];

/// How many of a visibility mask's low bits are the server's, the gameplay types', see
/// `SpaceVisibilityFlags._SERVER_FLAGS_NUMBER`.
const SERVER_VISIBILITY_BITS: u32 = 20;
/// The static models' bodies that a shape can touch, see [`StaticBodyKind`], as its
/// query's `keep` keeps them: a destructible only while it stands, its remains and its
/// wreck only once it broke, say.
const TOUCHED: [StaticBodyKind; 5] = [
    StaticBodyKind::Solid,
    StaticBodyKind::Ramp,
    StaticBodyKind::Destructible,
    StaticBodyKind::Remains,
    StaticBodyKind::Wreck,
];


/// A space as what moves in it needs it: its terrain, its static models' collision, its
/// foliage and its water. The default one is empty, with none of them.
#[derive(Debug, Default)]
pub struct Space {
    pub terrain: Terrain,
    pub statics: Statics,
    /// Its trees and bushes, as what they hide, see [`foliage`].
    pub foliage: Foliage,
    /// Its bodies of water, see [`water`].
    pub water: Water,
    /// What of the game's models is destructible, the space's or not: what the
    /// destructibles of [`Self::statics`] were read from, and the settings that apply to
    /// all of them.
    pub destructibles: DestructibleDefs,
}

impl Space {

    /// Load a space, `spaces/08_ruinberg` say, as a gameplay type has it, `ctf` say:
    /// only its static models visible in it, see [`visibility_mask`], what of them is
    /// destructible as the game lists it, its water's shoreline on its terrain.
    pub fn load(fs: &ResFilesystem, space_dir: &str, gameplay: &str) -> io::Result<Self> {

        let destructibles = DestructibleDefs::load(fs)?;
        let mask = visibility_mask(fs, space_dir, gameplay)?;
        let terrain = Terrain::load(fs, space_dir)?;
        let mut files = SpaceFiles::open(fs, space_dir)?;

        Ok(Self {
            water: Water::load(&mut files, |x, z| terrain.height_at(x, z))?,
            statics: Statics::load(&mut files, &destructibles, mask)?,
            foliage: Foliage::load(&mut files, &destructibles, mask),
            terrain,
            destructibles,
        })

    }

    /// The height of its water's surface over this point of the ground plane, where its
    /// terrain is under it, see [`water`].
    pub fn water_level(&self, x: f32, z: f32) -> Option<f32> {
        let level = self.water.level_at(x, z)?;
        (self.terrain.height_at(x, z)? < level).then_some(level)
    }

    // -- Contacts --

    /// The surfaces whose bounds overlap a box, minimum then maximum: the terrain's
    /// triangles, then the static models' that `keep` keeps, each with its normal,
    /// whichever way its winding has it, up for the terrain's.
    pub(crate) fn surfaces_in<'a>(
        &'a self,
        min: Vec3,
        max: Vec3,
        keep: &impl Fn(&StaticTriangle) -> bool,
        mut each: impl FnMut([Vec3; 3], Vec3, SpaceSurface<'a>),
    ) {
        self.terrain.triangles_in(min.xz(), max.xz(), |triangle| {
            let [a, b, c] = triangle;
            if a.y.min(b.y).min(c.y) <= max.y && a.y.max(b.y).max(c.y) >= min.y {
                each(triangle, (b - a).cross(c - a).normalize_or(Vec3::Y), SpaceSurface::Terrain);
            }
        });
        for kind in TOUCHED {
            for triangle in self.statics.triangles_in(kind, min, max) {
                if triangle.normal != Vec3::ZERO && keep(triangle) {
                    each(triangle.vertices, triangle.normal, SpaceSurface::Static(triangle));
                }
            }
        }
    }

    /// The first surface a ray from `origin` along `direction`, a unit vector, crosses
    /// within `length`, of those `keep` keeps: the terrain only from above.
    pub fn ray<'a>(&'a self, origin: Vec3, direction: Vec3, length: f32, keep: &impl Fn(&StaticTriangle) -> bool) -> Option<SpaceHit<'a>> {
        self.ray_through(origin, direction, length, keep, true)
    }

    /// The first static model's triangle a ray from `origin` along `direction`, a unit
    /// vector, crosses within `length`, of those `keep` keeps, see [`Self::ray`]: the
    /// terrain left out, a ray from under it, a tree's from its buried foot say, not
    /// stopped by it.
    pub fn static_ray<'a>(&'a self, origin: Vec3, direction: Vec3, length: f32, keep: &impl Fn(&StaticTriangle) -> bool) -> Option<SpaceHit<'a>> {
        self.ray_through(origin, direction, length, keep, false)
    }

    /// The first surface a ray crosses, see [`Self::ray`], the terrain's from above if
    /// it counts.
    fn ray_through<'a>(&'a self, origin: Vec3, direction: Vec3, length: f32, keep: &impl Fn(&StaticTriangle) -> bool, terrain: bool) -> Option<SpaceHit<'a>> {
        let end = origin + direction * length;
        let mut first: Option<SpaceHit<'a>> = None;
        self.surfaces_in(origin.min(end), origin.max(end), keep, |triangle, normal, surface| {
            let facing = direction.dot(normal);
            if matches!(surface, SpaceSurface::Terrain) && (!terrain || facing >= 0.0) {
                return;
            }
            let Some(distance) = ray_triangle(origin, direction, triangle) else { return };
            if distance <= length && first.is_none_or(|first| distance < first.distance) {
                first = Some(SpaceHit {
                    point: origin + direction * distance,
                    normal: if facing > 0.0 { -normal } else { normal },
                    distance,
                    surface,
                });
            }
        });
        first
    }

    /// Where a sphere touches the surfaces `keep` keeps, grown by `margin`: one contact
    /// for each way out of them, the deepest, none on an edge on or behind a face it touches,
    /// `KEPT_CONTACTS` at most, see [`contact`].
    pub fn sphere<'a>(&'a self, center: Vec3, radius: f32, margin: f32, keep: &impl Fn(&StaticTriangle) -> bool) -> SpaceContacts<'a> {

        // Where it touches each triangle within its reach, with the triangle's plane.
        let reach = Vec3::splat(radius + margin);
        let mut touches: SmallVec<[SphereTouch<'a>; 16]> = SmallVec::new();
        self.surfaces_in(center - reach, center + reach, keep, |triangle, face_normal, surface| {
            let Some((point, normal, depth)) = sphere_triangle(center, radius, triangle, face_normal, surface) else { return };
            if depth < -margin {
                return;
            }
            let contact = SpaceContact {
                point,
                normal,
                depth,
                surface,
            };
            touches.push(SphereTouch {
                contact,
                face_normal,
            });
        });

        // One contact each way out of a surface, the deepest, none on an edge on or
        // behind a face it touches.
        let mut contacts = SpaceContacts::new();
        for touch in touches.iter().filter(|touch| !touch.hidden_by_face(&touches)) {
            let contact = touch.contact;
            match contacts.iter_mut().find(|other| other.same_way(&contact)) {
                Some(other) if other.depth < contact.depth => *other = contact,
                Some(_) => {}
                None => contacts.push(contact),
            }
        }
        keep_deepest(&mut contacts);
        contacts

    }

    /// Where a box touches the surfaces `keep` keeps, grown by `margin`: for each face of
    /// them, `MANIFOLD` points at most, `KEPT_CONTACTS` at most of all, see [`contact`].
    pub fn cuboid<'a>(&'a self, cuboid: &SpaceCuboid, margin: f32, keep: &impl Fn(&StaticTriangle) -> bool) -> SpaceContacts<'a> {
        self.cuboid_through(cuboid, margin, keep, true)
    }

    /// Where a box touches the static models' triangles `keep` keeps, see
    /// [`Self::cuboid`]: the terrain left out, so that what it is in doesn't take the
    /// room of what it touches of them, as a box half in the ground would.
    pub fn static_cuboid<'a>(&'a self, cuboid: &SpaceCuboid, margin: f32, keep: &impl Fn(&StaticTriangle) -> bool) -> SpaceContacts<'a> {
        self.cuboid_through(cuboid, margin, keep, false)
    }

    /// Where a box touches the surfaces `keep` keeps, see [`Self::cuboid`], the
    /// terrain's if it counts.
    fn cuboid_through<'a>(&'a self, cuboid: &SpaceCuboid, margin: f32, keep: &impl Fn(&StaticTriangle) -> bool, terrain: bool) -> SpaceContacts<'a> {

        // Every point of every surface it is in, of those within its bounds: each world
        // axis reaches as far as its own axes do along it. A triangle's points all go
        // one way out, grouped with those on the same face.
        let axes = Mat3::from_quat(cuboid.rotation);
        let reach = Vec3::splat(margin) + Vec3::new(
            cuboid.half.dot(axes.row(0).abs()),
            cuboid.half.dot(axes.row(1).abs()),
            cuboid.half.dot(axes.row(2).abs()),
        );
        let mut ways: Vec<SpaceContacts<'a>> = Vec::new();
        self.surfaces_in(cuboid.center - reach, cuboid.center + reach, keep, |triangle, normal, surface| {
            if !terrain && matches!(surface, SpaceSurface::Terrain) {
                return;
            }
            let mut points = SpaceContacts::new();
            box_triangle(cuboid, margin, triangle, normal, surface, &mut points);
            let Some(first) = points.first() else { return };
            match ways.iter_mut().find(|way| way[0].same_face(first)) {
                Some(way) => way.extend(points),
                None => ways.push(points),
            }
        });

        // For each face, the points spanning the most of it.
        let mut contacts = SpaceContacts::new();
        for way in &ways {
            contacts.extend(spanning(way));
        }
        keep_deepest(&mut contacts);
        contacts

    }

}

/// The visibility mask of a gameplay type in a space, which the static models in it
/// have, see [`bin::StaticModelInstance::visibility_mask`]: as the client's
/// `SpaceVisibilityFlags.py` reads it, its bit as the space's
/// `space.settings/spaceVisibilityFlags` maps it, else its id.
pub fn visibility_mask(fs: &ResFilesystem, space_dir: &str, gameplay: &str) -> io::Result<u32> {

    let path = format!("{space_dir}/space.settings");
    let settings = pxml::from_reader(io::BufReader::new(fs.read(&path)?))
        .map_err(|e| invalid(format!("{path}: {e}")))?;

    let bit = match settings.get_child_element("spaceVisibilityFlags") {
        Some(flags) => flags.iter_children("type")
            .filter_map(|flag| flag.as_element())
            .find(|flag| flag.get_child_string("tag") == Some(gameplay))
            .and_then(|flag| flag.get_child_integer("bitIndex"))
            .ok_or_else(|| invalid(format!("{path}: no visibility bit for gameplay {gameplay}")))? as u32,
        None => GAMEPLAY_NAMES.iter().position(|name| *name == gameplay)
            .ok_or_else(|| invalid(format!("unknown gameplay {gameplay}")))? as u32,
    };

    if bit >= SERVER_VISIBILITY_BITS {
        return Err(invalid(format!("{path}: visibility bit {bit} of gameplay {gameplay} isn't the server's")));
    }
    Ok(1 << bit)

}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}


#[cfg(test)]
mod tests {

    use glam::Quat;

    use super::statics::Statics;
    use super::*;

    /// A space of these static triangles, solid, no terrain.
    fn space_of(triangles: &[[Vec3; 3]]) -> Space {
        let triangles = triangles.iter()
            .map(|&vertices| StaticTriangle::new(vertices, 0, 0, StaticBodyKind::Solid))
            .collect();
        Space {
            statics: Statics::from_triangles(triangles),
            ..Space::default()
        }
    }

    /// A floor at 0, from -10 to 10, as two triangles wound down.
    fn floor() -> Space {
        let a = Vec3::new(-10.0, 0.0, -10.0);
        let b = Vec3::new(10.0, 0.0, -10.0);
        let c = Vec3::new(10.0, 0.0, 10.0);
        let d = Vec3::new(-10.0, 0.0, 10.0);
        space_of(&[[a, b, c], [a, c, d]])
    }

    fn all(_: &StaticTriangle) -> bool {
        true
    }

    #[test]
    fn rays_hit_the_first_surface() {
        let space = floor();
        // Down onto it, its normal up against the ray, whatever its winding.
        let hit = space.ray(Vec3::new(1.0, 2.0, 3.0), Vec3::NEG_Y, 5.0, &all).unwrap();
        assert!((hit.distance - 2.0).abs() < 1e-5 && hit.normal.distance(Vec3::Y) < 1e-5, "{hit:?}");
        // Too short, or what it keeps not that.
        assert!(space.ray(Vec3::new(1.0, 2.0, 3.0), Vec3::NEG_Y, 1.5, &all).is_none());
        assert!(space.ray(Vec3::new(1.0, 2.0, 3.0), Vec3::NEG_Y, 5.0, &|_| false).is_none());
    }

    #[test]
    fn spheres_touch_once_a_way() {
        let space = floor();
        // Sunk 0.1 m over the floor's diagonal, both its triangles touch it: one contact.
        let contacts = space.sphere(Vec3::new(0.0, 0.4, 0.0), 0.5, 0.0, &all);
        assert_eq!(contacts.len(), 1, "{contacts:?}");
        let contact = contacts[0];
        assert!((contact.depth - 0.1).abs() < 1e-5 && contact.normal.distance(Vec3::Y) < 1e-5, "{contact:?}");
        // Within the margin above it, it touches at a negative depth; beyond, not.
        assert!((space.sphere(Vec3::new(0.0, 0.52, 0.0), 0.5, 0.05, &all)[0].depth + 0.02).abs() < 1e-5);
        assert!(space.sphere(Vec3::new(0.0, 0.6, 0.0), 0.5, 0.05, &all).is_empty());
        // Against a wall's edge, it is pushed away from the edge.
        let wall = space_of(&[[Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 1.0, 0.0)]]);
        let contacts = wall.sphere(Vec3::new(0.3, 1.3, 0.0), 0.5, 0.0, &all);
        assert!(contacts.len() == 1 && contacts[0].normal.x > 0.5 && contacts[0].normal.y > 0.5, "{contacts:?}");
    }

    #[test]
    fn the_terrain_pushes_up_only() {
        let space = Space {
            terrain: Terrain::flat(2.0),
            ..Space::default()
        };
        // A sphere and a box sunk past their middles come out up, as deep as they are.
        let contacts = space.sphere(Vec3::new(50.0, 1.7, 50.0), 0.5, 0.0, &all);
        assert!(contacts.len() == 1 && contacts[0].normal.distance(Vec3::Y) < 1e-5, "{contacts:?}");
        assert!((contacts[0].depth - 0.8).abs() < 1e-4 && (contacts[0].point.y - 2.0).abs() < 1e-4, "{contacts:?}");
        let cuboid = SpaceCuboid {
            center: Vec3::new(50.0, 1.8, 50.0),
            rotation: Quat::from_rotation_y(0.4),
            half: Vec3::new(1.0, 0.5, 2.0),
        };
        let contacts = space.cuboid(&cuboid, 0.0, &all);
        assert!(!contacts.is_empty(), "{contacts:?}");
        for contact in &contacts {
            assert!(contact.normal.distance(Vec3::Y) < 1e-4 && (contact.depth - 0.7).abs() < 1e-3, "{contact:?}");
        }
        // A ray from under it goes through.
        assert!(space.ray(Vec3::new(50.0, 1.0, 50.0), Vec3::Y, 5.0, &all).is_none());
        let hit = space.ray(Vec3::new(50.0, 3.0, 50.0), Vec3::NEG_Y, 5.0, &all).unwrap();
        assert!((hit.distance - 1.0).abs() < 1e-4 && matches!(hit.surface, SpaceSurface::Terrain), "{hit:?}");
    }

    #[test]
    fn boxes_rest_on_faces_and_meet_walls() {
        let space = floor();
        // Sunk 0.1 m into it, level: out up, at its bottom's corners, 0.1 m deep.
        let cuboid = SpaceCuboid {
            center: Vec3::new(0.3, 0.4, 0.2),
            rotation: Quat::IDENTITY,
            half: Vec3::new(1.0, 0.5, 2.0),
        };
        let contacts = space.cuboid(&cuboid, 0.0, &all);
        assert_eq!(contacts.len(), 4, "{contacts:?}");
        for contact in &contacts {
            assert!(contact.normal.distance(Vec3::Y) < 1e-4 && (contact.depth - 0.1).abs() < 1e-4, "{contact:?}");
        }
        // Tilted onto a corner, it touches at the corner, deepest.
        let cuboid = SpaceCuboid {
            center: Vec3::new(0.0, 1.0, 0.0),
            rotation: Quat::from_rotation_z(0.3) * Quat::from_rotation_x(0.2),
            half: Vec3::new(1.0, 0.5, 2.0),
        };
        let contacts = space.cuboid(&cuboid, 0.0, &all);
        let deepest = contacts.iter().map(|contact| contact.depth).fold(0.0, f32::max);
        assert!(deepest > 0.0 && contacts.iter().all(|contact| contact.normal.y > 0.99), "{contacts:?}");
        // Its front 0.2 m into a wall, out back from it, the wall's 4 corners within it.
        let wall = space_of(&[
            [Vec3::new(-5.0, 0.0, 2.0), Vec3::new(5.0, 0.0, 2.0), Vec3::new(5.0, 5.0, 2.0)],
            [Vec3::new(-5.0, 0.0, 2.0), Vec3::new(5.0, 5.0, 2.0), Vec3::new(-5.0, 5.0, 2.0)],
        ]);
        let cuboid = SpaceCuboid {
            center: Vec3::new(0.0, 1.0, 0.2),
            rotation: Quat::IDENTITY,
            half: Vec3::new(1.0, 0.5, 2.0),
        };
        let contacts = wall.cuboid(&cuboid, 0.0, &all);
        assert_eq!(contacts.len(), 4, "{contacts:?}");
        for contact in &contacts {
            assert!(contact.normal.distance(Vec3::NEG_Z) < 1e-4 && (contact.depth - 0.2).abs() < 1e-4, "{contact:?}");
        }
    }

}
