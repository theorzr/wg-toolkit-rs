//! What the clients are told of a shell hitting a vehicle, made from its [`ShellImpact`]: where it hits, for every one
//! to show it, see [`HitPoint`], and what it did, for its shooter, see [`VehicleHitFlags`] and [`ShotResult`].

use bitflags::bitflags;
use glam::Vec3;

use wgtk::app::entity::EntityId;
use wgtk::script_dict;

use super::ballistics::impact::{ShellImpact, ShellOutcome};
use super::ballistics::shot::Shot;
use super::shell::NO_PREFAB_EFFECTS;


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
        /// It started a fire.
        const FIRE_STARTED = 0x4;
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
        /// It destroyed a track, `CHASSIS_DAMAGED_BY_PROJECTILE`: its shooter's crew says so.
        const TRACK_DESTROYED = 0x800;
        /// It destroyed the gun, `GUN_DAMAGED_BY_PROJECTILE`: its shooter's crew says so.
        const GUN_DESTROYED = 0x1000;
        /// Its explosion pierced the vehicle's own armour,
        /// `MATERIAL_WITH_POSITIVE_DF_PIERCED_BY_EXPLOSION`.
        const ARMOR_PIERCED_BY_EXPLOSION = 0x2000;
        /// Its explosion destroyed a track, `CHASSIS_DAMAGED_BY_EXPLOSION`.
        const TRACK_DESTROYED_BY_EXPLOSION = 0x20000;
        /// Its explosion destroyed the gun, `GUN_DAMAGED_BY_EXPLOSION`.
        const GUN_DESTROYED_BY_EXPLOSION = 0x40000;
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


/// What a vehicle alive took of a shell, and what its shooter's client learns of it, in
/// one `ShotResult` per vehicle for each shell.
#[derive(Debug, Clone, Copy)]
pub struct ShellHitResult {
    /// The vehicle.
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

impl VehicleHitFlags {

    /// What a shell's impact does for its shooter, the kill, the stun and the modules destroyed aside.
    pub fn of_impact(impact: &ShellImpact) -> Self {

        let main = impact.hit.material.is_some_and(|material| material.is_main_armor());
        let exploded =
            if impact.exploded && impact.damage > 0.0 {
                Self::ARMOR_PIERCED_BY_EXPLOSION
            } else {
                Self::empty()
            };

        match impact.outcome {
            ShellOutcome::Pierced => PIERCED_HIT_FLAGS,
            ShellOutcome::Ricochet => Self::DIRECT | Self::RICOCHET,
            ShellOutcome::Screens => Self::DIRECT | Self::SCREEN_PIERCED,
            ShellOutcome::NotPierced if main => Self::DIRECT | Self::ARMOR_NOT_PIERCED | exploded,
            ShellOutcome::NotPierced => Self::DIRECT | Self::SCREEN_NOT_PIERCED | exploded,
            ShellOutcome::Beside => Self::EXTERNAL_EXPLOSION | exploded,
        }

    }

}

impl VehicleHitEffect {

    /// What a shell's impact does where it hits.
    pub fn of_impact(impact: &ShellImpact) -> Self {
        match impact.outcome {
            ShellOutcome::Pierced => Self::ArmorPierced,
            ShellOutcome::Ricochet => Self::FinalRicochet,
            ShellOutcome::Screens => Self::ArmorPiercedNoDamage,
            ShellOutcome::NotPierced |
            ShellOutcome::Beside => Self::ArmorNotPierced,
        }
    }

}

script_dict! {
    /// `VEHICLE_HIT_POINT`: where a shell hit a vehicle.
    #[derive(Debug, Clone)]
    pub struct HitPoint {
        /// The game object hit, 0 for the vehicle itself.
        pub networkID: u32,
        /// Encoded over the hit part's bounds, see `VehicleIntersection::encode_segment`.
        pub segment: u64,
        /// What it did there, as `HitParamsEncoder` encodes it.
        pub params: u32,
    }
}

impl HitPoint {

    /// The one that the clients play a shell's impact from, its segment encoded over the hit part's `bounds` with its
    /// effect, for `showDamageFromShot`.
    pub fn of_impact(shot: &Shot, impact: &ShellImpact, bounds: [Vec3; 2]) -> Self {
        Self::new(shot, impact, bounds, VehicleHitEffect::of_impact(impact) as u8)
    }

    /// The sticker that a shell leaves on the armour it hit, for `damageStickers`, if it
    /// leaves one: its `armorPierced` one where it pierced, its `armorResisted` one where
    /// it didn't, a ricochet or a screen it pierced included, as the client shows both
    /// with its `armorResisted` effects, and none beside the vehicle. Its params also have the
    /// shell's prefab effects, as `setDamageSticker` adds them, which the clients choose the mark by.
    pub fn sticker(shot: &Shot, impact: &ShellImpact, bounds: [Vec3; 2]) -> Option<Self> {

        if impact.is_beside() {
            return None;
        }

        let sticker = if impact.is_pierced() { shot.def.pierced_sticker } else { shot.def.resisted_sticker }?;
        let prefab_effects_index = shot.def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS);

        let mut hit_point = Self::new(shot, impact, bounds, sticker & 0x7F);
        hit_point.params |= u32::from(prefab_effects_index) << 24;
        Some(hit_point)

    }

    /// One of a shell's impact, its segment encoded over the hit part's `bounds` with
    /// `context`. Its params are as `HitParamsEncoder` encodes them.
    fn new(shot: &Shot, impact: &ShellImpact, bounds: [Vec3; 2], context: u8) -> Self {
        let def = &shot.def;
        let effect = VehicleHitEffect::of_impact(impact);
        let params = ((def.caliber * 10.0) as u32 & 0xFFFF) << 8 | u32::from(def.kind_index & 15) << 4 | effect as u32;
        Self {
            networkID: 0,
            segment: impact.hit.encode_segment(bounds, context),
            params,
        }
    }

}

script_dict! {
    /// What a shell did to a vehicle, as its shooter sees it.
    #[derive(Debug, Clone)]
    pub struct ShotResult {
        /// The gun installation that fired it.
        pub gunInstallationIndex: u8,
        /// What it did, `VEHICLE_HIT_FLAGS`.
        pub hitFlags: u32,
        /// The vehicle it hit.
        pub vehicleID: EntityId,
    }
}


#[cfg(test)]
mod tests {

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use crate::base::battle::ballistics::fixture::{material, plate, shot, vehicle};
    use crate::res::item_def::ShellKind;

    use super::*;

    /// As the real server sent them for a 105 mm APCR shell: its prefab effects are in its sticker's params only.
    #[test]
    fn stickers_have_prefab_effects() {

        let mut def = shot(ShellKind::ArmorPiercingCr, 105.0, 300.0);
        def.pierced_sticker = Some(7);
        def.prefab_effects_index = Some(3);

        let point = Vec3::Z;
        let velocity = Vec3::NEG_Z * def.speed;
        let bounds = [Vec3::splat(-5.0), Vec3::splat(5.0)];
        let (collision, transforms) = vehicle(vec![plate(1.0, material(100.0, true))]);
        let mut rng = StdRng::seed_from_u64(1);
        let impact = ShellImpact::new(&def, 100.0, 1.0, point, velocity, &collision, &transforms, &mut rng).unwrap();

        let mut shot = Shot::new(1, def, point, velocity);
        let sticker = HitPoint::sticker(&shot, &impact, bounds).unwrap();
        assert_eq!(HitPoint::of_impact(&shot, &impact, bounds).params, 268868);
        assert_eq!((sticker.params, sticker.segment & 0xFF), (50600516, 7));

        // Without any, the clients are told so: 0 would be a HEAT shell's.
        shot.def.prefab_effects_index = None;
        let sticker = HitPoint::sticker(&shot, &impact, bounds).unwrap();
        assert_eq!(sticker.params >> 24, 255);

    }

}
