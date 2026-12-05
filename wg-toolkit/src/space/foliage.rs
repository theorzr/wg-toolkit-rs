//! A space's foliage: its speed trees, trees and bushes alike, each the hull of its
//! foliage, which hides what is behind it as much as its kind's `density` says, see
//! [`super::destructibles::Destructible::density`].
//!
//! A plant is a speed tree of [`SPTR`], numbered by the client as a destructible or
//! not: a young pine or a hawthorn the client doesn't number hides as much as a maple.
//! Its hull is its kind's, as its `.srt` file gives it, see [`SpeedTreeModel::hull`],
//! placed by its transform: a closed mesh around its crown, 24 triangles for a
//! Bush_Wild_5m, 52 for a Maple_25m, about half of its box. Where the file's hull is
//! only a box, as most bushes' are, it is the hull of the crown the model draws
//! instead, see [`FoliageCrown`]. A plant whose kind `destructibles.xml` doesn't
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
//! [`CELL`] wide squares on the ground plane, each listing the plants whose hull reaches
//! over it: the line walks the squares under it, and each plant they list is tested
//! once, in the plant's own frame: its hull's box first, then its triangles. The line is
//! in the hull from where it first crosses it to where it last does: through a crown
//! hollow on a side, it is in it all along.

use std::collections::HashMap;
use std::sync::Arc;
use std::io;

use glam::{Affine3A, BVec3, IVec2, Vec2, Vec3, Vec3Swizzles};
use tracing::warn;

use crate::res::fs::ResFilesystem;

use super::destructibles::Destructibles;
use super::speedtree::SpeedTreeModel;
use super::crown::FoliageCrown;
use super::bin::{SpaceBin, BWST, SPTR};
use super::line_triangle;

/// How wide a square of the plants' grid is, in metres, see the module's documentation.
/// Our choice: about a big tree's crown.
const CELL: f32 = 25.0;
/// The sides of a box, see [`FoliageHull::cuboid`]: each its 4 corners in turn, each
/// corner by its index's bits, x, y then z, set at the box's maximum.
const CUBOID_SIDES: [[usize; 4]; 6] = [
    [0, 2, 6, 4],
    [1, 3, 7, 5],
    [0, 1, 5, 4],
    [2, 3, 7, 6],
    [0, 1, 3, 2],
    [4, 5, 7, 6],
];
/// How many corners a hull has at most to be a box, turned or not, see
/// [`FoliageHull::of`].
const BOX_CORNERS: usize = 8;
/// How close two corners of a hull are to be one, in metres, see [`FoliageHull::of`].
/// Our choice.
const CORNER_TOLERANCE: f32 = 0.02;


/// See the module's documentation.
#[derive(Debug, Default)]
pub struct Foliage {
    /// Its plants, in [`SPTR`]'s order.
    plants: Vec<Plant>,
    /// For each square of the grid, by its corner of least coordinates in [`CELL`]s,
    /// the indexes in [`Self::plants`] of those reaching over it.
    cells: HashMap<IVec2, Vec<u32>>,
}

/// A speed tree as foliage, see the module's documentation.
#[derive(Debug, Clone)]
pub struct Plant {
    /// Its index in [`SPTR`], which the client numbers a destructible tree by, see
    /// [`super::bin::WGDE`].
    pub tree: u32,
    /// Its placement in the world: its scaled axes, then the point it stands on.
    pub transform: Affine3A,
    /// Its kind's foliage's hull, in its own frame, shared by the plants of its kind.
    pub hull: Arc<FoliageHull>,
    /// How much of what is behind it it hides, of 1, see the module's documentation.
    pub density: f32,
}

/// The hull of a kind of plant's foliage, see the module's documentation.
#[derive(Debug, Clone)]
pub struct FoliageHull {
    /// Its triangles, in the plant's own frame, Y up.
    pub triangles: Vec<[Vec3; 3]>,
    /// The box around them, minimum then maximum.
    pub bounds: [Vec3; 2],
}

/// Where a line crosses a plant, see [`Plant::crossing`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoliageCrossing {
    /// The plant's [`Plant::tree`].
    pub tree: u32,
    /// Its [`Plant::density`].
    pub density: f32,
    /// How far along the line it enters the plant's box, and leaves it, in metres from
    /// its start: 0 for a line starting in it, its length for one ending in it.
    pub enter: f32,
    pub leave: f32,
}

impl Foliage {

    /// Load the foliage of a space, `spaces/02_malinovka` say, the plants visible in a
    /// visibility mask, see [`super::visibility_mask`], their kinds' densities from these
    /// destructibles. A space without speed trees has none; a kind whose `.srt` fails to
    /// read is left out, and logged.
    pub fn load(fs: &ResFilesystem, space_dir: &str, destructibles: &Destructibles, visibility_mask: u32) -> io::Result<Self> {

        let mut bin = SpaceBin::load(fs, space_dir)?;
        let strings = bin.read_section::<BWST>()?;
        let Ok(trees) = bin.read_section::<SPTR>()
            .inspect_err(|e| warn!(space = space_dir, "Failed to read the speed trees: {e}"))
        else {
            return Ok(Self::default());
        };

        // Each kind's hull and density, read once for all its plants.
        let mut kinds: HashMap<u32, Option<(Arc<FoliageHull>, f32)>> = HashMap::new();
        let mut plants = Vec::new();
        for (index, tree) in trees.trees.iter().enumerate() {

            if tree.visibility_mask & visibility_mask == 0 {
                continue;
            }

            let kind = kinds.entry(tree.resource).or_insert_with(|| {
                let path = strings.get_string(tree.resource)?;
                let density = destructibles.get(path)?.density;
                let model = SpeedTreeModel::load(fs, path)
                    .inspect_err(|e| warn!(space = space_dir, path, "Failed to read a speed tree: {e}"))
                    .ok()?;
                let hull = FoliageHull::of(model)?;
                Some((Arc::new(hull), density))
            });

            let Some((hull, density)) = kind else { continue };
            plants.push(Plant {
                tree: index as u32,
                transform: tree.transform,
                hull: hull.clone(),
                density: *density,
            });

        }

        Ok(Self::new(plants))

    }

    /// Foliage of these plants, sorted by their [`Plant::tree`], each listed in the grid
    /// squares its hull reaches over.
    pub fn new(mut plants: Vec<Plant>) -> Self {

        plants.sort_by_key(|plant| plant.tree);

        let mut cells: HashMap<IVec2, Vec<u32>> = HashMap::new();
        for (index, plant) in plants.iter().enumerate() {
            let [low, high] = plant.reach().map(cell_of);
            for x in low.x..=high.x {
                for y in low.y..=high.y {
                    cells.entry(IVec2::new(x, y)).or_default().push(index as u32);
                }
            }
        }

        Self {
            plants,
            cells,
        }

    }

    /// Its plants, sorted by their [`Plant::tree`].
    pub fn plants(&self) -> &[Plant] {
        &self.plants
    }

    /// Its plant of this index in [`SPTR`], if its kind is known.
    pub fn plant(&self, tree: u32) -> Option<&Plant> {
        let index = self.plants.binary_search_by_key(&tree, |plant| plant.tree).ok()?;
        Some(&self.plants[index])
    }

    /// Where the line from `from` to `to` crosses its plants, each once, in no order,
    /// see the module's documentation.
    pub fn crossings(&self, from: Vec3, to: Vec3) -> Vec<FoliageCrossing> {

        let mut listed = cells_along(from.xz(), to.xz())
            .iter()
            .filter_map(|cell| self.cells.get(cell))
            .flatten()
            .copied()
            .collect::<Vec<_>>();
        listed.sort_unstable();
        listed.dedup();

        listed.into_iter()
            .filter_map(|index| self.plants[index as usize].crossing(from, to))
            .collect()

    }

}

impl Plant {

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

impl FoliageHull {

    /// The hull of a kind of plant, of its model: the model's own, unless that is only
    /// a box, then that of the crown the model draws, see [`FoliageCrown`]. None for a
    /// model without a hull, a dead tree say.
    pub fn of(model: SpeedTreeModel) -> Option<Self> {

        let own = Self::new(model.hull)?;
        if !own.is_box() {
            return Some(own);
        }

        let crown = FoliageCrown::new(&model.drawn)
            .map(|crown| crown.hull())
            .unwrap_or_default();
        Some(Self::new(crown).unwrap_or(own))

    }

    /// The hull of these triangles, none without any.
    pub fn new(triangles: Vec<[Vec3; 3]>) -> Option<Self> {

        let mut corners = triangles.iter().flatten();
        let first = *corners.next()?;
        let bounds = corners.fold([first, first], |[min, max], &corner| [min.min(corner), max.max(corner)]);

        Some(Self {
            triangles,
            bounds,
        })

    }

    /// Whether it is a box at most, turned or not: of [`BOX_CORNERS`] corners or fewer,
    /// those [`CORNER_TOLERANCE`] apart as one.
    fn is_box(&self) -> bool {

        let mut corners: Vec<Vec3> = Vec::new();
        for &corner in self.triangles.iter().flatten() {
            if corners.iter().all(|other| other.distance(corner) > CORNER_TOLERANCE) {
                corners.push(corner);
            }
        }

        corners.len() <= BOX_CORNERS

    }

    /// The hull of a box, minimum then maximum: the 12 triangles of its 6 sides.
    pub fn cuboid(min: Vec3, max: Vec3) -> Self {

        let corners: [Vec3; 8] = std::array::from_fn(|index| {
            Vec3::select(BVec3::new(index & 1 != 0, index & 2 != 0, index & 4 != 0), max, min)
        });
        let triangles = CUBOID_SIDES.iter()
            .flat_map(|&[a, b, c, d]| [
                [corners[a], corners[b], corners[c]],
                [corners[a], corners[c], corners[d]],
            ])
            .collect();

        Self {
            triangles,
            bounds: [min, max],
        }

    }

    /// Where the line from `start` by `offset`, in the plant's own frame, is in it: from
    /// where it first crosses it to where it last does, in lengths of `offset`, either
    /// before `start` or past its end, see the module's documentation. None if it misses
    /// it.
    fn span(&self, start: Vec3, offset: Vec3) -> Option<(f32, f32)> {

        // Its box first, which most lines miss.
        let [min, max] = self.bounds;
        for axis in 0..3 {
            if offset[axis].abs() <= f32::EPSILON && (start[axis] < min[axis] || start[axis] > max[axis]) {
                return None;
            }
        }
        let mut enter = f32::NEG_INFINITY;
        let mut leave = f32::INFINITY;
        for axis in (0..3).filter(|&axis| offset[axis].abs() > f32::EPSILON) {
            let near = (min[axis] - start[axis]) / offset[axis];
            let far = (max[axis] - start[axis]) / offset[axis];
            enter = enter.max(near.min(far));
            leave = leave.min(near.max(far));
        }
        if enter > leave || leave < 0.0 || enter > 1.0 {
            return None;
        }

        let mut first = f32::INFINITY;
        let mut last = f32::NEG_INFINITY;
        for &triangle in &self.triangles {
            if let Some(along) = line_triangle(start, offset, triangle) {
                first = first.min(along);
                last = last.max(along);
            }
        }
        (first < last).then_some((first, last))

    }

}

/// The grid square of a point of the ground plane, see [`Foliage`].
fn cell_of(at: Vec2) -> IVec2 {
    (at / CELL).floor().as_ivec2()
}

/// The grid squares under the line from `from` to `to` on the ground plane, in order:
/// each it enters, one axis at a time, as far along as it crosses their sides.
fn cells_along(from: Vec2, to: Vec2) -> Vec<IVec2> {

    let mut cell = cell_of(from);
    let end = cell_of(to);
    let offset = to - from;

    let step = IVec2::new(
        if offset.x < 0.0 { -1 } else { 1 },
        if offset.y < 0.0 { -1 } else { 1 },
    );
    let mut next = Vec2::new(
        side_crossed(from.x, offset.x, cell.x),
        side_crossed(from.y, offset.y, cell.y),
    );
    let across = Vec2::splat(CELL) / offset.abs();

    let squares = (end - cell).abs().element_sum();
    let mut cells = Vec::with_capacity(squares as usize + 1);
    cells.push(cell);
    for _ in 0..squares {
        if next.x < next.y {
            cell.x += step.x;
            next.x += across.x;
        } else {
            cell.y += step.y;
            next.y += across.y;
        }
        cells.push(cell);
    }
    cells

}

/// How far along a line, of its offset, it crosses the next side of its square, along
/// one axis: from `start`, by `offset`, in the square `cell`. Never along no offset.
fn side_crossed(start: f32, offset: f32, cell: i32) -> f32 {
    if offset > 0.0 {
        ((cell + 1) as f32 * CELL - start) / offset
    } else if offset < 0.0 {
        (cell as f32 * CELL - start) / offset
    } else {
        f32::INFINITY
    }
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A bush 6 m wide and 4 m high standing at `at`, a box, of SpTr index `tree`.
    fn bush(tree: u32, at: Vec3) -> Plant {
        let hull = FoliageHull::cuboid(Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 4.0, 3.0));
        Plant {
            tree,
            transform: Affine3A::from_translation(at),
            hull: Arc::new(hull),
            density: 0.5,
        }
    }

    #[test]
    fn walks_the_squares_under_a_line() {
        let cells = cells_along(Vec2::new(1.0, 1.0), Vec2::new(60.0, 30.0));
        assert_eq!(cells, [IVec2::new(0, 0), IVec2::new(1, 0), IVec2::new(1, 1), IVec2::new(2, 1)]);
        let cells = cells_along(Vec2::new(-1.0, 10.0), Vec2::new(-1.0, -40.0));
        assert_eq!(cells, [IVec2::new(-1, 0), IVec2::new(-1, -1), IVec2::new(-1, -2)]);
    }

    #[test]
    fn crosses_each_plant_on_the_line_once() {

        // One on a square's corner, listed in four squares, one by the line, one off it.
        let foliage = Foliage::new(vec![
            bush(7, Vec3::new(25.0, 0.0, 25.0)),
            bush(3, Vec3::new(60.0, 0.0, 22.0)),
            bush(5, Vec3::new(40.0, 0.0, 40.0)),
        ]);
        assert_eq!(foliage.plant(3).map(|plant| plant.tree), Some(3));

        let mut crossings = foliage.crossings(Vec3::new(0.0, 2.0, 25.0), Vec3::new(100.0, 2.0, 25.0));
        crossings.sort_by_key(|crossing| crossing.tree);
        assert_eq!(crossings.len(), 2, "{crossings:?}");
        assert_eq!(crossings[0].tree, 3);
        assert!((crossings[0].enter - 57.0).abs() < 1e-3 && (crossings[0].leave - 63.0).abs() < 1e-3);
        assert_eq!(crossings[1].tree, 7);
        assert!((crossings[1].enter - 22.0).abs() < 1e-3 && (crossings[1].leave - 28.0).abs() < 1e-3);

        // Over its top, it doesn't hide; ending in it, it does to the end.
        assert!(foliage.crossings(Vec3::new(0.0, 5.0, 25.0), Vec3::new(100.0, 5.0, 25.0)).iter().all(|crossing| crossing.tree != 7));
        let crossings = foliage.crossings(Vec3::new(0.0, 2.0, 25.0), Vec3::new(25.0, 1.0, 25.0));
        assert_eq!(crossings.len(), 1);
        assert!((crossings[0].leave - crossings[0].enter - 3.0).abs() < 0.01);

    }

}



