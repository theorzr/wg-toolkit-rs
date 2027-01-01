//! Where what moves in a space touches its surfaces, its terrain and its static models,
//! as one: for a ray ([`Space::ray`](super::Space::ray)), a sphere
//! ([`Space::sphere`](super::Space::sphere)), or a box
//! ([`Space::cuboid`](super::Space::cuboid)). Each contact has a point on the surface,
//! its normal out of it toward the shape, and how deep the shape is in it, with what it
//! touched ([`SpaceSurface`]): the terrain, or a static model's triangle.
//!
//! # Surfaces
//!
//! Both are triangles, found near the shape (`Space::surfaces_in`), which only the
//! queries see: the terrain's are read from its heights as a query walks its cells, two
//! for each, never kept; the static models' are in their grid. The static models'
//! triangles are two-sided, their winding telling nothing: a shape is pushed out the
//! side it is nearer. The terrain is one-sided: a
//! shape under it is pushed up, whatever its depth. What a query is given to `keep`
//! decides which static triangles count: not those of a destructible broken, say, nor
//! its remains until it breaks, see [`StaticBodyKind::Remains`](super::statics::StaticBodyKind::Remains).
//!
//! # Shapes
//!
//! ```text
//!   ray      the first surface it crosses within its length, Möller–Trumbore's test
//!   sphere   each surface within its radius: its point nearest the centre
//!   box      each surface it overlaps, by the separating axis test: the way out of it
//!            the least deep, along the box's 3 axes, the surface's normal, and the 9
//!            crossings of their edges, the surface's normal unless FACE_BIAS deeper;
//!            out of the terrain, only up its normal; its points the surface's corners
//!            within the box, each as deep as the box must move the way out to leave it
//! ```
//!
//! A sphere and a box are grown by a `margin`: what is that near touches already, at a
//! negative depth, so that what moves toward a surface can stop on it rather than in
//! it. A shape touching several triangles of one face, the terrain's cells or a wall's
//! two, would get their shared edges' points twice and the same normal over and over:
//! their contacts the same way out of the same surface, the terrain or one placed
//! model, are one, a sphere's the deepest. A sphere touching a face is near the edges
//! on it or behind it too: the other triangle's over a wall's diagonal, a kerb's top
//! front edge as it is pressed against the kerb's face below its top, or those of
//! another face sunk in that one. Those contacts, which would push it along the face,
//! are dropped, see `SphereTouch`; a face's outer edges and corners, a step's or a
//! wall's top, it still touches once beyond its face. A box's
//! are grouped by face, their normals
//! further apart, `SAME_FACE`, as the terrain's cells under it on rough ground or a
//! rock's triangles are, each a little apart: `MANIFOLD` points at most of each, those
//! spanning the most of them. Two models in the same place, as some maps have, each
//! keep theirs. A shape keeps `KEPT_CONTACTS` at most, its deepest: a box in a rock or a
//! pile of debris, of many faces each a different way, would keep a hundred or more.

use glam::{Quat, Vec3};
use smallvec::SmallVec;

use super::statics::StaticTriangle;


/// How alike two contacts' normals are, as their dot product, for them to be the same
/// way out of a surface.
const SAME_WAY: f32 = 0.999;
/// How alike two of a box's contacts' normals are, as their dot product, for them to be
/// on the same face of a surface, see [`Space::cuboid`](super::Space::cuboid): about
/// 18°. Our choice: the terrain's triangles under a box on rough ground, or a rock's, each a little apart,
/// are one face, of [`MANIFOLD`] points, where a box would otherwise keep that many of
/// each, a hundred or more.
const SAME_FACE: f32 = 0.95;
/// The most points a box keeps of its contacts on the same face of a surface: enough
/// to rest on it.
const MANIFOLD: usize = 4;
/// The most contacts a sphere or a box keeps, the deepest, see [`keep_deepest`]: a box
/// in a rock or a pile of debris, of many faces each a different way, would keep a
/// hundred or more. Our choice: two faces' worth, as many as [`SpaceContacts`] holds on
/// the stack.
const KEPT_CONTACTS: usize = 2 * MANIFOLD;
/// How far in front of a face a point may be, in metres, and still lie on it, as its
/// edges and those of the triangles beside it do, see [`SphereTouch::hidden_by_face`].
/// Our choice: a face's triangles are seldom quite in one plane.
const SAME_PLANE: f32 = 0.01;
/// How much deeper than the least deep way out of a triangle, in metres, a box is moved
/// out along the triangle's own normal: its edges may be inside a face of many
/// triangles, a rock's say, where a box would catch on them. Our choice.
const FACE_BIAS: f32 = 0.05;

/// What a contact touched.
#[derive(Debug, Clone, Copy)]
pub enum SpaceSurface<'a> {
    Terrain,
    Static(&'a StaticTriangle),
}

/// Where a shape touches a surface, see the module's documentation: a point on the
/// surface, its normal out of it toward the shape, and how deep the shape is in it,
/// negative short of it within the query's margin.
#[derive(Debug, Clone, Copy)]
pub struct SpaceContact<'a> {
    pub point: Vec3,
    pub normal: Vec3,
    pub depth: f32,
    pub surface: SpaceSurface<'a>,
}

/// Where a ray first crosses a surface: the point, the surface's normal against the
/// ray, and how far along the ray.
#[derive(Debug, Clone, Copy)]
pub struct SpaceHit<'a> {
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f32,
    pub surface: SpaceSurface<'a>,
}

/// A box in the world: its centre, how it is turned, and its half sizes along its own
/// axes.
#[derive(Debug, Clone, Copy)]
pub struct SpaceCuboid {
    pub center: Vec3,
    pub rotation: Quat,
    pub half: Vec3,
}

/// Where a sphere touches a triangle, see [`Space::sphere`](super::Space::sphere): the
/// contact, and the triangle's plane, to tell an edge inside a face from a true one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SphereTouch<'a> {
    /// Where it touches the triangle: its face, an edge or a corner.
    pub contact: SpaceContact<'a>,
    /// The triangle's normal, its winding's.
    pub face_normal: Vec3,
}

impl SpaceContact<'_> {

    /// Whether it is the same way out of the same surface as another, their normals alike
    /// within [`SAME_WAY`].
    pub(crate) fn same_way(&self, other: &SpaceContact) -> bool {
        self.same_surface(other) && self.normal.dot(other.normal) > SAME_WAY
    }

    /// Whether it is on the same face of the same surface as another, as a box groups
    /// them, their normals alike within [`SAME_FACE`].
    pub(crate) fn same_face(&self, other: &SpaceContact) -> bool {
        self.same_surface(other) && self.normal.dot(other.normal) > SAME_FACE
    }

    /// Whether it is of the same surface as another: the terrain, or the same placed
    /// model.
    fn same_surface(&self, other: &SpaceContact) -> bool {
        match (self.surface, other.surface) {
            (SpaceSurface::Terrain, SpaceSurface::Terrain) => true,
            (SpaceSurface::Static(a), SpaceSurface::Static(b)) => a.instance == b.instance,
            _ => false,
        }
    }

}

impl SphereTouch<'_> {

    /// Whether it touches an edge or a corner of its triangle on or behind a face the
    /// sphere touches too, of `others`: a triangle of the same surface whose face it
    /// touches, the edge no further in front of it than [`SAME_PLANE`]. That face holds
    /// the sphere, and the edge would push it along it: a wall's two triangles share a
    /// diagonal, over one the sphere is near the other's edge, which would push it down
    /// or up the wall; pressed against a kerb's face below its top, the sphere is near
    /// the top's front edge, which would push it down.
    pub(crate) fn hidden_by_face(&self, others: &[SphereTouch]) -> bool {
        !self.on_face() && others.iter().any(|other| {
            other.on_face()
                && other.contact.same_surface(&self.contact)
                && (self.contact.point - other.contact.point).dot(other.contact.normal) < SAME_PLANE
        })
    }

    /// Whether it touches its triangle's face, rather than an edge or a corner of it.
    fn on_face(&self) -> bool {
        self.contact.normal.dot(self.face_normal).abs() > SAME_WAY
    }

}

/// A shape's contacts, on the stack for most.
pub type SpaceContacts<'a> = SmallVec<[SpaceContact<'a>; 8]>;

/// How far along a ray, `direction` a unit vector, it crosses a triangle, either side,
/// see [`line_triangle`]. None if it misses it, or crosses it behind its origin.
pub(crate) fn ray_triangle(origin: Vec3, direction: Vec3, triangle: [Vec3; 3]) -> Option<f32> {
    line_triangle(origin, direction, triangle).filter(|&distance| distance >= 0.0)
}

/// How far along a line through `origin` it crosses a triangle, either side, in
/// lengths of `direction`, behind `origin` negative: Möller and Trumbore's test. None if
/// it misses it.
pub(crate) fn line_triangle(origin: Vec3, direction: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let edge_b = b - a;
    let edge_c = c - a;
    let across = direction.cross(edge_c);
    let determinant = edge_b.dot(across);
    if determinant.abs() < 1e-9 {
        return None;
    }
    let inverse = 1.0 / determinant;
    let from = origin - a;
    let u = from.dot(across) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let up = from.cross(edge_b);
    let v = direction.dot(up) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    Some(edge_c.dot(up) * inverse)
}

/// Where a sphere touches a triangle, its `normal` its winding's: the point on it nearest
/// the centre, the way out from there, and how deep the sphere is. Under the terrain,
/// whose triangles are one-sided, it is pushed up whatever its depth.
pub(crate) fn sphere_triangle(center: Vec3, radius: f32, triangle: [Vec3; 3], normal: Vec3, surface: SpaceSurface) -> Option<(Vec3, Vec3, f32)> {
    let above = (center - triangle[0]).dot(normal);
    let nearest = nearest_on_triangle(center, triangle);
    if matches!(surface, SpaceSurface::Terrain) && above < 0.0 {
        // Under it: out along its normal, from where the centre is under it if it is.
        let inside = (nearest - center).dot(normal).abs() <= -above + 1e-4;
        let point = if inside { center - normal * above } else { nearest };
        return Some((point, normal, radius - above));
    }
    let away = center - nearest;
    let distance = away.length();
    let way = if distance > 1e-6 {
        away / distance
    } else if above >= 0.0 {
        normal
    } else {
        -normal
    };
    Some((nearest, way, radius - distance))
}

/// The point of a triangle nearest a point, by which of its regions the point is in:
/// a corner's, an edge's, or its face. Ericson's `ClosestPtPointTriangle`.
pub(crate) fn nearest_on_triangle(point: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {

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

    let denominator = 1.0 / (va + vb + vc);
    a + ab * (vb * denominator) + ac * (vc * denominator)

}

/// Where a box, grown by `margin`, is in a triangle, its `normal` its winding's: the
/// way out of it the least deep, then each of its corners within the box, as deep as
/// the box, not grown, must move that way to leave it. See the module's documentation.
///
/// ```text
///        triangle          axis a
///       ╱╲                 ├──┤ triangle's shadow   [low … high]
///      ╱  ╲                       ├──┤ box's shadow  [−r … r]
///     ╲    ╲
///      ╲____╲              back    = r − low      (out to −a)
///                          forward = high + r     (out to +a)
/// ```
pub(crate) fn box_triangle<'a>(cuboid: &SpaceCuboid, margin: f32, triangle: [Vec3; 3], normal: Vec3, surface: SpaceSurface<'a>, out: &mut SpaceContacts<'a>) {

    // 1. The triangle in the box's frame.
    let inverse = cuboid.rotation.inverse();
    let local = triangle.map(|vertex| inverse * (vertex - cuboid.center));
    let own = inverse * normal;
    let grown = cuboid.half + margin;
    let one_sided = matches!(surface, SpaceSurface::Terrain);

    // 2. The way out, the least deep: none if an axis separates them. Its own normal's,
    //    unless another is shallower by FACE_BIAS: its edges may be inside a face of
    //    many triangles, not edges at all. Out of the terrain, one surface, only up.
    let edges = [local[1] - local[0], local[2] - local[1], local[0] - local[2]];
    let crossings = edges.into_iter()
        .flat_map(|edge| [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| edge.cross(axis)))
        .filter_map(Vec3::try_normalize);
    let mut least: Option<(Vec3, f32)> = None;
    let mut face: Option<(Vec3, f32)> = None;
    for (index, axis) in [own, Vec3::X, Vec3::Y, Vec3::Z].into_iter().chain(crossings).enumerate() {
        let reach = grown.dot(axis.abs());
        let (low, high) = shadow(&local, axis);
        let back = reach - low;
        let forward = high + reach;
        if back <= 0.0 || forward <= 0.0 {
            return;
        }
        if one_sided && index > 0 {
            continue;
        }
        for (way, depth) in [(-axis, back), (axis, forward)] {
            if one_sided && way.dot(own) < 0.0 {
                continue;
            }
            if index == 0 && face.is_none_or(|(_, face)| depth < face) {
                face = Some((way, depth));
            }
            if least.is_none_or(|(_, least)| depth < least) {
                least = Some((way, depth));
            }
        }
    }
    let (way, _) = match (face, least) {
        (Some(face), Some(least)) if face.1 <= least.1 + FACE_BIAS => face,
        (_, Some(least)) => least,
        _ => return,
    };

    // 3. Its corners within the box, each as deep as the box must move to leave it.
    let mut inside: Polygon = local.into_iter().collect();
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        let at = grown.dot(axis);
        inside = clip(&inside, axis, -at);
        inside = clip(&inside, -axis, -at);
    }
    let reach = cuboid.half.dot(way.abs());
    for point in inside {
        out.push(SpaceContact {
            point: cuboid.center + cuboid.rotation * point,
            normal: cuboid.rotation * way,
            depth: point.dot(way) + reach,
            surface,
        });
    }

}

/// Points' shadow on an axis: their least and their most along it.
fn shadow(points: &[Vec3], axis: Vec3) -> (f32, f32) {
    points.iter()
        .map(|point| point.dot(axis))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), along| (low.min(along), high.max(along)))
}

/// A convex polygon, at most a triangle cut by a box's 6 planes, so it never leaves the
/// stack.
type Polygon = SmallVec<[Vec3; 9]>;

/// What of a convex polygon lies on the side of a plane its normal points to, the plane
/// `normal · p = at`: a convex polygon, with one more vertex at most.
fn clip(polygon: &[Vec3], normal: Vec3, at: f32) -> Polygon {
    let mut clipped = Polygon::new();
    for (index, &from) in polygon.iter().enumerate() {
        let to = polygon[(index + 1) % polygon.len()];
        let from_side = from.dot(normal) - at;
        let to_side = to.dot(normal) - at;
        if from_side >= 0.0 {
            clipped.push(from);
        }
        if (from_side >= 0.0) != (to_side >= 0.0) {
            clipped.push(from.lerp(to, from_side / (from_side - to_side)));
        }
    }
    clipped
}

/// [`MANIFOLD`] of these contacts at most, those spanning the most of them: the
/// deepest, the one furthest from it, the one furthest from the line between, then the
/// one furthest from their middle.
pub(crate) fn spanning<'a>(
    contacts: &[SpaceContact<'a>],
) -> SmallVec<[SpaceContact<'a>; MANIFOLD]> {

    let mut kept: SmallVec<[SpaceContact<'a>; MANIFOLD]> = SmallVec::new();
    if contacts.len() <= MANIFOLD {
        kept.extend(contacts.iter().copied());
        return kept;
    }

    let deepest = furthest(contacts, |contact| contact.depth);
    let far = furthest(contacts, |contact| contact.point.distance_squared(deepest.point));
    let line = far.point - deepest.point;
    let off = furthest(contacts, |contact| (contact.point - deepest.point).cross(line).length_squared());
    let middle = (deepest.point + far.point + off.point) / 3.0;
    let last = furthest(contacts, |contact| contact.point.distance_squared(middle));

    for contact in [deepest, far, off, last] {
        if !kept.iter().any(|kept| kept.point.distance_squared(contact.point) < 1e-8) {
            kept.push(contact);
        }
    }
    kept

}

/// The contact scoring the most, of some.
fn furthest<'a>(
    contacts: &[SpaceContact<'a>],
    score: impl Fn(&SpaceContact) -> f32,
) -> SpaceContact<'a> {
    contacts.iter()
        .copied()
        .max_by(|a, b| score(a).total_cmp(&score(b)))
        .expect("contacts to choose from")
}

/// Keep [`KEPT_CONTACTS`] of these contacts at most, the deepest: those left out are the
/// shallowest, what a shape only nears, which it meets next if it goes on.
pub(crate) fn keep_deepest(contacts: &mut SpaceContacts) {
    if contacts.len() > KEPT_CONTACTS {
        contacts.sort_unstable_by(|a, b| b.depth.total_cmp(&a.depth));
        contacts.truncate(KEPT_CONTACTS);
    }
}
