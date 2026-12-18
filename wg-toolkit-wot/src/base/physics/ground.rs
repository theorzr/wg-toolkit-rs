//! The kind of ground a hull drives on ([`ground_at`]): firm, medium or soft, as the
//! terrain is painted, or firm on a static model, which its drive's turning speed and
//! rolling friction follow. What it stands on and what stops it, the terrain and the
//! static models alike, is the space's, see "Contacts" in `wgtk::space` and the `body`
//! module.

use glam::{Vec2, Vec3};

use wgtk::space::terrain::GroundKind;
use wgtk::space::statics::StaticBodyKind;
use wgtk::space::Space;


/// The ground the vehicle drives on where the terrain gives none, or off it. Measured:
/// on Graf Zeppelin's unpainted cells, a third of its drive, the Pershing turned 1.18
/// times as fast as on its medium ones, its firm ground's ratio to medium.
const DEFAULT_GROUND: GroundKind = GroundKind::Firm;

/// The ground the vehicle drives on a static model, a bridge's deck or a house's floor:
/// firm, whatever the terrain under it is painted. From the game: `material_kinds.xml`
/// gives a `ground_strength` to none of the materials static models are of, stone, wood
/// or metal, only to dirt, oil and black sand, soft.
const STATIC_GROUND: GroundKind = GroundKind::Firm;

/// How far above or below a position, in metres, a static model's face up may be for a
/// vehicle there to drive on it. Our choice: about as far as its springs reach.
const STATIC_GROUND_REACH: f32 = 0.5;

/// The least a face's normal points up for a vehicle to drive on it, its cosine with the
/// vertical. Our choice: up to 60° steep.
const STATIC_GROUND_UP: f32 = 0.5;


/// The kind of ground at a position: [`STATIC_GROUND`] on a static model's face up, of
/// what vehicles drive on, within [`STATIC_GROUND_REACH`] of it, else the terrain's, else
/// [`DEFAULT_GROUND`]: how it holds the vehicle back and how fast it turns there.
pub fn ground_at(space: &Space, position: Vec3) -> GroundKind {

    let point = Vec2::new(position.x, position.z);
    let on_static = [StaticBodyKind::Solid, StaticBodyKind::Ramp].into_iter()
        .flat_map(|kind| space.statics.triangles_at(kind, point))
        .any(|(triangle, height)| {
            !triangle.vehicles_pass
                && triangle.normal.y >= STATIC_GROUND_UP
                && (height - position.y).abs() <= STATIC_GROUND_REACH
        });

    if on_static {
        return STATIC_GROUND;
    }

    space.terrain.ground_at(position.x, position.z)
        .filter(|&ground| ground != GroundKind::None)
        .unwrap_or(DEFAULT_GROUND)

}
