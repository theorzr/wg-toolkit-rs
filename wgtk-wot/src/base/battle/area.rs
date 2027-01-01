//! What broke of a battle's destructibles, as the clients are told: each chunk of the
//! map that has some has a [`AreaDestructibles`] entity, listing those broken in
//! it, by kind.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f32::consts::PI;

use tracing::{info, warn};
use glam::Vec3;

use wgtk::app::base::{Ctx, Entity, EntityInit, Registration, SpaceKey, Visibility};
use wgtk::space::destructible::DestructibleKind;
use wgtk::app::entity::{EntityRef, Property};
use wgtk::space::statics::Statics;

use crate::base::BaseState;

use super::physics::{wrap_angle, DestructibleBreakage, DestructiblePiece, World};
use super::Battle;


/// How far from the middle of its chunk a [`AreaDestructibles`] entity is, in
/// metres. `RADIUS_FOR_LOCATION_AD` in the client's `DestructiblesCache.pyc`.
const AREA_OFFSET: f32 = 4.5;
/// How fast a vehicle goes for each step of a column's fall speed, in m/s, of 3 at
/// most. Fitted: the captured Pershing knocked down lamp posts at 5.5 and 12 m/s, which
/// fell at 2 and 3.
const FALL_SPEED_STEP: f32 = 2.5;


/// The destructibles' entities of a battle's chunks, see the module's documentation.
#[derive(Debug)]
pub struct DestructibleAreas {
    /// Each chunk's, by its id.
    areas: HashMap<u16, Area>,
}

/// A chunk's destructibles entity, and what it lists as broken.
#[derive(Debug)]
struct Area {
    /// Its `AreaDestructibles` entity, near the chunk's middle, see
    /// [`AREA_OFFSET`].
    entity: EntityRef<AreaDestructibles>,
    /// Its `destroyedModules`: each structure's module broken, by its index in the
    /// chunk, big-endian, then the module and whether a shot broke it.
    modules: Vec<[u8; 3]>,
    /// Its `destroyedFragiles`: each fragile broken, by its index, then whether a shot
    /// broke it.
    fragiles: Vec<[u8; 3]>,
    /// Its `fallenColumns`: each column knocked down, by its index, then the way it
    /// fell and how fast, see [`FALL_SPEED_STEP`].
    columns: Vec<[u8; 3]>,
    /// Its `fallenTrees`: each tree knocked down, by its index, then how far it may tip
    /// on 16 bits, then the way it fell and how fast, as columns do, see
    /// [`DestructibleFall`]: `encodeFallenTree` in the client's `DestructiblesCache.pyc`.
    ///
    /// [`DestructibleFall`]: crate::base::battle::physics::DestructibleFall
    trees: Vec<[u8; 5]>,
}

impl DestructibleAreas {

    /// The destructibles' entity of each chunk of a battle's space that has some, created
    /// right away, as the real server does.
    pub fn new(ctx: &mut Ctx<Battle>, space: SpaceKey, statics: &Statics) -> Self {

        let chunk_ids: BTreeSet<u16> = statics.destructibles()
            .map(|(_, destructible)| destructible.chunk_id)
            .collect();

        let mut areas = HashMap::new();
        for chunk_id in chunk_ids {

            let entity = ctx.create(AreaDestructibles);
            ctx.enter_space(entity, space, EntityInit {
                position: area_position(chunk_id),
                visibility: Visibility::Always,
                ..EntityInit::default()
            });

            areas.insert(chunk_id, Area {
                entity,
                modules: Vec::new(),
                fragiles: Vec::new(),
                columns: Vec::new(),
                trees: Vec::new(),
            });

        }

        Self { areas }

    }

    /// How many chunks have destructibles.
    pub fn len(&self) -> usize {
        self.areas.len()
    }

    /// Tell the clients of this battle what broke, rammed or shot, in its `world`, which
    /// falls its trees: each list once, however much of it broke, a house bringing down
    /// a dozen modules at once.
    pub fn show(
        &mut self,
        ctx: &mut Ctx<Battle>,
        breakages: impl IntoIterator<Item = DestructibleBreakage>,
        world: &World,
    ) {
        let mut broken = HashSet::new();
        for breakage in breakages {
            if let Some(list) = self.record(ctx.me(), breakage, world) {
                broken.insert(list);
            }
        }
        for (chunk_id, kind) in broken {
            self.areas[&chunk_id].show(ctx, kind);
        }
    }

    /// List a destructible broken in its chunk's entity, encoded as its kind is, see
    /// [`AreaDestructibles`], a tree as it falls in `world`: the list it
    /// changed, by its chunk's id and its kind.
    fn record(
        &mut self,
        battle: EntityRef<Battle>,
        breakage: DestructibleBreakage,
        world: &World,
    ) -> Option<(u16, DestructibleKind)> {

        let Some(area) = self.areas.get_mut(&breakage.piece.chunk_id) else {
            warn!(
                %battle,
                chunk_id = breakage.piece.chunk_id,
                index = breakage.piece.index,
                "Failed to tell of a destructible broken out of the areas",
            );
            return None;
        };

        let [high, low] = breakage.piece.index.to_be_bytes();
        match breakage.kind {
            DestructibleKind::Fragile => {
                area.fragiles.push([high, low, u8::from(breakage.shot)]);
            }
            DestructibleKind::FallingAtom => {
                let fall = ((breakage.speed / FALL_SPEED_STEP) as u8).min(3);
                area.columns.push([high, low, (pack_angle(breakage.yaw, 6) as u8) << 2 | fall]);
            }
            DestructibleKind::Tree => {
                let Some(fall) = world.tree_fall(breakage.piece) else {
                    warn!(
                        %battle,
                        chunk_id = breakage.piece.chunk_id,
                        index = breakage.piece.index,
                        "Failed to tell of a tree broken without its fall",
                    );
                    return None;
                };
                let [limit_high, limit_low] = pack_angle(fall.limit, 16).to_be_bytes();
                area.trees.push([high, low, limit_high, limit_low, (pack_angle(fall.yaw, 6) as u8) << 2 | fall.speed]);
            }
            DestructibleKind::Structure => {
                let module = breakage.piece.module.unwrap_or_default();
                area.modules.push([high, low, (module & 0x7f) << 1 | u8::from(breakage.shot)]);
            }
        }

        info!(
            %battle,
            chunk_id = breakage.piece.chunk_id,
            index = breakage.piece.index,
            kind = ?breakage.kind,
            module = ?breakage.piece.module,
            shot = breakage.shot,
            "Broke a destructible",
        );
        Some((breakage.piece.chunk_id, breakage.kind))

    }

}

impl Area {

    /// Tell the clients its list of destructibles of a kind broken.
    fn show(&self, ctx: &mut Ctx<Battle>, kind: DestructibleKind) {
        match kind {
            DestructibleKind::Fragile => ctx.set(self.entity, AreaDestructibles::DESTROYED_FRAGILES, self.fragiles.clone()),
            DestructibleKind::FallingAtom => ctx.set(self.entity, AreaDestructibles::FALLEN_COLUMNS, self.columns.clone()),
            DestructibleKind::Structure => ctx.set(self.entity, AreaDestructibles::DESTROYED_MODULES, self.modules.clone()),
            DestructibleKind::Tree => ctx.set(self.entity, AreaDestructibles::FALLEN_TREES, self.trees.clone()),
        }
    }

}

/// A piece as an explosion lists it, see `explodeProjectile`: none of an index the code
/// has no room for.
pub fn explosion_obstacle(piece: DestructiblePiece) -> Option<u32> {
    let index = u8::try_from(piece.index).ok()?;
    Some(u32::from(piece.chunk_id) << 16 | u32::from(index) << 8 | u32::from(piece.module.unwrap_or(0)))
}

/// The position of a chunk's [`AreaDestructibles`] entity: near the middle of the chunk,
/// where the client looks for it, `areaDestructiblesPositionFromChunkID` in its
/// `DestructiblesCache.pyc`.
fn area_position(chunk_id: u16) -> Vec3 {
    let x = i32::from(chunk_id >> 8) - 127;
    let z = i32::from(chunk_id & 0xff) - 127;
    let angle = PI / 10.0 * (x + z) as f32;
    Vec3::new(
        x as f32 * 100.0 + 50.0 + AREA_OFFSET * angle.cos(),
        0.0,
        z as f32 * 100.0 + 50.0 + AREA_OFFSET * angle.sin(),
    )
}

/// An angle on `bits` bits, as the client's `packAngleToUint`: from -π to π over 0 to its
/// most. Fitted on 6 bits: the two lamp posts the captured Pershing knocked down fell its
/// way, within 0.25 rad, read so; on 16, the captured trees tip 69° to 103°, read so,
/// big-endian.
fn pack_angle(angle: f32, bits: u32) -> u16 {
    let most = ((1u32 << bits) - 1) as f32;
    ((wrap_angle(angle) + PI) / (2.0 * PI) * most).round() as u16
}

/// A map chunk's destructibles, those destroyed in it, each encoded as the client's
/// `DestructiblesCache.pyc` does: its index in the chunk, high byte first, then what its
/// kind tells, see the client's `AreaDestructibles.pyc`.
#[derive(Debug)]
pub struct AreaDestructibles;

impl Entity for AreaDestructibles {

    type State = BaseState;

    const NAME: &'static str = "AreaDestructibles";

    fn register(entity: &mut Registration<Self>) {
        entity
            .property(Self::DESTROYED_MODULES)
            .property(Self::DESTROYED_FRAGILES)
            .property(Self::FALLEN_COLUMNS)
            .property(Self::FALLEN_TREES);
    }

}

impl AreaDestructibles {
    /// Its broken modules.
    pub const DESTROYED_MODULES: Property<Self, Vec<[u8; 3]>> = Property::new("destroyedModules");
    /// Its broken fragile objects.
    pub const DESTROYED_FRAGILES: Property<Self, Vec<[u8; 3]>> = Property::new("destroyedFragiles");
    /// Its fallen columns.
    pub const FALLEN_COLUMNS: Property<Self, Vec<[u8; 3]>> = Property::new("fallenColumns");
    /// Its fallen trees.
    pub const FALLEN_TREES: Property<Self, Vec<[u8; 5]>> = Property::new("fallenTrees");
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn packs_a_fallen_tree_as_the_real_server() {

        // The first tree the captured battle's server felled could tip 87°, packed so.
        assert_eq!(pack_angle(1.519_67, 16).to_be_bytes(), [189, 234]);

    }

}
