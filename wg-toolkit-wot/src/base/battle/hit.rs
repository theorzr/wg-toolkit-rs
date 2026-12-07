//! What a shell does to a vehicle, as the vehicle shows it and its shooter learns it:
//! where it hits it, the effect there, and the hit's flags, see [`ShellHit`], then what
//! the vehicle took of it, see [`ShellHitResult`].

use glam::Vec3;

use wgtk::app::entity::EntityId;

use crate::base::ballistics::impact::{ShellImpact, ShellExplosion, ShellOutcome};
use crate::game::collision::VehicleIntersection;
use crate::base::ballistics::shot::Shot;
use crate::game::schema;


/// `VEHICLE_HIT_FLAGS` of a shell piercing a vehicle, as captured: a direct projectile,
/// through armour and a module.
const HIT_FLAGS_PIERCED: u32 = HIT_FLAG_DIRECT | 0x100 | 0x10;
/// `VEHICLE_HIT_FLAGS`: a direct projectile, an explosion beside the vehicle, a
/// ricochet, armour of the vehicle's own, then a screen, not pierced, a screen pierced,
/// the vehicle's own armour pierced by an explosion, the vehicle killed, and its crew's
/// stun started.
const HIT_FLAG_DIRECT: u32 = 0x100000;
const HIT_FLAG_EXTERNAL_EXPLOSION: u32 = 0x200000;
const HIT_FLAG_RICOCHET: u32 = 0x8;
const HIT_FLAG_ARMOR_NOT_PIERCED: u32 = 0x20;
const HIT_FLAG_SCREEN_NOT_PIERCED: u32 = 0x80;
const HIT_FLAG_SCREEN_PIERCED: u32 = 0x40;
const HIT_FLAG_ARMOR_PIERCED_BY_EXPLOSION: u32 = 0x2000;
pub const HIT_FLAG_VEHICLE_KILLED: u32 = 1;
pub const HIT_FLAG_STUN_STARTED: u32 = 0x400000;
/// `VEHICLE_HIT_EFFECT`.
const HIT_EFFECT_ARMOR_PIERCED_NO_DAMAGE: u8 = 0;
const HIT_EFFECT_FINAL_RICOCHET: u8 = 2;
const HIT_EFFECT_ARMOR_NOT_PIERCED: u8 = 3;
const HIT_EFFECT_ARMOR_PIERCED: u8 = 4;


/// What a shell does to a vehicle, see the module's documentation.
#[derive(Debug)]
pub struct ShellHit {
    /// Where it hits: where it pierces, stops or ricochets, or where its explosion beside
    /// the vehicle reaches its armour.
    pub hit: VehicleIntersection,
    /// Whether it exploded beside the vehicle, not on it.
    pub beside: bool,
    /// The `VEHICLE_HIT_EFFECT` of the point it hits.
    pub effect: u8,
    /// Its `VEHICLE_HIT_FLAGS` for the shooter, the kill aside.
    pub flags: u32,
    /// Its damage, before its spread.
    pub damage: f32,
}

/// What a vehicle alive took of a shell, and what its shooter's client learns of it, in
/// one `ShotResult` per vehicle for each shell.
#[derive(Debug, Clone, Copy)]
pub struct ShellHitResult {
    pub entity_id: EntityId,
    /// The damage it took, after its spread.
    pub dealt: i64,
    /// Its `VEHICLE_HIT_FLAGS`, the kill and the stun included.
    pub flags: u32,
}

impl ShellHitResult {

    /// A vehicle the shell's explosion stunned without damaging it.
    pub fn stunned(entity_id: EntityId) -> Self {
        Self {
            entity_id,
            dealt: 0,
            flags: HIT_FLAG_EXTERNAL_EXPLOSION | HIT_FLAG_STUN_STARTED,
        }
    }

}

impl ShellHit {

    /// A shell's impact on a vehicle, by its outcome on the armour it hit.
    pub fn of_impact(impact: &ShellImpact) -> Self {

        let main = impact.hit.material.is_some_and(|material| material.is_main_armor());
        let (effect, flags) = match impact.outcome {
            ShellOutcome::Pierced => (HIT_EFFECT_ARMOR_PIERCED, HIT_FLAGS_PIERCED),
            ShellOutcome::Ricochet => (HIT_EFFECT_FINAL_RICOCHET, HIT_FLAG_DIRECT | HIT_FLAG_RICOCHET),
            ShellOutcome::Screens => (HIT_EFFECT_ARMOR_PIERCED_NO_DAMAGE, HIT_FLAG_DIRECT | HIT_FLAG_SCREEN_PIERCED),
            ShellOutcome::NotPierced => {
                let stopped = if main { HIT_FLAG_ARMOR_NOT_PIERCED } else { HIT_FLAG_SCREEN_NOT_PIERCED };
                let exploded = if impact.damage > 0.0 { HIT_FLAG_ARMOR_PIERCED_BY_EXPLOSION } else { 0 };
                (HIT_EFFECT_ARMOR_NOT_PIERCED, HIT_FLAG_DIRECT | stopped | exploded)
            }
        };

        Self {
            hit: impact.hit,
            beside: false,
            effect,
            flags,
            damage: impact.damage,
        }
        
    }

    /// An HE shell's explosion beside a vehicle.
    pub fn of_explosion(explosion: &ShellExplosion) -> Self {
        let exploded = if explosion.damage > 0.0 { HIT_FLAG_ARMOR_PIERCED_BY_EXPLOSION } else { 0 };
        Self {
            hit: explosion.hit,
            beside: true,
            effect: HIT_EFFECT_ARMOR_NOT_PIERCED,
            flags: HIT_FLAG_EXTERNAL_EXPLOSION | exploded,
            damage: explosion.damage,
        }
    }

    /// The sticker it leaves on the armour it hit, if its shell leaves one: its
    /// `armorPierced` one where it pierced, its `armorResisted` one where it didn't, a
    /// ricochet or a screen it pierced included, as the client shows both with its
    /// `armorResisted` effects, and none beside the vehicle. As `encodeStickerIdData`
    /// encodes it (not parametrized: no prefab effects).
    pub fn sticker(&self, shot: &Shot, bounds: [Vec3; 2]) -> Option<schema::HitPoint> {
        if self.beside {
            return None;
        }
        let sticker = if self.pierced() { shot.def.pierced_sticker } else { shot.def.resisted_sticker }?;
        Some(self.point(shot, bounds, sticker & 0x7F))
    }

    /// Whether it pierced the vehicle's armour, leaving its pierced sticker, see
    /// [`Self::sticker`].
    pub fn pierced(&self) -> bool {
        self.effect == HIT_EFFECT_ARMOR_PIERCED
    }

    /// Its `VEHICLE_HIT_POINT`, its segment encoded over the hit part's `bounds` with
    /// `context`: its effect for `showDamageFromShot`, a sticker id for
    /// `damageStickers`. Its params are as `HitParamsEncoder` encodes them.
    pub fn point(&self, shot: &Shot, bounds: [Vec3; 2], context: u8) -> schema::HitPoint {
        let def = &shot.def;
        let params = ((def.caliber * 10.0) as u32 & 0xFFFF) << 8 | u32::from(def.kind_index & 15) << 4 | u32::from(self.effect);
        schema::HitPoint {
            networkID: 0,
            segment: self.hit.encode_segment(bounds, context),
            params,
        }
    }

}
