//! A space's static models, what its `space.bin` places: each placed model of
//! [`Bsmi`] is one of [`Bsmo`]'s, whose [`Collision`], when it has one, is a `.havok`
//! file. Models without one are decor nothing collides with, fallen branches or bricks.
//! Some maps also place CGF prefabs whole, see [`Gobj`] and [`Prefab`], Mountain Pass's
//! bridge say: their static obstacles' collisions are `.havok` files the same way. See
//! the [`super`] module for how this fits with the other sources.
//!
//! # What the statics hold
//!
//! A [`Statics`] is the map as it was built, the same for the whole battle:
//!
//! - **Triangles**: every triangle of every body of every placed model visible in the
//!   battle, moved into the world by its placement's transform. Each [`StaticTriangle`]
//!   keeps its bounds and normal, computed once, and where it came from: its placed
//!   model (`instance`, its index in [`Bsmi`], or its placed prefab's
//!   [`PrefabInstance::instance`]), its body's material kind and its
//!   [`StaticBodyKind`]. Malinovka has about 460,000.
//! - **Grids**: one per [`StaticBodyKind`], so a test asks only for the kind it cares
//!   about. Each maps a square cell of the ground plane, `GRID_CELL` (8 m) wide, to the
//!   triangles whose bounds overlap it. A triangle across several cells is in each of
//!   them.
//! - **Destructibles**: a [`DestructibleModel`] for each placed model that is
//!   destructible, keyed by its `Bsmi` index, the same as a triangle's `instance`.
//!   From a triangle a vehicle touches, it gives the client's number for what the
//!   triangle is a part of, its kind and its health at the scale it is placed at.
//! - **Trees**: a [`DestructibleSpeedTree`] for each speed tree of
//!   [`Sptr`](super::bin::Sptr) the client numbers as a destructible, but bushes, which
//!   nothing breaks (see
//!   [`DestructibleDef::bush`](super::destructibles::DestructibleDef::bush)): its
//!   placement, its number, its health at its scale and how it falls. Speed trees have
//!   no havok collision: each is given its model's trunk, the `.srt`'s tetrahedra
//!   stacked up its curve, or an upright prism of our own for a model without one, see
//!   [`StaticTriangle::trunk`], destructible, that shells pass. Its triangles'
//!   `instance` is its [`SpeedTreeId::instance`], its destructible keyed the same.
//!
//! ```text
//!   StaticTriangle { vertices, bounds, normal, instance, material_kind, kind, shells_pass,
//!                    vehicles_pass }
//!          │                                       │          │           │
//!          │ found through grids[kind]             │          │           └─ StaticBodyKind
//!          │ by the cells a box covers             ▼          │
//!          │                      destructibles[instance] ────┤
//!          │                      DestructibleModel           │ a house: which
//!          │                      { chunk_id, index, kind,    │ module, by its
//!          │                        health, modules } ────────┘ material kind
//! ```
//!
//! # How bodies are sorted
//!
//! A `.havok` model has several bodies; [`StaticBodyKind::of`] gives each a kind, by
//! its name and whether [`DestructibleDefs`] lists its model:
//!
//! | Body                                              | Kind           | For a vehicle            |
//! |---------------------------------------------------|----------------|--------------------------|
//! | `s_ramp…`, of a model part that isn't destructible | `Ramp`         | ground it drives up      |
//! | any other body of a car, fence, post or barrel (destructible whole) | `Destructible` | breaks as it drives in |
//! | a house's module, `n_wood0_1` say, and its solid bodies of the module's material kind, `s_wall_1` say | `Destructible` | a wall until it breaks |
//! | `n_…` of a model not listed                        | `Destructible` | nothing: no number to break it by |
//! | a tree's trunk, see [`StaticTriangle::trunk`]       | `Destructible` | a wall until it breaks   |
//! | `s_ramp…` of a car or another model destructible whole, what is left of it crushed | `Remains` | nothing until it breaks, then ground it drives up |
//! | `c_…` of a model destructible whole, the wreck a carriage leaves, `c_c_metal0` | `Wreck` | nothing; a shell stops on it once its piece broke |
//! | `c_…` of a house, a module's rubble, `c_c_wood0_1` of `n_wood0_1` say | `Wreck` | nothing: its material kind, 0, is no module's, so nothing breaks it |
//! | anything else                                      | `Solid`        | a wall, or ground if flat |
//!
//! A vehicle drives on through what it breaks, so a wreck, as tall as the carriage it
//! was, never stops one: only shells.
//!
//! A house's module and its walls share a material kind: the game gives each module
//! one, see [`super::destructibles::FIRST_MODULE_MATERIAL_KIND`], and its collision's
//! bodies carry it. A gun emplacement's `s_wall_1` is the solid side of its wooden
//! `n_wood0_1`, both 73, and breaks with it.
//!
//! Apart from its kind, a body's collision flags can mark it as one shells fly through
//! untouched ([`StaticTriangle::shells_pass`]). The light fences have that mark, and so
//! do the invisible helper walls and ramps on a fence; a vehicle still hits them all.
//! They can mark it as one vehicles drive through ([`StaticTriangle::vehicles_pass`]): a
//! debris pile's detailed mesh, under the smooth ramp they drive over, and walls that
//! only keep the camera out. Vehicles also drive through what lies under a ramp of its
//! model without that mark, a pile of sandbags' detailed body say: they drive over the
//! ramp, sinking into it, see `under_ramps`.
//!
//! # Models placed in parts
//!
//! A house is placed once for each of its modules: its `.havok` holds the bodies of
//! all of them, and [`Bsmi`] places it as many times, at one transform, each of a
//! [`Bsmo`] model of its own whose material names its module's body, `n_wood0_1_5`
//! say. Each placement takes only its part of the bodies: those of its module's
//! material kind, its walls with it; the first placement takes the bodies of no
//! module's, its floor (`s_ramp_0`) and its rubble (`c_c_…`). A model placed once
//! takes all its bodies.
//!
//! # Finding triangles
//!
//! [`Statics::triangles_in`] lists a kind's triangles whose bounds overlap a box,
//! walking the cells the box covers. A triangle in several of those cells is reported
//! only by the first of them, the cell where its overlap with the box starts, so each
//! comes once without a set to remember them. [`Statics::triangles_at`] is the same
//! for a vertical line, with the triangle's height there: it's how the ground under a
//! vehicle is found on bridges and decks.

use std::collections::HashMap;
use std::sync::Arc;
use std::io;

use glam::{Affine3A, Vec2, Vec3, Vec3Swizzles};
use tracing::warn;

use crate::havok::collision::Collision;
use crate::speedtree::SpeedTree;

use super::destructibles::{
    scaled_health, DestructibleDefs, DestructibleFallDef, DestructibleKind, DestructibleModuleDef,
};
use super::bin::{StaticModelInstance, PrefabInstance, SpeedTreeId, Bsmi, Bsmo, Bwst, Gobj, Wgde};
use super::contact::nearest_on_triangle;
use super::files::SpaceFiles;
use super::grid::SpaceGrid;
use super::prefab::Prefab;


/// How wide a cell of the triangles' grids is, in metres. Our choice: about a hull's
/// length.
const GRID_CELL: f32 = 8.0;

/// The trunk of a tree whose model has none, see [`StaticTriangle::trunk`]: its radius,
/// how high it rises over the point it stands on, and how deep under it it starts, in
/// metres in the tree's own frame, and its sides. Our choice: as high as a turret's
/// top, as deep as a slope under it falls away.
const TRUNK_RADIUS: f32 = 0.3;
const TRUNK_HEIGHT: f32 = 4.0;
const TRUNK_DEPTH: f32 = 1.0;
const TRUNK_SIDES: usize = 3;

/// How far above a ramp of its model, in metres, a vertex of another of its bodies may
/// be and still count as under it, see [`under_ramps`]. Our choice: a pile of sandbags'
/// detailed body pokes up to 18 cm through the smooth ramp over it, while a house's
/// foundation rises well above its floor's chamfered edge.
const UNDER_RAMP_MARGIN: f32 = 0.2;


/// The triangles of a space's static models, in the world.
#[derive(Debug)]
pub struct Statics {
    triangles: Vec<StaticTriangle>,
    /// For each [`StaticBodyKind`], the triangles whose bounds overlap each cell, by
    /// index, [`GRID_CELL`] wide.
    grids: [SpaceGrid; 5],
    /// The placed models that are destructible, by their index in [`Bsmi`].
    destructibles: HashMap<u32, DestructibleModel>,
    /// The speed trees that are destructible, in [`Sptr`](super::bin::Sptr)'s order.
    trees: Vec<DestructibleSpeedTree>,
}

/// A destructible placed model, as the client numbers it and as it is destroyed, see
/// [`Wgde`] and [`DestructibleDefs`].
#[derive(Debug, Clone)]
pub struct DestructibleModel {
    /// The id of the 100 m chunk it is in, see [`Wgde`].
    pub chunk_id: u16,
    /// Its index in its chunk.
    pub index: u16,
    pub kind: DestructibleKind,
    /// Its health, whole, scaled with it, see [`scaled_health`].
    pub health: f32,
    /// A structure's modules, their health scaled with it.
    pub modules: Vec<DestructibleModuleDef>,
}

impl DestructibleModel {

    /// One of a structure's modules, by its material kind.
    pub fn module(&self, material_kind: u8) -> Option<&DestructibleModuleDef> {
        self.modules.iter().find(|module| module.material_kind == material_kind)
    }

    /// The health of all of it, or of one of a structure's modules, by its material
    /// kind: none for a module it doesn't have.
    pub fn health_of(&self, module: Option<u8>) -> Option<f32> {
        match module {
            Some(material_kind) => self.module(material_kind).map(|module| module.health),
            None => Some(self.health),
        }
    }

}

/// A destructible speed tree of [`Sptr`](super::bin::Sptr), as the client numbers it,
/// see [`Wgde`], and as it falls, see [`DestructibleDefs`].
#[derive(Debug, Clone)]
pub struct DestructibleSpeedTree {
    /// The id of the 100 m chunk it is in, see [`Wgde`].
    pub chunk_id: u16,
    /// Its index in its chunk.
    pub index: u16,
    /// Its speed tree, its plant's, see [`super::foliage::FoliagePlant::tree`].
    pub tree: SpeedTreeId,
    /// Its placement in the world: its scaled axes, then the point it stands on, the
    /// bottom of its trunk.
    pub transform: Affine3A,
    /// How much larger than its kind it is placed, along its height, which the client
    /// scales its effects and its fall by.
    pub scale: f32,
    /// Its health, scaled with it, see [`scaled_health`].
    pub health: f32,
    /// How it falls, at a scale of 1, as its kind's entry says.
    pub fall: Option<DestructibleFallDef>,
}

/// A static model's collision as it is placed, loaded once for all its placements: a
/// placed model's of [`Bsmi`], or a placed prefab's obstacle's, see [`Prefab`].
struct ModelCollision {
    /// Its bodies.
    collision: Arc<Collision>,
    /// Each body's kind, see [`StaticBodyKind::of`].
    kinds: Vec<StaticBodyKind>,
    /// For each body, whether each of its triangles is under the model's ramps, see
    /// [`under_ramps`].
    under_ramps: Vec<Vec<bool>>,
}

/// A triangle of a placed static model.
#[derive(Debug, Clone, Copy)]
pub struct StaticTriangle {
    pub vertices: [Vec3; 3],
    /// Its bounding box, minimum then maximum.
    pub bounds: [Vec3; 2],
    /// Its unit normal, its vertices' winding deciding its side; zero if degenerate.
    pub normal: Vec3,
    /// Which placed model it is of, its index in [`Bsmi`], which placed prefab, its
    /// [`PrefabInstance::instance`], or which tree's trunk, its
    /// [`SpeedTreeId::instance`].
    pub instance: u32,
    /// Its body's material kind, see [`crate::havok::collision::CollisionBody`].
    pub material_kind: u32,
    pub kind: StaticBodyKind,
    /// Whether shells fly through it untouched, as its body's flags say, see
    /// [`CollisionBody::shells_pass`](crate::havok::collision::CollisionBody::shells_pass).
    /// False unless set.
    pub shells_pass: bool,
    /// Whether vehicles drive through it, as its body's flags say, see
    /// [`CollisionBody::vehicles_pass`](crate::havok::collision::CollisionBody::vehicles_pass),
    /// or as it lies under a ramp of its model. False unless set.
    pub vehicles_pass: bool,
}

/// What a static model's body is to what drives into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaticBodyKind {
    /// It stops what drives into it.
    Solid = 0,
    /// It is driven up, a house's floor, `s_ramp_0`, say.
    Ramp = 1,
    /// It breaks or falls when driven into, as [`DestructibleDefs`] lists it, or as its
    /// `n_` name says.
    Destructible = 2,
    /// What a destructible leaves once destroyed, nothing until then: a car crushed, its
    /// `s_ramp_0`, ground driven over.
    Remains = 3,
    /// What a destructible leaves standing once destroyed, nothing until then, which
    /// stops shells and vehicles: a carriage's wreck, its `c_c_metal0`; a house module's
    /// rubble, `c_c_stone0_1` of `n_stone0_1` say, of no module, nothing at all.
    Wreck = 4,
}

impl StaticBodyKind {

    /// The kind of a body of a model, by the model's path and the body's name and
    /// material kind, see [`crate::havok::collision::CollisionBody`].
    pub fn of(
        destructibles: &DestructibleDefs,
        model: &str,
        body: &str,
        material_kind: u32,
    ) -> Self {
        let destructible = destructibles.is_destructible(model, body, material_kind);
        let ramp = body.starts_with("s_ramp");
        if body.starts_with("c_") {
            Self::Wreck
        } else if ramp && destructible {
            Self::Remains
        } else if ramp {
            Self::Ramp
        } else if destructible || body.starts_with("n_") {
            Self::Destructible
        } else {
            Self::Solid
        }
    }

}

impl StaticTriangle {

    pub fn new(
        vertices: [Vec3; 3],
        instance: u32,
        material_kind: u32,
        kind: StaticBodyKind,
    ) -> Self {
        let [a, b, c] = vertices;
        Self {
            vertices,
            bounds: [a.min(b).min(c), a.max(b).max(c)],
            normal: (b - a).cross(c - a).normalize_or_zero(),
            instance,
            material_kind,
            kind,
            shells_pass: false,
            vehicles_pass: false,
        }
    }

    /// The triangles of the trunk of a tree of this model, placed by `transform`: its
    /// model's own, see [`SpeedTree::trunk`], or for a model without one an upright
    /// prism of our own, see [`TRUNK_RADIUS`]. They are of `instance`, destructible, and
    /// shells pass them.
    pub fn trunk(model: &SpeedTree, transform: Affine3A, instance: u32) -> Vec<Self> {
        let own = if model.trunk.is_empty() { trunk_prism() } else { model.trunk.clone() };
        own.into_iter()
            .map(|vertices| StaticTriangle {
                shells_pass: true,
                ..StaticTriangle::new(vertices.map(|vertex| transform.transform_point3(vertex)), instance, 0, StaticBodyKind::Destructible)
            })
            .collect()
    }

    /// Its height above a point of the ground plane, if it covers it: where a vertical
    /// line there crosses it. None for a vertical triangle.
    pub fn height_at(&self, point: Vec2) -> Option<f32> {
        let [a, b, c] = self.vertices.map(Vec3Swizzles::xz);
        let area = (b - a).perp_dot(c - a);
        if area.abs() < 1e-9 {
            return None;
        }
        // Barycentric weights of `b` and `c`, all three within 0 and 1 inside.
        let u = (point - a).perp_dot(c - a) / area;
        let v = (b - a).perp_dot(point - a) / area;
        if u < 0.0 || v < 0.0 || u + v > 1.0 {
            return None;
        }
        let [a, b, c] = self.vertices.map(|vertex| vertex.y);
        Some(a + (b - a) * u + (c - a) * v)
    }

    /// Its point nearest a point.
    pub fn nearest(&self, point: Vec3) -> Vec3 {
        nearest_on_triangle(point, self.vertices)
    }

}

impl Default for Statics {

    fn default() -> Self {
        Self::from_triangles(Vec::new())
    }

}

impl Statics {

    /// Load the static models of a space, those visible in a visibility mask, see [`super::visibility_mask`], their bodies' kinds from these
    /// destructibles. A model whose collision fails to load is left out, and logged.
    pub fn load(files: &mut SpaceFiles, definitions: &DestructibleDefs, visibility_mask: u32) -> io::Result<Self> {

        let space_dir = files.dir;
        let instances = files.bin.read_section::<Bsmi>()
            .map_err(|e| io::Error::new(e.kind(), format!("{space_dir}/space.bin: {e}")))?;
        let models = files.bin.read_section::<Bsmo>()
            .map_err(|e| io::Error::new(e.kind(), format!("{space_dir}/space.bin: {e}")))?;
        let numbered = files.bin.read_section::<Wgde>()
            .inspect_err(|e| warn!(space = space_dir, "Failed to read the destructibles' numbering: {e}"))
            .map(|section| section.destructibles)
            .unwrap_or_default();

        // The parts of each model placed in parts, the placements of one collision by one
        // transform, see "Models placed in parts".
        let mut parts: HashMap<(u32, [u32; 12]), Vec<usize>> = HashMap::new();
        for (index, instance) in instances.instances.iter().enumerate() {
            if instance.visibility_mask & visibility_mask == 0 {
                continue;
            }
            if let Some(havok) = models.models.get(instance.model as usize).and_then(|model| model.havok_fnv) {
                parts.entry((havok, placement_key(instance))).or_default().push(index);
            }
        }

        // Each model's collision, loaded once for all its placements, with its bodies'
        // kinds and which of their triangles are under its ramps.
        let mut collisions: HashMap<u32, Option<ModelCollision>> = HashMap::new();
        let mut triangles = Vec::new();
        for (index, instance) in instances.instances.iter().enumerate() {
            if instance.visibility_mask & visibility_mask == 0 {
                continue;
            }
            let Some(havok) = models.models.get(instance.model as usize).and_then(|model| model.havok_fnv) else { continue };
            let model_collision = collisions.entry(havok).or_insert_with(|| {
                let Some(path) = files.strings.get_string(havok) else {
                    warn!(space = space_dir, hash = havok, "Failed to find a static model's collision path");
                    return None;
                };
                ModelCollision::load(files, definitions, path)
            });
            let Some(model_collision) = &*model_collision else { continue };
            let collision = &model_collision.collision;

            // Of a model placed in parts, the bodies of its part only.
            let together = &parts[&(havok, placement_key(instance))];
            let part_kinds = together.iter()
                .map(|&part| part_material_kind(collision, &files.strings, &models, &instances.instances[part]))
                .collect::<Vec<_>>();

            for (body_index, body) in collision.bodies.iter().enumerate() {
                let owner = together.iter()
                    .zip(&part_kinds)
                    .find(|(_, part_kind)| **part_kind == Some(body.material_kind))
                    .map_or(together[0], |(&part, _)| part);
                if owner == index {
                    model_collision.push_body(body_index, instance.transform, index as u32, &mut triangles);
                }
            }
        }

        // The prefabs placed whole, their static obstacles' bodies all.
        let prefabs = match files.bin.read_section::<Gobj>() {
            Ok(section) => section.prefabs,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                warn!(space = space_dir, "Failed to read the placed prefabs: {e}");
                Vec::new()
            }
        };
        let mut prefab_collisions: HashMap<String, Option<ModelCollision>> = HashMap::new();
        for (index, prefab_instance) in prefabs.iter().enumerate() {

            if prefab_instance.visibility_mask & visibility_mask == 0 {
                continue;
            }
            let Some(path) = files.strings.get_string(prefab_instance.prefab_fnv) else {
                warn!(space = space_dir, hash = prefab_instance.prefab_fnv, "Failed to find a placed prefab's path");
                continue;
            };
            let prefab = match Prefab::load(files.fs, path) {
                Ok(prefab) => prefab,
                Err(e) => {
                    warn!(space = space_dir, path, "Failed to load a placed prefab: {e}");
                    continue;
                }
            };

            for obstacle in prefab.obstacles() {
                let model_collision = prefab_collisions.entry(obstacle.collision_path().to_string())
                    .or_insert_with(|| ModelCollision::load(files, definitions, obstacle.collision_path()));
                let Some(model_collision) = model_collision else { continue };
                let transform = prefab_instance.transform * obstacle.transform();
                for body_index in 0..model_collision.collision.bodies.len() {
                    model_collision.push_body(body_index, transform, PrefabInstance::instance(index), &mut triangles);
                }
            }

        }

        // Those that the client numbers and the game lists as destructible, models and
        // trees.
        let mut destructibles = HashMap::new();
        let mut trees = Vec::new();

        for numbered in numbered {

            for &id in &numbered.trees {

                let Some(tree) = files.trees.get(id.0 as usize) else { continue };

                if tree.visibility_mask & visibility_mask == 0 {
                    continue;
                }

                let srt_fnv = tree.srt_fnv;
                let transform = tree.transform;
                let Some(destructible) = files.strings.get_string(srt_fnv)
                    .and_then(|path| definitions.get(path)) else { continue };

                // A bush, vehicles drive through, and nothing breaks it.
                if destructible.bush {
                    continue;
                }

                let scale = transform.matrix3.y_axis.length();
                let health = scaled_health(scale, destructible.health);

                // Its trunk, of its own instance.
                let instance = id.instance();
                let model = files.speed_tree(srt_fnv).unwrap_or_default();
                triangles.extend(StaticTriangle::trunk(&model, transform, instance));
                destructibles.insert(instance, DestructibleModel {
                    chunk_id: numbered.chunk_id,
                    index: numbered.index,
                    kind: destructible.kind,
                    health,
                    modules: Vec::new(),
                });

                trees.push(DestructibleSpeedTree {
                    chunk_id: numbered.chunk_id,
                    index: numbered.index,
                    tree: id,
                    transform,
                    scale,
                    health,
                    fall: destructible.fall,
                });

            }

            for &index in &numbered.instances {
                
                let Some(instance) = instances.instances.get(index as usize) else { continue };
                    
                if instance.visibility_mask & visibility_mask == 0 {
                    continue;
                }
                
                let Some(havok) = models.models.get(instance.model as usize)
                    .and_then(|model| model.havok_fnv) else { continue };
                
                let Some(destructible) = files.strings.get_string(havok)
                    .and_then(|path| definitions.get(path)) else { continue };
                
                let scale = instance.transform.matrix3.x_axis.length();
                let modules = destructible.modules.values()
                    .map(|module| DestructibleModuleDef {
                        health: scaled_health(scale, module.health),
                        ..module.clone()
                    })
                    .collect();

                destructibles.insert(index, DestructibleModel {
                    chunk_id: numbered.chunk_id,
                    index: numbered.index,
                    kind: destructible.kind,
                    health: scaled_health(scale, destructible.health),
                    modules,
                });

            }

        }

        let mut statics = Self::from_triangles(triangles);
        statics.destructibles = destructibles;
        statics.trees = trees;
        Ok(statics)

    }

    /// Make a placed model destructible, by its index in [`Bsmi`]: for statics built of
    /// triangles, see [`Self::from_triangles`].
    pub fn add_destructible(&mut self, instance: u32, destructible: DestructibleModel) {
        self.destructibles.insert(instance, destructible);
    }

    /// A placed model's destructible, by its index in [`Bsmi`], if it is one.
    pub fn destructible(&self, instance: u32) -> Option<&DestructibleModel> {
        self.destructibles.get(&instance)
    }

    /// Every destructible speed tree.
    pub fn trees(&self) -> &[DestructibleSpeedTree] {
        &self.trees
    }

    /// Every destructible placed model, by its index in [`Bsmi`].
    pub fn destructibles(&self) -> impl Iterator<Item = (u32, &DestructibleModel)> {
        self.destructibles.iter().map(|(&instance, destructible)| (instance, destructible))
    }

    /// The statics of these triangles, already in the world.
    pub fn from_triangles(triangles: Vec<StaticTriangle>) -> Self {
        let mut grids = [(); 5].map(|_| SpaceGrid::new(GRID_CELL));
        for (index, triangle) in triangles.iter().enumerate() {
            let [min, max] = triangle.bounds.map(Vec3Swizzles::xz);
            grids[triangle.kind as usize].insert(index as u32, min, max);
        }
        Self {
            triangles,
            grids,
            destructibles: HashMap::new(),
            trees: Vec::new(),
        }
    }

    /// How many triangles it has.
    pub fn len(&self) -> usize {
        self.triangles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The triangles of a body kind whose bounds overlap a box, minimum then maximum,
    /// each once: each cell reports those whose overlap with the box starts in it.
    pub fn triangles_in(&self, kind: StaticBodyKind, min: Vec3, max: Vec3) -> impl Iterator<Item = &StaticTriangle> {
        let grid = &self.grids[kind as usize];
        let first = grid.cell_of(min.xz());
        grid.cells_in(min.xz(), max.xz())
            .flat_map(move |cell| grid.items(cell).iter().map(move |&index| (cell, index)))
            .map(|(cell, index)| (cell, &self.triangles[index as usize]))
            .filter(move |(cell, triangle)| {
                let [low, high] = triangle.bounds;
                low.cmple(max).all() && high.cmpge(min).all() && *cell == grid.cell_of(low.xz()).max(first)
            })
            .map(|(_, triangle)| triangle)
    }

    /// The triangles of a body kind above or below a point of the ground plane, each
    /// with its height there.
    pub fn triangles_at(&self, kind: StaticBodyKind, point: Vec2) -> impl Iterator<Item = (&StaticTriangle, f32)> {
        let min = Vec3::new(point.x, f32::MIN, point.y);
        let max = Vec3::new(point.x, f32::MAX, point.y);
        self.triangles_in(kind, min, max)
            .filter_map(move |triangle| Some((triangle, triangle.height_at(point)?)))
    }

}


/// What tells the placements of a model apart from those of its other parts, see
/// "Models placed in parts": its transform, bit for bit.
fn placement_key(instance: &StaticModelInstance) -> [u32; 12] {
    instance.transform.to_cols_array().map(f32::to_bits)
}

/// For each body of a collision, whether each of its triangles is under its ramps:
/// each vertex covered by one of its [`StaticBodyKind::Ramp`] bodies and no more than
/// [`UNDER_RAMP_MARGIN`] above it. A vehicle sinking into a ramp, a house's floor or a
/// pile of sandbags, drives over the detailed body inside it, the solid one shells hit:
/// these triangles are those vehicles pass. A ramp's own triangles aren't.
impl ModelCollision {

    /// Load a model's collision, a `.havok` resource of the space's files, its bodies'
    /// kinds from these destructibles: none if it fails to, which is logged.
    fn load(files: &SpaceFiles, definitions: &DestructibleDefs, path: &str) -> Option<Self> {

        let collision = Collision::load(files.fs, path)
            .inspect_err(|e| warn!(space = files.dir, path, "Failed to load a static model's collision: {e}"))
            .ok()?;

        let kinds = collision.bodies.iter()
            .map(|body| StaticBodyKind::of(definitions, path, &body.name, body.material_kind))
            .collect::<Vec<_>>();
        let under_ramps = under_ramps(&collision, &kinds);

        Some(Self {
            collision: Arc::new(collision),
            kinds,
            under_ramps,
        })

    }

    /// Push the triangles of one of its bodies, placed by this transform, of this
    /// instance.
    fn push_body(&self, body_index: usize, transform: Affine3A, instance: u32, triangles: &mut Vec<StaticTriangle>) {

        let body = &self.collision.bodies[body_index];
        let kind = self.kinds[body_index];

        for (triangle, &under_ramp) in body.triangles.iter().zip(&self.under_ramps[body_index]) {
            let vertices = triangle.map(|vertex| transform.transform_point3(vertex));
            triangles.push(StaticTriangle {
                shells_pass: body.shells_pass(),
                vehicles_pass: body.vehicles_pass() || under_ramp,
                ..StaticTriangle::new(vertices, instance, body.material_kind, kind)
            });
        }

    }

}

fn under_ramps(collision: &Collision, kinds: &[StaticBodyKind]) -> Vec<Vec<bool>> {

    let ramps = collision.bodies.iter()
        .zip(kinds)
        .filter(|(_, kind)| **kind == StaticBodyKind::Ramp)
        .flat_map(|(body, _)| &body.triangles)
        .map(|&vertices| StaticTriangle::new(vertices, 0, 0, StaticBodyKind::Ramp))
        .collect::<Vec<_>>();

    collision.bodies.iter()
        .zip(kinds)
        .map(|(body, kind)| {
            body.triangles.iter()
                .map(|vertices| {
                    *kind != StaticBodyKind::Ramp && !ramps.is_empty() && vertices.iter().all(|vertex| {
                        ramps.iter()
                            .filter_map(|ramp| ramp.height_at(vertex.xz()))
                            .any(|height| vertex.y <= height + UNDER_RAMP_MARGIN)
                    })
                })
                .collect()
        })
        .collect()

}

/// The material kind of the part of its collision a placement is of, see "Models
/// placed in parts": its own body's, the one its model's material names, if one does.
fn part_material_kind(
    collision: &Collision,
    strings: &Bwst,
    models: &Bsmo,
    instance: &StaticModelInstance,
) -> Option<u32> {
    let model = models.models.get(instance.model as usize)?;
    let material = strings.get_string(model.material_fnv)?;
    collision.bodies.iter()
        .find(|body| body.name == material)
        .map(|body| body.material_kind)
}

/// The triangles of our trunk, in a tree's own frame, see [`TRUNK_RADIUS`]: an upright
/// prism, its sides only.
fn trunk_prism() -> Vec<[Vec3; 3]> {
    (0..TRUNK_SIDES)
        .flat_map(|side| {
            let a = trunk_corner(side, -TRUNK_DEPTH);
            let b = trunk_corner(side + 1, -TRUNK_DEPTH);
            let c = trunk_corner(side + 1, TRUNK_HEIGHT);
            let d = trunk_corner(side, TRUNK_HEIGHT);
            [[a, b, c], [a, c, d]]
        })
        .collect()
}

/// The `side`th corner of our trunk, `height` above the point it stands on, in a
/// tree's own frame.
fn trunk_corner(side: usize, height: f32) -> Vec3 {
    let angle = side as f32 * std::f32::consts::TAU / TRUNK_SIDES as f32;
    Vec3::new(TRUNK_RADIUS * angle.sin(), height, TRUNK_RADIUS * angle.cos())
}

#[cfg(test)]
mod tests {

    use glam::Quat;

    use crate::space::bin::PREFAB_INSTANCE;
    use crate::res::fs::ResFilesystem;

    use super::*;

    /// A triangle across several cells is found once, in a box over them all, and not
    /// in a box beside it or above it.
    #[test]
    fn finds_each_triangle_once() {
        let triangle = StaticTriangle::new([Vec3::new(-10.0, 0.0, -10.0), Vec3::new(10.0, 0.0, -10.0), Vec3::new(10.0, 5.0, 10.0)], 0, 0, StaticBodyKind::Solid);
        let statics = Statics::from_triangles(vec![triangle]);
        assert_eq!(statics.triangles_in(StaticBodyKind::Solid, Vec3::splat(-20.0), Vec3::splat(20.0)).count(), 1);
        assert_eq!(statics.triangles_in(StaticBodyKind::Solid, Vec3::new(5.0, 1.0, 5.0), Vec3::new(30.0, 2.0, 30.0)).count(), 1);
        assert_eq!(statics.triangles_in(StaticBodyKind::Ramp, Vec3::splat(-20.0), Vec3::splat(20.0)).count(), 0);
        assert_eq!(statics.triangles_in(StaticBodyKind::Solid, Vec3::new(11.0, 0.0, -20.0), Vec3::new(30.0, 5.0, 20.0)).count(), 0);
        assert_eq!(statics.triangles_in(StaticBodyKind::Solid, Vec3::new(-20.0, 6.0, -20.0), Vec3::new(20.0, 9.0, 20.0)).count(), 0);
        assert!((statics.triangles[0].normal.length() - 1.0).abs() < 1e-5);
        // Its height above points of the ground plane, inside it, and none outside.
        let heights: Vec<f32> = statics.triangles_at(StaticBodyKind::Solid, Vec2::new(5.0, 0.0)).map(|(_, height)| height).collect();
        assert_eq!(heights.len(), 1);
        assert!((heights[0] - 2.5).abs() < 1e-5, "{heights:?}");
        assert_eq!(statics.triangles_at(StaticBodyKind::Solid, Vec2::new(-5.0, 5.0)).count(), 0);
    }

    /// A model's trunk placed by a tree's transform, scaled, turned and moved, its
    /// triangles destructible, shells passing them; our prism for a model without one.
    #[test]
    fn places_a_models_trunk() {
        let model = SpeedTree {
            trunk: vec![[Vec3::ZERO, Vec3::X, Vec3::new(0.0, 8.0, 0.0)]],
            ..SpeedTree::default()
        };
        let transform = Affine3A::from_scale_rotation_translation(
            Vec3::splat(2.0),
            Quat::from_rotation_y(90.0f32.to_radians()),
            Vec3::new(100.0, 5.0, 50.0),
        );
        let trunk = StaticTriangle::trunk(&model, transform, 7);
        assert_eq!(trunk.len(), 1);
        let [foot, side, top] = trunk[0].vertices;
        assert!(foot.abs_diff_eq(Vec3::new(100.0, 5.0, 50.0), 1e-4));
        assert!(side.abs_diff_eq(Vec3::new(100.0, 5.0, 48.0), 1e-4));
        assert!(top.abs_diff_eq(Vec3::new(100.0, 21.0, 50.0), 1e-4));
        assert_eq!((trunk[0].instance, trunk[0].kind, trunk[0].shells_pass), (7, StaticBodyKind::Destructible, true));
        // A model without one gets our prism, its sides only.
        assert_eq!(StaticTriangle::trunk(&SpeedTree::default(), transform, 7).len(), 2 * TRUNK_SIDES);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: Malinovka's placed collision,
    /// as many triangles as the client's models and its trees' trunks give, and a hangar of Graf Zeppelin's
    /// story map where a captured drive hits it, 2.8 m ahead of the hull's centre, its
    /// lamp post destructible.
    #[test]
    fn real_statics() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let destructibles = DestructibleDefs::load(&fs).unwrap();
        let mut files = SpaceFiles::open(&fs, "spaces/02_malinovka").unwrap();
        assert_eq!(Statics::load(&mut files, &destructibles, u32::MAX).unwrap().len(), 461_225);

        let mut files = SpaceFiles::open(&fs, "spaces/120_graf_zeppelin_scc").unwrap();
        let statics = Statics::load(&mut files, &destructibles, u32::MAX).unwrap();
        // The hull's centre when it stops against the hangar, heading -z.
        let center = Vec3::new(148.4, 15.7, 480.2);
        let ahead = statics.triangles_in(StaticBodyKind::Solid, center - Vec3::new(4.0, 0.3, 4.0), center + Vec3::new(4.0, 3.0, 4.0))
            .flat_map(|triangle| triangle.vertices)
            .filter(|vertex| (center.y - 0.3..center.y + 3.0).contains(&vertex.y))
            .map(|vertex| (vertex - center).xz().length())
            .fold(f32::INFINITY, f32::min);
        assert!((2.6..3.0).contains(&ahead), "{ahead}");
        // The lamp post it hits next, 0.6 m from its centre then.
        let lamp_post = Vec3::new(156.2, 15.6, 479.8);
        let near = statics.triangles_in(StaticBodyKind::Destructible, lamp_post - Vec3::splat(2.0), lamp_post + Vec3::splat(2.0)).count();
        assert!(near > 0);
        // What the real server named as the captured Pershing knocked them down: the
        // lamp post it fell, then the box it broke, in the chunk it drove in.
        let post = statics.destructible(5387).unwrap();
        assert_eq!((post.chunk_id, post.index, post.kind, post.health), (0x8083, 21, DestructibleKind::FallingAtom, 10.0));
        let crate_box = statics.destructible(5396).unwrap();
        assert_eq!((crate_box.chunk_id, crate_box.index, crate_box.kind), (0x8083, 9, DestructibleKind::Fragile));
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: Mountain Pass's bridge, of
    /// the prefab its scenario places, its deck 0.9 m above the river's bank where a
    /// vehicle drives onto it.
    #[test]
    fn real_prefab_statics() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let destructibles = DestructibleDefs::load(&fs).unwrap();
        let mut files = SpaceFiles::open(&fs, "spaces/37_caucasus").unwrap();
        let statics = Statics::load(&mut files, &destructibles, u32::MAX).unwrap();

        let deck = statics.triangles_at(StaticBodyKind::Solid, Vec2::new(50.98, 74.61))
            .filter(|(triangle, _)| triangle.instance & PREFAB_INSTANCE != 0)
            .map(|(_, height)| height)
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((0.8..1.1).contains(&deck), "{deck}");

    }

}
