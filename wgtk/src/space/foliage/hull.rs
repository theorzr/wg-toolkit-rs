//! The hull of a kind of plant's foliage, see [`FoliageHull`].

use glam::{BVec3, Vec3};

use crate::space::contact::line_triangle;
use crate::speedtree::SpeedTree;

use super::crown::FoliageCrown;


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


/// The hull of a kind of plant's foliage, see the [`super`] module's documentation.
#[derive(Debug, Clone)]
pub struct FoliageHull {
    /// Its triangles, in the plant's own frame, Y up.
    pub triangles: Vec<[Vec3; 3]>,
    /// The box around them, minimum then maximum.
    pub bounds: [Vec3; 2],
}

impl FoliageHull {

    /// The hull of a kind of plant, of its model: the model's own, unless that is only
    /// a box, then that of the crown the model draws, see [`FoliageCrown`]. None for a
    /// model without a hull, a dead tree say.
    pub fn of(model: &SpeedTree) -> Option<Self> {

        let own = Self::new(model.hull.clone())?;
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
    pub fn span(&self, start: Vec3, offset: Vec3) -> Option<(f32, f32)> {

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
