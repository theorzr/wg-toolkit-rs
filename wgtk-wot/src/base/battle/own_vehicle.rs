//! What only the client driving a vehicle knows of it, see [`OwnVehicle`], and where the server has
//! its gun aim, see [`GunMarkerComponent`].

use glam::Vec3;

use wgtk::app::entity::{ClientMethod, EntityId, Method, Property};
use wgtk::app::base::{Component, Registration};
use wgtk::script_dict;

use crate::res::item_def::{AimingDef, ShotDef};

use super::consumable::{Consumable, ConsumableStage, Consumables};
use super::efficiency::{BattleEvent, BattleEventsSummary};
use super::firing::dual::{DualGunState, DualGunStatus};
use super::module::{ModuleRepair, VehicleDamageInfo};
use super::device::OptionalDeviceStatus;
use super::gun::{Gun, GunComponents};
use super::vehicle::Vehicle;


/// A setting of a vehicle its client changes, numbered as it knows it,
/// `VEHICLE_SETTING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VehicleSettingCode {
    /// The shell loaded.
    CurrentShells = 0,
    /// The shell loaded after it.
    NextShells = 1,
    /// Whether the hull turns with the turret in sniper mode, `AUTOROTATION_ENABLED`.
    Autorotation = 2,
    /// Its siege mode on or off, `SIEGE_MODE_ENABLED`.
    SiegeMode = 3,
    /// A consumable to use, by its id, `ACTIVATE_EQUIPMENT`.
    UseConsumable = 16,
    /// Reloading a magazine that is not full.
    ReloadPartialClip = 17,
    /// Emptying a full magazine, for the mechanics that do.
    ResetFullClip = 18,
}

impl VehicleSettingCode {

    /// The setting of this `VEHICLE_SETTING` code, if one.
    pub fn from_wire(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::CurrentShells),
            1 => Some(Self::NextShells),
            2 => Some(Self::Autorotation),
            3 => Some(Self::SiegeMode),
            16 => Some(Self::UseConsumable),
            17 => Some(Self::ReloadPartialClip),
            18 => Some(Self::ResetFullClip),
            _ => None,
        }
    }

}

/// How near a vehicle is to drowning, numbered as the clients know it,
/// `DROWN_WARNING_LEVEL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrownWarningLevel {
    /// Out of water: no countdown.
    Safe = 0,
    /// Under water: its countdown to drowning.
    Danger = 2,
}

/// What the client knows of its own vehicle, on that vehicle.
#[derive(Debug)]
pub enum OwnVehicle {}

impl Component<Vehicle> for OwnVehicle {

    const NAME: &'static str = "OwnVehicle";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component
            .method(Self::ON_OBSERVED_BY_ENEMY)
            .method(Self::ON_SIGHT_POINTER_IN_SECTOR_CHANGED)
            .method(Self::ON_SIGHT_POINTER_VEHICLE_DETECTED)
            .method(Self::ON_SIGHT_POINTER_ENEMY_SPOTTED)
            .method(Self::ON_BATTLE_EVENTS)
            .property(Self::SYNC_VEHICLE_ATTRS)
            .property(Self::TARGETING_INFO)
            .property(Self::VEHICLE_AMMO_LIST)
            .property(Self::VEHICLE_SETTINGS)
            .property(Self::VEHICLE_GUN_RELOAD_TIME)
            .property(Self::VEHICLE_CLIP_RELOAD_TIME)
            .property(Self::VEHICLE_HEALTH_INFO)
            .property(Self::VEHICLE_DAMAGE_INFO_LIST)
            .property(Self::DESTROYED_DEVICES_IS_REPAIRING)
            .property(Self::VEHICLE_OPTIONAL_DEVICE_STATUS_LIST)
            .property(Self::SIEGE_STATE_STATUS)
            .property(Self::DUAL_GUN_STATUS)
            .property(Self::DUAL_GUN_STATE)
            .property(Self::DROWN_LEVEL)
            .property(Self::BATTLE_EVENTS_SUMMARY)
            .property(Self::FIX_ANGLES);
    }

}

impl OwnVehicle {
    /// The enemies spot the vehicle, as a `DIRECT_DETECTION_TYPE`: its sixth
    /// sense's lamp.
    pub const ON_OBSERVED_BY_ENEMY: ClientMethod<Self, (i16,)> = Method::client("onObservedByEnemy");
    /// The vehicle came into an enemy infrared scanner's sector, or left it: a
    /// lamp of its sixth sense.
    pub const ON_SIGHT_POINTER_IN_SECTOR_CHANGED: ClientMethod<Self, (bool,)> = Method::client("onSightPointerInSectorChanged");
    /// An enemy infrared scanner spotted the vehicle, hidden until then: a lamp
    /// of its sixth sense.
    pub const ON_SIGHT_POINTER_VEHICLE_DETECTED: ClientMethod<Self, ()> = Method::client("onSightPointerVehicleDetected");
    /// The vehicle's infrared scanner spotted this enemy, hidden until then: its
    /// gauge flashes.
    pub const ON_SIGHT_POINTER_ENEMY_SPOTTED: ClientMethod<Self, (EntityId,)> = Method::client("onSightPointerEnemySpotted");
    /// What the vehicle did and took since, for its ribbons and damage log.
    pub const ON_BATTLE_EVENTS: ClientMethod<Self, (Vec<BattleEvent>,)> = Method::client("onBattleEvents");
    /// Its view range and its shells' factors.
    pub const SYNC_VEHICLE_ATTRS: Property<Self, VehicleSyncAttrs> = Property::new("syncVehicleAttrs");
    /// How its turret and gun aim.
    pub const TARGETING_INFO: Property<Self, Option<TargetingInfo>> = Property::new("targetingInfo");
    /// Its shells and how many are left, then its consumables. Its client reads what changes of it item by item.
    pub const VEHICLE_AMMO_LIST: Property<Self, Vec<VehicleAmmo>> = Property::new("vehicleAmmoList");
    /// The shell loaded, then the next one.
    pub const VEHICLE_SETTINGS: Property<Self, Vec<VehicleSetting>> = Property::new("vehicleSettings");
    /// Its gun's reload.
    pub const VEHICLE_GUN_RELOAD_TIME: Property<Self, GunReloadTime> = Property::new("vehicleGunReloadTime");
    /// Its magazine's next shell loading, for a magazine loading one shell at a
    /// time.
    pub const VEHICLE_CLIP_RELOAD_TIME: Property<Self, ClipReloadTime> = Property::new("vehicleClipReloadTime");
    /// Its health, and its crew's.
    pub const VEHICLE_HEALTH_INFO: Property<Self, VehicleHealthInfo> = Property::new("vehicleHealthInfo");
    /// What happened last to each of its modules, damaged or destroyed, which its
    /// client shows as it is added.
    pub const VEHICLE_DAMAGE_INFO_LIST: Property<Self, Vec<VehicleDamageInfo>> = Property::new("vehicleDamageInfoList");
    /// The repair of each of its destroyed modules.
    pub const DESTROYED_DEVICES_IS_REPAIRING: Property<Self, Vec<ModuleRepair>> = Property::new("destroyedDevicesIsRepairing");
    /// Whether each of its optional devices working while it stands still does, if it has some.
    pub const VEHICLE_OPTIONAL_DEVICE_STATUS_LIST: Property<Self, Vec<OptionalDeviceStatus>> = Property::new("vehicleOptionalDeviceStatusList");
    /// Where it is in switching its siege mode, if it has one.
    pub const SIEGE_STATE_STATUS: Property<Self, Option<SiegeStateStatus>> = Property::new("siegeStateStatus");
    /// Its dual gun's volley, while it charges.
    pub const DUAL_GUN_STATUS: Property<Self, Option<DualGunStatus>> = Property::new("dualGunStatus");
    /// Its dual gun's barrels.
    pub const DUAL_GUN_STATE: Property<Self, Option<DualGunState>> = Property::new("dualGunState");
    /// Its countdown to drowning, if any.
    pub const DROWN_LEVEL: Property<Self, Option<DrownLevel>> = Property::new("drownLevel");
    /// Its totals, which its counters show, and who destroyed it.
    pub const BATTLE_EVENTS_SUMMARY: Property<Self, BattleEventsSummary> = Property::new("battleEventsSummary");
    /// The angles its gun is held at, a stationary reload's, which its client
    /// then aims at, if any.
    pub const FIX_ANGLES: Property<Self, Option<GunRotatorFixAngles>> = Property::new("fixAngles");
}

script_dict! {
    /// `VEHICLE_SYNC_ATTRS`: the vehicle's view range, and its shells' piercing and
    /// speed factors.
    #[derive(Debug, Clone)]
    pub struct VehicleSyncAttrs {
        /// Its view range, in metres.
        pub circularVisionRadius: u16,
        /// What its shells' piercing is multiplied by.
        pub gunPiercing: f32,
        /// What its shells' speed is multiplied by.
        pub gunShotsSpeed: f32,
    }
}

script_dict! {
    /// `TARGETING_INFO`: where the turret and gun point, how fast they turn, and how
    /// the gun's dispersion grows and shrinks.
    #[derive(Debug, Clone)]
    pub struct TargetingInfo {
        /// Its turret's yaw, in radians.
        pub turretYaw: f32,
        /// Its gun's pitch, in radians.
        pub gunPitch: f32,
        /// How fast its turret turns, in radians per second.
        pub maxTurretRotationSpeed: f32,
        /// How fast its gun pitches, in radians per second.
        pub maxGunRotationSpeed: f32,
        /// What its gun's dispersion is multiplied by.
        pub shotDispMultiplierFactor: f32,
        /// What turning its turret adds to its dispersion.
        pub gunShotDispersionFactorsTurretRotation: f32,
        /// What moving adds to its dispersion.
        pub chassisShotDispersionFactorsMovement: f32,
        /// What turning its hull adds to its dispersion.
        pub chassisShotDispersionFactorsRotation: f32,
        /// How long its gun takes to aim, in seconds.
        pub aimingTime: f32,
        /// What a shot adds to its dispersion.
        pub gunShotDispersionFactorsAfterShot: f32,
    }
}

impl TargetingInfo {

    /// That of a vehicle aiming as this: its turret's yaw and gun's pitch, in radians, their
    /// speeds and the dispersion factors, its gun's dispersion this many times its own,
    /// without the crew's and equipment's bonuses. A client given a slower turret takes its
    /// angles.
    pub fn of(aiming_def: &AimingDef, dispersion_factor: f32, yaw: f32, pitch: f32) -> Self {
        Self {
            turretYaw: yaw,
            gunPitch: pitch,
            maxTurretRotationSpeed: aiming_def.turret_rotation_speed,
            maxGunRotationSpeed: aiming_def.gun_rotation_speed,
            shotDispMultiplierFactor: dispersion_factor,
            gunShotDispersionFactorsTurretRotation: aiming_def.dispersion_turret_rotation,
            chassisShotDispersionFactorsMovement: aiming_def.dispersion_movement,
            chassisShotDispersionFactorsRotation: aiming_def.dispersion_rotation,
            aimingTime: aiming_def.aiming_time,
            gunShotDispersionFactorsAfterShot: aiming_def.dispersion_after_shot,
        }
    }

}

script_dict! {
    /// `GUN_ROTATOR_FIX_ANGLES`: the angles a vehicle's gun is held at, on its hull.
    #[derive(Debug, Clone)]
    pub struct GunRotatorFixAngles {
        /// Its turret's yaw, in radians.
        pub turretYaw: f32,
        /// Its gun's pitch, in radians.
        pub gunPitch: f32,
    }
}

script_dict! {
    /// A shell or a consumable of a vehicle.
    #[derive(Debug, Clone)]
    pub struct VehicleAmmo {
        /// Its integer compact descriptor.
        pub compactDescr: i32,
        /// The game time its cooldown ends at.
        pub endTime: f32,
        /// Its slot.
        pub index: u8,
        /// The [`ConsumableStage`] it was in, 0 for a shell.
        pub previousStage: u16,
        /// How many are left.
        pub quantity: u16,
        /// How many are in its gun's magazine, or the [`ConsumableStage`] it is in.
        pub quantityInClip: u16,
        /// How long its cooldown lasts, in seconds.
        pub totalTime: i16,
    }
}

impl VehicleAmmo {

    /// Those of a vehicle with this gun and these consumables: its shells, then them.
    pub fn of_shells_and_consumables(gun: &Gun, consumables: &Consumables) -> Vec<Self> {
        gun.ammo_state()
            .map(|(shot_def, count, in_magazine)| Self::of_shell(shot_def, count, in_magazine))
            .chain(consumables.iter().map(|consumable| Self::of_consumable(consumable, consumable.stage())))
            .collect()
    }

    /// This shell, so many of it left, and so many of them in the magazine, see [`Gun::ammo_state`].
    pub fn of_shell(shot_def: &ShotDef, count: u32, in_magazine: u32) -> Self {
        Self {
            compactDescr: shot_def.compact_descr.to_int() as i32,
            endTime: 0.0,
            index: 0,
            previousStage: 0,
            quantity: count as u16,
            quantityInClip: in_magazine as u16,
            totalTime: 0,
        }
    }

    /// This consumable, coming from this stage.
    pub fn of_consumable(consumable: &Consumable, previous_stage: ConsumableStage) -> Self {
        let def = consumable.def();
        Self {
            compactDescr: def.compact_descr.to_int() as i32,
            endTime: consumable.cooldown_end().unwrap_or(0.0) as f32,
            index: 0,
            previousStage: previous_stage as u16,
            quantity: consumable.uses_left(),
            quantityInClip: consumable.stage() as u16,
            totalTime: def.cooldown as i16,
        }
    }

}

script_dict! {
    /// `VEHICLE_SETTING`: one of a vehicle's settings, by code, the shell loaded say.
    #[derive(Debug, Clone)]
    pub struct VehicleSetting {
        /// Its `VEHICLE_SETTING` code.
        pub code: u8,
        /// Its value.
        pub value: i32,
        /// The vehicle it is of.
        pub vehicleID: EntityId,
    }
}

impl VehicleSetting {

    /// Those of a vehicle with this gun: its shell loaded, then the next one.
    pub fn of_shells(vehicle_id: EntityId, gun: &Gun) -> Vec<Self> {
        let (loaded, next) = gun.shells();
        [(VehicleSettingCode::CurrentShells, loaded), (VehicleSettingCode::NextShells, next)].into_iter()
            .map(|(code, shell)| Self {
                code: code as u8,
                value: shell.map_or(0, |def| def.compact_descr.to_int() as i32),
                vehicleID: vehicle_id,
            })
            .collect()
    }

}

script_dict! {
    /// How long a gun takes to reload, and when it is loaded: both 0 once it is, -1
    /// before the battle.
    #[derive(Debug, Clone)]
    pub struct GunReloadTime {
        /// How long the reload takes in all, in seconds.
        pub baseTime: f32,
        /// The wait between two shots of its magazine, in seconds.
        pub clipTime: f32,
        /// The game time it is loaded at.
        pub endTime: f32,
        /// How long is left of the reload, in seconds.
        pub timeLeft: f32,
    }
}

impl GunReloadTime {

    /// That of a gun at game time `now`: the reload going on, else its whole reload's length
    /// once loaded. The real server gives a quick shell change as a whole reload first, then
    /// as its share, and back on loaded; the share alone is enough here.
    pub fn of(gun: &Gun, now: f64) -> Self {
        match gun.reload() {
            Some(reload) => {
                // Just started, exactly its length, as the client checks it.
                let left = (reload.end - now).max(0.0) as f32;
                let left = if (reload.base_time - left).abs() < 1e-3 { reload.base_time } else { left };
                Self {
                    baseTime: reload.base_time,
                    clipTime: 0.0,
                    endTime: reload.end as f32,
                    timeLeft: left,
                }
            }
            None => Self {
                baseTime: gun.reload_time(),
                clipTime: 0.0,
                endTime: 0.0,
                timeLeft: 0.0,
            },
        }
    }

}

script_dict! {
    /// How long a magazine loading one shell at a time takes to load its next one, and
    /// when it is loaded: both 0 once full.
    #[derive(Debug, Clone)]
    pub struct ClipReloadTime {
        /// How long the shell takes to load, in seconds.
        pub baseTime: f32,
        /// The wait between two shots of the magazine instead of its own, in seconds, 0
        /// for its own.
        pub clipTime: f32,
        /// The game time it is loaded at, 0 once full.
        pub endTime: f32,
        /// How long its first shell takes to load into it empty, in seconds, which the
        /// client changes its shells in a share of.
        pub firstTime: f32,
        /// Whether its loading speeds up, which no magazine without a boost does.
        pub isBoostApplicable: bool,
        /// Whether its crew is stunned, loading it slower: the client's timer turns red.
        pub stunned: bool,
        /// How long the shell has left to load, in seconds, 0 once full.
        pub timeLeft: f32,
    }
}

impl ClipReloadTime {

    /// That of a magazine loading one shell at a time at game time `now`: its next shell
    /// loading, as [`GunReloadTime::of`] gives a reload, else both 0, full.
    pub fn of(gun: &Gun, components: &GunComponents, now: f64) -> Self {

        let (base_time, end_time, time_left) = match gun.shell_loading(components) {
            Some(loading) => {
                let left = (loading.end - now).max(0.0) as f32;
                let left = if (loading.base_time - left).abs() < 1e-3 { loading.base_time } else { left };
                (loading.base_time, loading.end as f32, left)
            }
            None => (0.0, 0.0, 0.0),
        };

        Self {
            baseTime: base_time,
            clipTime: 0.0,
            endTime: end_time,
            firstTime: gun.reload_time(),
            isBoostApplicable: false,
            stunned: gun.reload_slowed(),
            timeLeft: time_left,
        }

    }

}

script_dict! {
    #[derive(Debug, Clone)]
    pub struct VehicleHealthInfo {
        /// Why it was destroyed, in more detail, -1 for none.
        pub deathReasonExtID: i8,
        /// Why it was destroyed, an `ATTACK_REASONS` index.
        pub deathReasonID: i8,
        /// Its health left.
        pub health: i16,
        /// Its entity id.
        pub id: EntityId,
        /// Whether its crew is alive.
        pub isCrewActive: bool,
        /// Whether it is to respawn.
        pub isRespawnActive: bool,
    }
}

impl VehicleHealthInfo {

    /// That of a vehicle with this health, its crew active or not.
    pub fn of(vehicle_id: EntityId, health: i64, crew_active: bool) -> Self {
        Self {
            deathReasonExtID: -1,
            deathReasonID: -1,
            health: health as i16,
            id: vehicle_id,
            isCrewActive: crew_active,
            isRespawnActive: false,
        }
    }

}

script_dict! {
    /// `SIEGE_STATE_STATUS`: where its own vehicle is in switching its siege mode, a
    /// `VEHICLE_SIEGE_STATE`, the time it ends at, and how long is left of it, in seconds.
    #[derive(Debug, Clone)]
    pub struct SiegeStateStatus {
        /// Its `VEHICLE_SIEGE_STATE`.
        pub status: u8,
        /// The game time its switching ends at.
        pub endTime: f32,
        /// How long is left of its switching, in seconds.
        pub timeLeft: f32,
    }
}

script_dict! {
    /// `DROWN_LEVEL`: how near its own vehicle is to drowning, a `DROWN_WARNING_LEVEL`,
    /// and its countdown, the times it starts and ends at.
    #[derive(Debug, Clone)]
    pub struct DrownLevel {
        /// Its `DROWN_WARNING_LEVEL`.
        pub level: u8,
        /// The game times its countdown starts and ends at.
        pub times: Vec<f64>,
    }
}

/// The server's reticle of the client's own vehicle, on that vehicle.
#[derive(Debug)]
pub enum GunMarkerComponent {}

impl Component<Vehicle> for GunMarkerComponent {

    const NAME: &'static str = "GunMarkerComponent";

    fn register(component: &mut Registration<Vehicle, Self>) {
        component.property(Self::GUN_MARKER);
    }

}

impl GunMarkerComponent {
    /// Where its gun aims, none before it does.
    pub const GUN_MARKER: Property<Self, Option<GunMarker>> = Property::new("gunMarker");
}

script_dict! {
    /// Where the gun fires from, the shell's velocity and the dispersion angle.
    #[derive(Debug, Clone)]
    pub struct GunMarker {
        /// Where its gun fires from.
        pub gunPosition: Vec3,
        /// Its shell's velocity as fired, in m/s.
        pub shotVector: Vec3,
        /// Its dispersion angle, in radians.
        pub dispersion: f32,
    }
}
