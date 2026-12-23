//! A plant's crown, for the hull of a plant whose `.srt` gives only a box, see
//! [`super::FoliageHull::of`]: the box around what it draws, carved to what it
//! shows from around, and its hull, the surface of what is left, simplified.
//!
//! Its silhouettes are what it draws seen from [`CROWN_VIEWS`], each a picture of
//! squares of half a [`CROWN_CELL`]: from around it level, from around it higher up, and
//! from above. Its box, in cubes of a [`CROWN_CELL`], keeps the cubes every silhouette
//! covers: a line along one of these views through a gap in its silhouette, between
//! two clumps say, crosses nothing left. Cubes enclosed in it are then kept too, and
//! specks apart from the rest left out.
//!
//! Its hull is first the surface around the cubes kept, a corner in each group of 8
//! cubes it passes through, where the silhouettes end between the cubes kept and those
//! left out there. It is then simplified by joining the two corners of the edge that
//! moves it least, Garland and Heckbert's quadric error, until [`CROWN_TRIANGLES`] are
//! left.
//!
//! ```text
//!    seen from the left          from the front            kept
//!     ___       ___               _________               ___  ___
//!    |   |_____|   |             |         |             |   \/   |
//!    |_____________|             |_________|             |________|
//! ```

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::cmp::Ordering;

use glam::{DMat3, DVec3, IVec2, IVec3, Vec2, Vec3};


/// How wide a cube of a crown is at least, in metres. Our choice: about a leaf of a bush.
const CROWN_CELL: f32 = 0.25;
/// How many cubes a crown's box is across its widest side at most, a big tree's cubes
/// wider than [`CROWN_CELL`]. Our choice.
const CROWN_CUBES: f32 = 48.0;
/// The views a crown is seen from: how high they look from, in degrees, and how many
/// there are around it. Our choice: a view from one side shows what the view from the
/// other does, so the level ones turn by half a turn.
const CROWN_VIEWS: [(f32, usize); 3] = [
    (0.0, 8),
    (30.0, 8),
    (90.0, 1),
];
/// How many cubes a speck apart from the rest of a crown is at most, see
/// [`FoliageCrown::new`]. Our choice: a few leaves.
const CROWN_SPECK: usize = 8;
/// How many times where a crown's surface crosses between two cubes is halved, see
/// [`FoliageCrown::crossing`]. Our choice: a 16th of a cube.
const CROWN_STEPS: usize = 4;
/// How many triangles a crown's hull keeps. Our choice.
const CROWN_TRIANGLES: usize = 64;
/// How much a triangle's normal may turn when the corners of an edge of a crown's hull
/// are joined, the least cosine between before and after, see
/// [`CrownMesh::collapses`]. Our choice: it never folds over.
const CROWN_FOLD: f32 = 0.2;


/// See the module's documentation.
#[derive(Debug)]
pub struct FoliageCrown {
    /// Where its box starts, the lowest corner of its first cube.
    origin: Vec3,
    /// How wide its cubes are.
    cell: f32,
    /// How many cubes its box is along each axis, with an empty one on each side.
    size: IVec3,
    /// Which of its cubes are kept, X fastest then Y then Z.
    solid: Vec<bool>,
    /// Its silhouettes.
    views: Vec<CrownView>,
}

impl FoliageCrown {

    /// The crown of these triangles, in a plant's own frame, Y up: none without any.
    pub fn new(triangles: &[[Vec3; 3]]) -> Option<Self> {

        // Its box, an empty cube on each side.
        let mut corners = triangles.iter()
            .flatten()
            .filter(|corner| corner.is_finite());
        let first = *corners.next()?;
        let (min, max) = corners.fold(
            (first, first),
            |(min, max), &corner| (min.min(corner), max.max(corner)),
        );
        let cell = CROWN_CELL.max((max - min).max_element() / CROWN_CUBES);
        let origin = min - cell;
        let size = ((max - min) / cell).ceil().as_ivec3() + 3;

        // The cubes every view covers.
        let views = CrownView::around(triangles, cell / 2.0);
        let mut crown = Self {
            origin,
            cell,
            size,
            solid: vec![false; (size.x * size.y * size.z) as usize],
            views,
        };
        for cube in crown.cubes() {
            if crown.inner(cube) {
                let index = crown.index(cube);
                crown.solid[index] = crown.covered(crown.middle(cube));
            }
        }

        crown.fill();
        crown.clear_specks();
        crown.mend();
        if !crown.solid.contains(&true) {
            return None;
        }

        Some(crown)

    }

    /// Its hull, see the module's documentation.
    pub fn hull(&self) -> Vec<[Vec3; 3]> {
        let mut mesh = CrownMesh::new(self);
        mesh.simplify(CROWN_TRIANGLES);
        mesh.triangles()
    }

    // -- Its cubes --

    /// Each of its cubes.
    fn cubes(&self) -> impl Iterator<Item = IVec3> + use<> {
        let size = self.size;
        (0..size.z).flat_map(move |z| {
            (0..size.y).flat_map(move |y| (0..size.x).map(move |x| IVec3::new(x, y, z)))
        })
    }

    /// Whether a cube is in its box, not on its empty sides.
    fn inner(&self, cube: IVec3) -> bool {
        cube.cmpge(IVec3::ONE).all() && cube.cmplt(self.size - 1).all()
    }

    /// Where a cube is in [`Self::solid`], which must be in its box.
    fn index(&self, cube: IVec3) -> usize {
        (cube.x + self.size.x * (cube.y + self.size.y * cube.z)) as usize
    }

    /// Whether every silhouette covers a point.
    fn covered(&self, point: Vec3) -> bool {
        self.views.iter().all(|view| view.covers(point))
    }

    /// The middle of a cube, in the plant's frame.
    fn middle(&self, cube: IVec3) -> Vec3 {
        self.origin + (cube.as_vec3() + 0.5) * self.cell
    }

    /// Keeps the cubes it encloses: those out of its reach from the sides of its box.
    fn fill(&mut self) {

        let mut outside = vec![false; self.solid.len()];
        outside[0] = true;
        let mut next = vec![IVec3::ZERO];
        while let Some(cube) = next.pop() {
            for other in Self::beside(cube) {
                if other.cmpge(IVec3::ZERO).all() && other.cmplt(self.size).all() {
                    let index = self.index(other);
                    if !outside[index] && !self.solid[index] {
                        outside[index] = true;
                        next.push(other);
                    }
                }
            }
        }

        for (solid, outside) in self.solid.iter_mut().zip(outside) {
            *solid = !outside;
        }

    }

    /// The 6 cubes sharing a side with a cube.
    fn beside(cube: IVec3) -> [IVec3; 6] {
        [
            cube - IVec3::X,
            cube + IVec3::X,
            cube - IVec3::Y,
            cube + IVec3::Y,
            cube - IVec3::Z,
            cube + IVec3::Z,
        ]
    }

    /// Whether a cube is kept, none out of its box.
    fn is_solid(&self, cube: IVec3) -> bool {
        cube.cmpge(IVec3::ZERO).all()
            && cube.cmplt(self.size).all()
            && self.solid[self.index(cube)]
    }

    /// Leaves out its specks: groups of [`CROWN_SPECK`] cubes or fewer apart from the
    /// rest, unless it is only specks.
    fn clear_specks(&mut self) {

        let mut groups: Vec<Vec<IVec3>> = Vec::new();
        let mut seen = vec![false; self.solid.len()];
        for cube in self.cubes() {
            let index = self.index(cube);
            if !self.solid[index] || seen[index] {
                continue;
            }
            seen[index] = true;
            let mut group = vec![cube];
            let mut next = vec![cube];
            while let Some(cube) = next.pop() {
                for other in Self::beside(cube) {
                    if self.is_solid(other) && !seen[self.index(other)] {
                        seen[self.index(other)] = true;
                        group.push(other);
                        next.push(other);
                    }
                }
            }
            groups.push(group);
        }

        let largest = groups.iter().map(Vec::len).max().unwrap_or(0);
        if largest <= CROWN_SPECK {
            return;
        }
        for group in groups.iter().filter(|group| group.len() <= CROWN_SPECK) {
            for &cube in group {
                let index = self.index(cube);
                self.solid[index] = false;
            }
        }

    }

    /// Keeps more cubes where kept ones, or left out ones, only touch by an edge or a
    /// corner in a group of 8, so that its surface never touches itself.
    fn mend(&mut self) {

        let mut mended = true;
        while mended {
            mended = false;
            for corner in self.cubes() {
                if corner.cmplt(self.size - 1).all() && self.mend_group(corner) {
                    mended = true;
                }
            }
        }

    }

    /// Keeps one more cube of the group of 8 from this corner cube, if its kept cubes,
    /// or its left out ones, are apart in it: the one beside the most kept cubes.
    fn mend_group(&mut self, corner: IVec3) -> bool {

        let group = (0..8)
            .map(|bits| corner + IVec3::new(bits & 1, (bits >> 1) & 1, (bits >> 2) & 1))
            .collect::<Vec<_>>();
        let kept = group.iter()
            .filter(|&&cube| self.is_solid(cube))
            .count();
        if kept == 0 || kept == 8 {
            return false;
        }
        if self.groups_in(&group, true) <= 1 && self.groups_in(&group, false) <= 1 {
            return false;
        }

        let Some(&best) = group.iter()
            .filter(|&&cube| !self.is_solid(cube) && self.inner(cube))
            .max_by_key(|&&cube| {
                Self::beside(cube).iter()
                    .filter(|&&other| self.is_solid(other))
                    .count()
            })
        else {
            return false;
        };
        let index = self.index(best);
        self.solid[index] = true;
        true

    }

    /// How many groups the cubes kept, or left out, of a group of 8 make in it, a cube
    /// joined to those it shares a side with.
    fn groups_in(&self, group: &[IVec3], solid: bool) -> usize {

        let mut seen = [false; 8];
        let mut count = 0;
        for start in 0..8 {
            if seen[start] || self.is_solid(group[start]) != solid {
                continue;
            }
            count += 1;
            seen[start] = true;
            let mut next = vec![start];
            while let Some(at) = next.pop() {
                for other in 0..8 {
                    let apart = (group[at] - group[other]).abs().element_sum();
                    if !seen[other] && apart == 1 && self.is_solid(group[other]) == solid {
                        seen[other] = true;
                        next.push(other);
                    }
                }
            }
        }

        count

    }

    /// Where its surface crosses from a cube kept to one beside it left out: as far
    /// toward it as every silhouette covers, the middle of the cube kept at least.
    fn crossing(&self, kept: IVec3, left: IVec3) -> Vec3 {

        let from = self.middle(kept);
        let to = self.middle(left);
        let mut covered = 0.0;
        let mut not = 1.0;
        for _ in 0..CROWN_STEPS {
            let half = (covered + not) / 2.0;
            if self.covered(from.lerp(to, half)) {
                covered = half;
            } else {
                not = half;
            }
        }

        from.lerp(to, covered)

    }

}


/// A silhouette of a crown, see the module's documentation.
#[derive(Debug)]
struct CrownView {
    /// The way across it, in the plant's frame, in lengths of a square.
    across: Vec3,
    /// The way up it, in the plant's frame, in lengths of a square.
    up: Vec3,
    /// The squares the triangles cover in it.
    squares: HashSet<IVec2>,
}

impl CrownView {

    /// The silhouettes of these triangles from [`CROWN_VIEWS`], of squares this wide.
    fn around(triangles: &[[Vec3; 3]], square: f32) -> Vec<Self> {
        CROWN_VIEWS.iter()
            .flat_map(|&(pitch, count)| {
                let turn = if pitch == 0.0 { 180.0f32 } else { 360.0 };
                (0..count).map(move |index| {
                    let yaw = turn * index as f32 / count as f32;
                    (pitch.to_radians(), yaw.to_radians())
                })
            })
            .map(|(pitch, yaw)| {
                let toward = Vec3::new(
                    yaw.cos() * pitch.cos(),
                    -pitch.sin(),
                    yaw.sin() * pitch.cos(),
                );
                Self::new(toward, triangles, square)
            })
            .collect()
    }

    /// The silhouette of these triangles looking `toward` a unit vector, of squares this
    /// wide: those whose middle is within half a square of a triangle.
    fn new(toward: Vec3, triangles: &[[Vec3; 3]], square: f32) -> Self {

        let side = if toward.y.abs() > 0.99 { Vec3::X } else { Vec3::Y.cross(toward).normalize() };
        let mut view = Self {
            across: side / square,
            up: toward.cross(side) / square,
            squares: HashSet::new(),
        };

        for triangle in triangles {
            let [a, b, c] = triangle.map(|corner| view.project(corner));
            if !(a.is_finite() && b.is_finite() && c.is_finite()) {
                continue;
            }
            let min = a.min(b).min(c).floor().as_ivec2() - 1;
            let max = a.max(b).max(c).ceil().as_ivec2();
            for x in min.x..=max.x {
                for y in min.y..=max.y {
                    let middle = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    if triangle_distance(middle, [a, b, c]) <= 0.5 {
                        view.squares.insert(IVec2::new(x, y));
                    }
                }
            }
        }

        view

    }

    /// Where a point is in it, in lengths of a square.
    fn project(&self, point: Vec3) -> Vec2 {
        Vec2::new(point.dot(self.across), point.dot(self.up))
    }

    /// Whether it covers a point, or a square around where it is does.
    fn covers(&self, point: Vec3) -> bool {
        let at = self.project(point).floor().as_ivec2();
        (-1..=1).any(|x| (-1..=1).any(|y| self.squares.contains(&(at + IVec2::new(x, y)))))
    }

}

/// How far a point is from a triangle, on a plane: none in it.
fn triangle_distance(point: Vec2, [a, b, c]: [Vec2; 3]) -> f32 {

    let sides = [
        (b - a).perp_dot(point - a),
        (c - b).perp_dot(point - b),
        (a - c).perp_dot(point - c),
    ];
    let inside = sides.iter().all(|&side| side >= 0.0) || sides.iter().all(|&side| side <= 0.0);
    if inside && (b - a).perp_dot(c - a).abs() > 1e-9 {
        return 0.0;
    }

    [(a, b), (b, c), (c, a)].into_iter()
        .map(|(from, to)| {
            let along = to - from;
            let part = (point - from).dot(along) / along.length_squared().max(1e-12);
            point.distance(from + along * part.clamp(0.0, 1.0))
        })
        .fold(f32::INFINITY, f32::min)

}


/// A crown's hull being simplified: its corners, the error quadric of each, and its
/// triangles, outward.
#[derive(Debug)]
struct CrownMesh {
    /// Its corners.
    points: Vec<Vec3>,
    /// The error quadric of each corner, see [`CrownQuadric`].
    quadrics: Vec<CrownQuadric>,
    /// How many times each corner moved, telling an edge's cost from an older one.
    moves: Vec<u32>,
    /// The triangles around each corner.
    around: Vec<Vec<usize>>,
    /// Its triangles, none once joined away.
    triangles: Vec<Option<[usize; 3]>>,
}

impl CrownMesh {

    /// The surface around a crown's cubes: a corner in each group of 8 cubes it passes
    /// through, and a quad across each edge between the middles of a cube kept and of
    /// one beside it left out.
    fn new(crown: &FoliageCrown) -> Self {

        let mut mesh = Self {
            points: Vec::new(),
            quadrics: Vec::new(),
            moves: Vec::new(),
            around: Vec::new(),
            triangles: Vec::new(),
        };

        let mut corners = HashMap::new();
        for cube in crown.cubes() {
            for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
                let other = cube + axis;
                if crown.is_solid(cube) == crown.is_solid(other) {
                    continue;
                }
                let quad = Self::quad_around(cube, axis).map(|corner| {
                    *corners.entry(corner).or_insert_with(|| mesh.add_corner(crown, corner))
                });
                let out = if crown.is_solid(cube) { axis.as_vec3() } else { -axis.as_vec3() };
                mesh.add_quad(quad, out);
            }
        }

        for index in 0..mesh.triangles.len() {
            let quadric = CrownQuadric::of(mesh.corners(index));
            for corner in mesh.triangles[index].unwrap() {
                mesh.quadrics[corner].add(&quadric);
            }
        }

        mesh

    }

    /// The 4 groups of 8 cubes, by their lowest cube, around the edge between a cube
    /// and the one next along an axis, in turn.
    fn quad_around(cube: IVec3, axis: IVec3) -> [IVec3; 4] {
        let first = IVec3::new(axis.z, axis.x, axis.y);
        let second = IVec3::new(axis.y, axis.z, axis.x);
        [
            cube - first - second,
            cube - second,
            cube,
            cube - first,
        ]
    }

    /// Adds the corner in a group of 8 cubes, by its lowest cube: the middle of where
    /// its surface crosses between its cubes kept and those beside them left out, see
    /// [`FoliageCrown::crossing`].
    fn add_corner(&mut self, crown: &FoliageCrown, group: IVec3) -> usize {

        let mut sum = Vec3::ZERO;
        let mut count = 0.0;
        for bits in 0..8 {
            let cube = group + IVec3::new(bits & 1, (bits >> 1) & 1, (bits >> 2) & 1);
            for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
                let other = cube + axis;
                let inside = (other - group).cmple(IVec3::ONE).all();
                if inside && crown.is_solid(cube) && !crown.is_solid(other) {
                    sum += crown.crossing(cube, other);
                    count += 1.0;
                } else if inside && !crown.is_solid(cube) && crown.is_solid(other) {
                    sum += crown.crossing(other, cube);
                    count += 1.0;
                }
            }
        }

        self.points.push(sum / count);
        self.quadrics.push(CrownQuadric::ZERO);
        self.moves.push(0);
        self.around.push(Vec::new());
        self.points.len() - 1

    }

    /// Adds a quad as two triangles, cut along its shorter diagonal, facing `out`.
    fn add_quad(&mut self, quad: [usize; 4], out: Vec3) {

        let [a, b, c, d] = quad.map(|corner| self.points[corner]);
        let mut quad = quad;
        if (c - a).cross(d - b).dot(out) < 0.0 {
            quad.reverse();
        }

        let [a, b, c, d] = quad;
        let across_ac = self.points[a].distance(self.points[c]);
        let across_bd = self.points[b].distance(self.points[d]);
        let triangles = if across_ac <= across_bd {
            [[a, b, c], [a, c, d]]
        } else {
            [[a, b, d], [b, c, d]]
        };
        for triangle in triangles {
            for corner in triangle {
                self.around[corner].push(self.triangles.len());
            }
            self.triangles.push(Some(triangle));
        }

    }

    /// The corners of a triangle, which must not be joined away.
    fn corners(&self, triangle: usize) -> [Vec3; 3] {
        self.triangles[triangle].unwrap().map(|corner| self.points[corner])
    }

    /// Joins the corners of its edges, the cheapest first, until it has `count`
    /// triangles at most, or no edge can be.
    fn simplify(&mut self, count: usize) {

        let mut edges = BinaryHeap::new();
        for triangle in self.triangles.iter().flatten() {
            for index in 0..3 {
                let from = triangle[index];
                let to = triangle[(index + 1) % 3];
                if from < to {
                    edges.push(self.edge(from, to));
                }
            }
        }

        let mut left = self.triangles.len();
        while left > count {
            let Some(edge) = edges.pop() else { break };
            if self.moves[edge.from] != edge.moves[0] || self.moves[edge.to] != edge.moves[1] {
                continue;
            }
            if !self.collapses(&edge) {
                continue;
            }
                left -= self.join(&edge);
            for other in self.neighbours(edge.from) {
                edges.push(self.edge(edge.from, other));
            }
        }

    }

    /// An edge between two corners, and where they are best joined.
    fn edge(&self, from: usize, to: usize) -> CrownEdge {

        let quadric = self.quadrics[from].plus(&self.quadrics[to]);
        let ends = [
            self.points[from],
            self.points[to],
            (self.points[from] + self.points[to]) / 2.0,
        ];
        let best = quadric.minimum()
            .filter(|best| best.distance(ends[2]) <= self.points[from].distance(self.points[to]))
            .into_iter()
            .chain(ends)
            .min_by(|a, b| quadric.error(*a).total_cmp(&quadric.error(*b)))
            .unwrap_or(ends[2]);

        CrownEdge {
            from,
            to,
            moves: [self.moves[from], self.moves[to]],
            at: best,
            cost: quadric.error(best),
        }

    }

    /// Whether an edge's corners can be joined: they share two neighbours exactly, as
    /// corners of a closed surface do, and no triangle left folds over.
    fn collapses(&self, edge: &CrownEdge) -> bool {

        let to = self.neighbours(edge.to);
        let shared = self.neighbours(edge.from).iter()
            .filter(|corner| to.contains(corner))
            .count();
        if shared != 2 {
            return false;
        }

        for corner in [edge.from, edge.to] {
            for &triangle in &self.around[corner] {
                let Some(corners) = self.triangles[triangle] else { continue };
                if corners.contains(&edge.from) && corners.contains(&edge.to) {
                    continue;
                }
                let before = self.corners(triangle);
                let after = corners.map(|other| if other == corner { edge.at } else { self.points[other] });
                let before = (before[1] - before[0]).cross(before[2] - before[0]);
                let after = (after[1] - after[0]).cross(after[2] - after[0]);
                if after.length_squared() < 1e-12 {
                    return false;
                }
                if before.normalize_or_zero().dot(after.normalize()) < CROWN_FOLD {
                    return false;
                }
            }
        }

        true

    }

    /// The corners sharing an edge with a corner.
    fn neighbours(&self, corner: usize) -> Vec<usize> {
        let mut neighbours = self.around[corner].iter()
            .filter_map(|&triangle| self.triangles[triangle])
            .flatten()
            .filter(|&other| other != corner)
            .collect::<Vec<_>>();
        neighbours.sort_unstable();
        neighbours.dedup();
        neighbours
    }

    /// Joins an edge's corners at its point, into its first: how many triangles that
    /// leaves out.
    fn join(&mut self, edge: &CrownEdge) -> usize {

        let mut gone = 0;
        let moved = std::mem::take(&mut self.around[edge.to]);
        for triangle in moved {
            let Some(corners) = self.triangles[triangle].as_mut() else { continue };
            if corners.contains(&edge.from) {
                self.triangles[triangle] = None;
                gone += 1;
            } else {
                for corner in corners.iter_mut() {
                    if *corner == edge.to {
                        *corner = edge.from;
                    }
                }
                self.around[edge.from].push(triangle);
            }
        }

        let triangles = &self.triangles;
        self.around[edge.from].retain(|&triangle| triangles[triangle].is_some());
        self.points[edge.from] = edge.at;
        let quadric = self.quadrics[edge.to].clone();
        self.quadrics[edge.from].add(&quadric);
        self.moves[edge.from] += 1;
        self.moves[edge.to] += 1;
        gone

    }

    /// Its triangles left.
    fn triangles(&self) -> Vec<[Vec3; 3]> {
        (0..self.triangles.len())
            .filter(|&index| self.triangles[index].is_some())
            .map(|index| self.corners(index))
            .collect()
    }

}


/// An edge of a crown's hull to join, see [`CrownMesh::simplify`].
#[derive(Debug)]
struct CrownEdge {
    /// Its first corner, which it is joined into.
    from: usize,
    /// Its other corner.
    to: usize,
    /// How many times its corners had moved.
    moves: [u32; 2],
    /// Where its corners are best joined.
    at: Vec3,
    /// How far that moves the hull, its quadric error.
    cost: f64,
}

impl PartialEq for CrownEdge {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for CrownEdge {}

impl PartialOrd for CrownEdge {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CrownEdge {
    /// The cheaper the greater, first out of a [`BinaryHeap`].
    fn cmp(&self, other: &Self) -> Ordering {
        other.cost.total_cmp(&self.cost)
    }
}


/// The sum of the squared distances to planes, of a point: its quadric, `[x, y, z, 1]`
/// times this symmetric matrix times it, area weighted.
#[derive(Debug, Clone)]
struct CrownQuadric {
    /// Its upper 3 by 3 part.
    square: DMat3,
    /// Its last column's first 3.
    linear: DVec3,
    /// Its last.
    constant: f64,
}

impl CrownQuadric {

    /// The quadric of no plane, nothing anywhere.
    const ZERO: Self = Self {
        square: DMat3::ZERO,
        linear: DVec3::ZERO,
        constant: 0.0,
    };

    /// The quadric of a triangle's plane, times its area.
    fn of([a, b, c]: [Vec3; 3]) -> Self {

        let normal = (b - a).cross(c - a).as_dvec3();
        let area = normal.length() / 2.0;
        let Some(normal) = normal.try_normalize() else { return Self::ZERO };
        let offset = -normal.dot(a.as_dvec3());

        Self {
            square: DMat3::from_cols(
                normal * normal.x,
                normal * normal.y,
                normal * normal.z,
            ) * area,
            linear: normal * offset * area,
            constant: offset * offset * area,
        }

    }

    /// Adds another quadric to it.
    fn add(&mut self, other: &Self) {
        self.square += other.square;
        self.linear += other.linear;
        self.constant += other.constant;
    }

    /// It plus another quadric.
    fn plus(&self, other: &Self) -> Self {
        let mut sum = self.clone();
        sum.add(other);
        sum
    }

    /// Its error at a point.
    fn error(&self, point: Vec3) -> f64 {
        let point = point.as_dvec3();
        point.dot(self.square * point) + 2.0 * self.linear.dot(point) + self.constant
    }

    /// The point of its least error, none if it is along a line or a plane.
    fn minimum(&self) -> Option<Vec3> {
        if self.square.determinant().abs() < 1e-9 {
            return None;
        }
        Some((-(self.square.inverse() * self.linear)).as_vec3())
    }

}


#[cfg(test)]
mod tests {

    use glam::Vec3Swizzles;

    use crate::space::contact::line_triangle;
    use super::*;

    /// How high a hull is over a point of the ground plane, none if it isn't over it.
    fn top_at(hull: &[[Vec3; 3]], x: f32, z: f32) -> Option<f32> {
        hull.iter()
            .filter_map(|&triangle| line_triangle(Vec3::new(x, 0.0, z), Vec3::Y, triangle))
            .reduce(f32::max)
    }

    /// A flat square of leaves, from `min` to `max` on the ground plane, at `height`.
    fn leaves(min: Vec2, max: Vec2, height: f32) -> [[Vec3; 3]; 2] {
        let [a, b, c, d] = [min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)]
            .map(|corner| Vec3::new(corner.x, height, corner.y));
        [[a, b, c], [a, c, d]]
    }

    /// A box of leaves, from `min` to `max`, its 6 sides.
    fn clump(min: Vec3, max: Vec3) -> Vec<[Vec3; 3]> {
        let mut drawn = Vec::new();
        drawn.extend(leaves(min.xz(), max.xz(), min.y));
        drawn.extend(leaves(min.xz(), max.xz(), max.y));
        let corners = [
            Vec2::new(min.x, min.z),
            Vec2::new(max.x, min.z),
            Vec2::new(max.x, max.z),
            Vec2::new(min.x, max.z),
        ];
        for index in 0..4 {
            let from = corners[index];
            let to = corners[(index + 1) % 4];
            let a = Vec3::new(from.x, min.y, from.y);
            let b = Vec3::new(to.x, min.y, to.y);
            let c = Vec3::new(to.x, max.y, to.y);
            let d = Vec3::new(from.x, max.y, from.y);
            drawn.push([a, b, c]);
            drawn.push([a, c, d]);
        }
        drawn
    }

    #[test]
    fn dips_between_two_clumps() {

        // A clump 2 m high, then 1 m apart, one 1 m high, over leaves on the ground.
        let mut drawn = Vec::new();
        drawn.extend(clump(Vec3::new(0.0, 0.1, 0.0), Vec3::new(2.0, 2.0, 2.0)));
        drawn.extend(clump(Vec3::new(3.0, 0.1, 0.5), Vec3::new(4.0, 1.0, 1.5)));
        drawn.extend(leaves(Vec2::ZERO, Vec2::new(4.0, 2.0), 0.1));

        let hull = FoliageCrown::new(&drawn).unwrap().hull();
        assert!(hull.len() <= CROWN_TRIANGLES);
        let big = top_at(&hull, 1.0, 1.0).unwrap();
        let gap = top_at(&hull, 2.5, 1.0).unwrap();
        let small = top_at(&hull, 3.5, 1.0).unwrap();
        assert!((big - 2.0).abs() <= 0.3, "{big}");
        assert!(gap < 0.6, "{gap}");
        assert!((small - 1.0).abs() <= 0.3, "{small}");

        assert!(FoliageCrown::new(&[]).is_none());

    }

    #[test]
    fn opens_between_two_clumps() {

        // Two clumps, 2 m apart, nothing between them.
        let mut drawn = clump(Vec3::new(0.0, 0.1, 0.0), Vec3::new(2.0, 2.0, 2.0));
        drawn.extend(clump(Vec3::new(4.0, 0.1, 0.0), Vec3::new(6.0, 1.5, 2.0)));

        // A line between them, along a view, crosses nothing.
        let hull = FoliageCrown::new(&drawn).unwrap().hull();
        let from = Vec3::new(3.0, 0.5, -10.0);
        let through = hull.iter()
            .any(|&triangle| line_triangle(from, Vec3::Z, triangle).is_some());
        assert!(!through);
        let big = top_at(&hull, 1.0, 1.0).unwrap();
        assert!((big - 2.0).abs() <= 0.3, "{big}");

    }

}

