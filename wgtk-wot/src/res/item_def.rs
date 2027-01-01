//! Vehicle definitions, read from the game's `scripts/item_defs/vehicles`: per nation,
//! `list.xml` gives each vehicle's type id, `<vehicle>.xml` its modules by name, and
//! `components/<kind>.xml` the modules' ids (in an `ids` section) and the shared
//! modules' definitions (in a `shared` section), guns with their shells. `components/shells.xml` gives each
//! shell's id.

use std::collections::HashMap;
use std::sync::Arc;
use std::io;

use glam::{Affine3A, Vec2, Vec3};

use tracing::warn;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::{self, Element};
use wgtk::enum_codec;

use super::collision::{ArmorMaterial, CollisionModel, VehicleCollision, VehiclePart};
use super::item_descr::{IntCompactDescr, ItemType, VehicleDescr};
use super::external::{ExternalModule, TrackZones};
use super::device::{self, DeviceDef, DeviceSlotDef, SupplySlotDefs};
use super::consumable::{ConsumableDef, ConsumableKind};
use super::module::VehicleModuleKind;
use super::internal::InternalModule;
use super::crew::CrewMemberDef;


/// The slot of a consumable among a vehicle's `supplySlots`, as `supply_slot_types.xml` numbers it.
const CONSUMABLE_SLOT_ID: &str = "6";

/// `HP_TO_WATTS`: an engine's power is given in horsepower.
const HP_TO_WATTS: f32 = 735.5;

/// The nations, `nations.NAMES` order: a nation's id is its index.
pub const NATIONS: &[&str] = &[
    "ussr", "germany", "usa", "china", "france", "uk", "japan", "czech", "sweden", "poland", "italy",
];

/// `DEFAULT_PIERCING_POWER_RANDOMIZATION`.
const DEFAULT_PEN_RANDOMIZATION: f32 = 0.25;

/// `SHELL_TYPES_LIST`: a shell kind's index is its position.
const SHELL_KINDS: &[&str] = &[
    "HOLLOW_CHARGE", "HIGH_EXPLOSIVE", "ARMOR_PIERCING", "ARMOR_PIERCING_HE", "ARMOR_PIERCING_CR", "SMOKE",
];

/// The most road wheels a chassis has, both sides, and wheels at its tracks' ends.
pub const MAX_ROAD_WHEELS: usize = 32;
pub const MAX_TRACK_ENDS: usize = 4;

/// The most wheels a chassis' general wheels have.
pub const MAX_GENERAL_WHEELS: usize = 16;

/// `PIERCING_POWER_INTERPOLATION_DIST_FIRST` and `_LAST`, the same as for damage.
const INTERPOLATION_DISTANCES: [f32; 2] = [50.0, 500.0];

/// How far above the lowest road wheel's bottom a wheel's bottom may be, in metres, for
/// it to be a road wheel: higher, it is a return roller, on top of its track, a metre
/// up. Our choice.
const ROAD_WHEEL_RISE: f32 = 0.25;

/// How far apart along a chassis two of its general wheels may be, in metres, to be on
/// the same axle. Our choice.
const AXLE_SPREAD: f32 = 0.1;

/// How high a chassis' rising general wheels rise, in metres, see
/// [`GeneralWheels::raised`]. From the game: the default `wheelRiseHeight`, in
/// `getDefaultWheeledChassisXPhysicsCfg` of `physics_shared.pyc`, the server's own being
/// stripped from the client's definitions.
const WHEEL_RISE_HEIGHT: f32 = 0.2;

/// How fast a crew without any skill repairs a module, as a share of how fast the best one does, whose
/// time the definitions give, `repairTime`: the garage shows a module's divided by it.
const UNSKILLED_REPAIR_SPEED: f32 = 0.57;

/// How long a crew without skills takes to repair a destroyed module that isn't a track, in seconds. Our choice, only
/// the game's server knowing how fast it does, `healthRegenPerSec`.
const DEVICE_REPAIR_TIME: f32 = 25.0;

/// `MAIN_TRACK_PAIR_IDX`: the index of the inner pair of tracks of a chassis that has two, its short one, which its
/// chassis' own model has.
const INNER_TRACK_PAIR: i64 = 0;
/// That of its outer pair, all along it.
const OUTER_TRACK_PAIR: i64 = 1;

/// How long a vehicle takes to switch to its siege mode, or back, in seconds, when its
/// `siege_mode` section doesn't say: `_readSiegeModeParams`' default.
const SIEGE_SWITCH_TIME: f32 = 2.0;

/// How many times longer a vehicle whose engine is damaged takes to switch its siege mode when its definition
/// doesn't say: `engineDamageCoeff`'s default.
const SIEGE_DAMAGED_ENGINE_FACTOR: f32 = 2.0;

/// The top level of a vehicle's heated shot, see [`OverheatStacksDef`]:
/// `OverheatStacksParams`' fixed `levelMax`.
const OVERHEAT_MAX_LEVEL: u8 = 255;

/// How long each step of a heated shot's levels takes, gained or lost, in seconds, see
/// [`OverheatStacksDef`]: `OverheatStacksParams`' fixed `gainTime`.
const OVERHEAT_GAIN_TIME: f32 = 1.0;

/// The most less a heated shot disperses, a share of its dispersion, see
/// [`OverheatStacksDef::dispersion_factor`]: `OverheatStacksParams`' clamp of its
/// `aimLevelBonus`, per level.
const OVERHEAT_MAX_LEVEL_DISPERSION_BONUS: f32 = 0.99;


/// What it takes to give a vehicle to an account: its descriptor with the default
/// modules, its crew and its default ammunition.
#[derive(Debug, Clone)]
pub struct VehicleDef {
    /// Its name, as its nation's list gives it, `G42_Maus` say.
    pub name: String,
    /// Its class, the first of its tags.
    pub class: VehicleClass,
    /// Its tags, `heavyTank` or `builtinRepairkit_user` say.
    pub tags: Vec<String>,
    /// Its level, `level` in its nation's list.
    pub level: i64,
    /// How many consumables it carries at most: none for the first vehicles of a nation.
    pub consumable_places: usize,
    /// Its slots for optional devices, in their order.
    pub device_slot_defs: Vec<DeviceSlotDef>,
    /// The slots that its player can choose one of in place of its first slot about nothing, none for the lowest levels.
    pub slot_option_defs: Vec<DeviceSlotDef>,
    /// The camouflage that optional devices give it instead of their own, see [`device::read_camouflage_increases`].
    pub camouflage_increases: HashMap<String, [f32; 2]>,
    /// Its descriptor, with its default modules.
    pub descr: VehicleDescr,
    /// Its crew members, in crew order.
    pub crew_defs: Vec<CrewMemberDef>,
    /// The default gun's shells, by integer descriptor, with their default share of
    /// the ammunition.
    pub shells: Vec<(IntCompactDescr, f32)>,
    /// How the default gun fires each of its shells, in the same order.
    pub shot_defs: Vec<ShotDef>,
    /// How many shells it carries at most.
    pub max_ammo: u32,
    /// Hull plus default turret, before any battle modifier.
    pub max_health: u32,
    /// How it moves with its default modules.
    pub mobility_def: MobilityDef,
    /// How much damage its default modules that shells damage take.
    pub modules_def: VehicleModulesDef,
    /// How its default turret and gun aim.
    pub aiming_def: AimingDef,
    /// How its default gun's shells come beyond one per reload, and its gun's part.
    pub magazine_def: MagazineDef,
    /// The default gun's CGF prefab, if it has one: its `prefabs/main`, in the vehicle's
    /// turret, else in the shared gun. It holds the gun's muzzle flashes and recoil,
    /// which the clients show only once the server replicates it.
    pub gun_prefab: Option<String>,
    /// How far it sees, and how hard it is to see.
    pub vision_def: VisionDef,
    /// The default modules' collision models.
    pub collision: Arc<VehicleCollision>,
    /// Its siege mode, if it has one: a wheeled vehicle's fast one.
    pub siege_def: Option<SiegeDef>,
    /// Its rocket boosters, if it has some: a BZ-75's, tagged `rocketAcceleration`, or a
    /// PTZ-78's staged ones, `mechanics/stagedJetBoosters`.
    pub rocket_acceleration_def: Option<RocketAccelerationDef>,
    /// Its liquid fuel boosters, if it has some, `mechanics/rechargeableNitro`: a
    /// BZ-79's.
    pub rechargeable_nitro_def: Option<RechargeableNitroDef>,
    /// Its semi-automatic loading, if it has one, `mechanics/battleFury`: a T803's.
    pub battle_fury_def: Option<BattleFuryDef>,
    /// Its default gun's secondary gun, fired on demand, if it has one: a Ho-Ri
    /// Shugo's rocket launcher, a Taschenratte's support weapon.
    pub secondary_gun_def: Option<SecondaryGunDef>,
    /// Its infrared scanner, if it has one, `mechanics/sightPointer`: a WZ-219's.
    pub sight_pointer_def: Option<SightPointerDef>,
    /// Its laser target designator, if it has one, `mechanics/targetDesignator`: a
    /// Borkenkäfer's.
    pub target_designator_def: Option<TargetDesignatorDef>,
}

enum_codec! {
    /// A vehicle's class, its first tag in its nation's list, numbered as the clients'
    /// `VEHICLE_CLASSES` order them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum VehicleClass {
        /// A light tank, `lightTank`.
        LightTank = 0,
        /// A medium tank, `mediumTank`.
        MediumTank = 1,
        /// A heavy tank, `heavyTank`.
        HeavyTank = 2,
        /// A self-propelled gun, `SPG`.
        Artillery = 3,
        /// A tank destroyer, `AT-SPG`.
        TankDestroyer = 4,
    }
}

/// A vehicle's infrared scanner, as `SightPointerParams` reads its
/// `mechanics/sightPointer` section: switched on, it scans a sector ahead of its
/// turret, narrowing stage by stage, where it sees farther and its enemies hide less,
/// its turret slower; then it cools down. Spotting an enemy hidden until then, it
/// reveals its vehicle to its enemies a while.
#[derive(Debug, Clone, PartialEq)]
pub struct SightPointerDef {
    /// How long it takes to deploy as the battle starts, in seconds, the clients'
    /// animation included: `initialDeployTime`.
    pub deploy_time: f32,
    /// How long it takes to cool down after a scan, in seconds, the clients' animation
    /// included: `reloadTime`.
    pub reload_time: f32,
    /// The stages of a scan, in order: the first `activeStages` of
    /// `sightPointerStages`, by `id`.
    pub stage_defs: Vec<SightPointerStageDef>,
    /// How long spotting an enemy hidden until then reveals its vehicle, in seconds,
    /// none if it doesn't: `selfRevealVisionTime`, if `selfReveal`.
    pub self_reveal_time: Option<f32>,
}

/// A vehicle's laser target designator, as `TargetDesignatorParams` reads its
/// `mechanics/targetDesignator` section: switched on, its next shot marks the enemy it
/// hits, a spotted one kept spotted a while and taking more damage from shells, a hidden
/// one shown to its team where it was hit; then it cools down.
#[derive(Debug, Clone, PartialEq)]
pub struct TargetDesignatorDef {
    /// How long it takes to deploy as the battle starts, in seconds: `deployTime`.
    pub deploy_time: f32,
    /// How long it takes to cool down after its shot, in seconds: `cooldownTime`.
    pub cooldown_time: f32,
    /// How long an enemy spotted as it is hit stays marked and spotted, in seconds:
    /// `spottedMarkedTime`.
    pub spotted_mark_time: f32,
    /// How long an enemy hidden as it is hit is shown where it was hit, in seconds:
    /// `unspottedMarkedTime`.
    pub unspotted_mark_time: f32,
    /// What the damage of the shells a marked enemy takes is multiplied by:
    /// `damageIncomeFactor`.
    pub damage_income_factor: f32,
}

/// A stage of an infrared scanner's scan, of its `sightPointerStages`.
#[derive(Debug, Clone, PartialEq)]
pub struct SightPointerStageDef {
    /// How long it lasts, in seconds: `duration`.
    pub duration: f32,
    /// How wide its sector is, side to side, in radians: `angle`, in degrees.
    pub angle: f32,
    /// What its vehicle's view range is multiplied by within its sector:
    /// `vision_modifiers` `dynAttrs/inConeVision/circularVisionRadiusFactor`.
    pub view_range_factor: f32,
    /// What the camouflage the foliage gives enemies within its sector is multiplied by:
    /// `vision_modifiers` `dynAttrs/inConeVision/demaskFoliageFactor`.
    pub foliage_factor: f32,
    /// What the camouflage of enemies moving within its sector is multiplied by:
    /// `vision_modifiers` `dynAttrs/inConeVision/demaskMovingFactor`.
    pub moving_factor: f32,
    /// What how fast its vehicle's turret turns is multiplied by: `vehicle_modifiers`
    /// `dynAttrs/turret/rotationSpeed`.
    pub turret_rotation_speed: f32,
}

/// A gun's secondary gun, its second gun installation, as `_readGun` reads it from the
/// turret's `secondaryGuns`: fired on demand along its gun, a burst of shells from its
/// barrels, it then reloads.
#[derive(Debug, Clone, PartialEq)]
pub struct SecondaryGunDef {
    /// What it is, which its clients show it as.
    pub kind: SecondaryGunKind,
    /// Its shell, its first shot.
    pub shot_def: ShotDef,
    /// How long it reloads after a burst, in seconds: `reloadTime`.
    pub reload_time: f32,
    /// Its base dispersion angle, in radians: `atan(shotDispersionRadius / 100)`.
    pub dispersion_angle: f32,
    /// How many shells a burst fires: `burst/count`, 1 without a burst.
    pub burst: u32,
    /// How long between two shells of a burst, in seconds: 60 over `burst/rate`, per
    /// minute.
    pub burst_interval: f32,
    /// Where its barrels' shells start, in its turret's frame from its turret's joint,
    /// fired in turn: its turret's `multiGun` positions, else its `gunPosition`.
    pub barrels: Vec<Vec3>,
    /// Its CGF prefab, if it has one: its `prefabs/main`, which shows it loaded and
    /// firing.
    pub prefab: Option<String>,
}

/// What a secondary gun is, which its clients show it as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondaryGunKind {
    /// A coaxial rocket launcher, of its own `mechanics/auxiliaryRocketLauncher`: a
    /// Ho-Ri Shugo's.
    RocketLauncher,
    /// A support weapon, of its vehicle's `mechanics/supportWeapon`: a Taschenratte's.
    SupportWeapon,
}

/// A vehicle's semi-automatic loading, its `mechanics/battleFury`, as
/// `BattleFuryParams` reads it: each enemy it hits raises its level, each it destroys
/// more, each level reloading its gun faster, until it loses one each time its duration
/// passes without a hit.
#[derive(Debug, Clone, PartialEq)]
pub struct BattleFuryDef {
    /// Its highest level: `maxLevel`.
    pub max_level: u8,
    /// How long a level lasts without a hit, in seconds: `duration`.
    pub duration: f32,
    /// The share of its gun's reload time each level takes off: `reloadSpdBonus`.
    pub reload_bonus: f32,
    /// The levels a hit gains: `gainPerHit`.
    pub gain_per_hit: u8,
    /// The levels a kill gains: `gainPerKill`.
    pub gain_per_kill: u8,
}

/// A vehicle's rocket boosters, as `_readRocketAccelerationParams` reads its
/// `rocketAcceleration` section, or `StagedJetBoostersParams` its
/// `mechanics/stagedJetBoosters`: lit, they burn a while, its engine stronger and its
/// top speed forward higher, and push it as they light; then they reload, so many
/// times. They light once deployed, a while into the battle.
#[derive(Debug, Clone, PartialEq)]
pub struct RocketAccelerationDef {
    /// Whether they are staged jet boosters, `mechanics/stagedJetBoosters`: their left
    /// and right rockets burn apart, as its driver turns it.
    pub staged: bool,
    /// How long they take to deploy as the battle starts, in seconds: `deployTime`.
    pub deploy_time: f32,
    /// How long they take to reload once burnt out, in seconds: `reloadTime`.
    pub reload_time: f32,
    /// How many times they light, none for no end: `reuseCount`, -1 for no end.
    pub uses: Option<u8>,
    /// How long they burn, in seconds: `duration`.
    pub duration: f32,
    /// How they push it as they light.
    pub push_def: RocketPushDef,
    /// How it moves while they burn.
    pub boost_def: BoosterMobilityDef,
    /// Their CGF prefab, if they have one: staged ones' hull `slotPrefabs/rocket_joint`,
    /// which shows each side's rockets burning, once the server replicates it.
    pub prefab: Option<String>,
}

/// A vehicle's liquid fuel boosters, as `RechargeableNitroParams` reads its
/// `mechanics/rechargeableNitro` section: lit and put out at will, they burn their fuel,
/// as `RocketAccelerationDef`'s boosters move it and push it as they light, and refill
/// it once put out. They light again only after a cooldown and with enough fuel.
#[derive(Debug, Clone, PartialEq)]
pub struct RechargeableNitroDef {
    /// How long they take to deploy as the battle starts, in seconds: `deployTime`.
    pub deploy_time: f32,
    /// How long they take to refill their whole fuel, in seconds: `reloadTime`.
    pub reload_time: f32,
    /// How long their whole fuel burns, in seconds: `duration`.
    pub duration: f32,
    /// The share of their whole fuel they need to light again once put out:
    /// `threshold`.
    pub threshold: f32,
    /// How long they wait at least to light again once put out, in seconds: `cooldown`.
    pub cooldown: f32,
    /// How they push it as they light: `impulse`.
    pub push_def: RocketPushDef,
    /// How it moves while they burn: `modifiers`, its top speed forward and how fast it
    /// turns from `addMaxSpeedForwardBonus` and `addRotationSpeedBonus`.
    pub boost_def: BoosterMobilityDef,
}

/// How a vehicle's boosters have it move while they burn: what they multiply its
/// engine's power, its top speeds and how fast it turns by.
#[derive(Debug, Clone, PartialEq)]
pub struct BoosterMobilityDef {
    /// What its engine's power is multiplied by: `dynAttrs/engine/power`.
    pub engine_power: f32,
    /// What its top speed forward is multiplied by: `dynAttrs/vehicle/maxSpeed/forward`.
    pub speed_forward: f32,
    /// What its top speed backward is multiplied by:
    /// `dynAttrs/vehicle/maxSpeed/backward`.
    pub speed_backward: f32,
    /// What how fast its hull turns is multiplied by, on every ground:
    /// `dynAttrs/vehicle/rotationSpeed`.
    pub rotation_speed: f32,
}

/// How rocket boosters push their vehicle ahead as they light, their `impulse`
/// section, which only the server reads.
#[derive(Debug, Clone, PartialEq)]
pub struct RocketPushDef {
    /// How hard they push, in newtons: `magnitude`, which we read as kilonewtons.
    pub force: f32,
    /// Where they push it, in the vehicle's frame (x right, y up, z forward), from its
    /// centre of mass, which we read `applyPoint` as from: below and behind it, which
    /// lifts its nose.
    pub point: Vec3,
    /// How long they push, in seconds: `duration`.
    pub duration: f32,
    /// The signed speeds along its heading it must be within for them to push, in m/s:
    /// `impulseSpeedLimits`, in km/h, none for any.
    pub speed_limits: Option<[f32; 2]>,
}

/// A vehicle's siege mode, which vehicles tagged `siegeMode` switch to and back: how it
/// moves and aims in it, from its own definition, `<name>_siege_mode.xml`, how long it
/// takes to switch to it and back, in seconds, `siege_mode/switchOnTime` and
/// `switchOffTime`, and whether it stops meanwhile.
/// A wheeled vehicle's is its fast one: faster, steering less.
#[derive(Debug, Clone, PartialEq)]
pub struct SiegeDef {
    /// How it moves in siege mode.
    pub mobility_def: MobilityDef,
    /// How its turret and gun aim in siege mode: a Strv 103's gun pitches, aims faster
    /// and is more accurate.
    pub aiming_def: AimingDef,
    /// How long switching to it takes, in seconds.
    pub switch_on: f32,
    /// How long switching back takes, in seconds.
    pub switch_off: f32,
    /// How many times longer switching either way takes with its engine damaged or destroyed:
    /// `siege_mode/engineDamageCoeff`, 2 unless it says otherwise, and 1 for a vehicle whose
    /// `siege_mode/device` is another one.
    pub damaged_engine_factor: f32,
    /// Whether it stops while switching, its engine off: `stopEngineOnSwitch`, true
    /// unless it says otherwise, and never for a vehicle that switches on its own, tagged
    /// `autoSiege`.
    pub stop_engine: bool,
    /// When it switches on its own, if it does, tagged `autoSiege`: an STB-1's, whose
    /// siege mode is its hull tilting to aim.
    pub auto_siege_def: Option<AutoSiegeDef>,
    /// Its gun's shells in siege mode, as [`VehicleDef::shot_defs`] are out of it: its
    /// gun's own `shots` there override what they set of them, see [`ShotDef::local`].
    pub shot_defs: Vec<ShotDef>,
    /// Whether its siege mode is its gun's shell switcher, its gun's
    /// `mechanics/shellParamsSwitcher`: the German heavies' calibrated shells, which its
    /// clients show through its `ShellParamsSwitcherController`.
    pub shell_switcher: bool,
    /// Its pillbox mode, if it has one, `mechanics/pillboxSiegeMode`: a Strv 107-12's.
    pub pillbox_def: Option<PillboxSiegeDef>,
}

/// A vehicle's pillbox mode, its `mechanics/pillboxSiegeMode` section, as
/// `PillboxSiegeModeParams` reads it: a third mode beside driving and its siege mode,
/// moving and aiming as its siege mode does, its `modifiers` then stopping it, slowing
/// its turning, and reloading and aiming its gun better. Its switching times, in
/// seconds, are its own from and to it, its siege mode's between the two others.
#[derive(Debug, Clone, PartialEq)]
pub struct PillboxSiegeDef {
    /// How long switching from driving to it takes: `switchDriveToPillboxTime`.
    pub drive_to_pillbox: f32,
    /// How long switching from its siege mode to it takes: `switchSiegeToPillboxTime`.
    pub siege_to_pillbox: f32,
    /// How long switching from it to its siege mode takes: `switchPillboxToSiegeTime`.
    pub pillbox_to_siege: f32,
    /// How long switching from it to driving takes: `switchPillboxToDriveTime`.
    pub pillbox_to_drive: f32,
    /// What its top speed forward is multiplied by in it:
    /// `dynAttrs/vehicle/maxSpeed/forward`.
    pub speed_forward: f32,
    /// What its top speed backward is multiplied by in it:
    /// `dynAttrs/vehicle/maxSpeed/backward`.
    pub speed_backward: f32,
    /// What how fast its hull turns is multiplied by in it:
    /// `dynAttrs/vehicle/rotationSpeed`.
    pub rotation_speed: f32,
    /// What how fast its suspension tilts its hull is multiplied by in it:
    /// `dynAttrs/hull_aiming/pitch/wheelsCorrectionSpeedFactor`.
    pub hull_pitch_speed: f32,
    /// What its gun's reload time is multiplied by in it: `dynAttrs/gun/reloadTime`.
    pub reload_time: f32,
    /// What its gun's dispersion is multiplied by in it:
    /// `dynAttrs/multShotDispersionFactor`.
    pub dispersion: f32,
}

impl PillboxSiegeDef {

    /// Read a vehicle's `mechanics/pillboxSiegeMode` section, of the vehicle of the
    /// given name.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let modifiers = section.get_child_element("modifiers");
        Ok(Self {
            drive_to_pillbox: Self::read_switch_time(section, "switchDriveToPillboxTime", name)?,
            siege_to_pillbox: Self::read_switch_time(section, "switchSiegeToPillboxTime", name)?,
            pillbox_to_siege: Self::read_switch_time(section, "switchPillboxToSiegeTime", name)?,
            pillbox_to_drive: Self::read_switch_time(section, "switchPillboxToDriveTime", name)?,
            speed_forward: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/vehicle/maxSpeed/forward"),
            speed_backward: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/vehicle/maxSpeed/backward"),
            rotation_speed: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/vehicle/rotationSpeed"),
            hull_pitch_speed: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/hull_aiming/pitch/wheelsCorrectionSpeedFactor"),
            reload_time: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/gun/reloadTime"),
            dispersion: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/multShotDispersionFactor"),
        })

    }

    /// One of its switching times, in seconds, of the vehicle of the given name.
    fn read_switch_time(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .ok_or_else(|| invalid(format!("{name} has a pillbox mode without {key}")))
    }

}

/// When a vehicle tagged `autoSiege` switches its siege mode on its own, as
/// `_readSiegeModeParams` reads its `siege_mode` section, in km/h there: its client never
/// asks to.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoSiegeDef {
    /// The speed it switches on below, in m/s: `autoSwitchOnRequiredVehicleSpeed`, 0.1
    /// km/h unless it says otherwise.
    pub on_below: f32,
    /// The speed it switches off above, in m/s: `autoSwitchOffRequiredVehicleSpeed`, 1
    /// km/h unless it says otherwise.
    pub off_above: f32,
}

impl AutoSiegeDef {

    /// A vehicle's, from its `siege_mode` section, `params`, if it has one.
    fn read(params: Option<&Element>) -> Self {
        let on_below = params.and_then(|params| params.get_child_float("autoSwitchOnRequiredVehicleSpeed"));
        let off_above = params.and_then(|params| params.get_child_float("autoSwitchOffRequiredVehicleSpeed"));
        Self {
            on_below: on_below.unwrap_or(0.1) / 3.6,
            off_above: off_above.unwrap_or(1.0) / 3.6,
        }
    }

}

/// How a vehicle moves with its default modules: the values the game derives its
/// physics from, see `VehicleDescriptor.physics`.
#[derive(Debug, Clone, PartialEq)]
pub struct MobilityDef {
    /// Top speed forward, in m/s.
    pub speed_forward: f32,
    /// Top speed backward, in m/s.
    pub speed_backward: f32,
    /// How fast the vehicle turns on the spot on firm, medium and soft ground, in rad/s:
    /// its chassis' `rotationSpeed` on firm ground, slower on the others as their
    /// resistance is higher, `rotationSpeedLimit` in `vehicles.pyc`, which its engine's
    /// power over its weight would also scale, both the default ones here. Measured on the
    /// real server within 1% on all three grounds.
    pub rotation_speed: [f32; 3],
    /// The engine's power, in W: the server's physics' own, `smplEnginePower` in the
    /// vehicle's `physics/detailed` section, else the engine's.
    pub engine_power: f32,
    /// The vehicle's weight, in kg: its hull's, chassis', turret's, gun's, engine's,
    /// fuel tank's and radio's.
    pub weight: f32,
    /// The chassis' rolling friction on firm, medium and soft ground, from the same
    /// physics section: the share of its weight the ground holds it back with.
    pub rolling_friction: [f32; 3],
    /// Where its front right track rests on the ground, from its centre, in metres: across
    /// to the track's centre, and along. Its chassis' `topRightCarryingPoint`, which its
    /// `carryingTriangles` rest on.
    pub carrying_point: Vec2,
    /// The box of what collides of it, its chassis and its hull, in the vehicle's frame
    /// (x right, y up, z forward): minimum then maximum, from their collision models.
    pub bounds: [Vec3; 2],
    /// Its turret's box, from its collision model, in the vehicle's frame as it faces
    /// ahead: what else of it hits the ground when it rolls over.
    pub turret_bounds: [Vec3; 2],
    /// Its chassis' wheels, where its model places them, if it does.
    pub wheels: Option<Wheels>,
    /// Its chassis' wheels that the client steers and rolls by what the server tells,
    /// a wheeled vehicle's, if it has any.
    pub general_wheels: Option<GeneralWheels>,
}

/// How much damage a vehicle's modules take, and what it does to it.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleModulesDef {
    /// That of each module that shells damage, once each, all the optics as one, and all the ammunition racks: none of
    /// what it doesn't have, tracks or outer tracks.
    pub health_defs: Vec<(VehicleModuleKind, ModuleHealthDef)>,
    /// What its gun's dispersion is multiplied by while it is damaged, `whileGunDamaged`.
    pub damaged_gun_dispersion_factor: f32,
    /// The chance that its engine catches fire each time a shell damages it enough, up to 1, `fireStartingChance`.
    pub engine_fire_chance: f32,
    /// The least damage of a shell that may have its engine catch fire, `minFireStartingDamage`.
    pub engine_fire_damage: f32,
}

impl VehicleModulesDef {

    /// Read that of a vehicle's default chassis, turret, gun, engine, fuel tank and radio, with the common `materials`,
    /// its engine catching fire from a damage of `engine_fire_damage` on.
    fn read(
        materials: &Element,
        vehicle: &Element,
        chassis: Option<&Element>,
        turret: &Element,
        gun: &GunSections,
        engine: &DefaultModule,
        fuel_tank: &DefaultModule,
        radio: &DefaultModule,
        engine_fire_damage: f32,
    ) -> Self {

        let hull = vehicle.get_child_element("hull");
        let hull_armor = hull.and_then(|hull| hull.get_child_element("armor"));
        let ammo_bay = hull.and_then(|hull| hull.get_child_element("ammoBayHealth"));
        let optics = turret.get_child_element("surveyingDeviceHealth");
        let ring = turret.get_child_element("turretRotatorHealth");

        let track_def = chassis.and_then(|chassis| ModuleHealthDef::read_tracks(track_pair(chassis)));
        let outer_track_def = chassis.and_then(outer_track_pair).and_then(ModuleHealthDef::read_tracks);
        let gun_def = ModuleHealthDef::read_device(materials, "gun", gun.child("armor"), |key| {
            gun.value(&[key]).and_then(pxml::Value::as_float)
        });
        let optics_def = ModuleHealthDef::read_device(materials, "surveyingDevice", turret.get_child_element("armor"), |key| {
            optics?.get_child_float(key)
        });
        let ring_def = ModuleHealthDef::read_device(materials, "turretRotator", hull_armor, |key| {
            ring?.get_child_float(key)
        });
        let engine_def = ModuleHealthDef::read_device(materials, "engine", hull_armor, |key| engine.float(key));
        let fuel_tank_def = ModuleHealthDef::read_device(materials, "fuelTank", hull_armor, |key| fuel_tank.float(key));
        let radio_def = ModuleHealthDef::read_device(materials, "radio", hull_armor, |key| radio.float(key));
        let ammo_bay_def = ModuleHealthDef::read_device(materials, "ammoBay", hull_armor, |key| {
            ammo_bay?.get_child_float(key)
        });

        let health_defs = [
            (VehicleModuleKind::LeftTrack, track_def.clone()),
            (VehicleModuleKind::RightTrack, track_def),
            (VehicleModuleKind::OuterLeftTrack, outer_track_def.clone()),
            (VehicleModuleKind::OuterRightTrack, outer_track_def),
            (VehicleModuleKind::Gun, gun_def),
            (VehicleModuleKind::Optics, optics_def),
            (VehicleModuleKind::Engine, engine_def),
            (VehicleModuleKind::AmmoBay, ammo_bay_def),
            (VehicleModuleKind::FuelTank, fuel_tank_def),
            (VehicleModuleKind::Radio, radio_def),
            (VehicleModuleKind::TurretRotator, ring_def),
        ];

        Self {
            health_defs: health_defs.into_iter()
                .filter_map(|(kind, health_def)| Some((kind, health_def?)))
                .collect(),
            damaged_gun_dispersion_factor: gun.value(&["shotDispersionFactors", "whileGunDamaged"])
                .and_then(pxml::Value::as_float)
                .unwrap_or(1.0),
            engine_fire_chance: engine.float("fireStartingChance").unwrap_or(0.0),
            engine_fire_damage,
        }

    }

}

/// How much damage a module takes, and how the crew repairs it, as `readDeviceHealthParams`
/// reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleHealthDef {
    /// Its health in full, `maxHealth`.
    pub max_health: f32,
    /// The health that the crew repairs it to, `maxRegenHealth`: at it or under, it is
    /// damaged.
    pub repaired_health: f32,
    /// How long the crew takes to repair it, destroyed, in seconds, without any skill.
    pub repair_time: f32,
    /// How its vehicle moving slows its repair, if it does.
    pub repair_limiter_def: Option<RepairLimiterDef>,
    /// The chance that a shell meeting it damages it, up to 1.
    pub hit_chance: f32,
    /// The chance that an explosion reaching it does.
    pub explosion_hit_chance: f32,
    /// Whether a shell meeting it without damaging it stops there, going no farther through the vehicle: its material's
    /// `continueTraceIfNoHit`, false.
    pub stops_shell: bool,
}

impl ModuleHealthDef {

    /// Read that of each track of a pair of a chassis, from its section, see [`track_pair`]: none if it has no
    /// tracks, but wheels.
    fn read_tracks(tracks: &Element) -> Option<Self> {
        tracks.get_child_element("armor")?.get_child("leftTrack")?;
        Some(Self {
            max_health: tracks.get_child_float("maxHealth")?,
            repaired_health: tracks.get_child_float("maxRegenHealth")?,
            repair_time: tracks.get_child_float("repairTime")? / UNSKILLED_REPAIR_SPEED,
            repair_limiter_def: tracks.get_child_element("repairSpeedLimiter").and_then(RepairLimiterDef::read),
            hit_chance: 1.0,
            explosion_hit_chance: 1.0,
            stops_shell: false,
        })
    }

    /// Read that of a module that isn't a track, `read_float` reading its own numbers by their names: its health, and its
    /// chance to be hit, which few have. Else its chances are its part's for its material, in its `armor`, or those of
    /// the common `materials`.
    fn read_device(
        materials: &Element,
        material_name: &str,
        armor: Option<&Element>,
        read_float: impl Fn(&str) -> Option<f32>,
    ) -> Option<Self> {

        let default = materials.get_child_element(material_name)?;
        let overrides = armor.and_then(|armor| armor.get_child_element(material_name));
        let [hit_chance, explosion_hit_chance] = ["chanceToHitByProjectile", "chanceToHitByExplosion"].map(|name| {
            read_float("chanceToHit")
                .or_else(|| overrides?.get_child_float(name))
                .or_else(|| default.get_child_float(name))
        });

        Some(Self {
            max_health: read_float("maxHealth")?,
            repaired_health: read_float("maxRegenHealth")?,
            repair_time: DEVICE_REPAIR_TIME,
            repair_limiter_def: None,
            hit_chance: hit_chance?,
            explosion_hit_chance: explosion_hit_chance?,
            stops_shell: !default.get_child("continueTraceIfNoHit")?.as_boolean()?,
        })

    }

}

/// How a module's repair slows while its vehicle moves, `repairSpeedLimiter`.
#[derive(Debug, Clone, PartialEq)]
pub struct RepairLimiterDef {
    /// What the speed of its repair is multiplied by then.
    pub speed_factor: f32,
    /// The speed over which it slows, in km/h.
    pub start_speed: f32,
    /// The speed under which it is as fast as before again, in km/h.
    pub stop_speed: f32,
}

impl RepairLimiterDef {

    /// Read it from its section.
    fn read(limiter: &Element) -> Option<Self> {
        Some(Self {
            speed_factor: limiter.get_child_float("repairSpeedModifier")?,
            start_speed: limiter.get_child_float("speedToStartLimitedRepair")?,
            stop_speed: limiter.get_child_float("speedToStopLimitedRepair")?,
        })
    }

}

/// A wheel of a chassis: its centre, in the vehicle's frame, and its radius, in metres.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WheelDef {
    /// Its centre, in the vehicle's frame.
    pub center: Vec3,
    /// Its radius, in metres.
    pub radius: f32,
}

/// A chassis' wheels, as its definition names them (`chassis/wheels`) and its model's
/// nodes place them (`<chassis>.visual_processed`): those its tracks rest on, the road
/// wheels, and those its tracks turn around at their ends, the leading ones, its idlers
/// and sprockets, `isLeading`. The return rollers, on top of its tracks, aren't kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Wheels {
    /// Its road wheels, the first `road_count` of them.
    road_defs: [WheelDef; MAX_ROAD_WHEELS],
    /// How many road wheels it has.
    road_count: u8,
    /// The wheels its tracks turn around at their ends, the first `end_count` of them.
    end_defs: [WheelDef; MAX_TRACK_ENDS],
    /// How many wheels its tracks turn around.
    end_count: u8,
    /// How thick its tracks are, in metres: how far above the ground its road wheels'
    /// bottoms are, on average, its origin on the ground.
    pub track_thickness: f32,
}

impl Wheels {

    /// Wheels of these road wheels and track ends, as many as fit, see
    /// [`MAX_ROAD_WHEELS`] and [`MAX_TRACK_ENDS`].
    pub fn new(road_defs: &[WheelDef], end_defs: &[WheelDef], track_thickness: f32) -> Self {
        let road_defs = &road_defs[..road_defs.len().min(MAX_ROAD_WHEELS)];
        let end_defs = &end_defs[..end_defs.len().min(MAX_TRACK_ENDS)];
        let mut wheels = Self {
            road_defs: std::array::from_fn(|_| WheelDef::default()),
            road_count: road_defs.len() as u8,
            end_defs: std::array::from_fn(|_| WheelDef::default()),
            end_count: end_defs.len() as u8,
            track_thickness,
        };
        wheels.road_defs[..road_defs.len()].clone_from_slice(road_defs);
        wheels.end_defs[..end_defs.len()].clone_from_slice(end_defs);
        wheels
    }

    /// Its road wheels.
    pub fn road(&self) -> &[WheelDef] {
        &self.road_defs[..self.road_count as usize]
    }

    /// The wheels at its tracks' ends, the frontmost and the rearmost of each side.
    pub fn ends(&self) -> &[WheelDef] {
        &self.end_defs[..self.end_count as usize]
    }

}

/// A wheel of a chassis' general wheels, see [`GeneralWheels`]: its centre, in the
/// vehicle's frame, its radius and its width, in metres, and whether it steers.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GeneralWheel {
    /// Its centre, in the vehicle's frame.
    pub center: Vec3,
    /// Its radius, in metres.
    pub radius: f32,
    /// How wide its tyre is, in metres: its `geometry/width`, or as wide as its radius
    /// where none is given, our choice.
    pub width: f32,
    /// Whether it steers.
    pub steers: bool,
    /// How far its axle steers it at most turning with no way asked, in radians,
    /// positive to the right, the vehicle turning right, the inner wheel's: its axle's
    /// `axleSteeringLockAngles`. Negative for an axle steering against the front's,
    /// none for one that doesn't steer.
    pub lock: f32,
    /// How far its axle steers it at most driving, as `lock`: its axle's
    /// `axleSteeringAngles`.
    pub on_move: f32,
    /// Whether it rises off the ground in its vehicle's speed mode, see
    /// [`GeneralWheels::raised`].
    pub rises: bool,
}

impl GeneralWheel {

    /// The radius of the circle it turns the vehicle on at its lock, the centre `level`
    /// metres ahead, in metres, see [`GeneralWheels`].
    fn radius_at_lock(&self, level: f32) -> f32 {
        (self.center.z - level).abs() / self.lock.abs().tan() + self.center.x.abs()
    }

}

/// A chassis' general wheels, as its definition names them (`chassis/wheels`, with
/// `generalWheels`): those not under a track, `nonTrack`, by their `index`, which the
/// client turns and rolls by its vehicle's `steeringAngles`, one for each that steers,
/// `steeringProcessor`, and `wheelsScroll`, one for each. How far their axles steer
/// comes from its physics section, and whether it turns on the spot, as tracks do,
/// `isWheeledOnSpotRotation`.
///
/// A chassis whose physics section has a `wheelRiseSpeed` raises its inner axles' wheels, all
/// but its first and last axles', in its vehicle's speed mode: the default of `axleCanBeRised`
/// in `physics_shared.pyc`, the server's own being stripped from the client's definitions. They
/// rise [`WHEEL_RISE_HEIGHT`] in `1 / wheelRiseSpeed` seconds, as the client's
/// `model_assembler.pyc` has them rise.
///
/// They steer as a car's: each pointing where it goes as the vehicle turns about a
/// centre level with its axles that don't steer, between them, else with its middle,
/// those on the inside of the turn more than those outside.
///
/// ```text
///   seen from above, front up, turning right about the centre ·, R from the middle:
///
///     / /     front axle, z ahead of the centre's level
///     | |  ·  axles that don't steer, level with it
///     \ \     rear axle, steering against the front
///
///   a wheel at (x, z) points at atan((z − level) · c / (1 − x · c)), c = 1 / R, the
///   curvature, signed as the turn: the inner one, nearer the centre, the most
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeneralWheels {
    /// Its wheels, by their index, the first `count` of them.
    wheels: [GeneralWheel; MAX_GENERAL_WHEELS],
    /// How many wheels it has.
    count: u8,
    /// Whether it turns on the spot, as tracks do: `isWheeledOnSpotRotation`.
    pub turns_on_spot: bool,
    /// How high its rising wheels rise, in metres, see [`GeneralWheel::rises`]: none if
    /// none does.
    pub rise_height: f32,
    /// How long its rising wheels take to rise, or to come back down, in seconds.
    pub rise_time: f32,
    /// Whether its rising wheels are up: in its vehicle's speed mode, its siege mode's
    /// definition.
    pub raised: bool,
}

impl GeneralWheels {

    /// General wheels of these, by their index, as many as fit, see
    /// [`MAX_GENERAL_WHEELS`].
    pub fn new(wheels: &[GeneralWheel], turns_on_spot: bool) -> Self {
        let wheels = &wheels[..wheels.len().min(MAX_GENERAL_WHEELS)];
        let mut general = Self {
            wheels: [GeneralWheel::default(); MAX_GENERAL_WHEELS],
            count: wheels.len() as u8,
            turns_on_spot,
            rise_height: 0.0,
            rise_time: 0.0,
            raised: false,
        };
        general.wheels[..wheels.len()].copy_from_slice(wheels);
        general
    }

    /// The tightest they turn the vehicle, its curvature, in rad/s for each m/s it
    /// goes, on their locks, else as they steer driving, see [`Self::curvature`].
    pub fn turning(&self, locked: bool) -> f32 {
        self.curvature(self.steering(locked))
    }

    /// How far their keys steer them, on their locks, else driving, by the angle of the
    /// wheel that turns the vehicle the tightest, which [`Self::curvature`] takes, in
    /// radians.
    pub fn steering(&self, locked: bool) -> f32 {
        self.tightest().map_or(0.0, |wheel| if locked { wheel.lock.abs() } else { wheel.on_move.abs() })
    }

    /// The vehicle's curvature, in rad/s for each m/s it goes, positive to the right,
    /// its tightest turning wheel pointing at this angle, positive to the right: one
    /// over the radius of the circle it puts it on, see [`GeneralWheels`].
    ///
    /// ```text
    ///   R = |z − level| / tan |δ| + |x|
    /// ```
    pub fn curvature(&self, angle: f32) -> f32 {
        let Some(wheel) = self.tightest().filter(|_| angle != 0.0) else { return 0.0 };
        angle.signum() / ((wheel.center.z - self.level()).abs() / angle.abs().tan() + wheel.center.x.abs())
    }

    /// How far its tightest turning wheel steers for the vehicle to turn with this
    /// curvature, in rad/s for each m/s, positive to the right, see [`Self::curvature`],
    /// in radians, no further than its lock.
    pub fn steering_for(&self, curvature: f32) -> f32 {
        let Some(wheel) = self.tightest().filter(|_| curvature != 0.0) else { return 0.0 };
        let radius = (1.0 / curvature.abs() - wheel.center.x.abs()).max(1e-3);
        curvature.signum() * ((wheel.center.z - self.level()).abs() / radius).atan().min(wheel.lock.abs())
    }

    /// Where a wheel points, in radians, positive to the right, the vehicle turning
    /// with this curvature, in rad/s for each m/s, positive to the right, see
    /// [`GeneralWheels`]. Without steering, straight ahead.
    pub fn angle(&self, wheel: &GeneralWheel, curvature: f32) -> f32 {
        if !wheel.steers {
            return 0.0;
        }
        ((wheel.center.z - self.level()) * curvature).atan2(1.0 - wheel.center.x * curvature)
    }

    /// The wheel that turns the vehicle the tightest at its lock, the inner one of its
    /// axles that steer, if any steers.
    fn tightest(&self) -> Option<&GeneralWheel> {
        let level = self.level();
        self.all().iter()
            .filter(|wheel| wheel.steers && wheel.lock != 0.0)
            .min_by(|a, b| a.radius_at_lock(level).total_cmp(&b.radius_at_lock(level)))
    }

    /// How far ahead the centre they turn about is level with, in metres: between its
    /// axles that don't steer, else its middle.
    fn level(&self) -> f32 {
        let mut sum = 0.0;
        let mut count = 0;
        for wheel in self.all().iter().filter(|wheel| wheel.lock == 0.0 && wheel.on_move == 0.0) {
            sum += wheel.center.z;
            count += 1;
        }
        if count == 0 { 0.0 } else { sum / count as f32 }
    }

    /// Its wheels, by their index.
    pub fn all(&self) -> &[GeneralWheel] {
        &self.wheels[..self.count as usize]
    }

    /// How high its rising wheels are when they are done rising or coming down, in
    /// metres: up, [`Self::rise_height`], in speed mode, else down, 0.
    pub fn rise_goal(&self) -> f32 {
        if self.raised { self.rise_height } else { 0.0 }
    }

}

/// A shell as the default gun fires it: what the client needs to show its tracer.
#[derive(Debug, Clone, PartialEq)]
pub struct ShotDef {
    pub compact_descr: IntCompactDescr,
    /// Its kind's index in `SHELL_TYPES_LIST`.
    pub kind_index: u8,
    /// In millimetres.
    pub caliber: f32,
    /// Its effects' index in `common/shot_effects.xml`.
    pub effects_index: u8,
    /// The damage sticker a pierce leaves, as its effects give it, `armorPierced`: its
    /// index in `common/damage_stickers.xml`.
    pub pierced_sticker: Option<u8>,
    /// The damage sticker a hit that doesn't pierce leaves, as its effects give it,
    /// `armorResisted`: its index in `common/damage_stickers.xml`.
    pub resisted_sticker: Option<u8>,
    /// Its prefab effects' index in `common/prefab_effects/shot_effects.xml`: its own
    /// `prefabEffects`, else its kind's default in `common/vehicle.xml`.
    pub prefab_effects_index: Option<u8>,
    /// In m/s and m/s², scaled by `projectileSpeedFactor` as the client's item loader
    /// does.
    pub speed: f32,
    pub gravity: f32,
    /// In metres.
    pub max_distance: f32,
    /// The damage it deals to a vehicle it pierces, on average, within 50 m.
    pub damage_near: f32,
    /// The same at 500 m and beyond, see [`Self::damage_at`].
    pub damage_far: f32,
    /// Its average damage to a module that isn't a track up to 50 m, in health points, `damage/devices`, see
    /// [`Self::module_damage_at`].
    pub module_damage_near: f32,
    /// The same at 500 m and beyond.
    pub module_damage_far: f32,
    /// The armour it pierces within 50 m, in millimetres, as the gun fires it.
    pub pen_near: f32,
    /// The same at 500 m and beyond, see [`Self::pen_at`].
    pub pen_far: f32,
    /// How much its penetration varies, either way, as a share of it.
    pub pen_randomization: f32,
    /// How much it turns toward an armour's normal as it hits it, in radians: AP kinds
    /// only.
    pub normalization_angle: f32,
    /// The cosine of the angle from an armour's normal past which it ricochets off it:
    /// none for the kinds that never do.
    pub ricochet_angle_cos: Option<f32>,
    /// The share of its penetration a HEAT jet loses per metre once through a screen.
    pub jet_pen_loss: f32,
    /// How far an HE shell's explosion damages, in metres: its gun's shot's
    /// `explosionRadius`, else its own, else `caliber² / 5555`, as the legacy HE
    /// mechanics have it.
    pub explosion_radius: f32,
    /// How far its explosion reaches the destructibles around it, in metres: as far as
    /// the client's explosion pushes what it broke, its effects'
    /// `physicsParams/splashRadius`, and no less than [`Self::explosion_radius`].
    pub splash_radius: f32,
    /// How it stuns the crews of the vehicles near where it explodes, if it does.
    pub stun_def: Option<StunDef>,
}

/// How a shell stuns, as `gun_readers.readStunParams` reads it from the shell, its
/// gun's shot overriding it, the rest from `common/stun.xml`. A vehicle within its
/// radius is stunned for a share of its duration, at a share of its effect: each a
/// guaranteed part, and a part that grows with the damage it took.
#[derive(Debug, Clone, PartialEq)]
pub struct StunDef {
    /// In metres: the shell's explosion radius unless set.
    pub radius: f32,
    /// Its longest, in seconds.
    pub duration: f32,
    /// Its shortest, in seconds, `minStunDuration`.
    pub min_duration: f32,
    /// How strong it is, of the full stun's effect, at most 1.
    pub factor: f32,
    /// The share of its duration any stun lasts, and the share the damage adds.
    pub guaranteed_duration: f32,
    pub damage_duration_coeff: f32,
    /// The share of its effect any stun has, and the share the damage adds.
    pub guaranteed_effect: f32,
    pub damage_effect_coeff: f32,
    /// What the full stun does to a vehicle, the same for every shell.
    pub effects: StunEffects,
}

/// What a stun does to a vehicle, as `common/stun.xml` gives it in full: factors of its
/// engine's power, its top speeds and how fast it turns, its turret's traverse, its view
/// range, its reload and aiming times, and its gun's dispersion, at rest and as it moves,
/// turns or turns its turret. A weaker stun has each factor that much nearer 1, see
/// [`Self::scaled`].
#[derive(Debug, Clone, PartialEq)]
pub struct StunEffects {
    pub engine_power: f32,
    pub max_speed: f32,
    pub rotation_speed: f32,
    pub turret_traverse: f32,
    pub view_distance: f32,
    pub reload_time: f32,
    pub aiming_time: f32,
    pub min_dispersion: f32,
    pub movement_dispersion: f32,
    pub rotation_dispersion: f32,
    pub turret_rotation_dispersion: f32,
}

/// `SHELL_TYPES`, by their index in `SHELL_TYPES_LIST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    HollowCharge = 0,
    HighExplosive = 1,
    ArmorPiercing = 2,
    ArmorPiercingHe = 3,
    ArmorPiercingCr = 4,
    Smoke = 5,
}

impl ShotDef {

    /// The shot of the shell `shell_name` as its gun's `shot` has it, as `_readShell`
    /// and `gun_readers.readShot` read them, with the game's common definitions in
    /// `files`.
    fn read(files: &ShotFiles, shell_name: &str, shot: &Element) -> io::Result<Self> {

        let shell = files.shells.get_child_element(shell_name)
            .ok_or_else(|| invalid(format!("no definition for shell {shell_name}")))?;
        let shell_id = shell.get_child_integer("id")
            .ok_or_else(|| invalid(format!("no id for shell {shell_name}")))?;
        let compact_descr = IntCompactDescr {
            item_type: ItemType::Shell,
            nation: files.nation_id,
            id: shell_id as u16,
        };

        let kind_name = shell.get_child_string("kind")
            .ok_or_else(|| invalid(format!("shell {shell_name} has no kind")))?;
        let kind = SHELL_KINDS.iter().position(|&kind| kind == kind_name)
            .ok_or_else(|| invalid(format!("shell {shell_name} has no known kind")))? as u8;
        let caliber = shell.get_child_float("caliber")
            .ok_or_else(|| invalid(format!("shell {shell_name} has no caliber")))?;
        let damage = shell.get_child_value_at(&["damage", "armor"])
            .and_then(float_pair)
            .ok_or_else(|| invalid(format!("shell {shell_name} has no damage")))?;
        let module_damage = shell.get_child_value_at(&["damage", "devices"])
            .and_then(float_pair)
            .ok_or_else(|| invalid(format!("shell {shell_name} has no damage to modules")))?;
        let pen = shot.get_child_value("piercingPower")
            .and_then(float_pair)
            .ok_or_else(|| invalid(format!("shell {shell_name} has no penetration")))?;
        let [speed, gravity, max_distance] = ["speed", "gravity", "maxDistance"]
            .map(|key| shot.get_child_float(key)
                .ok_or_else(|| invalid(format!("shell {shell_name} has no {key}"))));
        let speed_factor = files.projectile_speed_factor;

        // As `_readShell` reads each kind's own parameters, `_SHELL_EXTRA_DATA` the
        // ones the kind uses.
        let ricochet_angle_cos = shell.get_child_float("ricochetAngle")
            .filter(|_| matches!(kind_name, "ARMOR_PIERCING" | "ARMOR_PIERCING_CR" | "HOLLOW_CHARGE"))
            .map(|angle| angle.to_radians().cos());
        let normalization_angle = shell.get_child_float("normalizationAngle")
            .filter(|_| kind_name.starts_with("ARMOR_PIERCING"))
            .unwrap_or(0.0)
            .to_radians();

        let explosion_radius = shot.get_child_float("explosionRadius")
            .or_else(|| shell.get_child_float("explosionRadius"))
            .filter(|&radius| radius > 0.0)
            .unwrap_or(caliber * caliber / 5555.0);
        let effects = shell.get_child_string("effects")
            .ok_or_else(|| invalid(format!("shell {shell_name} has no effects")))?;
        let splash_radius = files.splash_radius(effects, explosion_radius);
        let high_explosive = kind_name == "HIGH_EXPLOSIVE";

        Ok(Self {
            compact_descr,
            kind_index: kind,
            caliber,
            effects_index: files.effects_index(effects)
                .ok_or_else(|| invalid(format!("shell {shell_name} has no known effects")))?,
            pierced_sticker: files.sticker(effects, "armorPierced"),
            resisted_sticker: files.sticker(effects, "armorResisted"),
            prefab_effects_index: files.prefab_effects_index(shell, kind_name),
            speed: speed? * speed_factor,
            gravity: gravity? * speed_factor * speed_factor,
            max_distance: max_distance?,
            damage_near: damage[0],
            damage_far: damage[1],
            module_damage_near: module_damage[0],
            module_damage_far: module_damage[1],
            pen_near: pen[0],
            pen_far: pen[1],
            pen_randomization: shell.get_child_float("piercingPowerRandomization")
                .unwrap_or(DEFAULT_PEN_RANDOMIZATION),
            normalization_angle,
            ricochet_angle_cos,
            jet_pen_loss: 10.0 * shell.get_child_float("piercingPowerLossFactorByDistance").unwrap_or(0.0),
            explosion_radius,
            splash_radius,
            stun_def: StunDef::read(shell, shot, &files.stun_defaults, high_explosive, explosion_radius),
        })

    }

    pub fn kind(&self) -> ShellKind {
        match self.kind_index {
            0 => ShellKind::HollowCharge,
            1 => ShellKind::HighExplosive,
            2 => ShellKind::ArmorPiercing,
            3 => ShellKind::ArmorPiercingHe,
            4 => ShellKind::ArmorPiercingCr,
            _ => ShellKind::Smoke,
        }
    }

    /// Its kind as the damage log shows it, a `BATTLE_LOG_SHELL_TYPES`: an HE shell's
    /// legacy mechanics, with a stun or without.
    pub fn log_kind(&self) -> u8 {
        match self.kind() {
            ShellKind::HollowCharge => 0,
            ShellKind::ArmorPiercing => 1,
            ShellKind::ArmorPiercingHe => 2,
            ShellKind::ArmorPiercingCr => 3,
            ShellKind::Smoke => 4,
            ShellKind::HighExplosive if self.stun_def.is_some() => 6,
            ShellKind::HighExplosive => 7,
        }
    }

    /// Its penetration after flying this many metres: linear from 50 m to 500 m, as
    /// `computePiercingPowerAtDist` interpolates it.
    pub fn pen_at(&self, distance: f32) -> f32 {
        interpolate_by_distance([self.pen_near, self.pen_far], distance)
    }

    /// Its average damage after flying this many metres, as `computeDamageAtDist`
    /// interpolates it.
    pub fn damage_at(&self, distance: f32) -> f32 {
        interpolate_by_distance([self.damage_near, self.damage_far], distance)
    }

    /// Its average damage to a module that isn't a track after flying this many metres, as [`Self::damage_at`].
    pub fn module_damage_at(&self, distance: f32) -> f32 {
        interpolate_by_distance([self.module_damage_near, self.module_damage_far], distance)
    }

    /// This shell as its gun's own entry for it in a vehicle's `shots` overrides it,
    /// `local`, as `_readShotLocal` and `_readShellLocal` read it, with the game's common
    /// definitions in `files`: its damage, an AP kind's normalization and ricochet
    /// angle, a HEAT shell's ricochet angle and loss behind a screen, its effects, its
    /// penetration, speed, gravity and range.
    fn local(&self, local: &Element, files: &ShotFiles) -> Self {

        let mut shot_def = self.clone();
        let kind = self.kind();
        let projectile_speed_factor = files.projectile_speed_factor;

        if let Some([near, far]) = local.get_child_value_at(&["damage", "armor"]).and_then(float_pair) {
            shot_def.damage_near = near;
            shot_def.damage_far = far;
        }
        if let Some([near, far]) = local.get_child_value_at(&["damage", "devices"]).and_then(float_pair) {
            shot_def.module_damage_near = near;
            shot_def.module_damage_far = far;
        }

        let ricochets = matches!(
            kind,
            ShellKind::ArmorPiercing |
            ShellKind::ArmorPiercingHe |
            ShellKind::ArmorPiercingCr |
            ShellKind::HollowCharge
        );
        if let Some(angle) = local.get_child_float("ricochetAngle").filter(|_| ricochets) {
            shot_def.ricochet_angle_cos = Some(angle.to_radians().cos());
        }
        if let Some(angle) = local.get_child_float("normalizationAngle").filter(|_| kind != ShellKind::HollowCharge && ricochets) {
            shot_def.normalization_angle = angle.to_radians();
        }
        if let Some(loss) = local.get_child_float("piercingPowerLossFactorByDistance").filter(|_| kind == ShellKind::HollowCharge) {
            shot_def.jet_pen_loss = 10.0 * loss;
        }

        if let Some(effects) = local.get_child_string("effects") {
            if let Some(effects_index) = files.effects_index(effects) {
                shot_def.effects_index = effects_index;
                shot_def.pierced_sticker = files.sticker(effects, "armorPierced");
                shot_def.resisted_sticker = files.sticker(effects, "armorResisted");
                shot_def.splash_radius = files.splash_radius(effects, shot_def.explosion_radius);
            }
        }

        if let Some([near, far]) = local.get_child_value("piercingPower").and_then(float_pair) {
            shot_def.pen_near = near;
            shot_def.pen_far = far;
        }
        if let Some(speed) = local.get_child_float("speed") {
            shot_def.speed = speed * projectile_speed_factor;
        }
        if let Some(gravity) = local.get_child_float("gravity") {
            shot_def.gravity = gravity * projectile_speed_factor * projectile_speed_factor;
        }
        if let Some(max_distance) = local.get_child_float("maxDistance") {
            shot_def.max_distance = max_distance;
        }

        shot_def

    }

}

impl StunDef {

    /// A shell's stun, if it has one: its `hasStun` and parameters, its gun's `shot`
    /// overriding them, its other parameters from `defaults`, `common/stun.xml`, and
    /// its radius, unless set, the explosion's of an HE shell, `explosion_radius`.
    pub fn read(shell: &Element, shot: &Element, defaults: &Element, high_explosive: bool, explosion_radius: f32) -> Option<Self> {

        let has_stun = shot.get_child_boolean("hasStun")
            .or_else(|| shell.get_child_boolean("hasStun"))
            .unwrap_or(false);
        if !has_stun {
            return None;
        }

        let sections = [shot, shell, defaults];
        let radius = Self::param(&sections, "stunRadius")
            .or_else(|| high_explosive.then_some(explosion_radius))?;

        Some(Self {
            radius,
            duration: Self::param(&sections, "stunDuration").or_else(|| defaults.get_child_float("baseStunDuration"))?,
            min_duration: defaults.get_child_float("minStunDuration")?,
            factor: Self::param(&sections, "stunFactor").unwrap_or(1.0),
            guaranteed_duration: Self::param(&sections, "guaranteedStunDuration")?,
            damage_duration_coeff: Self::param(&sections, "damageDurationCoeff")?,
            guaranteed_effect: Self::param(&sections, "guaranteedStunEffect")?,
            damage_effect_coeff: Self::param(&sections, "damageEffectCoeff")?,
            effects: StunEffects::read(defaults)?,
        })

    }

    /// A stun parameter of the first of these sections that has it: the shot's, the
    /// shell's, then the defaults'.
    fn param(sections: &[&Element], name: &str) -> Option<f32> {
        sections.iter().find_map(|section| section.get_child_float(name))
    }

    /// How long a vehicle that took this share of the shell's damage is stunned, in
    /// seconds, and how strongly, of the full effect: the guaranteed parts, and the
    /// damage's parts grown by its share, the duration no shorter than its shortest.
    pub fn of_damage(&self, share: f32) -> (f32, f32) {
        let share = share.clamp(0.0, 1.0);
        let duration = self.duration * (self.guaranteed_duration + self.damage_duration_coeff * share);
        let effect = self.factor * (self.guaranteed_effect + self.damage_effect_coeff * share);
        (duration.max(self.min_duration), effect.min(1.0))
    }

}

impl StunEffects {

    /// The full stun's effects, from `common/stun.xml`, 1 for the factors it lacks.
    pub fn read(config: &Element) -> Option<Self> {
        Some(Self {
            engine_power: config.get_child_float("stunFactorEnginePower")?,
            max_speed: config.get_child_float("stunFactorMaxSpeed")?,
            rotation_speed: config.get_child_float("stunFactorVehicleRotationSpeed")?,
            turret_traverse: config.get_child_float("stunFactorTurretTraverse")?,
            view_distance: config.get_child_float("stunFactorViewDistance")?,
            reload_time: config.get_child_float("stunFactorReloadTime").unwrap_or(1.0),
            aiming_time: config.get_child_float("stunFactorAimingTime").unwrap_or(1.0),
            min_dispersion: config.get_child_float("stunFactorMinShotDispersion").unwrap_or(1.0),
            movement_dispersion: config.get_child_float("stunFactorVehicleMovementShotDispersion").unwrap_or(1.0),
            rotation_dispersion: config.get_child_float("stunFactorVehicleRotationShotDispersion").unwrap_or(1.0),
            turret_rotation_dispersion: config.get_child_float("stunFactorTurretRotationShotDispersion").unwrap_or(1.0),
        })
    }

    /// Those of a stun this strong, a share of the full stun's: each factor moved from 1
    /// toward its full value by the share.
    pub fn scaled(&self, effect: f32) -> Self {
        Self {
            engine_power: Self::toward(self.engine_power, effect),
            max_speed: Self::toward(self.max_speed, effect),
            rotation_speed: Self::toward(self.rotation_speed, effect),
            turret_traverse: Self::toward(self.turret_traverse, effect),
            view_distance: Self::toward(self.view_distance, effect),
            reload_time: Self::toward(self.reload_time, effect),
            aiming_time: Self::toward(self.aiming_time, effect),
            min_dispersion: Self::toward(self.min_dispersion, effect),
            movement_dispersion: Self::toward(self.movement_dispersion, effect),
            rotation_dispersion: Self::toward(self.rotation_dispersion, effect),
            turret_rotation_dispersion: Self::toward(self.turret_rotation_dispersion, effect),
        }
    }

    /// A full stun's factor moved from 1 toward it by this share of the full effect.
    fn toward(factor: f32, effect: f32) -> f32 {
        1.0 + (factor - 1.0) * effect
    }

    /// How a stunned vehicle moves: its engine weaker, its top speeds lower, and its
    /// hull turning slower.
    pub fn mobility(&self, mobility_def: &MobilityDef) -> MobilityDef {
        MobilityDef {
            engine_power: mobility_def.engine_power * self.engine_power,
            speed_forward: mobility_def.speed_forward * self.max_speed,
            speed_backward: mobility_def.speed_backward * self.max_speed,
            rotation_speed: mobility_def.rotation_speed.map(|speed| speed * self.rotation_speed),
            ..mobility_def.clone()
        }
    }

    /// How a stunned vehicle aims: its turret slower, its aiming longer, its reload too,
    /// and its gun more dispersed.
    pub fn aiming(&self, aiming_def: &AimingDef) -> AimingDef {
        AimingDef {
            turret_rotation_speed: aiming_def.turret_rotation_speed * self.turret_traverse,
            aiming_time: aiming_def.aiming_time * self.aiming_time,
            reload_time: aiming_def.reload_time * self.reload_time,
            dispersion_angle: aiming_def.dispersion_angle * self.min_dispersion,
            dispersion_movement: aiming_def.dispersion_movement * self.movement_dispersion,
            dispersion_rotation: aiming_def.dispersion_rotation * self.rotation_dispersion,
            dispersion_turret_rotation: aiming_def.dispersion_turret_rotation * self.turret_rotation_dispersion,
            ..aiming_def.clone()
        }
    }

}

/// A value at a distance between its values at [`INTERPOLATION_DISTANCES`], held before
/// the first, carried on past the last, never below zero.
fn interpolate_by_distance([near, far]: [f32; 2], distance: f32) -> f32 {
    let [first, last] = INTERPOLATION_DISTANCES;
    let t = (distance.max(first) - first) / (last - first);
    (near + (far - near) * t).max(0.0)
}

/// How the default turret and gun aim, in the units the client's own item loader
/// converts them to: speeds in rad/s, dispersion factors per m/s and per rad/s.
#[derive(Debug, Clone, PartialEq)]
pub struct AimingDef {
    pub turret_rotation_speed: f32,
    pub gun_rotation_speed: f32,
    /// Seconds for the dispersion to shrink by e.
    pub aiming_time: f32,
    pub dispersion_turret_rotation: f32,
    pub dispersion_after_shot: f32,
    pub dispersion_movement: f32,
    pub dispersion_rotation: f32,
    /// What the dispersion that these four add is multiplied by, 1 without optional devices: its client knows it by those
    /// of its vehicle, and isn't told.
    pub added_dispersion_factor: f32,
    /// The turret's yaw limits relative to the hull, in radians, positive rightward:
    /// None when it turns all around, as `turretYawLimits` has it within ±179°.
    pub yaw_limits: Option<(f32, f32)>,
    /// The gun's pitch limits, in radians, positive downward: the highest elevation
    /// and the deepest depression for each turret yaw.
    pub min_pitch: PitchCurve,
    pub max_pitch: PitchCurve,
    /// The base dispersion angle, in radians: `atan(shotDispersionRadius / 100)`.
    pub dispersion_angle: f32,
    /// The first shell's speed in m/s and gravity in m/s², scaled by the game's
    /// `projectileSpeedFactor` as the client's item loader does.
    pub shot_speed: f32,
    pub shot_gravity: f32,
    /// Seconds between two shots, before crew and equipment.
    pub reload_time: f32,
    /// Where the turret turns, from the vehicle's origin: the chassis' `hullPosition`
    /// plus the hull's turret position.
    pub turret_position: Vec3,
    /// Where the gun pitches, from the turret's pivot, turning with it.
    pub gun_position: Vec3,
    /// How far its barrel goes ahead of where it pitches, in metres: its collision model's
    /// bounds, as the client takes its muzzle from them.
    pub gun_length: f32,
    /// The yaw its turret stays at, in radians, as `staticTurretYaw` has it: its yaw
    /// limits close onto it while its hull drives or switches its siege mode, as the
    /// client's `VehicleGunRotator` closes them. None for most guns.
    pub static_yaw: Option<f32>,
    /// The pitch its gun stays at, in radians, as `staticPitch` has it: its pitch limits
    /// close onto it while it switches its siege mode. None for most guns.
    pub static_pitch: Option<f32>,
    /// How its hull aims its gun, if it does: a Strv 103's, its `hull_aiming` section.
    pub hull_aiming: Option<HullAimingDef>,
}

/// How a vehicle's hull aims its gun, its `hull_aiming` section, as
/// `_readHullAimingParams` reads it, for a gun that barely turns on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct HullAimingDef {
    /// Whether its hull turns toward the point its gun tracks, unless `yawDisabled`.
    pub yaw: bool,
    /// How its suspension tilts its hull for its gun to pitch, if it does, `pitch`
    /// enabled: a Strv 103's in siege mode.
    pub pitch: Option<HullPitchDef>,
}

/// How a vehicle's suspension tilts its hull for its gun to pitch, its
/// `hull_aiming/pitch` section, as `_readHullAimingParams` reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct HullPitchDef {
    /// How fast it tilts, in rad/s: `wheelsCorrectionSpeed`.
    pub speed: f32,
    /// The most it tilts nose up, in radians, positive downward as a gun's pitch:
    /// `wheelsCorrectionAngles/pitchMin`.
    pub min: f32,
    /// The most it tilts nose down: `wheelsCorrectionAngles/pitchMax`.
    pub max: f32,
    // TODO: Read `isFlexible`, which the STB-1's and the Type 71's set, once we know
    // what it changes in how they tilt.
}

/// How far the vehicle sees with its default turret, how hard it is to see, and how far its radio reaches, as the
/// client's `vehicles.pyc` reads them: before crew, equipment and the camouflage paint's
/// bonus.
#[derive(Debug, Clone, PartialEq)]
pub struct VisionDef {
    /// How far its turret sees, in metres: its `circularVisionRadius`.
    pub view_range: f32,
    /// Its camouflage standing still and moving, as a share of an observer's view range
    /// beyond the closest it is always seen at: its `invisibility` `still` and `moving`.
    pub camouflage_still: f32,
    pub camouflage_moving: f32,
    /// The share of its camouflage it keeps right after firing: its default gun's
    /// `invisibilityFactorAtShot`, the vehicle's own for a shared gun if it sets one.
    pub camouflage_at_shot: f32,
    /// How far its default radio reaches, in metres: its `distance`.
    pub radio_range: f32,
}

/// How the default gun's shells come, beyond one per reload: from a magazine (`clip` to
/// the game), in bursts, as `_readGunClip` and `_readGunBurst` read them, its own section for the vehicle if
/// it has one, else the shared gun's.
#[derive(Debug, Clone, PartialEq)]
pub struct MagazineDef {
    /// The shells in a full magazine, 1 without one: the gun reloads it whole once
    /// empty, in its reload time.
    pub size: u32,
    /// Seconds between two shots of the magazine, from its `rate` per minute.
    pub interval: f32,
    /// The shells the gun fires each time it is fired, 1 without bursts.
    pub burst_size: u32,
    /// Seconds between two shells of a burst, from its `rate` per minute.
    pub burst_interval: f32,
    /// How it fires its magazine while its trigger is held, for a gun tagged
    /// `autoShoot`.
    pub auto_shoot_def: Option<AutoShootDef>,
    /// Its two barrels, for a gun tagged `dualGun`.
    pub dual_gun_def: Option<DualGunDef>,
    /// How it heats as it fires, for a gun with the `temperatureGun` mechanic.
    pub heat_def: Option<GunHeatDef>,
    /// How much more it disperses after a shot, until it cools down, for a gun tagged
    /// `dualAccuracy`: a Type 71's.
    pub dual_accuracy_def: Option<DualAccuracyDef>,
    /// How its magazine loads one shell at a time, for a gun with an `autoreload`
    /// section: a Progetto 65's.
    pub auto_reload_def: Option<AutoReloadDef>,
    /// How it fires its bursts only once charged, for a gun with the `chargeableBurst`
    /// mechanic: a Black Rock's.
    pub chargeable_burst_def: Option<ChargeableBurstDef>,
    /// How its shot heats up before it is fired, for a vehicle with the `chargeShot`
    /// mechanic: an Object 432U's.
    pub charge_shot_def: Option<ChargeShotDef>,
    /// How its magazine's shell loading is hurried on demand, for a vehicle with the
    /// `autoreloaderSurge` mechanic: a CAV mod. 71's.
    pub auto_reload_surge_def: Option<AutoReloadSurgeDef>,
    /// How its shot gets more accurate while its vehicle stays slow, for a vehicle with
    /// the `accuracyStacks` mechanic: a Leopard 120 Verbessert's.
    pub accuracy_stacks_def: Option<AccuracyStacksDef>,
    /// How its magazine reloads only with its turret locked, and stops on demand, for a
    /// gun with the `stationaryReload` mechanic: an AS XX 40 t's.
    pub stationary_reload_def: Option<StationaryReloadDef>,
    /// How its magazine starts reloading holding its last shell, which it still fires,
    /// for a gun with the `extraShotClip` mechanic: an AMX 67 Imbattable's.
    pub extra_shot_clip_def: Option<ExtraShotClipDef>,
    /// How its gun's charge builds up and boosts its shells' damage, for a gun with the
    /// `propellantAfterburnerGun` mechanic: a Fauteur's.
    pub propellant_gun_def: Option<PropellantGunDef>,
    /// How its gun fires early during its reload, for a gun with the `lowChargeShot`
    /// mechanic: a Gorilla's.
    pub low_charge_shot_def: Option<LowChargeShotDef>,
    /// How its shot heats up while its vehicle stays slow, for a vehicle with the
    /// `overheatStacks` mechanic: a Hirschkäfer's.
    pub overheat_stacks_def: Option<OverheatStacksDef>,
}

/// How a vehicle's next shot gets more accurate while it stays slow, its
/// `mechanics/accuracyStacks` section, as `AccuracyStacksParams` reads it: a level
/// after each gain time spent slow enough, each less dispersed, its top one stabilized
/// too; a shot drops it back.
#[derive(Debug, Clone, PartialEq)]
pub struct AccuracyStacksDef {
    /// Its top level: `levelMax`.
    pub max_level: u8,
    /// Its level as its battle starts: `levelInitial`.
    pub initial_level: u8,
    /// Its level once its gun fired: `levelAfterShot`.
    pub level_after_shot: u8,
    /// How much less its gun disperses per level, a share of its dispersion:
    /// `aimLevelBonus`.
    pub level_dispersion_bonus: f32,
    /// The most less its gun disperses from its levels, a share of its dispersion:
    /// `aimBonusCap`.
    pub max_dispersion_bonus: f32,
    /// The fastest it gains levels at, in km/h: `gainMaxSpd`.
    pub max_gain_speed: f32,
    /// How long a level takes to gain, in seconds: `gainTime`.
    pub gain_time: f32,
    /// How much less its gun disperses moving and turning at its top level, a share of
    /// those dispersions: `stabilizeBonus`.
    pub stabilize_bonus: f32,
}

/// How a vehicle's next shot heats up while it stays slow, its
/// `mechanics/overheatStacks` section, as `OverheatStacksParams` reads it: past a delay
/// spent slow enough, its levels climb a step after each gain time, up to its top one,
/// each dealing more damage, less dispersed; faster, the delay drains, then its levels;
/// a shot or a shell change drops them all.
#[derive(Debug, Clone, PartialEq)]
pub struct OverheatStacksDef {
    /// Its top level: `levelMax`, always [`OVERHEAT_MAX_LEVEL`].
    pub max_level: u8,
    /// How long each step of its levels takes, gained or lost, in seconds: `gainTime`,
    /// always [`OVERHEAT_GAIN_TIME`].
    pub gain_time: f32,
    /// How long its levels take to climb from none to its top one, in seconds:
    /// `heatingTime`.
    pub heating_time: f32,
    /// How long its levels take to drop from its top one to none, in seconds:
    /// `coolingTime`.
    pub cooling_time: f32,
    /// What its shot's damage is multiplied by at its top level: `dmgBonus`.
    pub damage_bonus: f32,
    /// One more than how much less its shot disperses at its top level, a share of its
    /// dispersion: `aimBonus`.
    pub aim_bonus: f32,
    /// The fastest it heats at, in km/h: `gainMaxSpd`.
    pub max_gain_speed: f32,
    /// How long it stays slow enough before its levels climb, and too fast before they
    /// drop, in seconds: `delayTimerDuration`.
    pub delay_time: f32,
}

/// How a vehicle hurries its magazine's shell loading on demand, its
/// `mechanics/autoreloaderSurge` section, as `AutoreloaderSurgeParams` reads it: each
/// charge spent cuts the shell loading to a short fixed time, the charges coming back
/// one at a time, faster while its magazine is full.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoReloadSurgeDef {
    /// The most charges it holds: `maxCharges`.
    pub max_charges: u8,
    /// The charges it holds as its battle starts: `startCharges`.
    pub start_charges: u8,
    /// How long a charge takes to come back while its magazine is not full, in
    /// seconds: `chargeTimeSRegular`.
    pub charge_time: f32,
    /// How long a charge takes to come back while its magazine is full, in seconds:
    /// `chargeTimeSFullClip`.
    pub full_charge_time: f32,
    /// How long the shell loading takes from a charge spent, in seconds: `reloadTime`.
    pub reload_time: f32,
}

/// How a gun reloads its magazine only with its turret locked, its
/// `mechanics/stationaryReload` section, as `StationaryReloadParams` reads it: its turret
/// turns to fixed angles and locks there, waits, loads its shells one at a time, then
/// waits again before it is free to fire; its reload stops on demand once it holds a
/// shell. Its turret turns at its own speed, both `…SpeedFactor`s of the guns having it
/// being 1.
#[derive(Debug, Clone, PartialEq)]
pub struct StationaryReloadDef {
    /// How long it waits once its turret is locked, before it loads, in seconds:
    /// `preparingDelay`.
    pub preparing_delay: f32,
    /// How long it waits once loaded or stopped, before it fires, in seconds:
    /// `finishingDelay`.
    pub finishing_delay: f32,
    /// The turret's yaw it is locked at, on the hull, in radians: `fixAngles`' first,
    /// in degrees.
    pub fix_yaw: f32,
    /// The gun's pitch it is locked at, in radians: `fixAngles`' second, in degrees.
    pub fix_pitch: f32,
}

/// How a gun's charge builds up and boosts its shells' damage, its
/// `mechanics/propellantAfterburnerGun` section, as `PropellantGunParams` reads it: it
/// charges over time up to its limit, its overcharge's once that limit is lifted, and
/// discharges back to its limit once set again; each shell fired deals more the higher
/// it is, and spends some. Its `shouldPauseOnReload` is false on the guns having it,
/// and not read.
#[derive(Debug, Clone, PartialEq)]
pub struct PropellantGunDef {
    /// How fast it charges, per second: `chargingPerSec`.
    pub charge_rate: f32,
    /// How fast it discharges down to its limit, per second: `dischargingPerSec`.
    pub discharge_rate: f32,
    /// The charge a shell fired spends: `chargeSpendingAfterShot`.
    pub shot_cost: f32,
    /// The shells it boosts none of, by integer descriptor: `forbiddenShells`.
    pub forbidden_shells: Vec<IntCompactDescr>,
    /// How long it waits after a shot before it charges again, in seconds:
    /// `chargeDelay`.
    pub charge_delay: f32,
    /// How long its limit can't be switched again once switched, in seconds:
    /// `overchargeSwitchCooldown`.
    pub switch_cooldown: f32,
    /// Its stages, by their top charge, those of its overcharge last:
    /// `chargeStages`.
    pub stage_defs: Vec<PropellantStageDef>,
}

/// A stage of a gun's charge, a `chargeStages/stage` section: from the previous
/// stage's top charge to its own, its shells' damage factor rising from its first to
/// its last.
#[derive(Debug, Clone, PartialEq)]
pub struct PropellantStageDef {
    /// Its top charge: `maxCharge`.
    pub max_charge: f32,
    /// Whether it is reached only with its limit lifted: `isOvercharge`.
    pub overcharge: bool,
    /// What its shells' damage is multiplied by, at its start and at its top charge:
    /// `damageFactorLimits`.
    pub damage_factors: [f32; 2],
    /// What its gun's dispersion is multiplied by, its
    /// `dynAttrs/multShotDispersionFactor` modifiers.
    pub dispersion_factor: f32,
    /// What its gun's aiming time is multiplied by, its `dynAttrs/gun/aimingTime`
    /// modifiers.
    pub aiming_time_factor: f32,
}

/// How a gun's magazine reloads holding its last shell, its `mechanics/extraShotClip`
/// section, as `ExtraShotClipParams` reads it: its whole reload starts once its magazine
/// holds one shell, which it still fires meanwhile, its reload then taking longer.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtraShotClipDef {
    /// How much longer its reload takes once its last shell is fired during it, in
    /// seconds: `extraReloadTime`.
    pub extra_reload_time: f32,
}

/// How a gun fires early during its reload, its `mechanics/lowChargeShot` section, as
/// `LowChargeShotParams` reads it: from this share of its reload on, a low-charge shot,
/// its siege mode's shells, more dispersed; not in its last seconds, then a full one
/// once loaded. Its siege mode is its low charge, which the server switches.
#[derive(Debug, Clone, PartialEq)]
pub struct LowChargeShotDef {
    /// The share of its reload after which it fires a low-charge shot:
    /// `reloadTimeCoefficient`, which `getLowChargeReloadTime` takes as its rate of
    /// fire with them.
    pub reload_time_factor: f32,
    /// How long before its reload ends it fires nothing, in seconds:
    /// `almostFinishedTime`.
    pub almost_finished_time: f32,
    /// What its dispersion is multiplied by for a low-charge shot: its
    /// `dynAttrs/multShotDispersionFactor` modifiers.
    pub dispersion_factor: f32,
}

/// How a vehicle's shot heats up before it is fired, its `mechanics/chargeShot` section,
/// as `ChargeShotParams` reads it: started on a loaded gun, it climbs a level after
/// each level's time, each dealing more damage; at its top level it waits its last
/// time for the shot, then blocks the gun.
#[derive(Debug, Clone, PartialEq)]
pub struct ChargeShotDef {
    /// How long each level lasts, in seconds, `timePerLevel`: its first ones before the
    /// next level, its top one's before the gun is blocked.
    pub level_times: Vec<f32>,
    /// What each level multiplies its shot's damage by, `damageFactorsPerLevel`.
    pub damage_factors: Vec<f32>,
    /// How long the gun is blocked, in seconds, its top level held too long:
    /// `shotBlockTime`.
    pub block_time: f32,
}

/// How a gun fires its bursts only once charged, its `mechanics/chargeableBurst` section,
/// as `ChargeableBurstParams` reads it: single shells until they pierced enemies so many
/// times, then a burst, aiming as its modifiers have it until the burst is fired.
#[derive(Debug, Clone, PartialEq)]
pub struct ChargeableBurstDef {
    /// The enemies its shells pierce before its burst is charged: `penetrationCount`.
    pub penetration_count: u32,
    /// What its aiming time is multiplied by while charged, its
    /// `dynAttrs/gun/aimingTime` modifiers.
    pub aiming_time: f32,
    /// What its dispersion while moving is multiplied by while charged, its
    /// `dynAttrs/chassis/shotDispersionFactors/movement` modifiers.
    pub dispersion_movement: f32,
    /// What its dispersion while its hull turns is multiplied by while charged, its
    /// `dynAttrs/chassis/shotDispersionFactors/rotation` modifiers.
    pub dispersion_rotation: f32,
    /// What its dispersion while its turret turns is multiplied by while charged, its
    /// `dynAttrs/gun/shotDispersionFactors/turretRotation` modifiers.
    pub dispersion_turret_rotation: f32,
}

/// How a magazine loads one shell at a time, its gun's `autoreload` section, as
/// `_readGunClipAutoreload` reads it: a shell after each, from the gun's first shot on,
/// each loading longer the fewer shells it holds, a shot starting it again.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoReloadDef {
    /// How long each shell takes to load, in seconds, `reloadTime`: the last one, into
    /// a magazine of one shell short, first, the first one, into an empty magazine,
    /// last, as `getFirstReloadTime` takes it.
    pub reload_times: Vec<f32>,
}

/// How a gun of two accuracies disperses after a shot, its `dualAccuracy` section, as
/// `_readGunDualAccuracyParams` reads it: more, until it fired no shell for its cooling
/// delay, then as its own dispersion has it, until its next shell.
#[derive(Debug, Clone, PartialEq)]
pub struct DualAccuracyDef {
    /// Its dispersion after a shot, in radians, its spread at 100 m:
    /// `atan(afterShotDispersionRadius / 100)`.
    pub dispersion_angle: f32,
    /// How long it disperses so after its last shell, in seconds: `coolingDelay`.
    pub cooling_delay: f32,
}

/// How an automatic gun fires its magazine while its trigger is held, its `autoShoot`
/// section, as `_readGunAutoShoot` reads it: one group of shells every magazine
/// interval, its dispersion growing with each.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoShootDef {
    /// How much each shell adds to its dispersion factor, as the client's
    /// `AutoShootDispersionState` adds it up.
    pub dispersion_per_shot: f32,
    /// The most its shells add to its dispersion factor.
    pub max_dispersion: f32,
    /// The shells it fires at once, every magazine interval.
    pub group_size: u32,
    /// Its `aimingDelay`, in seconds, 0 when absent: 0.3 on the Ares guns. Only the
    /// server uses it, perhaps a delay before its first shell (`DELAY_SHOOT`).
    // TODO: Use it, once a capture or a real gameplay says what it delays.
    pub aiming_delay: f32,
}

/// The two barrels of a dual gun, its `dualGun` section, as `_readGunDualGunParams`
/// reads it: each fires on its own, in turn, or both at once in a volley that charges
/// while the trigger is held.
#[derive(Debug, Clone, PartialEq)]
pub struct DualGunDef {
    /// Each barrel's reload, in seconds, the left one's then the right one's.
    pub reload_times: [f32; 2],
    /// Seconds between two single shots of the two barrels: the gun switching to the
    /// other one.
    pub rate_time: f32,
    /// How long the trigger is held, in seconds, before the volley starts charging: let
    /// go before, it fires a single barrel.
    pub charge_threshold: f32,
    /// How long the volley charges, in seconds, before both barrels fire.
    pub charge_time: f32,
    /// Seconds after a volley before its barrels start reloading.
    pub reload_lock_time: f32,
}

/// How a gun heats as it fires, its `mechanics/temperatureGun` section, as
/// `TemperatureGunParams` reads it: each shell heats it, and it cools some time after
/// the last one, more dispersed the hotter it is; and how it overheats, its
/// `mechanics/overheatGun` section, if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct GunHeatDef {
    /// The degrees each shell heats it by.
    pub heating_per_shot: f32,
    /// Seconds after its last shell before it starts cooling.
    pub cooling_delay: f32,
    /// The degrees it cools by a second.
    pub cooling_per_sec: f32,
    /// The degrees it must cool below a thermal state's top before it falls back to the
    /// state under it.
    pub hysteresis: f32,
    /// Its thermal states, coolest first, the last one's top its highest temperature.
    pub thermal_state_defs: Vec<GunThermalStateDef>,
    /// How it overheats, its `mechanics/overheatGun` section.
    pub overheat_def: Option<GunOverheatDef>,
}

/// A thermal state of a heating gun, a `thermalStates/state`: up to its top temperature,
/// its dispersion is multiplied by its `dynAttrs/multShotDispersionFactor` modifiers.
#[derive(Debug, Clone, PartialEq)]
pub struct GunThermalStateDef {
    /// Its top temperature, in degrees.
    pub max_temperature: f32,
    /// What its gun's dispersion is multiplied by, 1 without a modifier.
    pub dispersion_factor: f32,
}

/// How a heating gun overheats, as `OverheatGunParams` reads it: from a temperature on
/// it fires not, until cooled down to another, cooling slower meanwhile.
#[derive(Debug, Clone, PartialEq)]
pub struct GunOverheatDef {
    /// What its cooling is multiplied by while overheated.
    pub cooling_factor: f32,
    /// The temperature it overheats at.
    pub on_temperature: f32,
    /// The temperature it fires again at, once overheated.
    pub off_temperature: f32,
    /// The temperature its client warns from.
    pub warn_temperature: f32,
}

impl Default for MagazineDef {
    fn default() -> Self {
        Self {
            size: 1,
            interval: 0.0,
            burst_size: 1,
            burst_interval: 0.0,
            auto_shoot_def: None,
            dual_gun_def: None,
            heat_def: None,
            dual_accuracy_def: None,
            auto_reload_def: None,
            chargeable_burst_def: None,
            charge_shot_def: None,
            auto_reload_surge_def: None,
            accuracy_stacks_def: None,
            stationary_reload_def: None,
            extra_shot_clip_def: None,
            propellant_gun_def: None,
            low_charge_shot_def: None,
            overheat_stacks_def: None,
        }
    }
}

impl AutoShootDef {

    /// Read a gun's `autoShoot` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {
        Ok(Self {
            dispersion_per_shot: section.get_child_float("shotDispersionPerShot")
                .ok_or_else(|| invalid(format!("gun {gun_name} has no autoShoot/shotDispersionPerShot")))?,
            max_dispersion: section.get_child_float("maxShotDispersion")
                .ok_or_else(|| invalid(format!("gun {gun_name} has no autoShoot/maxShotDispersion")))?,
            group_size: section.get_child_integer("groupSize").unwrap_or(1).max(1) as u32,
            aiming_delay: section.get_child_float("aimingDelay").unwrap_or(0.0),
        })
    }

}

impl DualGunDef {

    /// Read a gun's `dualGun` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let reload_times = section.get_child_string("reloadTimes")
            .and_then(|times| {
                let mut times = times.split_whitespace().map(|time| time.parse::<f32>().ok());
                Some([times.next()??, times.next()??])
            })
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid dualGun/reloadTimes")))?;

        Ok(Self {
            reload_times,
            rate_time: Self::read_float(section, "rateTime", gun_name)?,
            charge_threshold: Self::read_float(section, "chargeThreshold", gun_name)?,
            charge_time: Self::read_float(section, "chargeTime", gun_name)?,
            reload_lock_time: Self::read_float(section, "reloadLockTime", gun_name)?,
        })

    }

    /// Read a float of a gun's `dualGun` section, of the gun of the given name.
    fn read_float(section: &Element, name: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(name)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no dualGun/{name}")))
    }

}

impl GunHeatDef {

    /// Read a gun's `mechanics` section, of the gun of the given name: its
    /// `temperatureGun` mechanic, if it has one, and its `overheatGun` one.
    fn read(mechanics: &Element, gun_name: &str) -> io::Result<Option<Self>> {

        let Some(section) = mechanics.get_child_element("temperatureGun") else { return Ok(None) };

        let mut thermal_state_defs = section.get_child_element("thermalStates")
            .into_iter()
            .flat_map(|states| states.iter_children("state"))
            .filter_map(pxml::Value::as_element)
            .map(|state| GunThermalStateDef::read(state, gun_name))
            .collect::<io::Result<Vec<_>>>()?;
        if thermal_state_defs.is_empty() {
            return Err(invalid(format!("gun {gun_name} has no temperatureGun/thermalStates")));
        }
        thermal_state_defs.sort_by(|a, b| a.max_temperature.total_cmp(&b.max_temperature));

        let overheat_def = mechanics.get_child_element("overheatGun")
            .map(|section| GunOverheatDef::read(section, gun_name))
            .transpose()?;

        Ok(Some(Self {
            heating_per_shot: Self::read_float(section, "heatingPerShot", gun_name)?,
            cooling_delay: Self::read_float(section, "coolingDelay", gun_name)?,
            cooling_per_sec: Self::read_float(section, "coolingPerSec", gun_name)?,
            hysteresis: Self::read_float(section, "thermalStateHysteresis", gun_name)?,
            thermal_state_defs,
            overheat_def,
        }))

    }

    /// Read a float of a gun's `temperatureGun` section, of the gun of the given name.
    fn read_float(section: &Element, name: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(name)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no temperatureGun/{name}")))
    }

    /// Its highest temperature, its hottest thermal state's top.
    pub fn max_temperature(&self) -> f32 {
        self.thermal_state_defs.last().map_or(0.0, |state| state.max_temperature)
    }

}

impl GunThermalStateDef {

    /// Read a `thermalStates/state` section, of the gun of the given name: its
    /// dispersion factor, the product of its `dynAttrs/multShotDispersionFactor`
    /// modifiers.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let max_temperature = section.get_child_float("maxTemperature")
            .ok_or_else(|| invalid(format!("gun {gun_name} has a thermal state without maxTemperature")))?;

        let dispersion_factor = section.get_child_element("modifiers")
            .into_iter()
            .flat_map(|modifiers| modifiers.iter_children("mul"))
            .filter_map(pxml::Value::as_element)
            .filter(|modifier| modifier.get_child_string("name") == Some("dynAttrs/multShotDispersionFactor"))
            .filter_map(|modifier| modifier.get_child_float("value"))
            .product();

        Ok(Self { max_temperature, dispersion_factor })

    }

}

impl GunOverheatDef {

    /// Read a gun's `overheatGun` section, of the gun of the given name, its warning
    /// from the temperature it overheats at unless it sets one.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let on_temperature = Self::read_float(section, "tempOverheatOnThreshold", gun_name)?;

        Ok(Self {
            cooling_factor: Self::read_float(section, "coolingPerSecFactor", gun_name)?,
            on_temperature,
            off_temperature: Self::read_float(section, "tempOverheatOffThreshold", gun_name)?,
            warn_temperature: section.get_child_float("tempOverheatWarnThreshold").unwrap_or(on_temperature),
        })

    }

    /// Read a float of a gun's `overheatGun` section, of the gun of the given name.
    fn read_float(section: &Element, name: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(name)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no overheatGun/{name}")))
    }

}

impl DualAccuracyDef {

    /// Read a gun's `dualAccuracy` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let radius = section.get_child_float("afterShotDispersionRadius")
            .ok_or_else(|| invalid(format!("gun {gun_name} has no dualAccuracy/afterShotDispersionRadius")))?;
        let cooling_delay = section.get_child_float("coolingDelay")
            .ok_or_else(|| invalid(format!("gun {gun_name} has no dualAccuracy/coolingDelay")))?;

        Ok(Self { dispersion_angle: (radius / 100.0).atan(), cooling_delay })

    }

}

impl ChargeableBurstDef {

    /// Read a gun's `chargeableBurst` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let penetration_count = section.get_child_integer("penetrationCount")
            .and_then(|count| u32::try_from(count).ok())
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid chargeableBurst/penetrationCount")))?;

        let modifiers = section.get_child_element("modifiers");
        Ok(Self {
            penetration_count,
            aiming_time: Self::read_factor(modifiers, "dynAttrs/gun/aimingTime"),
            dispersion_movement: Self::read_factor(modifiers, "dynAttrs/chassis/shotDispersionFactors/movement"),
            dispersion_rotation: Self::read_factor(modifiers, "dynAttrs/chassis/shotDispersionFactors/rotation"),
            dispersion_turret_rotation: Self::read_factor(modifiers, "dynAttrs/gun/shotDispersionFactors/turretRotation"),
        })

    }

    /// The product of the `mul` modifiers of this name, 1 without any.
    fn read_factor(modifiers: Option<&Element>, name: &str) -> f32 {
        modifiers.into_iter()
            .flat_map(|modifiers| modifiers.iter_children("mul"))
            .filter_map(pxml::Value::as_element)
            .filter(|modifier| modifier.get_child_string("name") == Some(name))
            .filter_map(|modifier| modifier.get_child_float("value"))
            .product()
    }

    /// This aiming as its charged burst has it.
    pub fn aiming(&self, aiming_def: &AimingDef) -> AimingDef {
        AimingDef {
            aiming_time: aiming_def.aiming_time * self.aiming_time,
            dispersion_movement: aiming_def.dispersion_movement * self.dispersion_movement,
            dispersion_rotation: aiming_def.dispersion_rotation * self.dispersion_rotation,
            dispersion_turret_rotation: aiming_def.dispersion_turret_rotation * self.dispersion_turret_rotation,
            ..aiming_def.clone()
        }
    }

}

impl ChargeShotDef {

    /// Read a vehicle's `chargeShot` section, of the vehicle of the given name.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let level_times = Self::read_floats(section, "timePerLevel", name)?;
        let damage_factors = Self::read_floats(section, "damageFactorsPerLevel", name)?;
        if damage_factors.len() != level_times.len() {
            return Err(invalid(format!("{name} has as many chargeShot levels as damage factors")));
        }

        let block_time = section.get_child_float("shotBlockTime")
            .ok_or_else(|| invalid(format!("{name} has no chargeShot/shotBlockTime")))?;
        Ok(Self { level_times, damage_factors, block_time })

    }

    /// Read a list of floats of a vehicle's `chargeShot` section, a string of them, of
    /// the vehicle of the given name.
    fn read_floats(section: &Element, key: &str, name: &str) -> io::Result<Vec<f32>> {
        section.get_child_string(key)
            .and_then(|floats| floats.split_whitespace().map(|float| float.parse().ok()).collect::<Option<Vec<f32>>>())
            .filter(|floats| !floats.is_empty())
            .ok_or_else(|| invalid(format!("{name} has no valid chargeShot/{key}")))
    }

    /// Its top level.
    pub fn max_level(&self) -> u8 {
        (self.level_times.len() - 1) as u8
    }

}

impl AccuracyStacksDef {

    /// Read a vehicle's `accuracyStacks` section, of the vehicle of the given name.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let max_level = Self::read_level(section, "levelMax", name)?;
        let initial_level = Self::read_level(section, "levelInitial", name)?;
        let level_after_shot = Self::read_level(section, "levelAfterShot", name)?;

        Ok(Self {
            max_level,
            initial_level: initial_level.min(max_level),
            level_after_shot: level_after_shot.min(max_level),
            level_dispersion_bonus: Self::read_float(section, "aimLevelBonus", name)?,
            max_dispersion_bonus: section.get_child_float("aimBonusCap").unwrap_or(0.99),
            max_gain_speed: Self::read_float(section, "gainMaxSpd", name)?,
            gain_time: Self::read_float(section, "gainTime", name)?,
            stabilize_bonus: Self::read_float(section, "stabilizeBonus", name)?,
        })

    }

    /// Read a level of a vehicle's `accuracyStacks` section, of the vehicle of the given
    /// name.
    fn read_level(section: &Element, key: &str, name: &str) -> io::Result<u8> {
        section.get_child_integer(key)
            .and_then(|level| u8::try_from(level).ok())
            .ok_or_else(|| invalid(format!("{name} has no valid accuracyStacks/{key}")))
    }

    /// Read a number of a vehicle's `accuracyStacks` section, of the vehicle of the given
    /// name.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&value| value >= 0.0)
            .ok_or_else(|| invalid(format!("{name} has no valid accuracyStacks/{key}")))
    }

    /// What its gun's dispersion is multiplied by at this level.
    pub fn dispersion_factor(&self, level: u8) -> f32 {
        1.0 - (f32::from(level) * self.level_dispersion_bonus).min(self.max_dispersion_bonus)
    }

    /// This aiming stabilized as its top level has it: less dispersed moving and
    /// turning.
    pub fn stabilized(&self, aiming_def: &AimingDef) -> AimingDef {
        let stabilize_factor = 1.0 - self.stabilize_bonus;
        AimingDef {
            dispersion_movement: aiming_def.dispersion_movement * stabilize_factor,
            dispersion_rotation: aiming_def.dispersion_rotation * stabilize_factor,
            dispersion_turret_rotation: aiming_def.dispersion_turret_rotation * stabilize_factor,
            ..aiming_def.clone()
        }
    }

}

impl AutoReloadSurgeDef {

    /// Read a vehicle's `autoreloaderSurge` section, of the vehicle of the given name.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let max_charges = Self::read_charges(section, "maxCharges", name)?;
        let start_charges = Self::read_charges(section, "startCharges", name)?;

        Ok(Self {
            max_charges,
            start_charges: start_charges.min(max_charges),
            charge_time: Self::read_time(section, "chargeTimeSRegular", name)?,
            full_charge_time: Self::read_time(section, "chargeTimeSFullClip", name)?,
            reload_time: Self::read_time(section, "reloadTime", name)?,
        })

    }

    /// Read a count of charges of a vehicle's `autoreloaderSurge` section, of the
    /// vehicle of the given name.
    fn read_charges(section: &Element, key: &str, name: &str) -> io::Result<u8> {
        section.get_child_integer(key)
            .and_then(|charges| u8::try_from(charges).ok())
            .ok_or_else(|| invalid(format!("{name} has no valid autoreloaderSurge/{key}")))
    }

    /// Read a time of a vehicle's `autoreloaderSurge` section, in seconds, of the vehicle
    /// of the given name.
    fn read_time(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&time| time > 0.0)
            .ok_or_else(|| invalid(format!("{name} has no valid autoreloaderSurge/{key}")))
    }

}

impl StationaryReloadDef {

    /// Read a gun's `stationaryReload` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let fix_angles = section.get_child_string("fixAngles")
            .and_then(|angles| angles.split_whitespace()
                .map(|angle| angle.parse::<f32>().ok())
                .collect::<Option<Vec<_>>>())
            .filter(|angles| angles.len() == 2)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid stationaryReload/fixAngles")))?;

        Ok(Self {
            preparing_delay: Self::read_time(section, "preparingDelay", gun_name)?,
            finishing_delay: Self::read_time(section, "finishingDelay", gun_name)?,
            fix_yaw: fix_angles[0].to_radians(),
            fix_pitch: fix_angles[1].to_radians(),
        })

    }

    /// Read a time of a gun's `stationaryReload` section, in seconds, of the gun of the
    /// given name.
    fn read_time(section: &Element, key: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&time| time >= 0.0)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid stationaryReload/{key}")))
    }

}

impl PropellantGunDef {

    /// Read a gun's `propellantAfterburnerGun` section, of the gun of the given name, of
    /// a vehicle of this nation, whose shells `files` has.
    fn read(section: &Element, files: &ShotFiles, nation: &str, gun_name: &str) -> io::Result<Self> {

        let forbidden_shells = section.get_child_string("forbiddenShells")
            .unwrap_or_default()
            .split_whitespace()
            .map(|shell| Self::read_shell(shell, files, nation, gun_name))
            .collect::<io::Result<Vec<_>>>()?;

        let mut stage_defs = section.get_child_element("chargeStages")
            .into_iter()
            .flat_map(|stages| stages.iter_children("stage"))
            .map(|stage| stage.as_element()
                .ok_or_else(|| invalid(format!("gun {gun_name} has an invalid propellantAfterburnerGun stage")))
                .and_then(|stage| PropellantStageDef::read(stage, gun_name)))
            .collect::<io::Result<Vec<_>>>()?;
        
        stage_defs.sort_by(|a, b| a.max_charge.total_cmp(&b.max_charge));
        if stage_defs.is_empty() {
            return Err(invalid(format!("gun {gun_name} has no propellantAfterburnerGun stage")));
        }

        Ok(Self {
            charge_rate: Self::read_value(section, "chargingPerSec", gun_name)?,
            discharge_rate: Self::read_value(section, "dischargingPerSec", gun_name)?,
            shot_cost: Self::read_value(section, "chargeSpendingAfterShot", gun_name)?,
            forbidden_shells,
            charge_delay: Self::read_value(section, "chargeDelay", gun_name)?,
            switch_cooldown: Self::read_value(section, "overchargeSwitchCooldown", gun_name)?,
            stage_defs,
        })

    }

    /// The integer descriptor of a shell, `nation:name`, of the vehicle's nation, whose
    /// shells `files` has.
    fn read_shell(shell: &str, files: &ShotFiles, nation: &str, gun_name: &str) -> io::Result<IntCompactDescr> {
        let id = shell.split_once(':')
            .filter(|&(shell_nation, _)| shell_nation == nation)
            .and_then(|(_, name)| files.shells.get_child_element(name))
            .and_then(|shell| shell.get_child_integer("id"))
            .ok_or_else(|| invalid(format!("gun {gun_name} forbids an unknown shell: {shell}")))?;
        Ok(IntCompactDescr { item_type: ItemType::Shell, nation: files.nation_id, id: id as u16 })
    }

    /// Read a value of a gun's `propellantAfterburnerGun` section, not negative, of the
    /// gun of the given name.
    fn read_value(section: &Element, key: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&value| value >= 0.0)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid propellantAfterburnerGun/{key}")))
    }

    /// Its top charge with its limit set: its last stage's before its overcharge.
    pub fn max_charge(&self) -> f32 {
        self.stage_defs.iter()
            .take_while(|stage_def| !stage_def.overcharge)
            .last()
            .map_or(0.0, |stage_def| stage_def.max_charge)
    }

    /// Its top charge with its limit lifted: its last stage's, if of its overcharge,
    /// else its limit's.
    pub fn max_overcharge(&self) -> f32 {
        match self.stage_defs.last() {
            Some(stage_def) if stage_def.overcharge => stage_def.max_charge,
            _ => self.max_charge(),
        }
    }

}

impl PropellantStageDef {

    /// Read a `chargeStages/stage` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let max_charge = section.get_child_float("maxCharge")
            .filter(|&charge| charge > 0.0)
            .ok_or_else(|| invalid(format!("gun {gun_name} has a propellantAfterburnerGun stage without maxCharge")))?;
        let damage_factors = section.get_child_string("damageFactorLimits")
            .and_then(|factors| factors.split_whitespace()
                .map(|factor| factor.parse::<f32>().ok())
                .collect::<Option<Vec<_>>>())
            .and_then(|factors| <[f32; 2]>::try_from(factors).ok())
            .ok_or_else(|| invalid(format!("gun {gun_name} has a propellantAfterburnerGun stage without damageFactorLimits")))?;

        let modifiers = section.get_child_element("modifiers");
        Ok(Self {
            max_charge,
            overcharge: section.get_child_boolean("isOvercharge").unwrap_or(false),
            damage_factors,
            dispersion_factor: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/multShotDispersionFactor"),
            aiming_time_factor: ChargeableBurstDef::read_factor(modifiers, "dynAttrs/gun/aimingTime"),
        })

    }

}

impl ExtraShotClipDef {

    /// Read a gun's `extraShotClip` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {
        let extra_reload_time = section.get_child_float("extraReloadTime")
            .filter(|&time| time >= 0.0)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid extraShotClip/extraReloadTime")))?;
        Ok(Self { extra_reload_time })
    }

}

impl LowChargeShotDef {

    /// Read a gun's `lowChargeShot` section, of the gun of the given name.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {
        Ok(Self {
            reload_time_factor: Self::read_float(section, "reloadTimeCoefficient", gun_name)?,
            almost_finished_time: Self::read_float(section, "almostFinishedTime", gun_name)?,
            dispersion_factor: ChargeableBurstDef::read_factor(
                section.get_child_element("modifiers"),
                "dynAttrs/multShotDispersionFactor",
            ),
        })
    }

    /// A non-negative float of the gun `gun_name`'s section, at `key`.
    fn read_float(section: &Element, key: &str, gun_name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&value| value >= 0.0)
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid lowChargeShot/{key}")))
    }

}

impl OverheatStacksDef {

    /// Read a vehicle's `overheatStacks` section, of the vehicle of the given name.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let heating_time = Self::read_float(section, "heatingTime", name)?;
        let cooling_time = Self::read_float(section, "coolingTime", name)?;
        if heating_time <= 0.0 || cooling_time <= 0.0 {
            return Err(invalid(format!("{name} has no valid overheatStacks heating and cooling times")));
        }

        Ok(Self {
            max_level: OVERHEAT_MAX_LEVEL,
            gain_time: OVERHEAT_GAIN_TIME,
            heating_time,
            cooling_time,
            damage_bonus: Self::read_float(section, "dmgBonus", name)?,
            aim_bonus: Self::read_float(section, "aimBonus", name)?,
            max_gain_speed: Self::read_float(section, "gainMaxSpd", name)?,
            delay_time: Self::read_float(section, "delayTimerDuration", name)?,
        })

    }

    /// A non-negative float of the vehicle `name`'s section, at `key`.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .filter(|&value| value >= 0.0)
            .ok_or_else(|| invalid(format!("{name} has no valid overheatStacks/{key}")))
    }

    /// How many levels a step gains: `levelInc`.
    pub fn level_gain(&self) -> f32 {
        f32::from(self.max_level) * self.gain_time / self.heating_time
    }

    /// How many levels a step loses: `levelDec`.
    pub fn level_loss(&self) -> f32 {
        f32::from(self.max_level) * self.gain_time / self.cooling_time
    }

    /// What its shot's damage is multiplied by at this level: one more than its
    /// `dmgLevelBonus` per level.
    pub fn damage_factor(&self, level: u8) -> f32 {
        let level_bonus = (self.damage_bonus - 1.0) / f32::from(self.max_level);
        1.0 + level_bonus * f32::from(level)
    }

    /// What its shot's dispersion is multiplied by at this level: one less its
    /// `aimLevelBonus` per level.
    pub fn dispersion_factor(&self, level: u8) -> f32 {
        let level_bonus = ((self.aim_bonus - 1.0) / f32::from(self.max_level))
            .clamp(0.0, OVERHEAT_MAX_LEVEL_DISPERSION_BONUS);
        1.0 - level_bonus * f32::from(level)
    }

}

impl AutoReloadDef {

    /// Read a gun's `autoreload` section, of the gun of the given name: a single time
    /// is a number, several a string of them.
    fn read(section: &Element, gun_name: &str) -> io::Result<Self> {

        let reload_times = match section.get_child_string("reloadTime") {
            Some(times) => times.split_whitespace().map(|time| time.parse::<f32>().ok()).collect(),
            None => section.get_child_float("reloadTime").map(|time| vec![time]),
        };

        let reload_times = reload_times
            .filter(|times| !times.is_empty() && times.iter().all(|&time| time > 0.0))
            .ok_or_else(|| invalid(format!("gun {gun_name} has no valid autoreload/reloadTime")))?;
        Ok(Self { reload_times })

    }

    /// How long a shell takes to load into a magazine already holding this many, in
    /// seconds: the first shell's time, into an empty one, its last.
    pub fn reload_time(&self, held: u32) -> f32 {
        let last = self.reload_times.len() - 1;
        self.reload_times[last.saturating_sub(held as usize)]
    }

}

impl AimingDef {

    /// The lowest and highest pitch over all turret yaws, `pitchLimits['absolute']`.
    pub fn absolute_pitch_limits(&self) -> (f32, f32) {
        (self.min_pitch.lowest(), self.max_pitch.highest())
    }

}

/// A gun pitch limit over the turret's yaw, as `(yaw, pitch)` points in radians, the yaw
/// going from 0 (forward) to 2π, both ends having the same pitch.
#[derive(Debug, Clone, PartialEq)]
pub struct PitchCurve(pub Vec<(f32, f32)>);

impl PitchCurve {

    /// Parse a curve as the game's definitions write it, `position angle` pairs with the
    /// position a fraction of a turn and the angle in degrees.
    fn parse(curve: &str) -> Option<Self> {
        let numbers = curve.split_whitespace().map(str::parse::<f32>).collect::<Result<Vec<_>, _>>().ok()?;
        let points: Vec<_> = numbers.chunks_exact(2)
            .map(|pair| (pair[0] * std::f32::consts::TAU, pair[1].to_radians()))
            .collect();
        (points.len() >= 2 && numbers.len() % 2 == 0).then_some(Self(points))
    }

    /// The limit at a turret yaw, interpolated between the points around it.
    pub fn at(&self, yaw: f32) -> f32 {
        let yaw = yaw.rem_euclid(std::f32::consts::TAU);
        self.0.windows(2)
            .find(|pair| yaw <= pair[1].0)
            .map(|pair| {
                let from_yaw = pair[0].0;
                let to_yaw = pair[1].0;
                let t = if to_yaw > from_yaw { (yaw - from_yaw) / (to_yaw - from_yaw) } else { 0.0 };
                pair[0].1 + (pair[1].1 - pair[0].1) * t
            })
            .unwrap_or(self.0[0].1)
    }

    fn lowest(&self) -> f32 {
        self.0.iter().map(|&(_, pitch)| pitch).fold(f32::INFINITY, f32::min)
    }

    fn highest(&self) -> f32 {
        self.0.iter().map(|&(_, pitch)| pitch).fold(f32::NEG_INFINITY, f32::max)
    }

}

impl VehicleClass {

    /// Every class, in the clients' order.
    pub const ALL: [Self; 5] = [
        Self::LightTank,
        Self::MediumTank,
        Self::HeavyTank,
        Self::Artillery,
        Self::TankDestroyer,
    ];

    /// Every vehicle's class, by its nation and name as replays give them,
    /// `germany:G42_Maus` say.
    pub fn by_vehicle(fs: &ResFilesystem) -> io::Result<HashMap<String, Self>> {

        let mut classes = HashMap::new();
        for nation in NATIONS {
            for dir in vehicle_dirs(fs, nation) {
                let list = read_xml(fs, &format!("{dir}/list.xml"))?;
                for (name, vehicle) in list.iter_children_all() {
                    let class = vehicle.as_element()
                        .and_then(|vehicle| vehicle.get_child_string("tags"))
                        .and_then(|tags| tags.split_whitespace().next())
                        .and_then(Self::from_tag);
                    if let Some(class) = class {
                        classes.insert(format!("{nation}:{name}"), class);
                    }
                }
            }
        }

        Ok(classes)

    }

    /// The class of this tag, a vehicle's first.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|class| class.tag() == tag)
    }

    /// Its tag, `heavyTank` say.
    pub fn tag(self) -> &'static str {
        match self {
            Self::LightTank => "lightTank",
            Self::MediumTank => "mediumTank",
            Self::HeavyTank => "heavyTank",
            Self::Artillery => "SPG",
            Self::TankDestroyer => "AT-SPG",
        }
    }

}

impl VehicleDef {

    /// Load a vehicle by nation id and type id, as its descriptors give them.
    pub fn load_by_id(fs: &ResFilesystem, nation_id: u8, type_id: u16) -> io::Result<Self> {
        let nation = NATIONS.get(usize::from(nation_id))
            .ok_or_else(|| invalid(format!("unknown nation id {nation_id}")))?;
        for dir in vehicle_dirs(fs, nation) {
            let list = read_xml(fs, &format!("{dir}/list.xml"))?;
            let name = list.iter_children_all()
                .find(|(_, vehicle)| vehicle.as_element().and_then(|v| v.get_child_integer("id")) == Some(type_id.into()))
                .map(|(name, _)| name.clone());
            if let Some(name) = name {
                return Self::load(fs, nation, &name);
            }
        }
        Err(invalid(format!("no vehicle {type_id} in {nation}")))
    }

    /// Load a vehicle by its full name, `<nation>:<name>`, as players give it.
    pub fn load_by_full_name(fs: &ResFilesystem, full_name: &str) -> io::Result<Self> {
        let (nation, name) = full_name.split_once(':')
            .ok_or_else(|| invalid(format!("expected <nation>:<name>, got {full_name}")))?;
        Self::load(fs, nation, name)
    }

    /// Load a vehicle by nation and name, `GB98_T95_FV4201_Chieftain` say, with the
    /// first module of each kind as the default one, as the game does. A vehicle of an
    /// extension, story mode's `A1035_Pershing_SM_SCC` say, is read from the
    /// extension's own definitions, see [`vehicle_dirs`].
    pub fn load(fs: &ResFilesystem, nation: &str, name: &str) -> io::Result<Self> {

        let nation_id = NATIONS.iter().position(|n| *n == nation)
            .ok_or_else(|| invalid(format!("unknown nation {nation}")))? as u8;

        let (dir, type_id, level, tags) = vehicle_dirs(fs, nation).into_iter()
            .find_map(|dir| {
                let list = read_xml(fs, &format!("{dir}/list.xml")).ok()?;
                let entry = list.get_child_element(name)?;
                let tags = entry.get_child_string("tags").unwrap_or_default().to_string();
                Some((dir, entry.get_child_integer("id")?, entry.get_child_integer("level")?, tags))
            })
            .ok_or_else(|| invalid(format!("no vehicle {name} in {nation}")))?;
        let tags = tags.split_whitespace().collect::<Vec<_>>();
        let class = tags.first().and_then(|tag| VehicleClass::from_tag(tag))
            .ok_or_else(|| invalid(format!("{name} has no class")))?;

        let vehicle = read_xml(fs, &format!("{dir}/{name}.xml"))?;
        let turrets = vehicle.get_child_element("turrets0")
            .ok_or_else(|| invalid(format!("{name} has no turret")))?;
        let turret_name = first_module(turrets, name, "turret")?;
        let turret = turrets.get_child_element(&turret_name).unwrap();
        let guns = turret.get_child_element("guns")
            .ok_or_else(|| invalid(format!("{name} has no guns")))?;
        let gun_name = first_module(guns, name, "gun")?;

        let guns_components = read_components(fs, &dir, "guns")?;
        let gun = GunSections {
            name: &gun_name,
            local: guns.get_child_element(&gun_name),
            shared: guns_components.get_child_element("shared")
                .and_then(|shared| shared.get_child_element(&gun_name))
                .ok_or_else(|| invalid(format!("no definition for gun {gun_name}")))?,
        };
        let max_ammo = gun.value(&["maxAmmo"])
            .and_then(pxml::Value::as_integer)
            .ok_or_else(|| invalid(format!("no ammunition capacity for {gun_name}")))? as u32;

        // Shells are scaled as `gun_readers.readShot` does.
        let common = read_xml(fs, "scripts/item_defs/vehicles/common/vehicle.xml")?;
        let projectile_speed_factor = common
            .get_child_value_at(&["miscParams", "projectileSpeedFactor"])
            .and_then(pxml::Value::as_float)
            .ok_or_else(|| invalid("no projectile speed factor".to_string()))?;
        let shot_files = ShotFiles::load(fs, &dir, nation_id, &common, projectile_speed_factor)?;

        let mut shells = Vec::new();
        let mut shell_names = Vec::new();
        let mut shot_defs = Vec::new();
        let shots = gun.shared.get_child_element("shots")
            .into_iter()
            .flat_map(|shots| shots.iter_children_all());
        for (shell_name, shot) in shots {
            let shot = shot.as_element()
                .ok_or_else(|| invalid(format!("no shot for shell {shell_name}")))?;
            let shot_def = ShotDef::read(&shot_files, shell_name, shot)?;
            shells.push((shot_def.compact_descr, shot.get_child_float("defaultPortion").unwrap_or(0.0)));
            shell_names.push(shell_name.to_string());
            shot_defs.push(shot_def);
        }

        let max_health = vehicle.get_child_element("hull")
            .and_then(|hull| hull.get_child_integer("maxHealth"))
            .zip(turret.get_child_integer("maxHealth"))
            .map(|(hull, turret)| (hull + turret) as u32)
            .ok_or_else(|| invalid(format!("{name} has no health")))?;

        let collision = read_collision(fs, &common, nation, name, &vehicle, &turret_name, turret, &gun)?;
        let gun_length = collision.parts[VehiclePart::Gun as usize].bounds[1].z;
        let aiming_def = aiming(&vehicle, name, gun.shared, gun_length, projectile_speed_factor)?;

        // What collides of it: its chassis and its hull, in the vehicle's frame.
        let [chassis_bounds, hull_bounds] = [collision.parts[0].bounds, collision.parts[1].bounds];
        let bounds = [
            chassis_bounds[0].min(hull_bounds[0] + collision.hull_position),
            chassis_bounds[1].max(hull_bounds[1] + collision.hull_position),
        ];
        let turret_bounds = collision.parts[2].bounds.map(|corner| corner + aiming_def.turret_position);

        let mobility_def = mobility(
            fs,
            &dir,
            name,
            &vehicle,
            turret,
            gun.local,
            gun.shared,
            speed_limit(&vehicle, name, "forward")?,
            speed_limit(&vehicle, name, "backward")?,
            [bounds, turret_bounds],
        )?;

        let chassis = vehicle.get_child_element("chassis")
            .and_then(|chassis| chassis.iter_children_all().next())
            .and_then(|(_, chassis)| chassis.as_element());
        let materials = common.get_child_element("materials")
            .ok_or_else(|| invalid("no common materials".to_string()))?;
        let engine = DefaultModule::read(fs, &dir, name, &vehicle, "engines")?;
        let fuel_tank = DefaultModule::read(fs, &dir, name, &vehicle, "fuelTanks")?;
        let radio = DefaultModule::read(fs, &dir, name, &vehicle, "radios")?;
        let engine_fire_damage = common
            .get_child_value_at(&["miscParams", "minFireStartingDamage"])
            .and_then(pxml::Value::as_float)
            .ok_or_else(|| invalid("no least damage to start a fire".to_string()))?;

        let crew_defs = CrewMemberDef::read_all(materials, &vehicle);
        let modules_def = VehicleModulesDef::read(
            materials,
            &vehicle,
            chassis,
            turret,
            &gun,
            &engine,
            &fuel_tank,
            &radio,
            engine_fire_damage,
        );

        // Its siege mode's definition differs in how it moves and aims, its modules the
        // same. As `_readSiegeModeParams` reads it, and `Avatar.updateSiegeStateStatus`
        // stops a vehicle switching it unless it switches on its own.
        let siege_def = if tags.contains(&"siegeMode") {

            let siege_vehicle = read_xml(fs, &format!("{dir}/{name}_siege_mode.xml"))?;
            let params = vehicle.get_child_element("siege_mode");
            let auto_siege = tags.contains(&"autoSiege");
            let stop_engine = params
                .and_then(|params| params.get_child_boolean("stopEngineOnSwitch"))
                .unwrap_or(true);

            let engine_switched = params
                .and_then(|params| params.get_child_string("device"))
                .is_none_or(|device| device == "engine");
            let damaged_engine_factor =
                if engine_switched {
                    params
                        .and_then(|params| params.get_child_float("engineDamageCoeff"))
                        .unwrap_or(SIEGE_DAMAGED_ENGINE_FACTOR)
                } else {
                    1.0
                };

            let siege_shots = siege_vehicle.get_child_element("turrets0")
                .and_then(|turrets| turrets.get_child_element(&turret_name))
                .and_then(|turret| turret.get_child_element("guns"))
                .and_then(|guns| guns.get_child_element(&gun_name))
                .and_then(|gun| gun.get_child_element("shots"));
            let siege_shot_defs = local_shot_defs(&shot_defs, &shell_names, siege_shots, &shot_files);

            let mut mobility_def = mobility(
                fs,
                &dir,
                name,
                &siege_vehicle,
                turret,
                gun.local,
                gun.shared,
                speed_limit(&siege_vehicle, name, "forward")?,
                speed_limit(&siege_vehicle, name, "backward")?,
                [bounds, turret_bounds],
            )?;
            if let Some(general_wheels) = &mut mobility_def.general_wheels {
                general_wheels.raised = true;
            }

            Some(SiegeDef {
                mobility_def,
                aiming_def: aiming(&siege_vehicle, name, gun.shared, gun_length, projectile_speed_factor)?,
                switch_on: siege_switch_time(params, "switchOnTime"),
                switch_off: siege_switch_time(params, "switchOffTime"),
                damaged_engine_factor,
                stop_engine: stop_engine && !auto_siege,
                auto_siege_def: auto_siege.then(|| AutoSiegeDef::read(params)),
                shot_defs: siege_shot_defs,
                shell_switcher: gun.child("mechanics")
                    .is_some_and(|mechanics| mechanics.get_child_element("shellParamsSwitcher").is_some()),
                pillbox_def: vehicle.get_child_element("mechanics")
                    .and_then(|mechanics| mechanics.get_child_element("pillboxSiegeMode"))
                    .map(|section| PillboxSiegeDef::read(section, name))
                    .transpose()?,
            })

        } else {
            None
        };

        let staged_jet_boosters = vehicle.get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("stagedJetBoosters"));
        let rocket_acceleration_def = if let Some(section) = staged_jet_boosters {
            let prefab = vehicle.get_child_element("hull")
                .and_then(|hull| hull.get_child_element("slotPrefabs"))
                .and_then(|prefabs| prefabs.get_child_string("rocket_joint"))
                .map(str::to_string);
            Some(RocketAccelerationDef { prefab, ..RocketAccelerationDef::read(section, true, name)? })
        } else {
            tags.contains(&"rocketAcceleration")
                .then(|| vehicle.get_child_element("rocketAcceleration")
                    .ok_or_else(|| invalid(format!("{name} has no rocketAcceleration section")))
                    .and_then(|section| RocketAccelerationDef::read(section, false, name)))
                .transpose()?
        };

        let rechargeable_nitro_def = vehicle.get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("rechargeableNitro"))
            .map(|section| RechargeableNitroDef::read(section, name))
            .transpose()?;

        let battle_fury_def = vehicle.get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("battleFury"))
            .map(|section| BattleFuryDef::read(section, name))
            .transpose()?;

        let sight_pointer_def = vehicle.get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("sightPointer"))
            .map(|section| SightPointerDef::read(section, name))
            .transpose()?;

        let target_designator_def = vehicle.get_child_element("mechanics")
            .and_then(|mechanics| mechanics.get_child_element("targetDesignator"))
            .map(TargetDesignatorDef::read);

        let support_weapon = vehicle.get_child_element("mechanics")
            .is_some_and(|mechanics| mechanics.get_child("supportWeapon").is_some());
        let secondary_gun_def = SecondaryGunDef::read(turret, &guns_components, &shot_files, &gun, support_weapon)?;

        let descr = VehicleDescr {
            nation: nation_id,
            type_id: type_id as u16,
            chassis: default_module(fs, &dir, &vehicle, name, "chassis")?,
            engine: default_module(fs, &dir, &vehicle, name, "engines")?,
            fuel_tank: default_module(fs, &dir, &vehicle, name, "fuelTanks")?,
            radio: default_module(fs, &dir, &vehicle, name, "radios")?,
            turret: module_id(&*read_components(fs, &dir, "turrets")?, &turret_name)?,
            gun: module_id(&guns_components, &gun_name)?,
            optional_devices: Vec::new(),
            extra_flags: 0,
            extra: Vec::new(),
        };

        let (size, interval) = gun.rate("clip")?.unwrap_or((1, 0.0));
        let (burst_size, burst_interval) = gun.rate("burst")?.unwrap_or((1, 0.0));
        let magazine_def = MagazineDef {
            size,
            interval,
            burst_size,
            burst_interval,
            auto_shoot_def: gun.child("autoShoot")
                .map(|section| AutoShootDef::read(section, gun.name))
                .transpose()?,
            dual_gun_def: gun.child("dualGun")
                .map(|section| DualGunDef::read(section, gun.name))
                .transpose()?,
            heat_def: gun.child("mechanics")
                .map(|section| GunHeatDef::read(section, gun.name))
                .transpose()?
                .flatten(),
            dual_accuracy_def: gun.child("dualAccuracy")
                .map(|section| DualAccuracyDef::read(section, gun.name))
                .transpose()?,
            auto_reload_def: gun.child("autoreload")
                .map(|section| AutoReloadDef::read(section, gun.name))
                .transpose()?,
            chargeable_burst_def: gun.child("mechanics")
                .and_then(|section| section.get_child_element("chargeableBurst"))
                .map(|section| ChargeableBurstDef::read(section, gun.name))
                .transpose()?,
            charge_shot_def: vehicle.get_child_element("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("chargeShot"))
                .map(|section| ChargeShotDef::read(section, name))
                .transpose()?,
            auto_reload_surge_def: vehicle.get_child_element("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("autoreloaderSurge"))
                .map(|section| AutoReloadSurgeDef::read(section, name))
                .transpose()?,
            accuracy_stacks_def: vehicle.get_child_element("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("accuracyStacks"))
                .map(|section| AccuracyStacksDef::read(section, name))
                .transpose()?,
            stationary_reload_def: gun.child("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("stationaryReload"))
                .map(|section| StationaryReloadDef::read(section, gun.name))
                .transpose()?,
            extra_shot_clip_def: gun.child("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("extraShotClip"))
                .map(|section| ExtraShotClipDef::read(section, gun.name))
                .transpose()?,
            propellant_gun_def: gun.child("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("propellantAfterburnerGun"))
                .map(|section| PropellantGunDef::read(section, &shot_files, nation, gun.name))
                .transpose()?,
            low_charge_shot_def: gun.child("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("lowChargeShot"))
                .map(|section| LowChargeShotDef::read(section, gun.name))
                .transpose()?,
            overheat_stacks_def: vehicle.get_child_element("mechanics")
                .and_then(|mechanics| mechanics.get_child_element("overheatStacks"))
                .map(|section| OverheatStacksDef::read(section, name))
                .transpose()?,
        };

        let gun_prefab = gun.value(&["prefabs", "main"])
            .and_then(pxml::Value::as_string)
            .map(str::to_string);

        let consumable_places = vehicle.get_child_string("supplySlots")
            .unwrap_or_default()
            .split_whitespace()
            .filter(|&slot_id| slot_id == CONSUMABLE_SLOT_ID)
            .count();

        let vision_def = VisionDef {
            view_range: turret.get_child_float("circularVisionRadius")
                .ok_or_else(|| invalid(format!("{name} has no turret circularVisionRadius")))?,
            camouflage_still: vehicle.get_child_value_at(&["invisibility", "still"])
                .and_then(pxml::Value::as_float)
                .ok_or_else(|| invalid(format!("{name} has no invisibility/still")))?,
            camouflage_moving: vehicle.get_child_value_at(&["invisibility", "moving"])
                .and_then(pxml::Value::as_float)
                .ok_or_else(|| invalid(format!("{name} has no invisibility/moving")))?,
            camouflage_at_shot: gun_float(gun.local, gun.shared, gun.name, &["invisibilityFactorAtShot"])?,
            radio_range: radio.float("distance")
                .ok_or_else(|| invalid(format!("{name} has no radio distance")))?,
        };

        let slot_defs = SupplySlotDefs::load(fs)?;

        Ok(Self {
            name: name.to_string(),
            class,
            tags: tags.into_iter().map(str::to_string).collect(),
            level,
            consumable_places,
            device_slot_defs: slot_defs.device_slots(&vehicle).cloned().collect(),
            slot_option_defs: slot_defs.slot_options(&vehicle).cloned().collect(),
            camouflage_increases: device::read_camouflage_increases(&vehicle),
            descr,
            crew_defs,
            shells,
            shot_defs,
            max_ammo,
            max_health,
            mobility_def,
            modules_def,
            aiming_def,
            magazine_def,
            gun_prefab,
            vision_def,
            collision,
            siege_def,
            rocket_acceleration_def,
            rechargeable_nitro_def,
            battle_fury_def,
            secondary_gun_def,
            sight_pointer_def,
            target_designator_def,
        })

    }

    /// The default ammunition, by shell: the capacity split by the shells' default
    /// shares, the rounding remainder to the first shell.
    pub fn default_ammo(&self) -> Vec<(IntCompactDescr, u32)> {
        let mut ammo: Vec<_> = self.shells.iter()
            .map(|&(cd, portion)| (cd, (portion * self.max_ammo as f32).round() as u32))
            .collect();
        let total: u32 = ammo.iter().map(|&(_, count)| count).sum();
        if let Some((_, first)) = ammo.first_mut() {
            *first = (*first + self.max_ammo).saturating_sub(total);
        }
        ammo
    }

    /// Why it can't carry these shells, so many of each, if it can't.
    pub fn ammo_refusal(&self, ammo: &[(IntCompactDescr, u32)]) -> Option<&'static str> {

        let foreign = ammo.iter()
            .any(|(descr, _)| !self.shells.iter().any(|(own_descr, _)| own_descr == descr));
        let repeated = ammo.iter()
            .enumerate()
            .any(|(place, (descr, _))| ammo[..place].iter().any(|(other_descr, _)| other_descr == descr));
        let total = ammo.iter().map(|&(_, count)| u64::from(count)).sum::<u64>();

        if foreign {
            Some("This vehicle's gun doesn't fire these shells")
        } else if repeated {
            Some("The same shell is given twice")
        } else if total > u64::from(self.max_ammo) {
            Some("This vehicle can't carry so many shells")
        } else {
            None
        }

    }

    /// Why it can't carry these consumables, one in each place, if it can't, all those there are being these. The client
    /// gives the places of its boosters after them.
    pub fn consumables_refusal(
        &self,
        consumables: &[Option<IntCompactDescr>],
        consumable_defs: &[ConsumableDef],
    ) -> Option<&'static str> {

        if consumables.iter().skip(self.consumable_places).any(Option::is_some) {
            return Some("This vehicle can't carry so many consumables, and this server has no boosters yet");
        }

        let mut has_fuel = false;
        for (place, descr) in consumables.iter().enumerate() {

            let Some(descr) = descr else { continue };
            let Some(def) = consumable_defs.iter().find(|def| def.compact_descr == *descr) else {
                return Some("This consumable does nothing on this server yet");
            };
            if !def.filter.allows(self.descr.nation, &self.tags) {
                return Some("This vehicle can't carry this consumable");
            }
            if consumables[..place].contains(&Some(*descr)) {
                return Some("The same consumable is given twice");
            }
            if def.kind == ConsumableKind::Fuel && has_fuel {
                return Some("This vehicle can't carry two fuels");
            }
            has_fuel |= def.kind == ConsumableKind::Fuel;

        }

        None

    }

    /// Its slots for optional devices, in their order, its player having chosen this one of its options if any.
    pub fn chosen_device_slots(&self, chosen_slot_id: Option<u8>) -> impl Iterator<Item = &DeviceSlotDef> {
        let option_def = self.slot_option_defs.iter().find(|def| Some(def.id) == chosen_slot_id);
        let replaced_index = self.device_slot_defs.iter().position(DeviceSlotDef::is_universal);
        self.device_slot_defs.iter()
            .enumerate()
            .map(move |(slot_index, slot_def)| match option_def {
                Some(option_def) if replaced_index == Some(slot_index) => option_def,
                _ => slot_def,
            })
    }

    /// Why it can't have these optional devices mounted, one in each of its slots, if it can't, all those there are being
    /// these.
    pub fn devices_refusal(
        &self,
        device_descrs: &[Option<IntCompactDescr>],
        device_defs: &[DeviceDef],
    ) -> Option<&'static str> {

        if device_descrs.iter().skip(self.device_slot_defs.len()).any(Option::is_some) {
            return Some("This vehicle has no such equipment slot");
        }

        for (slot_index, device_descr) in device_descrs.iter().enumerate() {

            let Some(device_descr) = device_descr else { continue };
            let Some(def) = device_defs.iter().find(|def| def.compact_descr == *device_descr) else {
                return Some("There is no such equipment");
            };
            if !def.suits(self) {
                return Some("This equipment can't be mounted on this vehicle");
            }

            let suits_others = device_descrs[..slot_index].iter()
                .flatten()
                .filter_map(|other_descr| device_defs.iter().find(|other| other.compact_descr == *other_descr))
                .all(|other| def.suits_device(other));
            if !suits_others {
                return Some("Two pieces of equipment doing the same can't be mounted together");
            }

        }

        None

    }

}

impl BattleFuryDef {

    /// A vehicle `name`'s, from its `mechanics/battleFury` section.
    fn read(section: &Element, name: &str) -> io::Result<Self> {
        Ok(Self {
            max_level: Self::read_level(section, "maxLevel", name)?,
            duration: Self::read_float(section, "duration", name)?,
            reload_bonus: Self::read_float(section, "reloadSpdBonus", name)?,
            gain_per_hit: Self::read_level(section, "gainPerHit", name)?,
            gain_per_kill: Self::read_level(section, "gainPerKill", name)?,
        })
    }

    /// A count of levels of the vehicle `name`'s section, at `key`.
    fn read_level(section: &Element, key: &str, name: &str) -> io::Result<u8> {
        section.get_child_integer(key)
            .map(|value| value as u8)
            .ok_or_else(|| invalid(format!("{name} has no battleFury/{key}")))
    }

    /// A float of the vehicle `name`'s section, at `key`.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .ok_or_else(|| invalid(format!("{name} has no battleFury/{key}")))
    }

}

impl SightPointerDef {

    /// A vehicle `name`'s, from its `mechanics/sightPointer` section.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let active_stages = section.get_child_integer("activeStages")
            .ok_or_else(|| invalid(format!("{name} has no sightPointer/activeStages")))?;
        let mut stages = section.get_child_element("sightPointerStages")
            .ok_or_else(|| invalid(format!("{name} has no sightPointer/sightPointerStages")))?
            .iter_children("stage")
            .filter_map(pxml::Value::as_element)
            .map(|stage| {
                let id = stage.get_child_integer("id")
                    .ok_or_else(|| invalid(format!("{name} has a sightPointer stage without id")))?;
                Ok((id, SightPointerStageDef::read(stage, name)?))
            })
            .collect::<io::Result<Vec<_>>>()?;
        stages.sort_by_key(|&(id, _)| id);
        if stages.len() < active_stages as usize {
            return Err(invalid(format!("{name} has fewer sightPointer stages than {active_stages}")));
        }

        let self_reveal = section.get_child_boolean("selfReveal").unwrap_or(false);
        let self_reveal_time = Self::read_float(section, "selfRevealVisionTime", name)?;

        Ok(Self {
            deploy_time: Self::read_float(section, "initialDeployTime", name)?,
            reload_time: Self::read_float(section, "reloadTime", name)?,
            stage_defs: stages.into_iter()
                .take(active_stages as usize)
                .map(|(_, stage_def)| stage_def)
                .collect(),
            self_reveal_time: self_reveal.then_some(self_reveal_time),
        })

    }

    /// A float of the vehicle `name`'s section, at `key`.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .ok_or_else(|| invalid(format!("{name} has no sightPointer/{key}")))
    }

    /// How long a scan lasts, all its stages, in seconds.
    pub fn duration(&self) -> f32 {
        self.stage_defs.iter().map(|stage_def| stage_def.duration).sum()
    }

}

impl TargetDesignatorDef {

    /// A vehicle's, from its `mechanics/targetDesignator` section, each value missing
    /// as the client defaults it.
    fn read(section: &Element) -> Self {
        Self {
            deploy_time: Self::read_float(section, "deployTime", 0.0),
            cooldown_time: Self::read_float(section, "cooldownTime", 1.0),
            spotted_mark_time: Self::read_float(section, "spottedMarkedTime", 1.0),
            unspotted_mark_time: Self::read_float(section, "unspottedMarkedTime", 1.0),
            damage_income_factor: Self::read_float(section, "damageIncomeFactor", 1.0),
        }
    }

    /// A float of the section, at `key`, not negative, else `default`, as the client's
    /// `readNonNegativeFloat` has it.
    fn read_float(section: &Element, key: &str, default: f32) -> f32 {
        section.get_child_float(key).unwrap_or(default).max(0.0)
    }

}

impl SightPointerStageDef {

    /// A vehicle `name`'s, from one of its `sightPointerStages/stage`.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let vision = section.get_child_element("vision_modifiers");
        let vehicle = section.get_child_element("vehicle_modifiers");

        Ok(Self {
            duration: section.get_child_float("duration")
                .ok_or_else(|| invalid(format!("{name} has a sightPointer stage without duration")))?,
            angle: section.get_child_float("angle")
                .ok_or_else(|| invalid(format!("{name} has a sightPointer stage without angle")))?
                .to_radians(),
            view_range_factor: Self::read_factor(vision, "dynAttrs/inConeVision/circularVisionRadiusFactor"),
            foliage_factor: Self::read_factor(vision, "dynAttrs/inConeVision/demaskFoliageFactor"),
            moving_factor: Self::read_factor(vision, "dynAttrs/inConeVision/demaskMovingFactor"),
            turret_rotation_speed: Self::read_factor(vehicle, "dynAttrs/turret/rotationSpeed"),
        })

    }

    /// The product of the `mul` modifiers of the given attribute in a stage's
    /// `modifiers` section, 1 without any.
    fn read_factor(modifiers: Option<&Element>, attribute: &str) -> f32 {
        modifiers.into_iter()
            .flat_map(|modifiers| modifiers.iter_children("mul"))
            .filter_map(pxml::Value::as_element)
            .filter(|modifier| modifier.get_child_string("name") == Some(attribute))
            .filter_map(|modifier| modifier.get_child_float("value"))
            .product()
    }

}

impl RocketAccelerationDef {

    /// Read a vehicle's `rocketAcceleration` section, or its `mechanics/stagedJetBoosters`
    /// for `staged` ones, of the vehicle of the given name.
    fn read(section: &Element, staged: bool, name: &str) -> io::Result<Self> {

        let push = section.get_child_element("impulse")
            .ok_or_else(|| invalid(format!("{name} has no rocket boosters' impulse")))?;
        let speed_limits = section.get_child_value("impulseSpeedLimits")
            .and_then(pxml::Value::as_vec2)
            .map(|limits| (limits / 3.6).to_array());
        let push_def = RocketPushDef {
            force: Self::read_float(push, "magnitude", name)? * 1000.0,
            point: push.get_child_vec3("applyPoint").unwrap_or(Vec3::ZERO),
            duration: Self::read_float(push, "duration", name)?,
            speed_limits,
        };

        let boost_def = BoosterMobilityDef {
            engine_power: BoosterMobilityDef::read_factor(section, "dynAttrs/engine/power"),
            speed_forward: BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/maxSpeed/forward"),
            speed_backward: BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/maxSpeed/backward"),
            rotation_speed: BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/rotationSpeed"),
        };

        let uses = section.get_child_integer("reuseCount")
            .ok_or_else(|| invalid(format!("{name} has no rocket boosters' reuseCount")))?;

        Ok(Self {
            staged,
            deploy_time: Self::read_float(section, "deployTime", name)?,
            reload_time: Self::read_float(section, "reloadTime", name)?,
            uses: u8::try_from(uses).ok(),
            duration: Self::read_float(section, "duration", name)?,
            push_def,
            boost_def,
            prefab: None,
        })

    }

    /// Read a float of a vehicle's rocket boosters' section, or of its `impulse`, of
    /// the vehicle of the given name.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .ok_or_else(|| invalid(format!("{name} has no rocket boosters' {key}")))
    }

}

impl RocketPushDef {

    /// Whether boosters push a vehicle going at this signed speed along its heading,
    /// in m/s: within their speed limits, if any.
    pub fn pushes_at(&self, speed: f32) -> bool {
        self.speed_limits.is_none_or(|[backward, forward]| (backward..=forward).contains(&speed))
    }

}

impl RechargeableNitroDef {

    /// Read a vehicle's `mechanics/rechargeableNitro` section, of the vehicle of the
    /// given name. Its top speed forward and turning bonuses replace the modifiers of
    /// theirs, as `RechargeableNitroParams._applyMechanicsAttrs` has them, unless 0.
    fn read(section: &Element, name: &str) -> io::Result<Self> {

        let push = section.get_child_element("impulse")
            .ok_or_else(|| invalid(format!("{name} has no rechargeableNitro/impulse")))?;
        let push_def = RocketPushDef {
            force: Self::read_float(push, "magnitude", name)? * 1000.0,
            point: push.get_child_vec3("applyPoint").unwrap_or(Vec3::ZERO),
            duration: Self::read_float(push, "duration", name)?,
            speed_limits: None,
        };

        let speed_forward_bonus = section.get_child_float("addMaxSpeedForwardBonus").unwrap_or(0.0);
        let rotation_speed_bonus = section.get_child_float("addRotationSpeedBonus").unwrap_or(0.0);
        let boost_def = BoosterMobilityDef {
            engine_power: BoosterMobilityDef::read_factor(section, "dynAttrs/engine/power"),
            speed_forward: if speed_forward_bonus != 0.0 {
                (1.0 + speed_forward_bonus).max(0.0)
            } else {
                BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/maxSpeed/forward")
            },
            speed_backward: BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/maxSpeed/backward"),
            rotation_speed: if rotation_speed_bonus != 0.0 {
                (1.0 + rotation_speed_bonus).max(0.0)
            } else {
                BoosterMobilityDef::read_factor(section, "dynAttrs/vehicle/rotationSpeed")
            },
        };

        Ok(Self {
            deploy_time: Self::read_float(section, "deployTime", name)?,
            reload_time: Self::read_float(section, "reloadTime", name)?,
            duration: Self::read_float(section, "duration", name)?,
            threshold: Self::read_float(section, "threshold", name)?,
            cooldown: Self::read_float(section, "cooldown", name)?,
            push_def,
            boost_def,
        })

    }

    /// Read a float of a vehicle's `mechanics/rechargeableNitro` section, or of its
    /// `impulse`, of the vehicle of the given name.
    fn read_float(section: &Element, key: &str, name: &str) -> io::Result<f32> {
        section.get_child_float(key)
            .ok_or_else(|| invalid(format!("{name} has no rechargeableNitro {key}")))
    }

}

impl BoosterMobilityDef {

    /// The product of a boosters' section's `modifiers/mul` of the given attribute, 1
    /// without any.
    fn read_factor(section: &Element, attribute: &str) -> f32 {
        section.get_child_element("modifiers")
            .into_iter()
            .flat_map(|modifiers| modifiers.iter_children("mul"))
            .filter_map(pxml::Value::as_element)
            .filter(|modifier| modifier.get_child_string("name") == Some(attribute))
            .filter_map(|modifier| modifier.get_child_float("value"))
            .product()
    }

    /// How a vehicle moving as `mobility_def` has it moves while its boosters burn: its
    /// engine stronger, faster forward, slower backward and turning.
    pub fn boosted(&self, mobility_def: &MobilityDef) -> MobilityDef {
        MobilityDef {
            engine_power: mobility_def.engine_power * self.engine_power,
            speed_forward: mobility_def.speed_forward * self.speed_forward,
            speed_backward: mobility_def.speed_backward * self.speed_backward,
            rotation_speed: mobility_def.rotation_speed.map(|speed| speed * self.rotation_speed),
            ..mobility_def.clone()
        }
    }

}

impl SecondaryGunDef {

    /// The secondary gun of the gun `gun` of `turret`, if it has one: its
    /// `secondaryGun`, the turret's own section for it, in `secondaryGuns`, over the
    /// shared one of the nation's guns, its shell from `shot_files`. A rocket launcher
    /// if of `mechanics/auxiliaryRocketLauncher`, else a support weapon if its vehicle
    /// is of `mechanics/supportWeapon`, `support_weapon`.
    fn read(
        turret: &Element,
        guns_components: &Element,
        shot_files: &ShotFiles,
        gun: &GunSections,
        support_weapon: bool,
    ) -> io::Result<Option<Self>> {

        let Some(name) = gun.value(&["secondaryGun"]).and_then(pxml::Value::as_string) else {
            return Ok(None);
        };
        
        let secondary = GunSections {
            name,
            local: turret.get_child_element("secondaryGuns")
                .and_then(|secondary_guns| secondary_guns.get_child_element(name)),
            shared: guns_components.get_child_element("shared")
                .and_then(|shared| shared.get_child_element(name))
                .ok_or_else(|| invalid(format!("no definition for secondary gun {name}")))?,
        };
        
        let rocket_launcher = secondary.child("mechanics")
            .is_some_and(|mechanics| mechanics.get_child("auxiliaryRocketLauncher").is_some());
        let kind = if rocket_launcher {
            SecondaryGunKind::RocketLauncher
        } else if support_weapon {
            SecondaryGunKind::SupportWeapon
        } else {
            return Ok(None);
        };

        let (shell_name, shot) = secondary.shared.get_child_element("shots")
            .and_then(|shots| shots.iter_children_all().next())
            .ok_or_else(|| invalid(format!("secondary gun {name} has no shot")))?;
        
        let shot = shot.as_element()
            .ok_or_else(|| invalid(format!("no shot for shell {shell_name}")))?;

        let dispersion_radius = gun_float(secondary.local, secondary.shared, name, &["shotDispersionRadius"])?;
        let (burst, burst_interval) = secondary.rate("burst")?.unwrap_or((1, 0.0));

        let mut barrels = turret.get_child_element("multiGun")
            .into_iter()
            .flat_map(|multi_gun| multi_gun.iter_children("gun"))
            .filter_map(pxml::Value::as_element)
            .filter_map(|barrel| barrel.get_child_vec3("position"))
            .collect::<Vec<_>>();
        if barrels.is_empty() {
            barrels.push(turret.get_child_vec3("gunPosition").unwrap_or(Vec3::ZERO));
        }
        
        Ok(Some(Self {
            kind,
            shot_def: ShotDef::read(shot_files, shell_name, shot)?,
            reload_time: gun_float(secondary.local, secondary.shared, name, &["reloadTime"])?,
            dispersion_angle: (dispersion_radius / 100.0).atan(),
            burst,
            burst_interval,
            barrels,
            prefab: secondary.value(&["prefabs", "main"])
                .and_then(pxml::Value::as_string)
                .map(str::to_string),
        }))

    }

}

// -- A vehicle's definition's parts --

/// A vehicle's gun, as its definitions give it: the vehicle's own section for it, which
/// may set some of its values, over the shared gun's, which sets all of them.
struct GunSections<'a> {
    /// The gun's name, its module's.
    name: &'a str,
    /// The vehicle's own section for it, in its turret's `guns`, if it has one.
    local: Option<&'a Element>,
    /// The shared gun's, in the nation's `components/guns.xml`.
    shared: &'a Element,
}

impl<'a> GunSections<'a> {

    /// Its section of this name: the vehicle's own, else the shared gun's.
    fn child(&self, name: &str) -> Option<&'a Element> {
        [self.local, Some(self.shared)].into_iter()
            .flatten()
            .find_map(|gun| gun.get_child_element(name))
    }

    /// Its value at this path: the vehicle's own, else the shared gun's.
    fn value(&self, path: &[&str]) -> Option<&'a pxml::Value> {
        [self.local, Some(self.shared)].into_iter()
            .flatten()
            .find_map(|gun| gun.get_child_value_at(path))
    }

    /// The shells it fires in a row, as its section of this name, `clip` or `burst`,
    /// gives them, and the interval between them in seconds, from their `rate` per
    /// minute: a count of 1, the default, has none.
    fn rate(&self, name: &str) -> io::Result<Option<(u32, f32)>> {

        let Some(section) = self.child(name) else { return Ok(None) };

        let count = section.get_child_integer("count").unwrap_or(1).max(1) as u32;
        let rate = section.get_child_float("rate")
            .filter(|&rate| rate > 0.0)
            .ok_or_else(|| invalid(format!("gun {} has no positive {name}/rate", self.name)))?;

        Ok(Some((count, if count > 1 { 60.0 / rate } else { 0.0 })))

    }

}

/// The default module of a vehicle of some kind, as its definitions give it: the vehicle's own section for it, which may
/// set some of its values, over that of the module which its nation's vehicles share.
struct DefaultModule<'a> {
    /// Its name.
    name: &'a str,
    /// The vehicle's own section for it, if it has one.
    own: Option<&'a Element>,
    /// The nation's components of its kind, which the shared one is in.
    components: Box<Element>,
}

impl<'a> DefaultModule<'a> {

    /// Read that of the vehicle `vehicle_name`, of this kind, its section's name, its nation's definitions in `dir`.
    fn read(fs: &ResFilesystem, dir: &str, vehicle_name: &str, vehicle: &'a Element, kind: &str) -> io::Result<Self> {
        let (name, own) = named_default_module(vehicle_name, vehicle, kind)?;
        Ok(Self {
            name,
            own: own.as_element(),
            components: read_components(fs, dir, kind)?,
        })
    }

    /// Its number of this name: the vehicle's own, else the shared one's.
    fn float(&self, key: &str) -> Option<f32> {
        self.own.and_then(|own| own.get_child_float(key))
            .or_else(|| self.components.get_child_element("shared")?.get_child_element(self.name)?.get_child_float(key))
    }

}

/// The definitions a vehicle's shots read beside its gun's: its nation's shells, and
/// the game's common definitions of their effects and stuns.
struct ShotFiles<'a> {
    /// The nation's id, its shells' compact descriptors'.
    nation_id: u8,
    /// The nation's `components/shells.xml`.
    shells: Box<Element>,
    /// `common/vehicle.xml`, its kinds' default prefab effects.
    common: &'a Element,
    /// `common/stun.xml`, the stun parameters a shell doesn't set.
    stun_defaults: Box<Element>,
    /// `common/shot_effects.xml`, the shells' effects.
    shot_effects: Box<Element>,
    /// `common/damage_stickers.xml`, the stickers the effects leave.
    damage_stickers: Box<Element>,
    /// `common/prefab_effects/shot_effects.xml`, the shells' prefab effects.
    prefab_shot_effects: Box<Element>,
    /// `miscParams/projectileSpeedFactor`, which scales their speed and gravity.
    projectile_speed_factor: f32,
}

impl<'a> ShotFiles<'a> {

    /// The ones of the nation `nation_id` in `dir`, `common/vehicle.xml` read already.
    fn load(
        fs: &ResFilesystem,
        dir: &str,
        nation_id: u8,
        common: &'a Element,
        projectile_speed_factor: f32,
    ) -> io::Result<Self> {
        Ok(Self {
            nation_id,
            shells: read_components(fs, dir, "shells")?,
            common,
            stun_defaults: read_xml(fs, "scripts/item_defs/vehicles/common/stun.xml")?,
            shot_effects: read_xml(fs, "scripts/item_defs/vehicles/common/shot_effects.xml")?,
            damage_stickers: read_xml(fs, "scripts/item_defs/vehicles/common/damage_stickers.xml")?,
            prefab_shot_effects: read_xml(fs, "scripts/item_defs/vehicles/common/prefab_effects/shot_effects.xml")?,
            projectile_speed_factor,
        })
    }

    /// The index of these effects in `common/shot_effects.xml`.
    fn effects_index(&self, effects: &str) -> Option<u8> {
        self.shot_effects.iter_children_all()
            .map(|(name, _)| name)
            .filter(|name| !name.starts_with("xmlns:"))
            .position(|name| name == effects)
            .map(|index| index as u8)
    }

    /// How far the explosion of these effects reaches the destructibles around it, in
    /// metres, for a shell exploding this far: their `physicsParams/splashRadius`, and no
    /// less than `explosion_radius`.
    fn splash_radius(&self, effects: &str, explosion_radius: f32) -> f32 {
        self.shot_effects.get_child_element(effects)
            .and_then(|effects| effects.get_child_value_at(&["physicsParams", "splashRadius"]))
            .and_then(pxml::Value::as_float)
            .unwrap_or(0.0)
            .max(explosion_radius)
    }

    /// The damage sticker these effects leave on this outcome, see [`target_sticker`].
    fn sticker(&self, effects: &str, outcome: &str) -> Option<u8> {
        target_sticker(&self.shot_effects, &self.damage_stickers, effects, outcome)
    }

    /// The index of a shell's prefab effects in `common/prefab_effects/shot_effects.xml`:
    /// its own `prefabEffects`, else its kind's default in `common/vehicle.xml`.
    fn prefab_effects_index(&self, shell: &Element, kind: &str) -> Option<u8> {
        shell.get_child_string("prefabEffects")
            .or_else(|| {
                self.common.get_child_element("defaultPrefabEffects")?
                    .get_child_element("shot")?
                    .get_child_string(kind)
            })
            .and_then(|effects| self.prefab_shot_effects.iter_children_all().position(|(name, _)| name == effects))
            .map(|index| index as u8)
    }

}

/// The name of the first module of a vehicle's section, its default one: `what` in the
/// error the vehicle `name` has none.
fn first_module(section: &Element, name: &str, what: &str) -> io::Result<String> {
    section.iter_children_all()
        .next()
        .map(|(module, _)| module.clone())
        .ok_or_else(|| invalid(format!("{name} has no {what}")))
}

/// The nation's components of this kind, `components/<kind>.xml` in its `dir`.
fn read_components(fs: &ResFilesystem, dir: &str, kind: &str) -> io::Result<Box<Element>> {
    read_xml(fs, &format!("{dir}/components/{kind}.xml"))
}

/// The id of this module in its kind's `components`.
fn module_id(components: &Element, module: &str) -> io::Result<u16> {
    components.get_child_element("ids")
        .and_then(|ids| ids.get_child_integer(module))
        .map(|id| id as u16)
        .ok_or_else(|| invalid(format!("no id for {module}")))
}

/// The id of the default module of a vehicle `name`, the first of its section `kind`,
/// from its nation's components of that kind, in `dir`.
fn default_module(fs: &ResFilesystem, dir: &str, vehicle: &Element, name: &str, kind: &str) -> io::Result<u16> {

    let section = vehicle.get_child_element(kind)
        .ok_or_else(|| invalid(format!("{name} has no {kind}")))?;
    let module = first_module(section, name, kind)?;

    module_id(&*read_components(fs, dir, kind)?, &module)

}

/// The collision models of a vehicle `name`'s default chassis, hull, turret and gun,
/// each group of them of its armour's material, from `common`'s materials, its modules
/// and crew inside of them, and its modules outside. The gun's hit tester and armour are the vehicle's own
/// for it, or the shared gun's.
fn read_collision(
    fs: &ResFilesystem,
    common: &Element,
    nation: &str,
    name: &str,
    vehicle: &Element,
    turret_name: &str,
    turret: &Element,
    gun: &GunSections,
) -> io::Result<Arc<VehicleCollision>> {

    let materials = common.get_child_element("materials")
        .ok_or_else(|| invalid("no common materials".to_string()))?;
    let chassis = vehicle.get_child_element("chassis")
        .and_then(|chassis| chassis.iter_children_all().next())
        .and_then(|(_, chassis)| chassis.as_element());
    let hull = vehicle.get_child_element("hull");
    let gun_module = [gun.local, Some(gun.shared)].into_iter()
        .flatten()
        .find(|gun| gun.get_child_element("hitTester").is_some());

    let parts = [
        ("chassis", chassis),
        ("hull", hull),
        ("turret", Some(turret)),
        ("gun", gun_module),
    ];
    let armors = [
        chassis.and_then(|chassis| track_pair(chassis).get_child_element("armor")),
        hull.and_then(|hull| hull.get_child_element("armor")),
        turret.get_child_element("armor"),
        gun.child("armor"),
    ];

    let mut models = Vec::new();
    for ((part, module), armor) in parts.into_iter().zip(armors) {

        let path = module
            .and_then(|module| module.get_child_element("hitTester")?.get_child_string("collisionModelClient"))
            .ok_or_else(|| invalid(format!("{name} has no {part} collision model")))?;
        models.push(read_armored_model(fs, materials, path, armor)?);

    }

    let outer_tracks = match chassis {
        Some(chassis) => read_outer_tracks(fs, materials, chassis)?,
        None => None,
    };

    let external_modules = VehiclePart::ALL.into_iter()
        .zip(&models)
        .chain(outer_tracks.as_ref().map(|model| (VehiclePart::OuterTracks, model)))
        .flat_map(|(part, model)| ExternalModule::of_model(part, model))
        .collect::<Vec<_>>();
    let hull_position = chassis.and_then(|chassis| chassis.get_child_vec3("hullPosition"))
        .ok_or_else(|| invalid(format!("{name} has no hull position")))?;
    let track_zones = chassis.and_then(|chassis| {
        read_track_zones(chassis, false, hull_position, &external_modules)
    });
    let outer_track_zones = chassis.and_then(|chassis| {
        read_track_zones(chassis, true, hull_position, &external_modules)
    });

    Ok(Arc::new(VehicleCollision {
        parts: models.try_into().unwrap(),
        outer_tracks,
        hull_position,
        internal_modules: InternalModule::of_vehicle(nation, name, turret_name),
        external_modules,
        track_zones,
        outer_track_zones,
        explosion_absorption_factor: 1.0,
    }))

}

/// The collision model of the outer tracks of a chassis, with their armour, if it has some.
fn read_outer_tracks(fs: &ResFilesystem, materials: &Element, chassis: &Element) -> io::Result<Option<CollisionModel>> {

    let Some(tracks) = outer_track_pair(chassis) else { return Ok(None) };
    let path = track_pair_section(chassis, "hitTester", OUTER_TRACK_PAIR)
        .and_then(|hit_tester| hit_tester.get_child_string("collisionModelClient"))
        .ok_or_else(|| invalid("no collision model of the outer tracks".to_string()))?;

    read_armored_model(fs, materials, path, tracks.get_child_element("armor")).map(Some)

}

/// A collision model, each group of it of its material in the `armor` of its part, from the common `materials`. The
/// definitions name it as a `.model`, the game ships it as a `.havok`.
fn read_armored_model(
    fs: &ResFilesystem,
    materials: &Element,
    path: &str,
    armor: Option<&Element>,
) -> io::Result<CollisionModel> {

    let path = path.strip_suffix(".model")
        .map_or_else(|| path.to_string(), |stem| format!("{stem}.havok"));
    let mut model = CollisionModel::load(fs, &path)?;

    let armor = armor.map(|armor| read_armor(materials, armor)).unwrap_or_default();
    for group in &mut model.groups {
        group.material = armor.get(&group.name).copied();
    }

    Ok(model)

}

/// The section of a chassis for its tracks' armour and health, as `_readTrackPairs` reads them: its own, or
/// that of its inner pair of tracks, [`INNER_TRACK_PAIR`], if it has two.
fn track_pair(chassis: &Element) -> &Element {
    track_pair_section(chassis, "trackPairParams", INNER_TRACK_PAIR).unwrap_or(chassis)
}

/// The section of a chassis for its outer tracks' armour and health, if it has some.
fn outer_track_pair(chassis: &Element) -> Option<&Element> {
    track_pair_section(chassis, "trackPairParams", OUTER_TRACK_PAIR)
}

/// The section of a chassis with this name for its pair of tracks of this index, its `trackPairIdx`.
fn track_pair_section<'a>(chassis: &'a Element, name: &str, pair_index: i64) -> Option<&'a Element> {
    chassis.iter_children(name)
        .filter_map(pxml::Value::as_element)
        .find(|section| section.get_child_integer("trackPairIdx") == Some(pair_index))
}

/// Where the tracks of a chassis, its outer ones or the others, take the most damage, among the modules of its vehicle
/// with its hull there: around its `drivingWheels`, the names of the front one and of the rear one. None if it has none.
fn read_track_zones(
    chassis: &Element,
    outer: bool,
    hull_position: Vec3,
    external_modules: &[ExternalModule],
) -> Option<TrackZones> {

    let mut wheel_names = chassis.get_child_string("drivingWheels")?.split_whitespace();
    let front_radius = wheel_radius(chassis, wheel_names.next()?)?;
    let rear_radius = wheel_radius(chassis, wheel_names.next()?)?;
    let bulk_health_factor = floats(chassis.get_child("bulkHealthFactor")?)?.first().copied()?;

    TrackZones::new(external_modules, outer, hull_position, [front_radius, rear_radius], bulk_health_factor)

}

/// A vehicle's shots, `shot_defs` of the shells `shell_names`, as another definition of
/// it, its siege mode's, overrides them with its gun's own `shots` there, `local`, see
/// [`ShotDef::local`], with the game's common definitions in `files`, as `_readGun`
/// reads them over the shared gun's.
fn local_shot_defs(
    shot_defs: &[ShotDef],
    shell_names: &[String],
    local: Option<&Element>,
    files: &ShotFiles,
) -> Vec<ShotDef> {
    shot_defs.iter()
        .zip(shell_names)
        .map(|(shot_def, shell_name)| match local.and_then(|shots| shots.get_child_element(shell_name)) {
            Some(local) => shot_def.local(local, files),
            None => shot_def.clone(),
        })
        .collect()
}

/// A part's armour section, by material name, each over the game's default for it, as
/// `_readArmor` reads it: a thickness, with the material's parameters it overrides as
/// children. A material without a default isn't one a vehicle uses.
fn read_armor(materials: &Element, armor: &Element) -> HashMap<String, ArmorMaterial> {
    armor.iter_children_all()
        .filter_map(|(name, value)| {
            let default = materials.get_child_element(name)?;
            let (thickness, overrides) = match value {
                pxml::Value::Element(element) => (element.value.as_float()?, Some(&**element)),
                value => (value.as_float()?, None),
            };
            let material = ArmorMaterial {
                armor: thickness,
                vehicle_damage_factor: overrides.and_then(|o| o.get_child_float("vehicleDamageFactor"))
                    .or_else(|| default.get_child_float("vehicleDamageFactor"))
                    .unwrap_or(0.0),
                use_hit_angle: material_flag(overrides, default, "useHitAngle"),
                may_ricochet: material_flag(overrides, default, "mayRicochet"),
                check_caliber_for_ricochet: material_flag(overrides, default, "checkCaliberForRicochet"),
                check_caliber_for_hit_angle_norm: material_flag(overrides, default, "checkCaliberForHitAngleNorm"),
                collide_once_only: material_flag(overrides, default, "collideOnceOnly"),
            };
            Some((name.clone(), material))
        })
        .collect()
}

/// A flag of an armour material, false if not given: the armour section's own,
/// `overrides`, else the game's default for it.
fn material_flag(overrides: Option<&Element>, default: &Element, param: &str) -> bool {
    overrides.and_then(|overrides| overrides.get_child_boolean(param))
        .or_else(|| default.get_child_boolean(param))
        .unwrap_or(false)
}

/// How the vehicle `name` aims with its default turret and gun, as its definition
/// `vehicle` has it, `<name>.xml` or its siege mode's: their speeds, aiming time,
/// dispersion and limits, its hull's aiming, the vehicle's own values for its gun before those of the
/// shared gun `gun_def`, `gun_length` long, and its gun's first shell's flight, scaled by
/// `projectile_speed_factor` as every shell is, see `gun_readers.readShot`.
fn aiming(
    vehicle: &Element,
    name: &str,
    gun_def: &Element,
    gun_length: f32,
    projectile_speed_factor: f32,
) -> io::Result<AimingDef> {

    let turret = vehicle.get_child_element("turrets0")
        .and_then(|turrets| turrets.iter_children_all().next())
        .and_then(|(_, turret)| turret.as_element())
        .ok_or_else(|| invalid(format!("{name} has no turret")))?;
    let (gun_name, own_gun) = turret.get_child_element("guns")
        .and_then(|guns| guns.iter_children_all().next())
        .map(|(gun_name, gun)| (gun_name.as_str(), gun.as_element()))
        .ok_or_else(|| invalid(format!("{name} has no guns")))?;

    let first_shot = gun_def.get_child_element("shots")
        .and_then(|shots| shots.iter_children_all().next())
        .and_then(|(_, shot)| shot.as_element())
        .ok_or_else(|| invalid(format!("gun {gun_name} has no shot")))?;
    let shot_speed = first_shot.get_child_float("speed")
        .ok_or_else(|| invalid(format!("gun {gun_name}'s first shot has no speed")))?;
    let shot_gravity = first_shot.get_child_float("gravity")
        .ok_or_else(|| invalid(format!("gun {gun_name}'s first shot has no gravity")))?;

    let chassis = vehicle.get_child_element("chassis")
        .and_then(|chassis| chassis.iter_children_all().next())
        .and_then(|(_, chassis)| chassis.as_element());
    let turret_position = chassis.and_then(|chassis| chassis.get_child_vec3("hullPosition"))
        .ok_or_else(|| invalid(format!("{name} has no hull position")))?
        + vehicle.get_child_element("hull")
        .and_then(|hull| hull.get_child_element("turretPositions"))
        .and_then(|positions| positions.get_child_vec3("turret"))
        .ok_or_else(|| invalid(format!("{name} has no turret position")))?;

    Ok(AimingDef {
        turret_rotation_speed: turret.get_child_float("rotationSpeed")
            .ok_or_else(|| invalid(format!("{name} has no turret rotation speed")))?
            .to_radians(),
        gun_rotation_speed: gun_float(own_gun, gun_def, gun_name, &["rotationSpeed"])?.to_radians(),
        aiming_time: gun_float(own_gun, gun_def, gun_name, &["aimingTime"])?,
        dispersion_turret_rotation: gun_float(own_gun, gun_def, gun_name, &["shotDispersionFactors", "turretRotation"])?.to_degrees(),
        dispersion_after_shot: gun_float(own_gun, gun_def, gun_name, &["shotDispersionFactors", "afterShot"])?,
        dispersion_movement: chassis_float(chassis, name, &["shotDispersionFactors", "vehicleMovement"])? * 3.6,
        dispersion_rotation: chassis_float(chassis, name, &["shotDispersionFactors", "vehicleRotation"])?.to_degrees(),
        added_dispersion_factor: 1.0,
        yaw_limits: yaw_limits(own_gun, gun_def, gun_name)?,
        min_pitch: pitch_limit(own_gun, gun_def, gun_name, "minPitch")?,
        max_pitch: pitch_limit(own_gun, gun_def, gun_name, "maxPitch")?,
        dispersion_angle: (gun_float(own_gun, gun_def, gun_name, &["shotDispersionRadius"])? / 100.0).atan(),
        shot_speed: shot_speed * projectile_speed_factor,
        shot_gravity: shot_gravity * projectile_speed_factor * projectile_speed_factor,
        reload_time: gun_float(own_gun, gun_def, gun_name, &["reloadTime"])?,
        turret_position,
        gun_position: turret.get_child_vec3("gunPosition")
            .ok_or_else(|| invalid(format!("{name} has no gun position")))?,
        gun_length,
        static_yaw: gun_float(own_gun, gun_def, gun_name, &["staticTurretYaw"]).ok().map(f32::to_radians),
        static_pitch: gun_float(own_gun, gun_def, gun_name, &["staticPitch"]).ok().map(f32::to_radians),
        hull_aiming: vehicle.get_child_element("hull_aiming").map(|hull_aiming| HullAimingDef {
            yaw: hull_aiming.get_child_value("yawDisabled").is_none(),
            pitch: hull_aiming.get_child_element("pitch")
                .filter(|pitch| pitch.get_child_boolean("isEnabled") == Some(true))
                .map(hull_pitch),
        }),
    })

}

/// A float of the gun `gun_name` at `path`: the vehicle's own value for it, in
/// `own_gun`, else the shared gun's, `gun_def`.
fn gun_float(own_gun: Option<&Element>, gun_def: &Element, gun_name: &str, path: &[&str]) -> io::Result<f32> {
    [own_gun, Some(gun_def)].into_iter().flatten()
        .find_map(|gun| gun.get_child_value_at(path).and_then(pxml::Value::as_float))
        .ok_or_else(|| invalid(format!("no {} for gun {gun_name}", path.join("/"))))
}

/// A float of the default chassis `chassis` of the vehicle `name`, at `path`.
fn chassis_float(chassis: Option<&Element>, name: &str, path: &[&str]) -> io::Result<f32> {
    chassis.and_then(|chassis| chassis.get_child_value_at(path).and_then(pxml::Value::as_float))
        .ok_or_else(|| invalid(format!("{name} has no chassis {}", path.join("/"))))
}

/// How far the gun `gun_name` turns its turret either way, in radians, as
/// `_readGunLocals` reads its `turretYawLimits` in degrees: none when it turns all
/// around, or nearly. The vehicle's own value for it, in `own_gun`, else the shared
/// gun's, `gun_def`.
fn yaw_limits(own_gun: Option<&Element>, gun_def: &Element, gun_name: &str) -> io::Result<Option<(f32, f32)>> {

    let Some(limits) = [own_gun, Some(gun_def)].into_iter().flatten()
        .find_map(|gun| gun.get_child_string("turretYawLimits")) else {
        return Ok(None);
    };

    match limits.split_whitespace().map(str::parse::<f32>).collect::<Result<Vec<_>, _>>().as_deref() {
        Ok(&[min, max]) if min <= max => Ok((min > -179.0 || max < 179.0).then(|| (min.to_radians(), max.to_radians()))),
        _ => Err(invalid(format!("invalid turretYawLimits for gun {gun_name}: {limits}"))),
    }

}

/// The pitch limit `limit` of the gun `gun_name`, `minPitch` or `maxPitch`, in its
/// `pitchLimits`: the vehicle's own value for it, in `own_gun`, else the shared gun's,
/// `gun_def`.
fn pitch_limit(own_gun: Option<&Element>, gun_def: &Element, gun_name: &str, limit: &str) -> io::Result<PitchCurve> {
    [own_gun, Some(gun_def)].into_iter().flatten()
        .find_map(|gun| gun.get_child_element("pitchLimits")?.get_child_string(limit))
        .and_then(PitchCurve::parse)
        .ok_or_else(|| invalid(format!("no valid {limit} for gun {gun_name}")))
}

/// How a hull's suspension tilts it for its gun to pitch, by its enabled
/// `hull_aiming/pitch` section, in degrees there.
fn hull_pitch(pitch: &Element) -> HullPitchDef {
    HullPitchDef {
        speed: pitch.get_child_float("wheelsCorrectionSpeed").unwrap_or(0.0).to_radians(),
        min: pitch.get_child_value_at(&["wheelsCorrectionAngles", "pitchMin"])
            .and_then(pxml::Value::as_float)
            .unwrap_or(0.0)
            .to_radians(),
        max: pitch.get_child_value_at(&["wheelsCorrectionAngles", "pitchMax"])
            .and_then(pxml::Value::as_float)
            .unwrap_or(0.0)
            .to_radians(),
    }
}

/// A vehicle's top speed one way, `forward` or `backward`, in m/s, from its
/// `speedLimits` in km/h.
fn speed_limit(vehicle: &Element, name: &str, direction: &str) -> io::Result<f32> {
    vehicle.get_child_element("speedLimits")
        .and_then(|limits| limits.get_child_float(direction))
        .map(|kmh| kmh / 3.6)
        .ok_or_else(|| invalid(format!("{name} has no {direction} speed")))
}

/// The damage sticker a shell of these shot `effects` leaves on a vehicle as it does,
/// `armorPierced` or `armorResisted` its `outcome`: its index in `damage_stickers`, as
/// `_readDamageStickers` numbers them, as `_readShotEffects` reads it.
fn target_sticker(shot_effects: &Element, damage_stickers: &Element, effects: &str, outcome: &str) -> Option<u8> {
    let sticker = shot_effects.get_child_element(effects)?
        .get_child_element("targetStickers")?
        .get_child_string(outcome)?;
    damage_stickers.iter_children_all()
        .map(|(name, _)| name)
        .filter(|name| !name.starts_with("xmlns:") && *name != "texture")
        .position(|name| name == sticker)
        .map(|index| index as u8)
}

/// How long switching its siege mode takes one way, by its `siege_mode` section's `key`,
/// in seconds, else [`SIEGE_SWITCH_TIME`].
fn siege_switch_time(params: Option<&Element>, key: &str) -> f32 {
    params.and_then(|params| params.get_child_float(key)).unwrap_or(SIEGE_SWITCH_TIME)
}

/// A pair of floats, `readFloatPair`'s: two space-separated, or one for both.
fn float_pair(value: &pxml::Value) -> Option<[f32; 2]> {
    value.as_vec2().map(|pair| pair.to_array()).or_else(|| value.as_float().map(|value| [value; 2]))
}

/// A vehicle's mobility with its default modules, its top speeds given, as
/// `VehicleDescriptor.physics` has it. The engine, fuel tank and radio are shared
/// modules, which the vehicle may set its own values for, as it may for its gun.
#[allow(clippy::too_many_arguments)]
fn mobility(
    fs: &ResFilesystem,
    dir: &str,
    name: &str,
    vehicle: &Element,
    turret: &Element,
    own_gun: Option<&Element>,
    gun: &Element,
    speed_forward: f32,
    speed_backward: f32,
    [bounds, turret_bounds]: [[Vec3; 2]; 2],
) -> io::Result<MobilityDef> {

    let (_, chassis) = named_default_module(name, vehicle, "chassis")?;
    let chassis = chassis.as_element().ok_or_else(|| missing_from(name, "chassis"))?;
    let terrain_resistance = chassis.get_child("terrainResistance").and_then(pxml::Value::as_vec3)
        .ok_or_else(|| missing_from(name, "chassis terrainResistance"))?;
    let carrying_point = chassis.get_child("topRightCarryingPoint").and_then(pxml::Value::as_vec2)
        .ok_or_else(|| missing_from(name, "chassis topRightCarryingPoint"))?;

    // What the client keeps of the server's physics, by module name.
    let physics = vehicle.get_child_element("physics").and_then(|physics| physics.get_child_element("detailed"));
    let (engine_name, _) = named_default_module(name, vehicle, "engines")?;
    let (chassis_name, _) = named_default_module(name, vehicle, "chassis")?;
    let engine_power = match physics.and_then(|physics| physics.get_child_value_at(&["engines", engine_name.as_str(), "smplEnginePower"])).and_then(pxml::Value::as_float) {
        Some(power) => power,
        None => module_float(fs, dir, name, vehicle, "engines", "power")?,
    };
    let rolling_friction = ["firm", "medium", "soft"].map(|ground| physics
        .and_then(|physics| physics.get_child_value_at(&["chassis", chassis_name.as_str(), "grounds", ground, "rollingFriction"]))
        .and_then(pxml::Value::as_float));
    let [Some(firm), Some(medium), Some(soft)] = rolling_friction else {
        return Err(missing_from(name, "rolling friction in its physics section"));
    };

    let hull_weight = vehicle.get_child_element("hull").and_then(|hull| hull.get_child_float("weight"))
        .ok_or_else(|| missing_from(name, "hull weight"))?;
    let turret_weight = turret.get_child_float("weight").ok_or_else(|| missing_from(name, "turret weight"))?;
    let gun_weight = own_gun.and_then(|gun| gun.get_child_float("weight")).or_else(|| gun.get_child_float("weight"))
        .ok_or_else(|| missing_from(name, "gun weight"))?;
    let chassis_weight = chassis.get_child_float("weight")
        .ok_or_else(|| missing_from(name, "chassis weight"))?;
    let weight = hull_weight + chassis_weight + turret_weight + gun_weight
        + module_float(fs, dir, name, vehicle, "engines", "weight")?
        + module_float(fs, dir, name, vehicle, "fuelTanks", "weight")?
        + module_float(fs, dir, name, vehicle, "radios", "weight")?;

    let rotation_speed = chassis.get_child_float("rotationSpeed")
        .ok_or_else(|| missing_from(name, "chassis rotationSpeed"))?
        .to_radians();

    let wheels = read_wheels(fs, chassis)
        .inspect_err(|e| warn!(vehicle = name, "Failed to read a chassis' wheels: {e}"))
        .ok()
        .flatten();
    let chassis_physics = physics.and_then(|physics| physics.get_child_element("chassis"))
        .and_then(|chassis| chassis.get_child_element(chassis_name));
    let general_wheels = read_general_wheels(chassis, chassis_physics);
    Ok(MobilityDef {
        speed_forward,
        speed_backward,
        rotation_speed: terrain_resistance.to_array().map(|resistance| rotation_speed * terrain_resistance.x / resistance),
        engine_power: engine_power * HP_TO_WATTS,
        weight,
        rolling_friction: [firm, medium, soft],
        carrying_point,
        bounds,
        turret_bounds,
        wheels,
        general_wheels,
    })

}

/// The default module of a section of the vehicle `name`, its first one, with its name.
fn named_default_module<'a>(name: &str, vehicle: &'a Element, section: &str) -> io::Result<&'a (String, pxml::Value)> {
    vehicle.get_child_element(section)
        .and_then(|section| section.iter_children_all().next())
        .ok_or_else(|| missing_from(name, section))
}

/// The error of something the definition of the vehicle `name` should have.
fn missing_from(name: &str, what: &str) -> io::Error {
    invalid(format!("{name} has no {what}"))
}

/// A number of the default module of a section of the vehicle `name`: the vehicle's own
/// value for it, else that of the module its nation's vehicles share, in the file named
/// after the section.
fn module_float(
    fs: &ResFilesystem,
    dir: &str,
    name: &str,
    vehicle: &Element,
    section: &str,
    key: &str,
) -> io::Result<f32> {

    let (module, own) = named_default_module(name, vehicle, section)?;
    if let Some(value) = own.as_element().and_then(|own| own.get_child_float(key)) {
        return Ok(value);
    }

    read_xml(fs, &format!("{dir}/components/{section}.xml"))?
        .get_child_element("shared")
        .and_then(|shared| shared.get_child_element(module))
        .and_then(|shared| shared.get_child_float(key))
        .ok_or_else(|| missing_from(name, &format!("{key} for {module}")))

}

/// A chassis' general wheels, see [`GeneralWheels`], how far their axles steer from
/// its section of the vehicle's physics, `physics`: none if its definition has none.
/// Its axles are its wheels' places along it, from the rearmost, as the physics section
/// lists them; without lock angles, an axle's lock is its angle driving.
fn read_general_wheels(chassis: &Element, physics: Option<&Element>) -> Option<GeneralWheels> {

    let wheels = chassis.get_child_element("wheels")?;
    if !wheels.get_child("generalWheels").and_then(pxml::Value::as_boolean).unwrap_or(false) {
        return None;
    }

    let mut indexed = Vec::new();
    for (key, value) in wheels.iter_children_all() {
        let Some(wheel) = value.as_element().filter(|_| key.as_str() == "wheel") else { continue };
        if !wheel.get_child("nonTrack").and_then(pxml::Value::as_boolean).unwrap_or(false) {
            continue;
        }
        let (Some(index), Some(center)) = (wheel.get_child_integer("index"), wheel.get_child_vec3("wheelPos")) else { continue };
        let radius = wheel.get_child_element("geometry")
            .and_then(|geometry| geometry.get_child_float("radius"))
            .or_else(|| wheel.get_child_float("radius"));
        let Some(radius) = radius else { continue };
        let width = wheel.get_child_element("geometry")
            .and_then(|geometry| geometry.get_child_float("width"))
            .unwrap_or(radius);
        let steers = wheel.get_child("steeringProcessor").is_some();
        indexed.push((index, GeneralWheel {
            center,
            radius,
            width,
            steers,
            lock: 0.0,
            on_move: 0.0,
            rises: false,
        }));
    }
    indexed.sort_by_key(|&(index, _)| index);

    // Its axles, from the rearmost, how far each steers, and whether it rises.
    let mut axles: Vec<f32> = Vec::new();
    for (_, wheel) in &indexed {
        if !axles.iter().any(|&z| (z - wheel.center.z).abs() < AXLE_SPREAD) {
            axles.push(wheel.center.z);
        }
    }
    axles.sort_by(f32::total_cmp);
    let on_move = physics.and_then(|physics| physics.get_child_value("axleSteeringAngles")).and_then(floats).unwrap_or_default();
    let lock = physics.and_then(|physics| physics.get_child_value("axleSteeringLockAngles")).and_then(floats).unwrap_or_else(|| on_move.clone());
    let rise_speed = physics.and_then(|physics| physics.get_child_float("wheelRiseSpeed")).unwrap_or(0.0);
    for (_, wheel) in &mut indexed {
        let Some(axle) = axles.iter().position(|&z| (z - wheel.center.z).abs() < AXLE_SPREAD) else { continue };
        wheel.lock = lock.get(axle).copied().unwrap_or(0.0).to_radians();
        wheel.on_move = on_move.get(axle).copied().unwrap_or(0.0).to_radians();
        wheel.rises = rise_speed > 0.0 && axle > 0 && axle + 1 < axles.len();
    }

    let turns_on_spot = physics.and_then(|physics| physics.get_child_value("isWheeledOnSpotRotation"))
        .is_some_and(|value| value.as_boolean().unwrap_or(false) || value.as_string().is_some_and(|value| value.trim().eq_ignore_ascii_case("true")));
    let wheels: Vec<GeneralWheel> = indexed.into_iter().map(|(_, wheel)| wheel).collect();
    if wheels.is_empty() {
        return None;
    }

    let mut general_wheels = GeneralWheels::new(&wheels, turns_on_spot);
    if wheels.iter().any(|wheel| wheel.rises) {
        general_wheels.rise_height = WHEEL_RISE_HEIGHT;
        general_wheels.rise_time = 1.0 / rise_speed;
    }
    Some(general_wheels)

}

/// The floats of a value: a vector's, or a string's, space-separated, or a single one.
fn floats(value: &pxml::Value) -> Option<Vec<f32>> {
    if let Some(vector) = value.as_vector() {
        return Some(vector.iter().copied().collect());
    }
    if let Some(text) = value.as_string() {
        return text.split_whitespace().map(|float| float.parse().ok()).collect();
    }
    value.as_float().map(|float| vec![float])
}

/// A chassis' wheels, see [`Wheels`]: none if its definition names none, or its model
/// places none of them.
fn read_wheels(fs: &ResFilesystem, chassis: &Element) -> io::Result<Option<Wheels>> {

    let named = named_wheels(chassis);
    let Some(model) = chassis.get_child_element("models").and_then(|models| models.get_child_string("undamaged")) else {
        return Ok(None);
    };
    let path = model.strip_suffix(".model").map_or_else(|| model.to_string(), |stem| format!("{stem}.visual_processed"));
    let visual = read_xml(fs, &path)?;
    let mut placed = HashMap::new();
    if let Some(root) = visual.get_child_element("node") {
        place_nodes(root, Affine3A::IDENTITY, &mut placed);
    }

    let found: Vec<(WheelDef, bool)> = named.iter()
        .filter_map(|(name, radius, leading)| {
            let wheel = WheelDef {
                center: *placed.get(name.as_str())?,
                radius: *radius,
            };
            Some((wheel, *leading))
        })
        .collect();
    let lowest = found.iter()
        .filter(|(_, leading)| !leading)
        .map(|(wheel, _)| wheel.center.y - wheel.radius)
        .reduce(f32::min);
    let Some(lowest) = lowest else { return Ok(None) };

    let road: Vec<WheelDef> = found.iter()
        .filter(|(wheel, leading)| !leading && wheel.center.y - wheel.radius <= lowest + ROAD_WHEEL_RISE)
        .map(|(wheel, _)| wheel.clone())
        .collect();
    let bottoms = road.iter().map(|wheel| wheel.center.y - wheel.radius).sum::<f32>();
    let track_thickness = (bottoms / road.len() as f32).max(0.0);

    // The frontmost and the rearmost leading wheel of each side.
    let mut ends: Vec<WheelDef> = Vec::new();
    for right in [true, false] {
        let side: Vec<WheelDef> = found.iter()
            .filter(|(wheel, leading)| *leading && (wheel.center.x > 0.0) == right)
            .map(|(wheel, _)| wheel.clone())
            .collect();
        let front = side.iter().cloned().max_by(|a, b| a.center.z.total_cmp(&b.center.z));
        let back = side.iter().cloned().min_by(|a, b| a.center.z.total_cmp(&b.center.z));
        for wheel in [front, back].into_iter().flatten() {
            if !ends.contains(&wheel) {
                ends.push(wheel);
            }
        }
    }

    Ok(Some(Wheels::new(&road, &ends, track_thickness)))

}

/// The wheels that a chassis' definition names, one by one or by group: the name of each, its radius, in metres,
/// and whether it is a leading one.
fn named_wheels(chassis: &Element) -> Vec<(String, f32, bool)> {

    let mut named: Vec<(String, f32, bool)> = Vec::new();
    let Some(wheels) = chassis.get_child_element("wheels") else { return named };
    for (key, value) in wheels.iter_children_all() {
        let Some(wheel) = value.as_element() else { continue };
        let Some(radius) = wheel.get_child_float("radius") else { continue };
        match key.as_str() {
            "wheel" => {
                let Some(name) = wheel.get_child_string("name") else { continue };
                let leading = wheel.get_child("isLeading").and_then(pxml::Value::as_boolean).unwrap_or(false);
                named.push((name.to_string(), radius, leading));
            }
            "group" => {
                let Some(template) = wheel.get_child_string("template") else { continue };
                let start = wheel.get_child_integer("startIndex").unwrap_or(0);
                let count = wheel.get_child_integer("count").unwrap_or(0);
                for index in start..start + count {
                    named.push((format!("{template}{index}"), radius, false));
                }
            }
            _ => {}
        }
    }

    named

}

/// The radius of the wheel of this name of a chassis, in metres: that of its geometry if it has no other, as
/// `readWheelsAndGroups` reads it.
fn wheel_radius(chassis: &Element, wheel_name: &str) -> Option<f32> {

    let named = named_wheels(chassis);
    if let Some((_, radius, _)) = named.iter().find(|(name, ..)| name == wheel_name) {
        return Some(*radius);
    }

    chassis.get_child_element("wheels")?
        .iter_children("wheel")
        .filter_map(pxml::Value::as_element)
        .find(|wheel| wheel.get_child_string("name") == Some(wheel_name))?
        .get_child_element("geometry")?
        .get_child_float("radius")

}

/// Where each node of a visual's tree is, by its identifier: its transform's
/// translation once composed with its parents', from `parent`.
fn place_nodes<'a>(node: &'a Element, parent: Affine3A, placed: &mut HashMap<&'a str, Vec3>) {
    let transform = parent * node.get_child("transform").and_then(pxml::Value::as_affine3).unwrap_or(Affine3A::IDENTITY);
    if let Some(identifier) = node.get_child_string("identifier") {
        placed.insert(identifier, transform.translation.into());
    }
    for child in node.iter_children("node") {
        if let Some(child) = child.as_element() {
            place_nodes(child, transform, placed);
        }
    }
}

/// Where a nation's vehicles are defined: the core's directory, then each enabled
/// extension's that has some, in name order, as `ExtensionsManager` finds them: a
/// top-level directory with an `extension.xml`. An extension lists its vehicles in its
/// own `list.xml`, and its components define their modules: story mode's do.
fn vehicle_dirs(fs: &ResFilesystem, nation: &str) -> Vec<String> {
    let mut extensions = fs.read_dir("").into_iter().flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.stat().is_dir())
        .map(|entry| entry.name().to_string())
        .filter(|extension| read_xml(fs, &format!("{extension}/extension.xml"))
            .is_ok_and(|extension| extension.get_child_boolean("IsEnabled") == Some(true)))
        .map(|extension| format!("{extension}/"))
        .collect::<Vec<_>>();
    extensions.sort();
    std::iter::once(String::new()).chain(extensions)
        .map(|root| format!("{root}scripts/item_defs/vehicles/{nation}"))
        .filter(|dir| fs.stat(format!("{dir}/list.xml")).is_ok())
        .collect()
}

pub fn read_xml(fs: &ResFilesystem, path: &str) -> io::Result<Box<Element>> {
    let file = fs.read(path).map_err(|e| io::Error::new(e.kind(), format!("{path}: {e}")))?;
    pxml::from_reader(io::BufReader::new(file)).map_err(|e| invalid(format!("{path}: {e}")))
}

pub fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}


#[cfg(test)]
mod tests {

    use super::*;

    /// With the game's `res` directory in `WGT_RES_PATH`: a Maus carries three consumables, each once, a large repair kit,
    /// a single fuel and its own nation's crew bonus among them, a Cobra its built-in one instead, and a T1 Cunningham none.
    #[test]
    fn real_consumable_places() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let consumable_defs = ConsumableDef::load_all(&fs).unwrap();
        let descr = |id| Some(IntCompactDescr { item_type: ItemType::Equipment, nation: 15, id });
        let [maus, cobra, cunningham] = ["germany:G42_Maus", "uk:GB106_Cobra", "usa:A01_T1_Cunningham"]
            .map(|name| VehicleDef::load_by_full_name(&fs, name).unwrap());

        assert_eq!([maus.consumable_places, cobra.consumable_places, cunningham.consumable_places], [3, 3, 0]);
        for (vehicle_def, consumables, allowed) in [
            (&maus, vec![descr(5), None, descr(3), None], true),
            (&maus, vec![descr(5), descr(4), descr(5)], false),
            (&maus, vec![None, None, None, descr(5)], false),
            (&maus, vec![descr(180)], false),
            (&maus, vec![descr(9), descr(66), descr(5)], true),
            (&maus, vec![descr(65), descr(66)], false),
            (&maus, vec![descr(11)], false),
            (&cobra, vec![descr(180), descr(3)], true),
            (&cobra, vec![descr(5)], false),
            (&cunningham, vec![descr(4)], false),
            (&cunningham, vec![None], true),
        ] {
            let refusal = vehicle_def.consumables_refusal(&consumables, &consumable_defs);
            assert_eq!(refusal.is_none(), allowed, "{}, {consumables:?}: {refusal:?}", vehicle_def.name);
        }

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the T110E4's mobility, as its
    /// definitions, its physics section and the shared modules give it.
    #[test]
    fn real_mobility() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let mobility = VehicleDef::load(&fs, "usa", "A83_T110E4").unwrap().mobility_def;
        assert_eq!(mobility.engine_power, 950.0 * HP_TO_WATTS);
        assert_eq!(mobility.rolling_friction, [0.1127, 0.1288, 0.21735]);
        // 26°/s on firm ground, its terrain resistance 1.4, 1.6 and 2.7.
        let degrees = mobility.rotation_speed.map(f32::to_degrees);
        assert!(degrees.iter().zip([26.0, 22.75, 13.481]).all(|(real, expected)| (real - expected).abs() < 1e-3), "{degrees:?}");
        // Hull, chassis, turret, engine, fuel tank and radio, and the gun's few tonnes.
        assert!((63_000.0..70_000.0).contains(&mobility.weight), "{}", mobility.weight);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Chieftain Mk. 6's tracks, repaired in 12 s by a crew
    /// without skills, the LTC II's, its main pair's of two, both seen by shells as armour, and an EBR's, none.
    #[test]
    fn real_track_health() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();

        for (nation, name, max_health, repaired_health, armor) in [
            ("uk", "GB84_Chieftain_Mk6", 250.0, 190.0, 25.0),
            ("usa", "A175_LTC_II", 120.0, 90.0, 10.0),
        ] {
            let vehicle_def = VehicleDef::load(&fs, nation, name).unwrap();
            let health_def = health_def(&vehicle_def, VehicleModuleKind::LeftTrack).unwrap();
            assert_eq!((health_def.max_health, health_def.repaired_health), (max_health, repaired_health));
            let track = vehicle_def.collision.parts[0].groups.iter().find(|group| group.name == "leftTrack").unwrap();
            assert_eq!(track.material.unwrap().armor, armor);
        }

        let chieftain = VehicleDef::load(&fs, "uk", "GB84_Chieftain_Mk6").unwrap();
        assert!((health_def(&chieftain, VehicleModuleKind::LeftTrack).unwrap().repair_time - 12.03).abs() < 0.01);

        // Its optics and its gun, hit by chance, its gun two times less accurate damaged.
        let optics_def = health_def(&chieftain, VehicleModuleKind::Optics).unwrap();
        assert_eq!((optics_def.max_health, optics_def.repaired_health, optics_def.hit_chance), (120.0, 60.0, 0.45));
        assert_eq!(health_def(&chieftain, VehicleModuleKind::Gun).unwrap().hit_chance, 0.33);

        // Its rack in its hull's section, its engine in its nation's, both stopping the shells that don't damage them.
        let ammo_bay_def = health_def(&chieftain, VehicleModuleKind::AmmoBay).unwrap();
        assert_eq!((ammo_bay_def.max_health, ammo_bay_def.repaired_health), (260.0, 180.0));
        assert_eq!((ammo_bay_def.hit_chance, ammo_bay_def.stops_shell, optics_def.stops_shell), (0.27, true, false));
        assert_eq!(health_def(&chieftain, VehicleModuleKind::Engine).unwrap().hit_chance, 0.45);
        assert_eq!(chieftain.modules_def.damaged_gun_dispersion_factor, 2.0);

        // Its fuel tank and its radio in its nation's too, and how its engine catches fire.
        let fuel_tank_def = health_def(&chieftain, VehicleModuleKind::FuelTank).unwrap();
        assert_eq!((fuel_tank_def.max_health, fuel_tank_def.repaired_health), (200.0, 70.0));
        assert_eq!((fuel_tank_def.hit_chance, fuel_tank_def.stops_shell), (0.45, true));
        let radio_def = health_def(&chieftain, VehicleModuleKind::Radio).unwrap();
        assert_eq!((radio_def.max_health, radio_def.repaired_health, radio_def.hit_chance), (180.0, 108.0, 0.45));
        assert_eq!(chieftain.vision_def.radio_range, 750.0);
        let ring_def = health_def(&chieftain, VehicleModuleKind::TurretRotator).unwrap();
        assert_eq!((ring_def.max_health, ring_def.repaired_health), (170.0, 85.0));
        assert_eq!((ring_def.hit_chance, ring_def.stops_shell), (0.45, true));
        assert_eq!((chieftain.modules_def.engine_fire_chance, chieftain.modules_def.engine_fire_damage), (0.1, 21.0));

        // The ends of its tracks, 7.2 m long, around its wheels of 0.32 m and 0.34 m, and those of the Projet Louis,
        // its wheels' radii in their geometry.
        let zones = chieftain.collision.track_zones.as_ref().unwrap();
        assert_eq!(zones.bulk_health_factor, 3.0);
        assert!((zones.front_start - zones.rear_end - (7.21 - 0.70 - 0.75)).abs() < 0.02, "{zones:?}");

        // The Ares' outer tracks, all along it, over its inner ones, at its rear.
        let ares = VehicleDef::load(&fs, "usa", "A191_Ares_90_C").unwrap();
        let outer_health_def = health_def(&ares, VehicleModuleKind::OuterLeftTrack).unwrap();
        assert_eq!((health_def(&ares, VehicleModuleKind::LeftTrack).unwrap().max_health, outer_health_def.max_health), (130.0, 260.0));
        assert_eq!(outer_health_def.repair_limiter_def.as_ref().unwrap().speed_factor, 0.33);
        let inner_bounds = ares.collision.model(VehiclePart::Chassis).bounds;
        let outer_bounds = ares.collision.model(VehiclePart::OuterTracks).bounds;
        assert!(inner_bounds[1].z < 1.0 && outer_bounds[1].z > 3.0, "{inner_bounds:?} {outer_bounds:?}");
        assert!(ares.collision.outer_track_zones.as_ref().unwrap().front_start > 2.0);

        let projet_louis = VehicleDef::load(&fs, "france", "F120_Projet_Louis").unwrap();
        assert!(projet_louis.collision.track_zones.is_some());

        let ebr = VehicleDef::load(&fs, "france", "F100_Panhard_EBR_90").unwrap();
        assert_eq!(health_def(&ebr, VehicleModuleKind::LeftTrack), None);

    }

    /// That of this module of a vehicle, if it has one that shells damage.
    fn health_def(vehicle_def: &VehicleDef, kind: VehicleModuleKind) -> Option<&ModuleHealthDef> {
        vehicle_def.modules_def.health_defs.iter()
            .find(|(other, _)| *other == kind)
            .map(|(_, health_def)| health_def)
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the EBR's six wheels, by their
    /// index, the rear and front pairs steering, locked 15° and 4.6° driving, the rear
    /// against the front, not on the spot; the Concept No. 5's front pair alone, 6°
    /// either way, and it turns on the spot.
    #[test]
    fn real_general_wheels() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let mobility = VehicleDef::load(&fs, "france", "F107_Hotchkiss_EBR").unwrap().mobility_def;
        let wheels = mobility.general_wheels.unwrap();
        let steers: Vec<bool> = wheels.all().iter().map(|wheel| wheel.steers).collect();
        assert_eq!(steers, [true, true, false, false, true, true]);
        assert!(wheels.all().iter().all(|wheel| wheel.radius == 0.608 && wheel.center.y == 0.618));
        assert_eq!(wheels.all()[4].center, Vec3::new(-1.119, 0.618, 2.005));
        let locks: Vec<[f32; 2]> = wheels.all().iter().map(|wheel| [wheel.lock, wheel.on_move].map(|lock| lock.to_degrees().round())).collect();
        assert_eq!(locks, [[-15.0, -5.0], [-15.0, -5.0], [0.0, 0.0], [0.0, 0.0], [15.0, 5.0], [15.0, 5.0]]);
        assert!(!wheels.turns_on_spot);

        let mobility = VehicleDef::load(&fs, "uk", "GB120_Concept_No_5").unwrap().mobility_def;
        let wheels = mobility.general_wheels.unwrap();
        let locks: Vec<f32> = wheels.all().iter().filter(|wheel| wheel.steers).map(|wheel| wheel.lock.to_degrees().round()).collect();
        assert_eq!(locks, [6.0, 6.0]);
        assert!(wheels.turns_on_spot);
        assert!(VehicleDef::load(&fs, "france", "F107_Hotchkiss_EBR").unwrap().siege_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the EBR 105's siege mode, its
    /// fast one, at 91 and 65 km/h where it goes 70 and 50 out of it, its wheels locked
    /// 15° where they lock 33°, switched at once.
    #[test]
    fn real_siege_mode() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "france", "F108_Panhard_EBR_105").unwrap();
        let siege = def.siege_def.unwrap();
        assert_eq!(top_speeds_kmh(&def.mobility_def), [70.0, 50.0]);
        assert_eq!(top_speeds_kmh(&siege.mobility_def), [91.0, 65.0]);
        assert_eq!(front_lock_degrees(&def.mobility_def), 33.0);
        assert_eq!(front_lock_degrees(&siege.mobility_def), 15.0);
        assert_eq!([siege.switch_on, siege.switch_off], [0.0; 2]);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the STB-1's siege mode, which
    /// it switches on below 30 km/h and off above, at once, its hull tilting 6° either way
    /// to aim at 10°/s, never turning to.
    #[test]
    fn real_auto_siege_mode() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "japan", "J16_ST_B1").unwrap();
        let siege = def.siege_def.unwrap();
        let auto = siege.auto_siege_def.unwrap();
        assert_eq!([auto.on_below, auto.off_above].map(|speed| (speed * 3.6).round()), [30.0; 2]);
        assert!(!siege.stop_engine);
        assert_eq!([siege.switch_on, siege.switch_off], [0.0; 2]);
        let hull_aiming = siege.aiming_def.hull_aiming.unwrap();
        let pitch = hull_aiming.pitch.unwrap();
        assert!(!hull_aiming.yaw);
        assert_eq!([pitch.min, pitch.max].map(|angle| angle.to_degrees().round()), [-6.0, 6.0]);
        assert!(def.aiming_def.hull_aiming.unwrap().pitch.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Type 71's gun of two
    /// accuracies, its own dispersion 0.22 m at 100 m, 0.38 m after a shot, until it
    /// fired none for 12 s; none on a Chieftain.
    #[test]
    fn real_dual_accuracy() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "japan", "J40_Type_71").unwrap();
        let dual = def.magazine_def.dual_accuracy_def.unwrap();
        assert!((def.aiming_def.dispersion_angle - (0.22f32 / 100.0).atan()).abs() < 1e-6, "{}", def.aiming_def.dispersion_angle);
        assert!((dual.dispersion_angle - (0.38f32 / 100.0).atan()).abs() < 1e-6, "{}", dual.dispersion_angle);
        assert_eq!(dual.cooling_delay, 12.0);
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        assert!(chieftain.magazine_def.dual_accuracy_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Progetto 65's magazine of
    /// four, loading its first shell in 16 s, then 14 s, 12 s and its last in 10 s; none
    /// on a Chieftain.
    #[test]
    fn real_auto_reload() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "italy", "It08_Progetto_M40_mod_65").unwrap();
        let auto_reload = def.magazine_def.auto_reload_def.unwrap();
        assert_eq!(def.magazine_def.size, 4);
        assert_eq!(auto_reload.reload_times, [10.0, 12.0, 14.0, 16.0]);
        assert_eq!([0, 1, 2, 3].map(|held| auto_reload.reload_time(held)), [16.0, 14.0, 12.0, 10.0]);
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        assert!(chieftain.magazine_def.auto_reload_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the BZ-75's rocket boosters,
    /// deployed in 5 s, burning 10 s six times, 4 s apart, its engine 2.5 times as strong,
    /// 1.5 times as fast forward, a tenth backward, turning 0.15 times as fast, pushed
    /// 70 kN for 0.5 s as they light; none on an STB-1.
    #[test]
    fn real_rocket_acceleration() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "china", "Ch48_BZ_75").unwrap();
        let rockets = def.rocket_acceleration_def.unwrap();
        assert_eq!([rockets.deploy_time, rockets.reload_time, rockets.duration], [5.0, 4.0, 10.0]);
        assert_eq!(rockets.uses, Some(6));
        let boost_def = &rockets.boost_def;
        assert_eq!([boost_def.engine_power, boost_def.speed_forward, boost_def.speed_backward, boost_def.rotation_speed], [2.5, 1.5, 0.1, 0.15]);
        assert_eq!([rockets.push_def.force, rockets.push_def.duration], [70_000.0, 0.5]);
        assert_eq!(rockets.push_def.point, Vec3::new(-0.062, -1.743, -2.12));
        assert!(!rockets.staged && rockets.push_def.speed_limits.is_none());
        assert!(VehicleDef::load(&fs, "japan", "J16_ST_B1").unwrap().rocket_acceleration_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the PTZ-78's staged jet
    /// boosters, deployed in 5 s, burning 10 s eight times, 15 s apart, its engine 1.1
    /// times as strong, 1.125 times as fast forward, turning 1.3 times as fast, pushed
    /// 50 kN for 0.3 s as they light, within 20 km/h.
    #[test]
    fn real_staged_jet_boosters() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "china", "Ch70_PTZ_78").unwrap();
        let rockets = def.rocket_acceleration_def.unwrap();
        assert!(rockets.staged);
        assert_eq!([rockets.deploy_time, rockets.reload_time, rockets.duration], [5.0, 15.0, 10.0]);
        assert_eq!(rockets.uses, Some(8));
        let boost_def = &rockets.boost_def;
        assert_eq!([boost_def.engine_power, boost_def.speed_forward, boost_def.speed_backward, boost_def.rotation_speed], [1.1, 1.125, 1.0, 1.3]);
        assert_eq!([rockets.push_def.force, rockets.push_def.duration], [50_000.0, 0.3]);
        assert!(rockets.prefab.unwrap().ends_with("Ch70_PTZ_78_staged_boosters.prefab"));
        let [backward, forward] = rockets.push_def.speed_limits.unwrap();
        assert!((backward + 20.0 / 3.6).abs() < 1e-5 && (forward - 20.0 / 3.6).abs() < 1e-5);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the WZ-219's infrared scanner,
    /// deployed in 40 s, cooling down 40 s, scanning 5 stages of 1 s from 15° to 7.2°,
    /// its last seeing 1.26 times as far, enemies' foliage and moving camouflage 0.65 and
    /// 0.855 times, its turret half as fast, revealing it 6 s.
    #[test]
    fn real_sight_pointer() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "china", "Ch71_WZ_219").unwrap();
        let scanner = def.sight_pointer_def.unwrap();
        assert_eq!([scanner.deploy_time, scanner.reload_time, scanner.duration()], [40.0, 40.0, 5.0]);
        assert_eq!(scanner.self_reveal_time, Some(6.0));
        assert_eq!(scanner.stage_defs.len(), 5);
        let first = &scanner.stage_defs[0];
        let last = &scanner.stage_defs[4];
        assert!((first.angle.to_degrees() - 15.0).abs() < 1e-4 && (last.angle.to_degrees() - 7.2).abs() < 1e-4);
        assert_eq!([last.view_range_factor, last.foliage_factor, last.moving_factor], [1.26, 0.65, 0.855]);
        assert_eq!(last.turret_rotation_speed, 0.5);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Borkenkäfer's laser
    /// target designator, deployed in 60 s, cooling down 25 s, marking a spotted enemy
    /// 10 s, ×1.1 damage, a hidden one 7 s.
    #[test]
    fn real_target_designator() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "germany", "G188_LeKpz_Borkenkafer").unwrap();
        let designator = def.target_designator_def.unwrap();
        assert_eq!([designator.deploy_time, designator.cooldown_time], [60.0, 25.0]);
        assert_eq!([designator.spotted_mark_time, designator.unspotted_mark_time], [10.0, 7.0]);
        assert!((designator.damage_income_factor - 1.1).abs() < 1e-6);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the BZ-79's liquid fuel
    /// boosters, deployed at once, 10 s of fuel refilled in 45 s, lit again from 30 %
    /// after 5 s, its engine 2.5 times as strong, 1.4 times as fast forward, a tenth
    /// backward, turning 0.2 times as fast, pushed 50 kN for 0.5 s as they light.
    #[test]
    fn real_rechargeable_nitro() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "china", "Ch67_BZ_79").unwrap();
        assert!(def.rocket_acceleration_def.is_none());
        let nitro = def.rechargeable_nitro_def.unwrap();
        assert_eq!([nitro.deploy_time, nitro.reload_time, nitro.duration, nitro.threshold, nitro.cooldown], [0.0, 45.0, 10.0, 0.3, 5.0]);
        let boost_def = &nitro.boost_def;
        assert_eq!([boost_def.engine_power, boost_def.speed_backward], [2.5, 0.1]);
        assert!((boost_def.speed_forward - 1.4).abs() < 1e-6);
        assert!((boost_def.rotation_speed - 0.2).abs() < 1e-6);
        assert_eq!([nitro.push_def.force, nitro.push_def.duration], [50_000.0, 0.5]);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Strv 103B's siege mode,
    /// its hull tilting to aim, stopping it while it switches, its gun's pitch between -4° and 2° where it stays
    /// at -1° out of it, aiming in 1 s where it takes 3, more accurate, slower to 10 km/h.
    #[test]
    fn real_strv_siege_mode() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "sweden", "S11_Strv_103B").unwrap();
        let siege = def.siege_def.unwrap();
        assert!(siege.stop_engine && siege.auto_siege_def.is_none());
        assert_eq!([siege.switch_on, siege.switch_off, siege.damaged_engine_factor], [2.0, 1.3, 2.0]);
        assert_eq!(top_speeds_kmh(&siege.mobility_def), [10.0, 10.0]);
        assert_eq!(pitch_degrees(&def.aiming_def), [-1.0, -1.0]);
        assert_eq!(pitch_degrees(&siege.aiming_def), [-4.0, 2.0]);
        assert_eq!([def.aiming_def.aiming_time, siege.aiming_def.aiming_time], [3.0, 1.0]);
        assert!(siege.aiming_def.dispersion_angle < def.aiming_def.dispersion_angle);
        // Its hull turns to aim in both, and tilts in siege mode only, 11° either way.
        let travel = def.aiming_def.hull_aiming.unwrap();
        let siege_aiming = siege.aiming_def.hull_aiming.unwrap();
        assert!(travel.yaw && siege_aiming.yaw && travel.pitch.is_none());
        let pitch = siege_aiming.pitch.unwrap();
        assert_eq!([pitch.min, pitch.max].map(|angle| angle.to_degrees().round()), [-11.0, 11.0]);
        assert!((pitch.speed.to_degrees() - 7.5).abs() < 1e-4);
        assert!(siege.pillbox_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Strv 107-12's pillbox
    /// mode beside its siege mode, its switching times to and from it, stopping it,
    /// turning it slower, and reloading and aiming its gun better.
    #[test]
    fn real_pillbox_siege_mode() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "sweden", "S36_Strv_107_12").unwrap();
        let siege = def.siege_def.unwrap();
        assert_eq!([siege.switch_on, siege.switch_off], [2.0, 1.0]);
        let pillbox = siege.pillbox_def.unwrap();
        let times = [
            pillbox.drive_to_pillbox,
            pillbox.siege_to_pillbox,
            pillbox.pillbox_to_siege,
            pillbox.pillbox_to_drive,
        ];
        assert_eq!(times, [5.0, 3.0, 3.0, 4.0]);
        assert_eq!([pillbox.speed_forward, pillbox.speed_backward, pillbox.rotation_speed], [0.0, 0.0, 0.4]);
        assert_eq!([pillbox.hull_pitch_speed, pillbox.reload_time, pillbox.dispersion], [0.6, 0.925, 0.85]);
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Kampfpanzer 67's siege
    /// mode, its shell switcher, its APCR shell turning more and ricocheting later, its
    /// HEAT shell losing less behind a screen, both dealing less damage.
    #[test]
    fn real_shell_switcher() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "germany", "G198_Kampfpanzer_67").unwrap();
        let siege = def.siege_def.clone().unwrap();
        assert!(siege.shell_switcher && !siege.stop_engine);
        assert_eq!([siege.switch_on, siege.switch_off], [1.0, 1.0]);
        let [apcr, heat] = [570, 571].map(|id| shot_of(&def, id));
        let [siege_apcr, siege_heat] = [570, 571]
            .map(|id| siege.shot_defs.iter().find(|shot| shot.compact_descr.id == id).unwrap());
        assert_eq!([apcr.damage_near, siege_apcr.damage_near], [420.0, 380.0]);
        assert_eq!([heat.damage_near, siege_heat.damage_near], [420.0, 380.0]);
        assert!((siege_apcr.normalization_angle - 7.0f32.to_radians()).abs() < 1e-6);
        assert!((siege_apcr.ricochet_angle_cos.unwrap() - 75.0f32.to_radians().cos()).abs() < 1e-6);
        assert!((heat.jet_pen_loss - 0.5).abs() < 1e-6 && (siege_heat.jet_pen_loss - 0.2).abs() < 1e-6);
        assert_eq!(apcr.pen_near, siege_apcr.pen_near);
    }

    /// The Black Rock's real gun: bursts of 2, 1.5 s apart, fired once 2 enemies were
    /// pierced, aiming faster and not dispersed by moving while charged.
    #[test]
    fn real_chargeable_burst() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "usa", "A179_Black_Rock").unwrap();
        let magazine_def = &def.magazine_def;
        assert_eq!((magazine_def.size, magazine_def.burst_size), (1, 2));
        assert!((magazine_def.burst_interval - 1.5).abs() < 1e-6);
        let burst = magazine_def.chargeable_burst_def.clone().unwrap();
        assert_eq!(burst.penetration_count, 2);
        assert!((burst.aiming_time - 0.3).abs() < 1e-6);
        assert_eq!(
            [burst.dispersion_movement, burst.dispersion_rotation, burst.dispersion_turret_rotation],
            [0.0; 3],
        );
    }

    /// The Object 432U's real charge shot: 3 levels after 1, 2.5 and 3.5 s, the top one
    /// held 6 s, then its gun blocked 4 s.
    #[test]
    fn real_charge_shot() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "ussr", "R230_Object_432U").unwrap();
        let charge_shot = def.magazine_def.charge_shot_def.clone().unwrap();
        assert_eq!(charge_shot.level_times, [1.0, 2.5, 3.5, 6.0]);
        assert_eq!(charge_shot.damage_factors, [1.0, 1.045, 1.177, 1.244]);
        assert_eq!((charge_shot.max_level(), charge_shot.block_time), (3, 4.0));
    }

    /// The CAV mod. 71's real surge: 3 charges, 1 to start with, back in 50 s, 18 s with
    /// its magazine full, each loading a shell in 8.5 s.
    #[test]
    fn real_auto_reload_surge() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "italy", "It43_CAV_mod_71").unwrap();
        assert_eq!(def.magazine_def.size, 4);
        let surge = def.magazine_def.auto_reload_surge_def.clone().unwrap();
        assert_eq!((surge.max_charges, surge.start_charges), (3, 1));
        assert_eq!([surge.charge_time, surge.full_charge_time, surge.reload_time], [50.0, 18.0, 8.5]);
    }

    /// The Leopard 120 Verbessert's real accuracy stacks: 4 levels of 5 s each below
    /// 20 km/h, 4% less dispersed each, stabilized by 70% at the top.
    #[test]
    fn real_accuracy_stacks() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "germany", "G185_Leopard_120_Verbessert").unwrap();
        let stacks = def.magazine_def.accuracy_stacks_def.clone().unwrap();
        assert_eq!((stacks.max_level, stacks.initial_level, stacks.level_after_shot), (4, 0, 0));
        assert_eq!([stacks.max_gain_speed, stacks.gain_time], [20.0, 5.0]);
        assert!((stacks.dispersion_factor(4) - 0.84).abs() < 1e-6);
        assert!((stacks.stabilize_bonus - 0.7).abs() < 1e-6);
    }

    /// The Hirschkäfer's real heated shot: 2 s slow before 14 s of heating, 10 s of
    /// cooling, ×1.25 damage and 13.5% less dispersed at its top level.
    #[test]
    fn real_overheat_stacks() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "germany", "G189_Hirschkafer").unwrap();
        let stacks = def.magazine_def.overheat_stacks_def.clone().unwrap();
        assert_eq!([stacks.heating_time, stacks.cooling_time], [14.0, 10.0]);
        assert_eq!([stacks.max_gain_speed, stacks.delay_time], [10.0, 2.0]);
        assert!((stacks.level_gain() - 255.0 / 14.0).abs() < 1e-4);
        assert!((stacks.damage_factor(255) - 1.25).abs() < 1e-6);
        assert!((stacks.dispersion_factor(255) - 0.864815).abs() < 1e-5);
    }

    /// The AS XX 40 t's real stationary reload: its turret locked straight ahead, 4.5 s
    /// before it loads its 5 shells, 33 s in all, and 3 s after.
    #[test]
    fn real_stationary_reload() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "france", "F135_AS_XX_40_t").unwrap();
        assert_eq!((def.magazine_def.size, def.aiming_def.reload_time), (5, 33.0));
        let stationary = def.magazine_def.stationary_reload_def.clone().unwrap();
        assert_eq!([stationary.preparing_delay, stationary.finishing_delay], [4.5, 3.0]);
        assert_eq!([stationary.fix_yaw, stationary.fix_pitch], [0.0, 0.0]);
    }

    /// The AMX 67 Imbattable's real extra shot clip: 4 shells, reloaded in 31 s, 4.5 s
    /// longer once its last one is fired during it.
    #[test]
    fn real_extra_shot_clip() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "france", "F136_AMX_67_Imbattable").unwrap();
        assert_eq!((def.magazine_def.size, def.aiming_def.reload_time), (4, 31.0));
        assert_eq!(def.magazine_def.interval, 2.5);
        let extra_shot_clip = def.magazine_def.extra_shot_clip_def.clone().unwrap();
        assert_eq!(extra_shot_clip.extra_reload_time, 4.5);
    }

    /// The Fauteur's real propellant gun: charging 4 a second up to 70, 100 overcharged,
    /// its HE shell not boosted.
    #[test]
    fn real_propellant_gun() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "france", "F143_Fauteur").unwrap();
        let propellant = def.magazine_def.propellant_gun_def.clone().unwrap();
        assert_eq!([propellant.charge_rate, propellant.discharge_rate, propellant.shot_cost], [4.0, 10.0, 61.0]);
        assert_eq!([propellant.max_charge(), propellant.max_overcharge()], [70.0, 100.0]);
        assert_eq!(propellant.stage_defs[1].damage_factors, [1.45, 1.575]);
        assert_eq!([propellant.stage_defs[1].dispersion_factor, propellant.stage_defs[1].aiming_time_factor], [1.95, 2.0]);
        assert_eq!(propellant.forbidden_shells.len(), 1);
        assert!(def.shot_defs.iter().any(|shot_def| shot_def.compact_descr == propellant.forbidden_shells[0]));
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Ho-Ri Shugo's rocket
    /// launcher, its turret's reload over the shared one.
    #[test]
    fn real_rocket_launcher() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "japan", "J53_Ho_Ri_Shugo").unwrap();
        let rocket_launcher = def.secondary_gun_def.clone().unwrap();
        assert_eq!(rocket_launcher.kind, SecondaryGunKind::RocketLauncher);
        assert_eq!(rocket_launcher.reload_time, 60.0);
        assert_eq!([rocket_launcher.burst as usize, rocket_launcher.barrels.len()], [1, 1]);
        assert_eq!(rocket_launcher.shot_def.kind(), ShellKind::HighExplosive);
        assert_eq!(rocket_launcher.shot_def.caliber, 120.0);
        assert!(rocket_launcher.prefab.unwrap().ends_with("gun_12_cm_Shisei_Funshinhou.prefab"));
        assert!(VehicleDef::load(&fs, "france", "F143_Fauteur").unwrap().secondary_gun_def.is_none());
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Taschenratte's support
    /// weapon, two 81.4 mm HE shells from its two barrels, 0.5 s apart, reloading in
    /// its turret's 50 s over the shared 30 s.
    #[test]
    fn real_support_weapon() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "germany", "G187_Taschenratte").unwrap();
        let support_weapon = def.secondary_gun_def.unwrap();
        assert_eq!(support_weapon.kind, SecondaryGunKind::SupportWeapon);
        assert_eq!([support_weapon.reload_time, support_weapon.burst_interval], [50.0, 0.5]);
        assert_eq!([support_weapon.burst as usize, support_weapon.barrels.len()], [2, 2]);
        assert_eq!(support_weapon.shot_def.kind(), ShellKind::HighExplosive);
        assert!((support_weapon.shot_def.caliber - 81.4).abs() < 1e-4);
        assert!(support_weapon.barrels[0].x < 0.0 && support_weapon.barrels[1].x > 0.0);
        assert!(support_weapon.prefab.unwrap().ends_with("gun_8_cm_8H62_2.prefab"));
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Gorilla's low-charge shot,
    /// its siege mode's AP shell less damaging, with its own effects.
    #[test]
    fn real_low_charge_shot() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "usa", "A195_Gorilla").unwrap();

        let low_charge_shot = def.magazine_def.low_charge_shot_def.clone().unwrap();
        assert_eq!(low_charge_shot.reload_time_factor, 0.5);
        assert_eq!(low_charge_shot.almost_finished_time, 2.0);
        assert_eq!(low_charge_shot.dispersion_factor, 1.3);

        let siege_def = def.siege_def.unwrap();
        let [full, low] = [&def.shot_defs[0], &siege_def.shot_defs[0]];
        assert_eq!([full.damage_near, low.damage_near], [800.0, 390.0]);
        assert_eq!([full.pen_near, low.pen_near], [305.0, 255.0]);
        assert_ne!(full.effects_index, low.effects_index);

    }

    /// Its gun's pitch limits forward, `minPitch` then `maxPitch`, in degrees, rounded.
    fn pitch_degrees(aiming_def: &AimingDef) -> [f32; 2] {
        [aiming_def.min_pitch.at(0.0), aiming_def.max_pitch.at(0.0)].map(|pitch| pitch.to_degrees().round())
    }

    /// Its top speeds forward and backward, in km/h, rounded.
    fn top_speeds_kmh(mobility_def: &MobilityDef) -> [f32; 2] {
        [mobility_def.speed_forward, mobility_def.speed_backward].map(|speed| (speed * 3.6).round())
    }

    /// The most its general wheels steer at a standstill, to the right, in degrees,
    /// rounded.
    fn front_lock_degrees(mobility_def: &MobilityDef) -> f32 {
        let wheels = mobility_def.general_wheels.unwrap();
        wheels.all().iter().map(|wheel| wheel.lock).fold(0.0, f32::max).to_degrees().round()
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: story mode's Pershing, from the
    /// extension's own definitions, by name and by its descriptor's id, with its own
    /// chassis turning at 38°/s where the core Pershing's turn at 47 and 50.
    #[test]
    fn extension_vehicle() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "usa", "A1035_Pershing_SM_SCC").unwrap();
        assert_eq!(def.descr.type_id, 409);
        assert!((def.mobility_def.rotation_speed[0].to_degrees() - 38.0).abs() < 1e-3);
        assert_eq!(VehicleDef::load_by_id(&fs, def.descr.nation, 409).unwrap().name, "A1035_Pershing_SM_SCC");
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Conqueror Gun Carriage's
    /// 9.2 in shells: its HE Mk 18, id 99, exploding 11.6 m wide, its own and not
    /// `caliber² / 5555`, and stunning as far, 33 s at most, 40% guaranteed, the
    /// effect's shares from `stun.xml`; its HE Mk 19, id 103, 6 m wide, and its AP,
    /// none.
    #[test]
    fn real_stun() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let def = VehicleDef::load(&fs, "uk", "GB31_Conqueror_Gun").unwrap();

        let stunning = shot_of(&def, 99);
        assert_eq!(stunning.explosion_radius, 11.6);
        let stun = stunning.stun_def.clone().unwrap();
        assert_eq!(stun, StunDef {
            radius: 11.6,
            duration: 33.0,
            min_duration: 5.0,
            factor: 1.0,
            guaranteed_duration: 0.4,
            damage_duration_coeff: 0.6,
            guaranteed_effect: 0.75,
            damage_effect_coeff: 0.25,
            effects: StunEffects {
                engine_power: 0.7,
                max_speed: 0.75,
                rotation_speed: 0.8,
                turret_traverse: 0.6,
                view_distance: 0.75,
                reload_time: 1.5,
                aiming_time: 1.5,
                min_dispersion: 1.75,
                movement_dispersion: 1.5,
                rotation_dispersion: 1.5,
                turret_rotation_dispersion: 1.5,
            },
        });
        // Half as strong, each factor halfway from 1.
        let half = stun.effects.scaled(0.5);
        assert!((half.turret_traverse - 0.8).abs() < 1e-6 && (half.reload_time - 1.25).abs() < 1e-6, "{half:?}");
        let (least, effect) = stun.of_damage(0.0);
        assert!((least - 13.2).abs() < 1e-3 && effect == 0.75, "{least} {effect}");
        let (most, effect) = stun.of_damage(1.0);
        assert!((most - 33.0).abs() < 1e-3 && effect == 1.0, "{most} {effect}");

        assert_eq!(shot_of(&def, 103).explosion_radius, 6.0);
        assert!(shot_of(&def, 103).stun_def.is_none() && shot_of(&def, 9).stun_def.is_none());
    }

    /// A vehicle's shot of the shell of this id.
    fn shot_of(def: &VehicleDef, id: u16) -> &ShotDef {
        def.shot_defs.iter().find(|shot| shot.compact_descr.id == id).unwrap()
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: every vehicle's chassis and
    /// physics section have what its mobility needs. Slow, loading every vehicle: run with `--ignored`.
    #[test]
    #[ignore]
    fn every_vehicle_has_rolling_friction() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let mut loaded = 0;
        for nation in NATIONS {
            let list = read_xml(&fs, &format!("scripts/item_defs/vehicles/{nation}/list.xml")).unwrap();
            for (name, _) in list.iter_children_all().filter(|(name, _)| !name.starts_with("xmlns")) {
                // Some listed vehicles miss other parts, which this test isn't about.
                match VehicleDef::load(&fs, nation, name) {
                    Ok(def) => {
                        assert!(def.mobility_def.rolling_friction.iter().all(|&friction| friction > 0.0), "{nation}:{name}");
                        loaded += 1;
                    }
                    Err(e) => assert!(!["rolling friction", "terrainResistance", "topRightCarryingPoint"].iter().any(|part| e.to_string().contains(part)), "{nation}:{name}: {e}"),
                }
            }
        }
        assert!(loaded > 1000, "{loaded}");
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: AP and APCR shells ricochet
    /// past 70° from the armour's normal, HEAT past 85°, HE never.
    #[test]
    fn real_ricochet_angles() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let mut kinds = std::collections::HashSet::new();
        for (nation, name) in [("uk", "GB98_T95_FV4201_Chieftain"), ("uk", "GB83_FV4005"), ("germany", "G44_JagdTiger"), ("france", "F75_Char_de_25t")] {
            for shot in VehicleDef::load(&fs, nation, name).unwrap().shot_defs {
                let angle = shot.ricochet_angle_cos.map(|cos| cos.acos().to_degrees().round());
                let expected = match shot.kind() {
                    ShellKind::ArmorPiercing |
                    ShellKind::ArmorPiercingCr => Some(70.0),
                    ShellKind::HollowCharge => Some(85.0),
                    _ => None,
                };
                assert_eq!(angle, expected, "{name}: {:?}", shot.kind());
                kinds.insert(shot.kind());
            }
        }
        assert!(kinds.contains(&ShellKind::HollowCharge) && kinds.contains(&ShellKind::ArmorPiercingCr), "{kinds:?}");
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a turret turning all around,
    /// and a casemate's few degrees either way.
    #[test]
    fn real_turret_yaw_limits() {
        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        assert_eq!(chieftain.aiming_def.yaw_limits, None);
        let jagdtiger = VehicleDef::load(&fs, "germany", "G44_JagdTiger").unwrap();
        let (min, max) = jagdtiger.aiming_def.yaw_limits.unwrap();
        assert!(min < 0.0 && max > 0.0 && max - min < 30f32.to_radians(), "{:?}", (min.to_degrees(), max.to_degrees()));
        // A turret, but not all around.
        let fv4005 = VehicleDef::load(&fs, "uk", "GB83_FV4005").unwrap();
        let (min, max) = fv4005.aiming_def.yaw_limits.unwrap();
        assert!((min.to_degrees() + 90.0).abs() < 1e-3 && (max.to_degrees() - 90.0).abs() < 1e-3, "{:?}", (min, max));
    }

}
