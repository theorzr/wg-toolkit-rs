//! What a shell does to a vehicle, as the vehicle shows it and its shooter learns it:
//! where it hits it, the effect there, and the hit's flags, see [`ShellHit`], then what
//! the vehicle took of it, see [`ShellHitResult`].

use bitflags::bitflags;
use glam::Vec3;

use wgtk::app::entity::EntityId;

use crate::base::ballistics::impact::{ShellImpact, ShellExplosion, ShellOutcome};
use crate::game::collision::VehicleIntersection;
use crate::base::ballistics::shot::Shot;
use crate::game::schema;


/// The `VEHICLE_HIT_FLAGS` of a shell piercing a vehicle, as captured: a direct
/// projectile, through armour and a module.
const PIERCED_HIT_FLAGS: VehicleHitFlags = VehicleHitFlags::DIRECT
    .union(VehicleHitFlags::MODULE_PIERCED)
    .union(VehicleHitFlags::ARMOR_PIERCED);


bitflags! {

    /// What a shell did to a vehicle, as its shooter's client learns it, numbered as the
    /// clients know it, `VEHICLE_HIT_FLAGS`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct VehicleHitFlags: u32 {
        /// The vehicle was killed.
        const VEHICLE_KILLED = 0x1;
        /// It ricocheted.
        const RICOCHET = 0x8;
        /// It pierced the vehicle's own armour,
        /// `MATERIAL_WITH_POSITIVE_DF_PIERCED_BY_PROJECTILE`.
        const ARMOR_PIERCED = 0x10;
        /// The vehicle's own armour stopped it,
        /// `MATERIAL_WITH_POSITIVE_DF_NOT_PIERCED_BY_PROJECTILE`.
        const ARMOR_NOT_PIERCED = 0x20;
        /// It pierced a screen, `ARMOR_WITH_ZERO_DF_PIERCED_BY_PROJECTILE`.
        const SCREEN_PIERCED = 0x40;
        /// A screen stopped it, `ARMOR_WITH_ZERO_DF_NOT_PIERCED_BY_PROJECTILE`.
        const SCREEN_NOT_PIERCED = 0x80;
        /// It pierced a module, `DEVICE_PIERCED_BY_PROJECTILE`.
        const MODULE_PIERCED = 0x100;
        /// Its explosion pierced the vehicle's own armour,
        /// `MATERIAL_WITH_POSITIVE_DF_PIERCED_BY_EXPLOSION`.
        const ARMOR_PIERCED_BY_EXPLOSION = 0x2000;
        /// It hit as a projectile, `ATTACK_IS_DIRECT_PROJECTILE`.
        const DIRECT = 0x100000;
        /// It exploded beside the vehicle, `ATTACK_IS_EXTERNAL_EXPLOSION`.
        const EXTERNAL_EXPLOSION = 0x200000;
        /// It started stunning the vehicle's crew.
        const STUN_STARTED = 0x400000;
    }

}

/// What a shell does at the point it hits a vehicle, as the clients show it, numbered
/// as they know it, `VEHICLE_HIT_EFFECT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleHitEffect {
    /// It pierced, without damage: a screen.
    ArmorPiercedNoDamage = 0,
    /// It ricocheted, for good.
    FinalRicochet = 2,
    /// It didn't pierce.
    ArmorNotPierced = 3,
    /// It pierced.
    ArmorPierced = 4,
}


/// What a shell does to a vehicle, see the module's documentation.
#[derive(Debug)]
pub struct ShellHit {
    /// Where it hits: where it pierces, stops or ricochets, or where its explosion beside
    /// the vehicle reaches its armour.
    pub hit: VehicleIntersection,
    /// Whether it exploded beside the vehicle, not on it.
    pub beside: bool,
    /// What it does at the point it hits.
    pub effect: VehicleHitEffect,
    /// What it does for the shooter, the kill aside.
    pub flags: VehicleHitFlags,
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
    /// What the shell did to it, the kill and the stun included.
    pub flags: VehicleHitFlags,
}

impl ShellHitResult {

    /// A vehicle the shell's explosion stunned without damaging it.
    pub fn stunned(entity_id: EntityId) -> Self {
        Self {
            entity_id,
            dealt: 0,
            flags: VehicleHitFlags::EXTERNAL_EXPLOSION.union(VehicleHitFlags::STUN_STARTED),
        }
    }

}

impl ShellHit {

    /// A shell's impact on a vehicle, by its outcome on the armour it hit.
    pub fn of_impact(impact: &ShellImpact) -> Self {

        let main = impact.hit.material.is_some_and(|material| material.is_main_armor());
        let (effect, flags) = match impact.outcome {
            ShellOutcome::Pierced => (VehicleHitEffect::ArmorPierced, PIERCED_HIT_FLAGS),
            ShellOutcome::Ricochet => (
                VehicleHitEffect::FinalRicochet,
                VehicleHitFlags::DIRECT | VehicleHitFlags::RICOCHET,
            ),
            ShellOutcome::Screens => (
                VehicleHitEffect::ArmorPiercedNoDamage,
                VehicleHitFlags::DIRECT | VehicleHitFlags::SCREEN_PIERCED,
            ),
            ShellOutcome::NotPierced => {
                let stopped = if main {
                    VehicleHitFlags::ARMOR_NOT_PIERCED
                } else {
                    VehicleHitFlags::SCREEN_NOT_PIERCED
                };
                let exploded = if impact.damage > 0.0 {
                    VehicleHitFlags::ARMOR_PIERCED_BY_EXPLOSION
                } else {
                    VehicleHitFlags::empty()
                };
                (VehicleHitEffect::ArmorNotPierced, VehicleHitFlags::DIRECT | stopped | exploded)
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

        let exploded = if explosion.damage > 0.0 {
            VehicleHitFlags::ARMOR_PIERCED_BY_EXPLOSION
        } else {
            VehicleHitFlags::empty()
        };

        Self {
            hit: explosion.hit,
            beside: true,
            effect: VehicleHitEffect::ArmorNotPierced,
            flags: VehicleHitFlags::EXTERNAL_EXPLOSION | exploded,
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
        self.effect == VehicleHitEffect::ArmorPierced
    }

    /// Its `VEHICLE_HIT_POINT`, its segment encoded over the hit part's `bounds` with
    /// `context`: its effect for `showDamageFromShot`, a sticker id for
    /// `damageStickers`. Its params are as `HitParamsEncoder` encodes them.
    pub fn point(&self, shot: &Shot, bounds: [Vec3; 2], context: u8) -> schema::HitPoint {
        let def = &shot.def;
        let params = ((def.caliber * 10.0) as u32 & 0xFFFF) << 8 | u32::from(def.kind_index & 15) << 4 | self.effect as u32;
        schema::HitPoint {
            networkID: 0,
            segment: self.hit.encode_segment(bounds, context),
            params,
        }
    }

}
