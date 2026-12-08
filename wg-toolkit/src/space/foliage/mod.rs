//! A space's foliage: its speed trees, trees and bushes alike, each the hull of its
//! foliage, which hides what is behind it as much as its kind's `density` says, see
//! [`super::destructibles::DestructibleDef::density`].
//!
//! A plant is a speed tree of [`Sptr`](super::bin::Sptr), numbered by the client as a
//! destructible or not: a young pine or a hawthorn the client doesn't number hides as
//! much as a maple. Its hull is its kind's, as its `.srt` file gives it, see
//! [`SpeedTree::hull`](crate::speedtree::SpeedTree::hull), placed by its transform: a
//! closed mesh around its crown, 24 triangles for a Bush_Wild_5m, 52 for a Maple_25m,
//! about half of its box. Where the file's hull is only a box, as most bushes' are, it
//! is the hull of the crown the model draws instead, see [`crown`]. A plant whose kind `destructibles.xml` doesn't
//! list is left out, its density unknown, and so is one whose kind has no hull, a dead
//! tree or ivy: it hides nothing.
//!
//! ```text
//!   SpTr  tree: transform, .srt hash ──▶ BWST: vegetation/…/Maple_25m.srt
//!                                          │                 │
//!                                          ▼                 ▼
//!                          <srt>: its foliage's hull   destructibles.xml: its density
//!                                          │                 │
//!                                          └──────┬──────────┘
//!                                                 ▼
//!                                   Plant { tree, transform, hull, density }
//! ```
//!
//! What a line of sight crosses, [`Foliage::crossings`], is looked for in a grid of
//! [`GRID_CELL`] wide cells on the ground plane, each listing the plants whose hull
//! reaches over it: the line walks the cells under it, and each plant they list is tested
//! once, in the plant's own frame: its hull's box first, then its triangles. The line is
//! in the hull from where it first crosses it to where it last does: through a crown
//! hollow on a side, it is in it all along.

mod crown;
mod hull;

pub use hull::FoliageHull;

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Affine3A, BVec3, Vec2, Vec3, Vec3Swizzles};

use super::destructibles::DestructibleDefs;
use super::files::SpaceFiles;
use super::bin::SpeedTreeId;
use super::grid::SpaceGrid;


/// How wide a cell of the plants' grid is, in metres, see the module's documentation.
/// Our choice: about a big tree's crown.
const GRID_CELL: f32 = 25.0;


/// See the module's documentation.
#[derive(Debug)]
pub struct Foliage {
    /// Its plants, in [`Sptr`](super::bin::Sptr)'s order.
    plants: Vec<FoliagePlant>,
    /// The indexes in [`Self::plants`] of those reaching over each cell, [`GRID_CELL`]
    /// wide.
    grid: SpaceGrid,
}

/// A speed tree as foliage, see the module's documentation.
#[derive(Debug, Clone)]
pub struct FoliagePlant {
    /// Its speed tree, which the client numbers a destructible tree by, see
    /// [`super::bin::Wgde`].
    pub tree: SpeedTreeId,
    /// Its placement in the world: its scaled axes, then the point it stands on.
    pub transform: Affine3A,
    /// Its kind's foliage's hull, in its own frame, shared by the plants of its kind.
    pub hull: Arc<FoliageHull>,
    /// How much of what is behind it it hides, of 1, see the module's documentation.
    pub density: f32,
}

/// Where a line crosses a plant, see [`FoliagePlant::crossing`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageCrossing {
    /// The plant's [`FoliagePlant::tree`].
    pub tree: SpeedTreeId,
    /// Its [`FoliagePlant::density`].
    pub density: f32,
    /// How the plant is placed: its own, or as it lies once felled.
    pub transform: Affine3A,
    /// Its hull's box, in its own frame: its [`FoliageHull::bounds`].
    pub bounds: [Vec3; 2],
    /// How far along the line it enters the plant's hull, in metres from its start: 0
    /// for a line starting in it.
    pub enter: f32,
    /// How far along the line it leaves the plant's hull, in metres from its start: its
    /// length for a line ending in it.
    pub leave: f32,
}

impl Default for Foliage {

    fn default() -> Self {
        Self::new(Vec::new())
    }

}

impl Foliage {

    /// Load the foliage of a space, the plants visible in a visibility mask, see
    /// [`super::visibility_mask`], their kinds' densities from these destructibles. A
    /// space without speed trees has none; a kind whose `.srt` fails to read is left
    /// out, and logged.
    pub fn load(files: &mut SpaceFiles, destructibles: &DestructibleDefs, visibility_mask: u32) -> Self {

        // Each kind's hull and density, made once for all its plants.
        let mut kinds: HashMap<u32, Option<(Arc<FoliageHull>, f32)>> = HashMap::new();
        let mut plants = Vec::new();
        for index in 0..files.trees.len() {

            let tree = &files.trees[index];
            if tree.visibility_mask & visibility_mask == 0 {
                continue;
            }

            let srt_fnv = tree.srt_fnv;
            let transform = tree.transform;
            let kind = kinds.entry(srt_fnv).or_insert_with(|| {
                let path = files.strings.get_string(srt_fnv)?;
                let density = destructibles.get(path)?.density;
                let hull = FoliageHull::of(&*files.speed_tree(srt_fnv)?)?;
                Some((Arc::new(hull), density))
            });

            let Some((hull, density)) = kind else { continue };
            plants.push(FoliagePlant {
                tree: SpeedTreeId(index as u32),
                transform,
                hull: hull.clone(),
                density: *density,
            });

        }

        Self::new(plants)

    }

    /// Foliage of these plants, sorted by their [`FoliagePlant::tree`], each listed in
    /// the grid cells its hull reaches over.
    pub fn new(mut plants: Vec<FoliagePlant>) -> Self {

        plants.sort_by_key(|plant| plant.tree);

        let mut grid = SpaceGrid::new(GRID_CELL);
        for (index, plant) in plants.iter().enumerate() {
            let [low, high] = plant.reach();
            grid.insert(index as u32, low, high);
        }

        Self { plants, grid }

    }

    /// Its plants, sorted by their [`FoliagePlant::tree`].
    pub fn plants(&self) -> &[FoliagePlant] {
        &self.plants
    }

    /// Its plant of this speed tree, if its kind is known.
    pub fn plant(&self, tree: SpeedTreeId) -> Option<&FoliagePlant> {
        let index = self.plants.binary_search_by_key(&tree, |plant| plant.tree).ok()?;
        Some(&self.plants[index])
    }

    /// Where the line from `from` to `to` crosses its plants, each once, in no order,
    /// see the module's documentation.
    pub fn crossings(&self, from: Vec3, to: Vec3) -> Vec<FoliageCrossing> {

        let mut listed = self.grid.cells_along(from.xz(), to.xz())
            .into_iter()
            .flat_map(|cell| self.grid.items(cell))
            .copied()
            .collect::<Vec<_>>();
        listed.sort_unstable();
        listed.dedup();

        listed.into_iter()
            .filter_map(|index| self.plants[index as usize].crossing(from, to))
            .collect()

    }

}

impl FoliagePlant {

    /// Where the line from `from` to `to` crosses its hull, if it does.
    pub fn crossing(&self, from: Vec3, to: Vec3) -> Option<FoliageCrossing> {
        self.crossing_at(&self.transform, from, to)
    }

    /// Where the line from `from` to `to` crosses its hull placed by `transform`, not its
    /// own: as it lies once felled, say.
    pub fn crossing_at(&self, transform: &Affine3A, from: Vec3, to: Vec3) -> Option<FoliageCrossing> {

        // In its own frame, where its hull is: an affine map keeps how far along the
        // line a point is, of its length.
        let local = transform.inverse();
        let start = local.transform_point3(from);
        let offset = local.transform_point3(to) - start;

        let (enter, leave) = self.hull.span(start, offset)?;
        let enter = enter.max(0.0);
        let leave = leave.min(1.0);
        if enter > leave {
            return None;
        }

        let length = (to - from).length();
        Some(FoliageCrossing {
            tree: self.tree,
            density: self.density,
            transform: *transform,
            bounds: self.hull.bounds,
            enter: enter * length,
            leave: leave * length,
        })

    }

    /// How far its hull reaches on the ground plane, its least then greatest
    /// coordinates, X and Z.
    fn reach(&self) -> [Vec2; 2] {
        let [min, max] = self.hull.bounds;
        let mut low = Vec2::splat(f32::INFINITY);
        let mut high = Vec2::splat(f32::NEG_INFINITY);
        for corner in 0..8 {
            let at = Vec3::select(BVec3::new(corner & 1 != 0, corner & 2 != 0, corner & 4 != 0), max, min);
            let at = self.transform.transform_point3(at).xz();
            low = low.min(at);
            high = high.max(at);
        }
        [low, high]
    }

}

impl FoliageCrossing {

    /// How far its plant's hull's box, as placed, is from `point` on the ground plane, in
    /// metres: 0 over it.
    pub fn ground_distance(&self, point: Vec3) -> f32 {
        let [min, max] = self.bounds;
        let local = self.transform.inverse().transform_point3(point);
        let nearest = self.transform.transform_point3(local.clamp(min, max));
        (nearest - point).xz().length()
    }

}

#[cfg(test)]
mod tests {

    use super::*;

    /// A bush 6 m wide and 4 m high standing at `at`, a box, of SpTr index `tree`.
    fn bush(tree: u32, at: Vec3) -> FoliagePlant {
        let hull = FoliageHull::cuboid(Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 4.0, 3.0));
        FoliagePlant {
            tree: SpeedTreeId(tree),
            transform: Affine3A::from_translation(at),
            hull: Arc::new(hull),
            density: 0.5,
        }
    }

    #[test]
    fn crosses_each_plant_on_the_line_once() {

        // One on a cell's corner, listed in four cells, one by the line, one off it.
        let foliage = Foliage::new(vec![
            bush(7, Vec3::new(25.0, 0.0, 25.0)),
            bush(3, Vec3::new(60.0, 0.0, 22.0)),
            bush(5, Vec3::new(40.0, 0.0, 40.0)),
        ]);
        assert_eq!(foliage.plant(SpeedTreeId(3)).map(|plant| plant.tree), Some(SpeedTreeId(3)));

        let mut crossings = foliage.crossings(Vec3::new(0.0, 2.0, 25.0), Vec3::new(100.0, 2.0, 25.0));
        crossings.sort_by_key(|crossing| crossing.tree);
        assert_eq!(crossings.len(), 2, "{crossings:?}");
        assert_eq!(crossings[0].tree, SpeedTreeId(3));
        assert!((crossings[0].enter - 57.0).abs() < 1e-3 && (crossings[0].leave - 63.0).abs() < 1e-3);
        assert_eq!(crossings[1].tree, SpeedTreeId(7));
        assert!((crossings[1].enter - 22.0).abs() < 1e-3 && (crossings[1].leave - 28.0).abs() < 1e-3);

        // Over its top, it doesn't hide; ending in it, it does to the end.
        assert!(foliage.crossings(Vec3::new(0.0, 5.0, 25.0), Vec3::new(100.0, 5.0, 25.0)).iter().all(|crossing| crossing.tree != SpeedTreeId(7)));
        let crossings = foliage.crossings(Vec3::new(0.0, 2.0, 25.0), Vec3::new(25.0, 1.0, 25.0));
        assert_eq!(crossings.len(), 1);
        assert!((crossings[0].leave - crossings[0].enter - 3.0).abs() < 0.01);

    }

    #[test]
    fn measures_from_the_nearest_of_its_box() {

        // A bush 6 m wide at 20 m: its near side 17 m away, its corner 5 m from a point
        // 4 m before it and 3 m beside it.
        let crossing = bush(1, Vec3::new(20.0, 0.0, 0.0))
            .crossing(Vec3::new(0.0, 2.0, 0.0), Vec3::new(40.0, 2.0, 0.0))
            .unwrap();
        assert!((crossing.ground_distance(Vec3::new(0.0, 1.0, 0.0)) - 17.0).abs() < 1e-4);
        assert!((crossing.ground_distance(Vec3::new(13.0, 1.0, 6.0)) - 5.0).abs() < 1e-4);
        assert_eq!(crossing.ground_distance(Vec3::new(21.0, 9.0, 1.0)), 0.0);

    }

}
