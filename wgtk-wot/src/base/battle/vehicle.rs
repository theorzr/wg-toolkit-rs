//! A vehicle of a battle, see [`Vehicle`]: what its battle simulates of it, what its clients see of it and ask it, the
//! components it may have, and its dicts.

use std::sync::Arc;
use std::mem;

use tracing::{debug, info, warn};
use glam::{Vec3, Vec4};
use rand::Rng;

use wgtk::app::entity::{AnyEntity, Audience, CellMethod, ClientMethod, EntityId, EntityRef, Method, Property};
use wgtk::app::base::{Ctx, Entity, EntityInit, Registration, SpaceKey, Visibility};
use wgtk::script::{Bytes, Pickle, Value};
use wgtk::app::db::AccountId;
use wgtk::script_dict;

use crate::res::item_def::{
    AimingDef, BattleFuryDef, MagazineDef, MobilityDef, RechargeableNitroDef, RocketAccelerationDef, SecondaryGunDef,
    SecondaryGunKind, SiegeDef, SightPointerDef, StunEffects, TargetDesignatorDef, VehicleDef, VisionDef,
};
use crate::res::collision::{VehicleCollision, VehiclePart};
use crate::base::debug::{self, DebugChannel, DebugPlace};
use crate::res::module::VehicleModuleKind;
use crate::res::item_descr::IntCompactDescr;
use crate::res::consumable::ConsumableKind;
use crate::res::device::DeviceEffects;
use crate::base::garage::account::GarageVehicleId;
use crate::base::garage::player::Player;
use crate::base::BaseState;

use super::own_vehicle::{
    DrownLevel, DrownWarningLevel, GunMarkerComponent, GunReloadTime, OwnVehicle, TargetingInfo, VehicleAmmo,
    VehicleHealthInfo, VehicleSetting, VehicleSettingCode, VehicleSyncAttrs,
};
use super::firing::secondary_gun::{
    AuxiliaryRocketLauncherComponent, SecondaryGun, SecondaryGunComponent, SupportWeaponComponent,
};
use super::replication::{replicate_prefabs, NetworkReplicationPointComponent, NetworkVehicleHierarchy, ReplicatedRockets};
use super::mobility::rocket::{RocketAccelerationController, RocketBoosters, StagedJetBoostersController};
use super::mobility::siege::{PillboxSiegeComponent, ShellParamsSwitcherController, Siege, SiegeMode};
use super::reload::low_charge_shot::{GunLowChargeShot, LowChargeShotPublicController};
use super::arena::{Arena, AvatarVehiclesInfo, DeathInfo, NONE_POSITION, VehicleInfo};
use super::detection::designator::{DesignatedTarget, TargetDesignator};
use super::module::{ModuleHitDraw, ModuleState, VehicleModules};
use super::detection::scanner::{InfraredScanner, ScanSector};
use super::physics::{self, GunAim, Hull, VehicleId, World};
use super::reload::stationary_reload::GunStationaryReload;
use super::firing::heat::{GunHeat, OverheatGunComponent};
use super::reload::auto_reload_surge::GunAutoReloadSurge;
use super::efficiency::{AttackReason, VehicleEfficiency};
use super::firing::chargeable_burst::GunChargeableBurst;
use super::ballistics::impact::{ModuleHit, ShellImpact};
use super::accuracy::accuracy_stack::GunAccuracyStacks;
use super::damage::overheat_stack::GunOverheatStacks;
use super::reload::extra_shot_clip::GunExtraShotClip;
use super::accuracy::dual_accuracy::GunDualAccuracy;
use super::damage::propellant_gun::GunPropellant;
use super::ballistics::shot::{Shot, ShotTarget};
use super::damage::charge_shot::GunChargeShot;
use super::firing::dual::DualGunChargerStatus;
use super::hit::{HitPoint, VehicleHitFlags};
use super::firing::auto_shoot::AutoShootGun;
use super::mobility::nitro::LiquidBoosters;
use super::driver::{ClientDriver, Driver};
use super::modifier::VehicleModifiers;
use super::gun::{Gun, GunComponents};
use super::reload::fury::BattleFury;
use super::shell::NO_PREFAB_EFFECTS;
use super::loadout::VehicleLoadout;
use super::consumable::Consumables;
use super::result::BattleResult;
use super::{view_delay, Battle};
use super::wheel::wheels_motion;
use super::step::VehicleStep;
use super::fire::VehicleFire;
use super::spawn::TeamStart;
use super::avatar::Avatar;
use super::device::Devices;
use super::crew::VehicleCrew;
use super::team::Team;
use super::bot::Bot;


/// How long a vehicle's general wheels' `steeringAngles` and `wheelsScroll` go unsent
/// while unchanged, in seconds, before the clients are given them again. Our choice: a
/// client a vehicle is created on, spotted again say, starts its wheels still, and drops
/// both until its appearance is loaded, so a vehicle going at a steady speed would show
/// still wheels on it.
const WHEELS_REFRESH: f64 = 1.0;

/// How fast a vehicle slides across its heading, in m/s, before the clients are told it
/// is strafing: their filter, which models its tracks, otherwise holds it back from
/// sliding, and draws it metres behind where it is shoved. Fitted on the collisions
/// capture, where the real server sets `isStrafing` on the ticks the player's vehicle
/// moves sideways faster than 0.03 to 0.05 m/s, pushed, skidding or sliding down a slope.
const STRAFING_SLIDE: f32 = 0.04;

/// How fast a vehicle goes, in m/s, before it is seen as moving, with its moving
/// camouflage, and the general wheels of a chassis turning on the spot steer. Our
/// choice: a vehicle stopped still settles at none.
pub const MOVING_SPEED: f32 = 0.1;

/// How long a vehicle is easier to see after it fired, in seconds. Our choice, about
/// how long the game's shows a shooter.
const SHOT_REVEAL_TIME: f64 = 3.0;

/// How much a shell's damage varies, either way, as a share of it.
const DAMAGE_SPREAD: f32 = 0.25;

/// `SPECIAL_VEHICLE_HEALTH.AMMO_BAY_DESTROYED`: the health a vehicle destroyed by its
/// ammo bay is shown with, which its clients show it burnt out from.
const AMMO_BAY_DESTROYED_HEALTH: i16 = -5;

/// `AMMOBAY_DESTRUCTION_MODE.POWDER_EXPLOSION`: an ammo bay's powder exploding.
const AMMO_BAY_POWDER_EXPLOSION: u8 = 1;

/// The fireball of a vehicle's ammo bay exploding, its `showAmmoBayEffect` volume: under
/// the common `miscParams/explosionCandleVolumes`' first, the clients play its
/// `explosion` effect. Our choice.
const AMMO_BAY_FIREBALL_VOLUME: f32 = 0.0;

/// The most damage stickers a vehicle keeps, see [`Vehicle::add_sticker`]: past it, each
/// new one replaces its oldest. Our choice, for a vehicle hit all over to show it.
const MAX_DAMAGE_STICKERS: usize = 128;

/// How long a vehicle lasts under water, its turret's ring under the surface, before it
/// drowns, in seconds. Our choice, as the game is said to: no capture has one drowning.
const DROWN_TIME: f64 = 10.0;

/// The first shot id of the first bot, of the next one twice that, and so on, apart from
/// the player's.
const BOT_FIRST_SHOT_ID: i32 = 1_000_000;

/// The `quickShellChangerFactor` of a vehicle, as captured: how much faster it changes
/// shells, from its crew and equipment.
const QUICK_SHELL_CHANGER_FACTOR: f32 = 0.268;

/// The default dog tag's components, as captured: their ids and grades.
const DEFAULT_DOG_TAG: [(i32, i8); 2] = [(300, 9), (66, 0)];

/// The colour of an engine and a transmission in the debug drawing, of 255: orange. Our choice, as those
/// after it, see [`Vehicle::debug_draw_modules`].
const DEBUG_ENGINE: Vec4 = Vec4::new(255.0, 150.0, 40.0, 255.0);
/// The colour of an ammunition rack there, of 255: red.
const DEBUG_AMMO_BAY: Vec4 = Vec4::new(255.0, 64.0, 64.0, 255.0);
/// The colour of the fuel tanks there, of 255: yellow.
const DEBUG_FUEL_TANK: Vec4 = Vec4::new(255.0, 230.0, 64.0, 255.0);
/// The colour of a radio and a turret's ring there, of 255: blue.
const DEBUG_EQUIPMENT: Vec4 = Vec4::new(80.0, 150.0, 255.0, 255.0);
/// The colour of the modules outside of it there, of 255: white, see [`DEBUG_DESTROYED`].
const DEBUG_EXTERNAL: Vec4 = Vec4::new(235.0, 235.0, 235.0, 255.0);
/// The colour of a module there while it is destroyed, of 255: magenta.
const DEBUG_DESTROYED: Vec4 = Vec4::new(255.0, 60.0, 220.0, 255.0);
/// The colour of the crew there, of 255: green.
const DEBUG_CREW: Vec4 = Vec4::new(80.0, 230.0, 100.0, 255.0);

/// A vehicle of a battle, whoever drives it: what its battle simulates, what its clients see, and what the
/// client driving it asks. Its battle calls its functions, which are given the battle's context, but for
/// those that its client calls.
#[derive(Debug)]
pub struct Vehicle {
    /// Itself, for what it does with its battle's context.
    pub entity: EntityRef<Self>,
    /// Its battle.
    battle: EntityRef<Battle>,
    /// Its team, one of the battle's `TEAMS`.
    pub team: Team,
    /// Its `vehiclesInfo` entry.
    pub info: VehicleInfo,
    /// Its entry's index in `vehiclesInfo`, which a kill updates.
    pub info_index: u32,
    /// Who drives it.
    pub driver: Driver,
    /// The one that the server simulates, in the battle's world.
    pub physics_id: VehicleId,
    /// Its gun: its shells, its magazine and its reload.
    pub gun: Gun,
    /// Its parts' collision models and armour, which shells hit.
    pub collision: Arc<VehicleCollision>,
    /// How far it sees and how hard it is to see, unstunned, see [`Self::view_range`].
    pub vision_def: VisionDef,
    /// How it moves, unstunned, in its siege mode or out of it: what its vehicle in the
    /// world moves as, stunned or not, see [`Self::apply_modifiers`].
    mobility_def: MobilityDef,
    /// How its turret and gun turn, aim and disperse, unstunned: what its vehicle in the
    /// world aims as, stunned or not, see [`Self::apply_modifiers`].
    aiming_def: AimingDef,
    /// The game time it last fired at, which makes it easier to see for a while, see
    /// [`Self::camouflage`].
    last_shot: Option<f64>,
    /// Its health left, none once destroyed.
    pub health: i64,
    /// Its health in full, which it starts with.
    pub max_health: i64,
    /// The `engineMode` last sent, sent again only once it changes.
    engine_mode: Option<[u8; 2]>,
    /// The `isStrafing` last sent, see [`STRAFING_SLIDE`].
    strafing: bool,
    /// The `steeringAngles` last sent, how its general wheels steer, see
    /// [`wheels_motion`].
    steering: Vec<u8>,
    /// The `wheelsScroll` last sent, how fast its general wheels roll, see
    /// [`wheels_motion`].
    scroll: Vec<u8>,
    /// The game time its wheels' `steering` and `scroll` were last sent at, sent again
    /// unchanged after [`WHEELS_REFRESH`].
    wheels_shown: f64,
    /// How many `damageStickers` it has, the marks shells left on it, where they pierced
    /// it and where they didn't, [`MAX_DAMAGE_STICKERS`] at most, see [`Self::add_sticker`].
    stickers: usize,
    /// The index of its oldest damage sticker, which its next one replaces once it has
    /// [`MAX_DAMAGE_STICKERS`].
    oldest_sticker: usize,
    /// The damage each hit deals it instead of its shell's, if it is invincible: then
    /// it never loses its last health point, nor drowns, see [`Self::take_damage`] and
    /// [`Self::drowns`]. A dev's `/invincible`.
    pub invincible: Option<i64>,
    /// What its engine's power, its top speeds and its traverse are multiplied by, 1 as
    /// they come. A dev's `/boost`, see [`Self::set_mobility_factors`].
    mobility_factors: MobilityFactors,
    /// Its crew's stun, see [`Self::stun`].
    stun: Option<CrewStun>,
    /// Its siege mode, if it has one, and where it is in switching it.
    siege: Option<Siege>,
    /// Its modules that shells damage: its tracks, its gun, its optics, its engine, its ammunition racks, its fuel tanks,
    /// its radio and its turret's ring.
    modules: VehicleModules,
    /// Its crew, which shells injure.
    crew: VehicleCrew,
    /// Its consumables, which its client uses, none for a bot.
    consumables: Consumables,
    /// Its optional devices, none for a bot.
    devices: Devices,
    /// Which one it is of the garage of its player, none for a bot.
    garage_vehicle_id: Option<GarageVehicleId>,
    /// Whether one of its components, asked something by its client, changed how it moves,
    /// aims or reloads: it does so from its next step on, see [`Self::command_component`].
    modifiers_due: bool,
    /// The game time it went under water at, its turret's ring under the surface, see
    /// [`Self::drowns`]: it drowns [`DROWN_TIME`] later.
    under_water: Option<f64>,
    /// Whether its turret was locked as last told to its client, see
    /// [`Self::show_gun_lock`].
    gun_locked: bool,
    /// What it did and took, which its client's counters show, see
    /// [`Self::show_efficiency`].
    pub efficiency: VehicleEfficiency,
}

/// What a vehicle's engine power, top speeds and traverse are multiplied by, a dev's
/// `/boost`, see [`Vehicle::set_mobility_factors`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MobilityFactors {
    /// Its engine power's.
    pub engine_power: f32,
    /// Its top speeds', forward and backward.
    pub top_speed: f32,
    /// How fast its hull turns', on every ground.
    pub traverse: f32,
}

impl Default for MobilityFactors {
    fn default() -> Self {
        Self { engine_power: 1.0, top_speed: 1.0, traverse: 1.0 }
    }
}

impl MobilityFactors {

    /// Its vehicle moves as they have it.
    pub fn modify(&self, modifiers: &mut VehicleModifiers) {

        let mobility_def = &mut modifiers.mobility_def;
        mobility_def.engine_power *= self.engine_power;
        mobility_def.speed_forward *= self.top_speed;
        mobility_def.speed_backward *= self.top_speed;
        for speed in &mut mobility_def.rotation_speed {
            *speed *= self.traverse;
        }

    }

}

/// A vehicle's crew's stun, see [`Vehicle::stun`].
#[derive(Debug, Clone)]
struct CrewStun {
    /// The game time it ends at.
    until: f64,
    /// Its share of the full stun's effect.
    effect: f32,
    /// What the full stun does.
    effects: StunEffects,
}

impl CrewStun {

    /// Its vehicle moves, aims and reloads as it has it, its client told how its gun disperses.
    fn modify(&self, modifiers: &mut VehicleModifiers) {
        let effects = self.effects.scaled(self.effect);
        modifiers.mobility_def = effects.mobility(&modifiers.mobility_def);
        modifiers.aiming_def = effects.aiming(&modifiers.aiming_def);
        modifiers.client_dispersion_factor *= effects.min_dispersion;
        modifiers.reload_factor *= effects.reload_time;
    }

}

impl Entity for Vehicle {

    type State = BaseState;

    const NAME: &'static str = "Vehicle";

    fn register(entity: &mut Registration<Self>) {

        entity
            .method(Self::SHOW_SHOOTING)
            .method(Self::SHOW_DAMAGE_FROM_SHOT)
            .method(Self::SHOW_DAMAGE_FROM_EXPLOSION)
            .method(Self::ON_HEALTH_CHANGED)
            .method(Self::SHOW_AMMO_BAY_EFFECT)
            .method(Self::ON_EXTRA_HITTED)
            .on(Self::TRACK_RELATIVE_POINT_WITH_GUN, Self::track_point)
            .on(Self::STOP_TRACKING_WITH_GUN, Self::hold_gun)
            .property(Self::HEALTH)
            .property(Self::DAMAGE_STICKERS)
            .property(Self::GUN_ANGLES_PACKED)
            .property(Self::ENGINE_MODE)
            .property(Self::AVATAR_ID)
            .property(Self::VEH_POST_PROGRESSION)
            .property(Self::CUSTOM_ROLE_SLOT_TYPE_ID)
            .property(Self::PUBLIC_INFO)
            .property(Self::IS_STRAFING)
            .property(Self::IS_CREW_ACTIVE)
            .property(Self::STEERING_ANGLES)
            .property(Self::WHEELS_SCROLL)
            .property(Self::SIEGE_STATE)
            .property(Self::STUN_INFO)
            .property(Self::PUBLIC_STATE_MODIFIERS)
            .property(Self::DOG_TAG)
            .property(Self::IS_MY_VEHICLE)
            .property(Self::QUICK_SHELL_CHANGER_FACTOR)
            .property(Self::ON_RESPAWN_RELOAD_TIME_FACTOR)
            .property(Self::PERK_EFFECTS)
            .property(Self::PERKS)
            .property(Self::PERKS_RIBBON_NOTIFY)
            .property(Self::CREW_COMPACT_DESCRS)
            .property(Self::ENHANCEMENTS)
            .property(Self::SETUPS)
            .property(Self::SETUPS_INDEXES)
            .property(Self::VEH_PERKS)
            .property(Self::DISABLED_SWITCHES)
            .property(Self::OWN_VEHICLE_POSITION);

        entity
            .component::<OwnVehicle>()
            .component::<GunMarkerComponent>()
            .component::<AutoShootGun>()
            .component::<GunHeat>()
            .component::<OverheatGunComponent>()
            .component::<GunDualAccuracy>()
            .component::<GunChargeableBurst>()
            .component::<GunChargeShot>()
            .component::<GunAutoReloadSurge>()
            .component::<GunAccuracyStacks>()
            .component::<GunOverheatStacks>()
            .component::<GunStationaryReload>()
            .component::<GunExtraShotClip>()
            .component::<GunPropellant>()
            .component::<SecondaryGunComponent>()
            .component::<AuxiliaryRocketLauncherComponent>()
            .component::<SupportWeaponComponent>()
            .component::<GunLowChargeShot>()
            .component::<LowChargeShotPublicController>()
            .component::<ShellParamsSwitcherController>()
            .component::<PillboxSiegeComponent>()
            .component::<RocketAccelerationController>()
            .component::<StagedJetBoostersController>()
            .component::<LiquidBoosters>()
            .component::<InfraredScanner>()
            .component::<TargetDesignator>()
            .component::<DesignatedTarget>()
            .component::<BattleFury>()
            .component::<VehicleFire>()
            .component::<NetworkReplicationPointComponent>()
            .component::<NetworkVehicleHierarchy>();

    }

}

impl Vehicle {

    /// It fires a burst of this many shells, by this barrel.
    /// Its arguments: `burst_count`, `gun_index`, `shell_kind`.
    pub const SHOW_SHOOTING: ClientMethod<Self, (u8, i8, u8)> = Method::client("showShooting");
    /// A shell hit it. The damage's factor is the damage as a fraction of its maximum health, out of
    /// 255.
    /// Its arguments: `attacker`, `points`, `effects_index`, `prefab_effects_index`, `damage`,
    /// `damage_factor`, `last_material_is_shield`, `speed`, `gun_installation_index`.
    pub const SHOW_DAMAGE_FROM_SHOT: ClientMethod<Self, (EntityId, Vec<HitPoint>, u8, u8, i32, u8, u8, f32, u8)> = Method::client("showDamageFromShot");
    /// An explosion beside the vehicle, its damage as `showDamageFromShot`'s.
    /// Its arguments: `attacker`, `center`, `effects_index`, `damage`, `damage_factor`,
    /// `gun_installation_index`.
    pub const SHOW_DAMAGE_FROM_EXPLOSION: ClientMethod<Self, (EntityId, Vec3, u8, i32, u8, u8)> = Method::client("showDamageFromExplosion");
    /// Its health changed, by whom and why, an `ATTACK_REASONS` index.
    /// Its arguments: `new_health`, `old_health`, `attacker`, `attack_reason`, `extended_reason`.
    pub const ON_HEALTH_CHANGED: ClientMethod<Self, (i16, i16, EntityId, u8, i8)> = Method::client("onHealthChanged");
    /// Its ammo bay burning off or exploding, an `AMMOBAY_DESTRUCTION_MODE`, its
    /// fireball's volume choosing the explosion's effect.
    /// Its arguments: `mode`, `fireball_volume`, `projected_turret_speed`.
    pub const SHOW_AMMO_BAY_EFFECT: ClientMethod<Self, (u8, f32, f32)> = Method::client("showAmmoBayEffect");
    /// One of its modules is destroyed, by its index among its extras, the shell having met it there, in its
    /// frame: a track comes off from there.
    pub const ON_EXTRA_HITTED: ClientMethod<Self, (i16, Vec3)> = Method::client("onExtraHitted");
    /// Aim its gun at a point, given from where its client shows it.
    pub const TRACK_RELATIVE_POINT_WITH_GUN: CellMethod<Self, (Vec3,)> = Method::cell("trackRelativePointWithGun");
    /// Stop its gun at this yaw and pitch.
    pub const STOP_TRACKING_WITH_GUN: CellMethod<Self, (f32, f32)> = Method::cell("stopTrackingWithGun");
    /// Its health left.
    pub const HEALTH: Property<Self, i16> = Property::new("health");
    /// The marks shells left on it.
    pub const DAMAGE_STICKERS: Property<Self, Vec<HitPoint>> = Property::new("damageStickers");
    /// Its turret's yaw and its gun's pitch, packed.
    pub const GUN_ANGLES_PACKED: Property<Self, u16> = Property::new("gunAnglesPacked");
    /// Its engine's mode, then its movement flags.
    pub const ENGINE_MODE: Property<Self, [u8; 2]> = Property::new("engineMode");
    /// The avatar driving it, 0 for none.
    pub const AVATAR_ID: Property<Self, EntityId> = Property::new("avatarID");
    /// Its field modifications.
    pub const VEH_POST_PROGRESSION: Property<Self, Vec<i32>> = Property::new("vehPostProgression");
    /// The slot for optional devices that its player chose for it, 0 for none.
    pub const CUSTOM_ROLE_SLOT_TYPE_ID: Property<Self, u8> = Property::new("customRoleSlotTypeId");
    /// What every client knows of it.
    pub const PUBLIC_INFO: Property<Self, PublicVehicleInfo> = Property::new("publicInfo");
    /// Whether it slides across its heading.
    pub const IS_STRAFING: Property<Self, bool> = Property::new("isStrafing");
    /// Whether its crew is alive.
    pub const IS_CREW_ACTIVE: Property<Self, bool> = Property::new("isCrewActive");
    /// Its general wheels' steering and speeds, see `GeneralWheels`.
    pub const STEERING_ANGLES: Property<Self, Vec<u8>> = Property::new("steeringAngles");
    /// How fast its general wheels roll, see `GeneralWheels`.
    pub const WHEELS_SCROLL: Property<Self, Vec<u8>> = Property::new("wheelsScroll");
    /// `VEHICLE_SIEGE_STATE`: where it is in switching its siege mode.
    pub const SIEGE_STATE: Property<Self, u8> = Property::new("siegeState");
    /// `STUN_INFO`: the game time its crew's stun ends at, 0 when not stunned.
    pub const STUN_INFO: Property<Self, f64> = Property::new("stunInfo");
    /// The effects on it that every client shows, by their index among its extras: its destroyed tracks.
    pub const PUBLIC_STATE_MODIFIERS: Property<Self, Vec<u8>> = Property::new("publicStateModifiers");
    /// The dog tag of its player.
    pub const DOG_TAG: Property<Self, BattleDogTag> = Property::new("dogTag");
    /// Its `MY_VEHICLE` level of detail, which only its own client gets.
    pub const IS_MY_VEHICLE: Property<Self, bool> = Property::new("isMyVehicle");
    /// How much of a reload changing its shell takes.
    pub const QUICK_SHELL_CHANGER_FACTOR: Property<Self, f32> = Property::new("quickShellChangerFactor");
    /// How much of a reload its first one takes after a respawn.
    pub const ON_RESPAWN_RELOAD_TIME_FACTOR: Property<Self, f32> = Property::new("onRespawnReloadTimeFactor");
    /// What its crew's perks affect.
    pub const PERK_EFFECTS: Property<Self, PerkEffects> = Property::new("perkEffects");
    /// Its crew's perks.
    pub const PERKS: Property<Self, Vec<Value>> = Property::new("perks");
    /// Its crew's perks its client shows a ribbon for.
    pub const PERKS_RIBBON_NOTIFY: Property<Self, Vec<Value>> = Property::new("perksRibbonNotify");
    /// Its crew's descriptors.
    pub const CREW_COMPACT_DESCRS: Property<Self, Vec<Bytes>> = Property::new("crewCompactDescrs");
    /// Its enhancements.
    pub const ENHANCEMENTS: Property<Self, Pickle> = Property::new("enhancements");
    /// Its setups of shells and equipment.
    pub const SETUPS: Property<Self, Pickle> = Property::new("setups");
    /// Which of its setups it uses.
    pub const SETUPS_INDEXES: Property<Self, Pickle> = Property::new("setupsIndexes");
    /// Its own perks.
    pub const VEH_PERKS: Property<Self, Pickle> = Property::new("vehPerks");
    /// Its setups it can't switch.
    pub const DISABLED_SWITCHES: Property<Self, Vec<i32>> = Property::new("disabledSwitches");
    /// Where the server last placed it, if its client is to know.
    pub const OWN_VEHICLE_POSITION: Property<Self, Option<OwnVehiclePosition>> = Property::new("ownVehiclePosition");

    // -- Made --

    /// The vehicle of a player of this battle, in its space at `start`, of the given
    /// configuration: it belongs to the player's avatar, and its client drives it once
    /// it has it, see [`Self::client_entered`].
    #[allow(clippy::too_many_arguments)]
    pub fn player(
        ctx: &mut Ctx<Self>,
        battle: EntityRef<Battle>,
        world: &mut World,
        avatar: EntityRef<Avatar>,
        space: SpaceKey,
        loadout: &VehicleLoadout,
        player: Player,
        team: Team,
        start: TeamStart,
        info_index: u32,
    ) -> Self {

        let public = PublicVehicleInfo::new(player.name, &loadout.descr, team, loadout.max_health as u16, loadout.crew.len());
        let vehicle = ctx.me();
        info!(%avatar, entity_id = %vehicle.entity_id(), "Created the vehicle, at {:?}", start.position);

        let driven = physics::Vehicle::new(
            start.position,
            start.direction,
            loadout.mobility_def.clone(),
            loadout.aiming_def.clone(),
        );
        let chosen_slot_id = loadout.chosen_slot_id.unwrap_or(0);
        let info = VehicleInfo {
            customRoleSlotTypeId: chosen_slot_id as i8,
            ..VehicleInfo::new(vehicle.entity_id(), &public, player.id)
        };
        Self::init(ctx, avatar.entity_id(), public, driven.turret.gun_angles_packed());
        ctx.set(vehicle, Self::CUSTOM_ROLE_SLOT_TYPE_ID, chosen_slot_id);

        let gun_prefabs = [
            loadout.gun_prefab.as_deref(),
            loadout.secondary_gun_def.as_ref().and_then(|def| def.prefab.as_deref()),
        ];
        let rockets_prefab = loadout.rocket_acceleration_def.as_ref().and_then(|def| def.prefab.as_deref());
        let replicated_rockets = replicate_prefabs(ctx, info_index, loadout.type_descr, gun_prefabs, rockets_prefab);

        if let Some(boosters_def) = loadout.rocket_acceleration_def.clone() {
            Self::add_boosters(ctx, boosters_def, loadout.type_descr, info_index, replicated_rockets);
        }
        Self::add_mechanics(
            ctx,
            loadout.rechargeable_nitro_def.clone(),
            loadout.sight_pointer_def.clone(),
            loadout.target_designator_def.clone(),
            loadout.battle_fury_def.clone(),
            loadout.siege_def.as_ref(),
        );
        Self::add_gun_mechanics(
            ctx,
            &loadout.magazine_def,
            loadout.secondary_gun_def.clone(),
            loadout.aiming_def.dispersion_angle,
        );

        ctx.set(vehicle, Self::IS_MY_VEHICLE, true);
        ctx.set(vehicle, Self::QUICK_SHELL_CHANGER_FACTOR, QUICK_SHELL_CHANGER_FACTOR);
        ctx.set(vehicle, Self::ON_RESPAWN_RELOAD_TIME_FACTOR, 1.0);
        ctx.set(vehicle, Self::PERK_EFFECTS, PerkEffects::default());
        ctx.set(vehicle, Self::PERKS, Vec::new());
        ctx.set(vehicle, Self::PERKS_RIBBON_NOTIFY, Vec::new());
        ctx.set(vehicle, Self::CREW_COMPACT_DESCRS, loadout.crew.iter().cloned().map(Bytes).collect());
        ctx.set(vehicle, Self::ENHANCEMENTS, Pickle(wgtk::pickle!({})));
        ctx.set(vehicle, Self::SETUPS, Pickle(loadout.setups.clone()));
        ctx.set(vehicle, Self::SETUPS_INDEXES, Pickle(loadout.setup_indexes.clone()));
        ctx.set(vehicle, Self::VEH_PERKS, Pickle(wgtk::pickle!({})));
        ctx.set(vehicle, Self::DISABLED_SWITCHES, Vec::new());
        ctx.set(vehicle, Self::OWN_VEHICLE_POSITION, None);
        ctx.enter_space(vehicle, space, vehicle_init(start, Some(avatar.any())));

        let ammo = loadout.shot_defs.iter().cloned().zip(loadout.ammo.iter().map(|&(_, count)| count)).collect();
        let gun = Gun::new(ammo, loadout.aiming_def.reload_time)
            .with_magazine(loadout.magazine_def.clone())
            .with_quick_change_factor(QUICK_SHELL_CHANGER_FACTOR);

        let devices = Devices::new(loadout.device_effects.clone());
        let device_effects = devices.effects();
        let consumables = Consumables::new(loadout.consumable_defs.clone());
        let crew = VehicleCrew::new(&loadout.crew_defs)
            .with_hit_chance(consumables.crew_hit_chance_factor() * device_effects.crew_hit_chance_factor)
            .with_level_increase(consumables.crew_level_increase() + device_effects.crew_level_increase);
        let modules = VehicleModules::new(&loadout.modules_def)
            .with_repair_speed(consumables.repair_speed_factor())
            .with_fire_chance(consumables.fire_chance_factor())
            .with_devices(device_effects);

        let garage_vehicle_id = GarageVehicleId { account_id: player.id, vehicle_id: loadout.vehicle_id };
        let siege = loadout.siege_def.clone().map(|siege_def| Siege::new(siege_def, loadout.shot_defs.clone()));

        Self {
            entity: vehicle,
            battle,
            team,
            info,
            info_index,
            driver: Driver::Client(ClientDriver::new(avatar)),
            physics_id: world.add(driven),
            gun,
            collision: loadout.collision.clone(),
            vision_def: loadout.vision_def.clone(),
            mobility_def: loadout.mobility_def.clone(),
            aiming_def: loadout.aiming_def.clone(),
            last_shot: None,
            health: loadout.max_health.into(),
            max_health: loadout.max_health.into(),
            engine_mode: None,
            strafing: false,
            steering: Vec::new(),
            scroll: Vec::new(),
            wheels_shown: 0.0,
            stickers: 0,
            oldest_sticker: 0,
            invincible: None,
            mobility_factors: MobilityFactors::default(),
            stun: None,
            modules,
            crew,
            consumables,
            devices,
            garage_vehicle_id: Some(garage_vehicle_id),
            siege,
            modifiers_due: false,
            under_water: None,
            gun_locked: false,
            efficiency: VehicleEfficiency::default(),
        }

    }

    /// A bot of this battle, in its space at `start`, of this definition and descriptor,
    /// in this team, no avatar, with its `vehiclesInfo` entry at the given index: the
    /// `bot_index`th bot, its shots numbered apart from the others'.
    #[allow(clippy::too_many_arguments)]
    pub fn bot(
        ctx: &mut Ctx<Self>,
        battle: EntityRef<Battle>,
        world: &mut World,
        space: SpaceKey,
        def: &VehicleDef,
        compact_descr: &[u8],
        team: Team,
        name: String,
        start: TeamStart,
        info_index: u32,
        bot_index: i32,
    ) -> Self {

        let ammo = def.shot_defs.iter().cloned().zip(def.default_ammo().into_iter().map(|(_, count)| count)).collect();
        let gun = Gun::new(ammo, def.aiming_def.reload_time)
            .with_magazine(def.magazine_def.clone())
            .with_shot_ids_from(BOT_FIRST_SHOT_ID * (bot_index + 1));

        let driven = physics::Vehicle::new(start.position, start.direction, def.mobility_def.clone(), def.aiming_def.clone());
        let gun_angles = driven.turret.gun_angles_packed();

        let public = PublicVehicleInfo::new(name, compact_descr, team, def.max_health as u16, def.crew_defs.len());

        let vehicle = ctx.me();
        info!(entity_id = %vehicle.entity_id(), ?team, "Created a bot: {}, at {:?}", def.name, start.position);
        let info = VehicleInfo::new(vehicle.entity_id(), &public, AccountId(0));
        Self::init(ctx, EntityId(0), public, gun_angles);

        let gun_prefabs = [
            def.gun_prefab.as_deref(),
            def.secondary_gun_def.as_ref().and_then(|def| def.prefab.as_deref()),
        ];
        let rockets_prefab = def.rocket_acceleration_def.as_ref().and_then(|def| def.prefab.as_deref());
        let replicated_rockets = replicate_prefabs(ctx, info_index, def.descr.int_descr(), gun_prefabs, rockets_prefab);

        if let Some(boosters_def) = def.rocket_acceleration_def.clone() {
            Self::add_boosters(ctx, boosters_def, def.descr.int_descr(), info_index, replicated_rockets);
        }
        Self::add_mechanics(
            ctx,
            def.rechargeable_nitro_def.clone(),
            def.sight_pointer_def.clone(),
            def.target_designator_def.clone(),
            def.battle_fury_def.clone(),
            def.siege_def.as_ref(),
        );
        Self::add_gun_mechanics(
            ctx,
            &def.magazine_def,
            def.secondary_gun_def.clone(),
            def.aiming_def.dispersion_angle,
        );

        ctx.enter_space(vehicle, space, vehicle_init(start, None));

        Self {
            entity: vehicle,
            battle,
            team,
            info,
            info_index,
            driver: Driver::Bot(Bot::default()),
            physics_id: world.add(driven),
            gun,
            collision: def.collision.clone(),
            vision_def: def.vision_def.clone(),
            mobility_def: def.mobility_def.clone(),
            aiming_def: def.aiming_def.clone(),
            last_shot: None,
            health: def.max_health.into(),
            max_health: def.max_health.into(),
            engine_mode: None,
            strafing: false,
            steering: Vec::new(),
            scroll: Vec::new(),
            wheels_shown: 0.0,
            stickers: 0,
            oldest_sticker: 0,
            invincible: None,
            mobility_factors: MobilityFactors::default(),
            stun: None,
            modules: VehicleModules::new(&def.modules_def),
            crew: VehicleCrew::new(&def.crew_defs),
            consumables: Consumables::default(),
            devices: Devices::new(DeviceEffects::NONE),
            garage_vehicle_id: None,
            siege: def.siege_def.clone().map(|siege_def| Siege::new(siege_def, def.shot_defs.clone())),
            modifiers_due: false,
            under_water: None,
            gun_locked: false,
            efficiency: VehicleEfficiency::default(),
        }

    }

    /// Set what every client gets of a fresh vehicle, before its creation on any: its
    /// public info, its full health, its gun's angles, and its avatar if driven by a
    /// client's. Its dog tag is the default one.
    fn init(ctx: &mut Ctx<Self>, avatar: EntityId, public: PublicVehicleInfo, gun_angles: u16) {

        let vehicle = ctx.me();
        ctx.set(vehicle, Self::AVATAR_ID, avatar);
        ctx.set(vehicle, Self::GUN_ANGLES_PACKED, gun_angles);
        ctx.set(vehicle, Self::DOG_TAG, BattleDogTag {
            dogTag: DogTag::default_one(),
            defaultDogTag: DogTag::default_one(),
            showDogTagToKiller: false,
        });
        ctx.set(vehicle, Self::HEALTH, public.maxHealth as i16);
        ctx.set(vehicle, Self::PUBLIC_INFO, public);
        ctx.set(vehicle, Self::IS_STRAFING, false);
        ctx.set(vehicle, Self::IS_CREW_ACTIVE, true);
        ctx.set(vehicle, Self::DAMAGE_STICKERS, Vec::new());
        ctx.set(vehicle, Self::PUBLIC_STATE_MODIFIERS, Vec::new());
        ctx.set(vehicle, Self::VEH_POST_PROGRESSION, Vec::new());
        ctx.set(vehicle, Self::CUSTOM_ROLE_SLOT_TYPE_ID, 0);

    }

    /// Give it its rocket boosters, of this definition, it being of this type and at this index in
    /// `vehiclesInfo`: staged ones with their replicated rockets.
    fn add_boosters(
        ctx: &mut Ctx<Self>,
        boosters_def: RocketAccelerationDef,
        type_descr: IntCompactDescr,
        info_index: u32,
        replicated_rockets: Option<ReplicatedRockets>,
    ) {

        let vehicle = ctx.me();
        let staged = boosters_def.staged;
        let boosters = RocketBoosters::new(boosters_def);

        if staged {
            ctx.add_component(vehicle, StagedJetBoostersController::new(boosters, info_index, replicated_rockets));
        } else {
            ctx.add_component(vehicle, RocketAccelerationController::new(boosters, type_descr));
        }

    }

    /// Give it the mechanics that are components of it and not of its gun, but its boosters, those
    /// it has a definition of.
    fn add_mechanics(
        ctx: &mut Ctx<Self>,
        nitro_def: Option<RechargeableNitroDef>,
        scanner_def: Option<SightPointerDef>,
        designator_def: Option<TargetDesignatorDef>,
        fury_def: Option<BattleFuryDef>,
        siege_def: Option<&SiegeDef>,
    ) {

        let vehicle = ctx.me();
        if let Some(nitro_def) = nitro_def {
            ctx.add_component(vehicle, LiquidBoosters::new(nitro_def));
        }
        if let Some(scanner_def) = scanner_def {
            ctx.add_component(vehicle, InfraredScanner::new(scanner_def));
        }
        if let Some(designator_def) = designator_def {
            ctx.add_component(vehicle, TargetDesignator::new(designator_def));
        }
        if let Some(fury_def) = fury_def {
            ctx.add_component(vehicle, BattleFury::new(fury_def));
        }
        if siege_def.is_some_and(|siege_def| siege_def.pillbox_def.is_some()) {
            ctx.add_component(vehicle, PillboxSiegeComponent);
        }

    }

    /// Give it the mechanics of its gun, those that its magazine's definition has, and its secondary
    /// gun, if any, its gun being of this base dispersion angle, in radians.
    fn add_gun_mechanics(
        ctx: &mut Ctx<Self>,
        magazine_def: &MagazineDef,
        secondary_gun_def: Option<SecondaryGunDef>,
        dispersion_angle: f32,
    ) {

        GunComponents::add(ctx, magazine_def);

        let vehicle = ctx.me();
        if let Some(dual_accuracy_def) = magazine_def.dual_accuracy_def.clone() {
            ctx.add_component(vehicle, GunDualAccuracy::new(dual_accuracy_def));
        }
        if let Some(accuracy_stacks_def) = magazine_def.accuracy_stacks_def.clone() {
            ctx.add_component(vehicle, GunAccuracyStacks::new(accuracy_stacks_def));
        }
        if let Some(overheat_stacks_def) = magazine_def.overheat_stacks_def.clone() {
            ctx.add_component(vehicle, GunOverheatStacks::new(overheat_stacks_def));
        }
        if let Some(propellant_gun_def) = magazine_def.propellant_gun_def.clone() {
            ctx.add_component(vehicle, GunPropellant::new(propellant_gun_def));
        }
        if let Some(charge_shot_def) = magazine_def.charge_shot_def.clone() {
            ctx.add_component(vehicle, GunChargeShot::new(charge_shot_def));
        }

        if let Some(secondary_gun_def) = secondary_gun_def {
            let kind = secondary_gun_def.kind;
            let secondary_gun = SecondaryGun::new(secondary_gun_def, dispersion_angle);
            match kind {
                SecondaryGunKind::RocketLauncher => {
                    ctx.add_component(vehicle, AuxiliaryRocketLauncherComponent { secondary_gun });
                }
                SecondaryGunKind::SupportWeapon => {
                    ctx.add_component(vehicle, SupportWeaponComponent { secondary_gun });
                }
            }
        }

    }

    /// Its client has it, `driven` in the world: from there on it drives it. It is given its
    /// components: [`OwnVehicle`], the client only turning its turret once it knows how fast it
    /// can, [`GunMarkerComponent`], for the client's server reticle, and those of its gun's and
    /// its own mechanics, which the client uses them through, and its clients show them from. A client
    /// coming back is told anew how they are.
    pub fn client_entered(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle) {

        let Driver::Client(driver) = &mut self.driver else { return };
        *driver = ClientDriver::new(driver.avatar());

        let now = ctx.game_time();
        let vehicle = self.entity;
        let entity_id = vehicle.entity_id();

        // What its client reads as its reload's time comes, before `OwnVehicle`: a component's
        // changes of a tick go out after those of the components shown before it.
        if let Some(mut extra_shot_clip) = ctx.component::<GunExtraShotClip>(vehicle) {
            extra_shot_clip.appear(ctx, vehicle);
        }
        if let Some(low_charge_shot) = ctx.component::<GunLowChargeShot>(vehicle) {
            low_charge_shot.appear(ctx, vehicle, self.gun.reload_time(), now);
        }

        ctx.show_component::<OwnVehicle>(vehicle, Audience::OwnClient);
        // How it aims, and its view range, which its minimap circles.
        self.apply_modifiers(ctx, driven);

        // What the real server sends right after, as updates: the ammunition, the
        // shells loaded, the reload and the health.
        ctx.set(vehicle, OwnVehicle::VEHICLE_AMMO_LIST, VehicleAmmo::of_shells_and_consumables(&self.gun, &self.consumables));
        ctx.set(vehicle, OwnVehicle::VEHICLE_SETTINGS, VehicleSetting::of_shells(entity_id, &self.gun));
        ctx.set(vehicle, OwnVehicle::VEHICLE_GUN_RELOAD_TIME, GunReloadTime::of(&self.gun, now));
        if self.gun.auto_reloads() {
            self.with_gun(ctx, |gun, ctx, components| gun.show_shell_loading(ctx, components, vehicle, now));
        }
        ctx.set(vehicle, OwnVehicle::VEHICLE_HEALTH_INFO, VehicleHealthInfo::of(entity_id, self.health, self.crew.is_active()));

        self.modules.appear(ctx, vehicle, now);
        self.devices.appear(ctx, vehicle);

        ctx.show_component::<GunMarkerComponent>(vehicle, Audience::OwnClient);
        ctx.set(vehicle, GunMarkerComponent::GUN_MARKER, None);

        self.gun.appear(ctx, vehicle, now);
        if let Some(auto_shoot) = ctx.component::<AutoShootGun>(vehicle) {
            auto_shoot.appear(ctx, vehicle);
        }
        if let Some(heat) = ctx.component::<GunHeat>(vehicle) {
            heat.appear(ctx, vehicle);
        }
        if let Some(chargeable_burst) = ctx.component::<GunChargeableBurst>(vehicle) {
            chargeable_burst.appear(ctx, vehicle);
        }
        if let Some(mut surge) = ctx.component::<GunAutoReloadSurge>(vehicle) {
            let restrictions = self.gun.surge_restrictions(&surge, now);
            surge.appear(ctx, vehicle, restrictions);
        }
        if let Some(stationary_reload) = ctx.component::<GunStationaryReload>(vehicle) {
            stationary_reload.appear(ctx, vehicle, now);
        }
        if let Some(dual_accuracy) = ctx.component::<GunDualAccuracy>(vehicle) {
            dual_accuracy.appear(ctx, vehicle);
        }
        if let Some(accuracy_stacks) = ctx.component::<GunAccuracyStacks>(vehicle) {
            accuracy_stacks.appear(ctx, vehicle);
        }
        if let Some(overheat_stacks) = ctx.component::<GunOverheatStacks>(vehicle) {
            overheat_stacks.appear(ctx, vehicle);
        }
        if let Some(mut propellant) = ctx.component::<GunPropellant>(vehicle) {
            propellant.appear(ctx, vehicle, now, &self.gun);
        }
        if let Some(mut charge_shot) = ctx.component::<GunChargeShot>(vehicle) {
            charge_shot.appear(ctx, vehicle);
        }
        if let Some(mut rocket_launcher) = ctx.component::<AuxiliaryRocketLauncherComponent>(vehicle) {
            rocket_launcher.appear(ctx, vehicle);
        }
        if let Some(mut support_weapon) = ctx.component::<SupportWeaponComponent>(vehicle) {
            support_weapon.appear(ctx, vehicle);
        }
        if let Some(siege) = &self.siege {
            siege.appear(ctx, vehicle);
        }
        if let Some(boosters) = ctx.component::<RocketAccelerationController>(vehicle) {
            boosters.appear(ctx, vehicle);
        }
        if let Some(mut staged_boosters) = ctx.component::<StagedJetBoostersController>(vehicle) {
            staged_boosters.appear(ctx, vehicle);
        }
        if let Some(liquid_boosters) = ctx.component::<LiquidBoosters>(vehicle) {
            liquid_boosters.appear(ctx, vehicle);
        }
        if let Some(scanner) = ctx.component::<InfraredScanner>(vehicle) {
            scanner.appear(ctx, vehicle, self.view_range());
        }
        if let Some(fury) = ctx.component::<BattleFury>(vehicle) {
            fury.appear(ctx, vehicle);
        }
        if let Some(designator) = ctx.component::<TargetDesignator>(vehicle) {
            designator.appear(ctx, vehicle);
        }

    }

    // -- What its client asks --

    /// Its client's gun tracks a point, given from where the client shows it.
    fn track_point(&mut self, ctx: &mut Ctx<Self>, point: Vec3) {
        self.with_battle(ctx, |battle, _, vehicle| battle.track_point(vehicle, point));
    }

    /// Its client's gun stops there, at this yaw and pitch.
    fn hold_gun(&mut self, ctx: &mut Ctx<Self>, yaw: f32, pitch: f32) {
        self.with_battle(ctx, |battle, _, vehicle| battle.hold_gun_of(vehicle, yaw, pitch));
    }

    /// Its client asks something of one of its components, being run, which `command` does. What that
    /// changes of how it moves, aims or reloads waits for its next step: it can't ask that component
    /// for it before, see [`Self::modifiers`].
    pub fn command_component(
        &mut self,
        ctx: &mut Ctx<Self>,
        command: impl FnOnce(&mut Self, &mut Ctx<Battle>, &mut VehicleStep),
    ) {
        self.command(ctx, |vehicle, ctx, step| {
            command(vehicle, ctx, step);
            vehicle.modifiers_due |= mem::take(&mut step.modifiers_changed);
        });
    }

    /// Its client asks something of its siege mode or of its gun, which `command` does, see
    /// [`Self::run_step`].
    pub fn command(
        &mut self,
        ctx: &mut Ctx<Self>,
        command: impl FnOnce(&mut Self, &mut Ctx<Battle>, &mut VehicleStep),
    ) {
        self.with_battle(ctx, |battle, ctx, vehicle| battle.command_vehicle(ctx, vehicle, command));
    }

    /// Have its battle do this with it, if a client drives it.
    pub fn with_battle(&mut self, ctx: &mut Ctx<Self>, act: impl FnOnce(&mut Battle, &mut Ctx<Battle>, &mut Self)) {
        if self.client_driver().is_some() {
            ctx.with(self.battle, |battle, ctx| act(battle, ctx, self));
        }
    }

    // -- What it is --

    /// Whether it isn't destroyed: it has some health left, and somebody of its crew.
    pub fn alive(&self) -> bool {
        self.health > 0 && self.crew.is_active()
    }

    /// Its bot, if one drives it.
    pub fn as_bot(&self) -> Option<&Bot> {
        match &self.driver {
            Driver::Bot(bot) => Some(bot),
            Driver::Client(_) |
            Driver::Nobody => None,
        }
    }

    /// Its bot, if one drives it, to order it.
    pub fn as_bot_mut(&mut self) -> Option<&mut Bot> {
        match &mut self.driver {
            Driver::Bot(bot) => Some(bot),
            Driver::Client(_) |
            Driver::Nobody => None,
        }
    }

    /// What its client has of it, if a client drives it.
    pub fn client_driver(&self) -> Option<&ClientDriver> {
        match &self.driver {
            Driver::Client(driver) => Some(driver),
            Driver::Bot(_) |
            Driver::Nobody => None,
        }
    }

    /// How hard it is to see at game time `now`, `driven` in the world, see
    /// [`VisionDef`], and whether it fired within [`SHOT_REVEAL_TIME`] before: its
    /// moving camouflage once it moves faster than [`MOVING_SPEED`], else its still
    /// one, and what its optional devices add to it, cut to its share at a shot if it fired,
    /// when the foliage near it hides it less too, see the `spotting` module.
    pub fn camouflage(&self, driven: &physics::Vehicle, now: f64) -> (f32, bool) {

        let camouflage = if self.moving(driven) {
            self.vision_def.camouflage_moving
        } else {
            self.vision_def.camouflage_still
        };
        let camouflage = camouflage + self.devices.camouflage_increase();

        let fired = self.last_shot.is_some_and(|at| now - at <= SHOT_REVEAL_TIME);
        if fired {
            (camouflage * self.vision_def.camouflage_at_shot, true)
        } else {
            (camouflage, false)
        }

    }

    /// Whether it moves, `driven` in the world: faster than [`MOVING_SPEED`].
    pub fn moving(&self, driven: &physics::Vehicle) -> bool {
        let hull = &driven.hull;
        hull.speed.hypot(hull.slide) > MOVING_SPEED
    }

    /// The sector its infrared scanner scans, if it has one and it scans, alive, from
    /// its turret ahead, as it stands in `world`, see [`InfraredScanner::sector`].
    pub fn scan_sector(&self, ctx: &Ctx<Battle>, world: &World) -> Option<ScanSector> {

        if !self.alive() {
            return None;
        }

        let scanner = ctx.component::<InfraredScanner>(self.entity)?;
        let transforms = world.vehicle(self.physics_id).part_transforms(self.collision.hull_position);
        let turret = transforms[VehiclePart::Turret as usize];

        scanner.sector(
            Vec3::from(turret.translation),
            Vec3::from(turret.matrix3.z_axis),
            self.view_range(),
        )

    }

    /// Where its hull is in the world.
    pub fn hull_center(&self, world: &World) -> Vec3 {
        Vec3::from(world.vehicle(self.physics_id).part_transforms(self.collision.hull_position)[VehiclePart::Hull as usize].translation)
    }

    /// It as shells hit it: its collision models where its parts are.
    pub fn shot_target(&self, world: &World) -> ShotTarget {
        let collision = self.collision.clone();
        ShotTarget {
            entity_id: self.entity.entity_id(),
            transforms: world.vehicle(self.physics_id).part_transforms(collision.hull_position),
            collision,
        }
    }

    /// Draw its modules and its crew, in [`DebugChannel::Modules`], following it: the box of each, where its parts are
    /// in `world`, and its name in the middle, with a `?` if its box is guessed, or its health at game time `now` if
    /// shells damage it. If not `in_full`, only its tracks are named, and its gun and its optics aren't drawn, being
    /// in the way of a player aiming.
    pub fn debug_draw_modules(&self, world: &World, now: f64, in_full: bool) {

        let driven = world.vehicle(self.physics_id);
        let transforms = driven.part_transforms(self.collision.hull_position);

        debug::at(DebugPlace::on(self.physics_id, driven.hull.position, driven.hull.orientation), || {
            for module in &self.collision.internal_modules {

                let transform = &transforms[module.part.transform_index()];
                let [min, max] = module.bounds;
                let guessed = if module.guessed { "?" } else { "" };
                let (health, color) = self.debug_module_health(module.kind, now);
                let name = format!("{}{guessed}{health}", module.kind.name());

                debug::cuboid(DebugChannel::Modules, transform, module.bounds, color);
                if in_full {
                    debug::text(DebugChannel::Modules, transform.transform_point3((min + max) / 2.0), name, color);
                }

            }
            for module in &self.collision.external_modules {

                if !in_full && !module.kind.is_track() {
                    continue;
                }

                let transform = &transforms[module.part.transform_index()];
                let [min, max] = module.bounds;
                let (health, color) = self.debug_module_health(module.kind, now);
                let name = format!("{}{health}", module.kind.name());

                debug::cuboid(DebugChannel::Modules, transform, module.bounds, color);
                debug::text(DebugChannel::Modules, transform.transform_point3((min + max) / 2.0), name, color);
                if let Some(zones) = self.collision.track_zones(module.kind) {
                    let part_z = if module.part == VehiclePart::Hull { self.collision.hull_position.z } else { 0.0 };
                    for z in [zones.rear_end - part_z, zones.front_start - part_z] {
                        if (min.z..max.z).contains(&z) {
                            debug::cross_section(DebugChannel::Modules, transform, module.bounds, z, color);
                        }
                    }
                }

            }
        });

    }

    /// The health of the module of this kind at game time `now`, to follow its name, empty if shells don't damage it,
    /// and the colour it is drawn in. A crew member has no health, being injured or not.
    fn debug_module_health(&self, kind: VehicleModuleKind, now: f64) -> (String, Vec4) {

        if let Some(injured) = self.crew.is_injured(kind) {
            let color = if injured { DEBUG_DESTROYED } else { debug_module_color(kind) };
            return (if injured { " injured" } else { "" }.to_string(), color);
        }

        match self.modules.health(kind.damaged_kind(), now) {
            Some((health, max_health, state)) => {
                let color = if state == ModuleState::Destroyed { DEBUG_DESTROYED } else { debug_module_color(kind) };
                (format!(" {health:.0}/{max_health:.0}"), color)
            }
            None => {
                (String::new(), debug_module_color(kind))
            }
        }

    }

    /// What its engine's power, top speeds and traverse are multiplied by, see
    /// [`Self::set_mobility_factors`].
    pub fn mobility_factors(&self) -> MobilityFactors {
        self.mobility_factors
    }

    /// How far it sees, in metres, its crew's stun, its commander injured and its optics destroyed shortening it,
    /// its crew's bonus extending it.
    pub fn view_range(&self) -> f32 {
        let factor = self.stun.as_ref().map_or(1.0, |stun| stun.effects.scaled(stun.effect).view_distance);
        self.vision_def.view_range
            * factor
            * self.modules.view_range_factor()
            * self.crew.view_range_factor()
            * self.devices.view_range_factor()
    }

    /// What its optional devices do together.
    pub fn device_effects(&self) -> &DeviceEffects {
        self.devices.effects()
    }

    /// How far its radio reaches, in metres, its radio damaged and its radio operator injured shortening it, its crew's
    /// bonus extending it.
    pub fn radio_range(&self) -> f32 {
        self.vision_def.radio_range * self.modules.radio_range_factor() * self.crew.radio_range_factor()
    }

    // -- Its mechanics --

    /// Step its mechanics before it moves, at game time `now`, while the battle is `fighting` or
    /// not, `driven` in the world: its siege mode, its modules, its optional devices, its boosters, its infrared
    /// scanner, its laser target designator, how enemy ones marked it, and its semi-automatic loading. Its gun then
    /// aims with the shell it has loaded, see [`Turret::load`](physics::Turret::load).
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle, now: f64, fighting: bool) {

        self.run_step(ctx, driven, now, fighting, |vehicle, ctx, step| {

            step.modifiers_changed = mem::take(&mut vehicle.modifiers_due);

            if let Some(siege) = &mut vehicle.siege {
                siege.set_engine_damaged(vehicle.modules.state(VehicleModuleKind::Engine) != ModuleState::Whole);
                siege.step(ctx, step, &mut vehicle.gun);
            }
            vehicle.modules.step(ctx, step);
            let moving = vehicle.moving(step.driven);
            vehicle.devices.step(ctx, step, moving);
            vehicle.consumables.step(ctx, step, &vehicle.gun);
            vehicle.use_automatic_extinguisher(ctx, step);
            
            if let Some(mut boosters) = ctx.component::<RocketAccelerationController>(vehicle.entity) {
                boosters.step(ctx, step);
            }
            if let Some(mut staged_boosters) = ctx.component::<StagedJetBoostersController>(vehicle.entity) {
                staged_boosters.step(ctx, step);
            }
            if let Some(mut liquid_boosters) = ctx.component::<LiquidBoosters>(vehicle.entity) {
                liquid_boosters.step(ctx, step);
            }
            if let Some(mut scanner) = ctx.component::<InfraredScanner>(vehicle.entity) {
                scanner.step(ctx, step);
            }
            if let Some(mut designated_target) = ctx.component::<DesignatedTarget>(vehicle.entity) {
                designated_target.step(ctx, step);
            }
            if let Some(mut designator) = ctx.component::<TargetDesignator>(vehicle.entity) {
                designator.step(ctx, step);
            }

        });

        let fury_changed = ctx.component::<BattleFury>(self.entity)
            .is_some_and(|mut fury| fury.step(ctx, self.entity, now));
        if fury_changed {
            self.apply_reload_factor(ctx);
        }

        if let (Some(loaded), _) = self.gun.shells() {
            driven.turret.load(loaded);
        }

    }

    /// Step its gun's mechanics once it moved and fired, at game time `now`, while the battle is
    /// `fighting` or not, `driven` in the world, see [`Gun::step`], and those that are components
    /// of it: a gun firing early then has its siege mode on while its next shot is a low-charge one, see
    /// [`Siege::follow_low_charge`].
    pub fn step_gun(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle, now: f64, fighting: bool) {
        self.run_step(ctx, driven, now, fighting, |vehicle, ctx, step| {

            vehicle.with_gun(ctx, |gun, ctx, components| gun.step(ctx, components, step));
            if let Some(mut dual_accuracy) = ctx.component::<GunDualAccuracy>(vehicle.entity) {
                dual_accuracy.step(ctx, step);
            }
            if let Some(mut accuracy_stacks) = ctx.component::<GunAccuracyStacks>(vehicle.entity) {
                accuracy_stacks.step(ctx, step);
            }
            if let Some(mut overheat_stacks) = ctx.component::<GunOverheatStacks>(vehicle.entity) {
                overheat_stacks.step(ctx, step, &vehicle.gun);
            }
            if let Some(mut propellant) = ctx.component::<GunPropellant>(vehicle.entity) {
                propellant.step(ctx, step, &vehicle.gun);
            }
            if let Some(mut charge_shot) = ctx.component::<GunChargeShot>(vehicle.entity) {
                charge_shot.step(ctx, step, &vehicle.gun);
            }
            if let Some(mut rocket_launcher) = ctx.component::<AuxiliaryRocketLauncherComponent>(vehicle.entity) {
                rocket_launcher.step(ctx, step);
            }
            if let Some(mut support_weapon) = ctx.component::<SupportWeaponComponent>(vehicle.entity) {
                support_weapon.step(ctx, step);
            }

            let low_charged = vehicle.low_charged(ctx);
            if let (Some(siege), Some(low_charged)) = (&mut vehicle.siege, low_charged) {
                siege.follow_low_charge(ctx, step, &mut vehicle.gun, low_charged);
            }

        });
    }

    /// Step its mechanics, or do with them what its client asks, as `run` does, given what they are
    /// to know of it, see [`VehicleStep`], at game time `now`, while the battle is `fighting` or
    /// not, `driven` in the world. If how it moves, aims or reloads changed, it does so from there
    /// on, see [`Self::apply_modifiers`].
    pub fn run_step(
        &mut self,
        ctx: &mut Ctx<Battle>,
        driven: &mut physics::Vehicle,
        now: f64,
        fighting: bool,
        run: impl FnOnce(&mut Self, &mut Ctx<Battle>, &mut VehicleStep),
    ) {

        let mut step = VehicleStep {
            vehicle: self.entity,
            driven,
            now,
            fighting,
            alive: self.alive(),
            view_range: self.view_range(),
            modifiers_changed: false,
        };

        run(self, ctx, &mut step);
        if step.modifiers_changed {
            self.apply_modifiers(ctx, step.driven);
        }

    }

    // -- Shown to its clients --

    /// Give the clients it as it is, `driven` in the world, at game time `now`: where it
    /// is, its gun's angles, and its engine's mode, whether it slides sideways, and how
    /// its general wheels steer and roll, once they change.
    pub fn show(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle, now: f64) {

        ctx.set_position(self.entity, driven.hull.position, driven.hull.shown_direction());
        ctx.set(self.entity, Self::GUN_ANGLES_PACKED, driven.turret.gun_angles_packed());

        let mode = driven.hull.engine_mode();
        if self.engine_mode != Some(mode) {
            self.engine_mode = Some(mode);
            ctx.set(self.entity, Self::ENGINE_MODE, mode);
        }

        let strafing = driven.hull.slide.abs() > STRAFING_SLIDE;
        if self.strafing != strafing {
            self.strafing = strafing;
            ctx.set(self.entity, Self::IS_STRAFING, strafing);
        }

        self.show_wheels(ctx, &driven.hull, now);

    }

    /// Show a wreck where it is, `driven` in the world, at game time `now`, once it was
    /// shoved, and its general wheels rolling as it moves, still once it stops.
    pub fn show_wreck(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle, now: f64) {

        let hull = &driven.hull;
        if ctx.position(self.entity) != Some((hull.position, hull.direction())) {
            ctx.set_position(self.entity, hull.position, hull.direction());
        }

        self.show_wheels(ctx, hull, now);

    }

    /// Give the clients how its general wheels steer and roll, `hull` in the world, at
    /// game time `now`, see [`wheels_motion`]: once they change, and again after
    /// [`WHEELS_REFRESH`] unchanged.
    fn show_wheels(&mut self, ctx: &mut Ctx<Battle>, hull: &Hull, now: f64) {

        let Some(wheels) = &hull.mobility_def.general_wheels else { return };
        let (steering, scroll) = wheels_motion(hull, wheels);

        let refresh = now - self.wheels_shown >= WHEELS_REFRESH;
        if refresh || self.steering != steering {
            ctx.set(self.entity, Self::STEERING_ANGLES, steering.clone());
            self.steering = steering;
            self.wheels_shown = now;
        }
        if refresh || self.scroll != scroll {
            ctx.set(self.entity, Self::WHEELS_SCROLL, scroll.clone());
            self.scroll = scroll;
            self.wheels_shown = now;
        }

    }

    /// Give its client, if a client drives it, what only it knows of it, `driven` in the
    /// world, its gun aimed so, see [`ClientDriver::show`].
    pub fn show_to_own_client(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle, aim: GunAim) {
        match &mut self.driver {
            Driver::Client(driver) => driver.show(ctx, self.entity, driven, aim),
            Driver::Bot(_) |
            Driver::Nobody => {}
        }
    }

    /// Its commander's sixth sense, the enemies spotting it or not at game time `now`, see
    /// [`ClientDriver::update_sixth_sense`]: a client's, while it is alive and its commander unhurt.
    pub fn update_sixth_sense(&mut self, ctx: &mut Ctx<Battle>, observed: bool, now: f64) {
        let senses = self.alive() && self.crew.has_commander();
        match &mut self.driver {
            Driver::Client(driver) => driver.update_sixth_sense(ctx, self.entity, senses && observed, now),
            Driver::Bot(_) |
            Driver::Nobody => {}
        }
    }

    /// Its client, if a client drives it, is shown at game time `now` what it did and took since last time,
    /// see [`VehicleEfficiency::show`].
    pub fn show_efficiency(&mut self, ctx: &mut Ctx<Battle>, now: f64) {
        self.efficiency.show(ctx, self.entity, now);
    }

    // -- Its gun --

    /// Do this with its gun, lent the components of it that it fires and loads with, see
    /// [`GunComponents`]. None of them may be in use meanwhile.
    pub fn with_gun<R>(
        &mut self,
        ctx: &mut Ctx<Battle>,
        act: impl FnOnce(&mut Gun, &mut Ctx<Battle>, &mut GunComponents) -> R,
    ) -> R {
        GunComponents::lend(ctx, self.entity, |ctx, components| act(&mut self.gun, ctx, components))
    }

    /// Its gun, empty until then, starts loading at game time `now`, as the battle starts
    /// fighting, see [`Gun::start_loading`], or is loaded at once if `at_once`, see
    /// [`Gun::fill`]: its client is told. From then on, its accuracy levels are gained, its loaded
    /// shot heats up, and its charge builds up, for a gun that has any.
    pub fn load_gun(&mut self, ctx: &mut Ctx<Battle>, now: f64, at_once: bool) {

        let vehicle = self.entity;
        self.with_gun(ctx, |gun, ctx, components| {
            if at_once { gun.fill(components, now) } else { gun.start_loading(components, now) }
            gun.show(ctx, components, vehicle, now);
        });

        if let Some(mut accuracy_stacks) = ctx.component::<GunAccuracyStacks>(self.entity) {
            accuracy_stacks.start();
        }
        if let Some(mut overheat_stacks) = ctx.component::<GunOverheatStacks>(self.entity) {
            overheat_stacks.start(now);
        }
        if let Some(mut propellant) = ctx.component::<GunPropellant>(self.entity) {
            propellant.start(now);
        }

    }

    /// Its client, if a client drives it, is told its gun got loaded by game time `now`, see
    /// [`Gun::show_loaded`].
    pub fn show_gun_loaded(&mut self, ctx: &mut Ctx<Battle>, now: f64) {
        let vehicle = self.entity;
        self.with_gun(ctx, |gun, ctx, components| gun.show_loaded(ctx, components, vehicle, now));
    }

    /// Whether its gun's next shot is a low-charge one, for a gun firing early during its reload,
    /// none for another one, see [`GunLowChargeShot::low_charged`].
    fn low_charged(&self, ctx: &Ctx<Battle>) -> Option<bool> {
        ctx.component::<GunLowChargeShot>(self.entity).map(|low_charge_shot| low_charge_shot.low_charged())
    }

    /// Its trigger is pulled at game time `now`, by its client or its bot, its gun aimed so: the
    /// shell fired, if any, see [`Gun::fire`], dealing as its gun's mechanics have it: its charge,
    /// see [`GunPropellant`], its heat, see [`GunOverheatStacks`], or how long it was heated up,
    /// see [`GunChargeShot`], a gun blocked by it firing nothing.
    pub fn fire(&mut self, ctx: &mut Ctx<Battle>, now: f64, aim: &GunAim) -> Option<Shot> {

        let mut charge_shot = ctx.component::<GunChargeShot>(self.entity);
        if charge_shot.as_mut().is_some_and(|charge_shot| !charge_shot.fires(now)) {
            return None;
        }

        let mut shot = self.with_gun(ctx, |gun, _, components| gun.fire(components, now, aim))?;
        if let Some(mut propellant) = ctx.component::<GunPropellant>(self.entity) {
            propellant.fired(&mut shot, now);
        }
        if let Some(mut overheat_stacks) = ctx.component::<GunOverheatStacks>(self.entity) {
            overheat_stacks.fired(&mut shot, now);
        }
        if let Some(charge_shot) = &mut charge_shot {
            charge_shot.fired(&mut shot);
        }
        Some(shot)

    }

    /// Its gun fired these shells at game time `now`, `driven` in the world: the first
    /// one by its trigger pulled if `pulled`, see [`Self::fire`], else all of them on
    /// their own, see [`Gun::fire_due`]. It is easier to see for a while, see
    /// [`Self::camouflage`]; each shell meets the vehicles as late as its client shows
    /// them; its turret's dispersion widens, but an automatic gun's, which grows on its
    /// own; a gun of two accuracies disperses more for a while, see [`GunDualAccuracy`],
    /// and one of accuracy levels drops back, see [`GunAccuracyStacks`]; and its client is
    /// told its gun, see [`Gun::show_shells`].
    pub fn fired(
        &mut self,
        ctx: &mut Ctx<Battle>,
        driven: &mut physics::Vehicle,
        shots: &mut [Shot],
        now: f64,
        pulled: bool,
    ) {

        let Some(volley) = shots.first().map(|shot| shot.volley) else { return };
        self.last_shot = Some(now);
        if let Some(siege) = &mut self.siege {
            siege.fired(ctx, self.entity, now);
        }

        let rewind = self.client_driver().map_or(0.0, |driver| view_delay(ctx, driver.avatar()));
        for shot in shots.iter_mut() {
            shot.rewind = rewind;
            info!(
                battle = %ctx.me(),
                entity_id = %self.entity.entity_id(),
                shot = shot.id,
                burst = shot.burst,
                rewind,
                "Fired a shell from {:?} at {:?}",
                shot.start,
                shot.start_velocity,
            );
        }

        if let Some(mut designator) = ctx.component::<TargetDesignator>(self.entity) {
            designator.mark_shots(ctx, self.entity, shots, now);
        }
        if let Some(mut dual_accuracy) = ctx.component::<GunDualAccuracy>(self.entity) {
            dual_accuracy.fired(now);
        }
        if let Some(mut accuracy_stacks) = ctx.component::<GunAccuracyStacks>(self.entity) {
            accuracy_stacks.fired();
        }
        if !self.gun.is_automatic() {
            driven.turret.fired(&driven.hull);
        }
        if volley {
            self.gun.show_volley(ctx, self.entity, DualGunChargerStatus::Applied, now);
        }

        let vehicle = self.entity;
        self.with_gun(ctx, |gun, ctx, components| gun.show_shells(ctx, components, vehicle, now, pulled));

    }

    /// Fire its secondary gun's shells due by game time `now`, if it has one, `driven` in the
    /// world, see [`Self::fire_secondary_gun`]: the shells fired.
    pub fn fire_secondary_due(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle, now: f64) -> Vec<Shot> {
        if let Some(mut rocket_launcher) = ctx.component::<AuxiliaryRocketLauncherComponent>(self.entity) {
            self.fire_secondary_gun(ctx, driven, now, &mut rocket_launcher.secondary_gun)
        } else if let Some(mut support_weapon) = ctx.component::<SupportWeaponComponent>(self.entity) {
            self.fire_secondary_gun(ctx, driven, now, &mut support_weapon.secondary_gun)
        } else {
            Vec::new()
        }
    }

    /// Fire the shells of this secondary gun of its due by game time `now`, `driven` in the
    /// world, see [`SecondaryGun::fire`], each from its barrel: it is easier to see for a
    /// while, see [`Self::camouflage`]; the shells meet the vehicles as late as its client
    /// shows them; and every client is shown each barrel firing. The shells fired.
    pub fn fire_secondary_gun(
        &mut self,
        ctx: &mut Ctx<Battle>,
        driven: &physics::Vehicle,
        now: f64,
        secondary_gun: &mut SecondaryGun,
    ) -> Vec<Shot> {

        let aim = driven.turret.gun_aim(&driven.hull);
        let mut shots = secondary_gun.fire(&mut self.gun, now, &aim, |barrel| {
            driven.turret.barrel_start(&driven.hull, barrel)
        });
        if shots.is_empty() {
            return shots;
        }

        self.last_shot = Some(now);
        let rewind = match &self.driver {
            Driver::Client(driver) => view_delay(ctx, driver.avatar()),
            Driver::Bot(_) |
            Driver::Nobody => 0.0,
        };

        for shot in &mut shots {
            shot.rewind = rewind;
            info!(
                battle = %ctx.me(),
                entity_id = %self.entity.entity_id(),
                shot = shot.id,
                barrel = shot.barrel,
                rewind = shot.rewind,
                "Fired the secondary gun from {:?} at {:?}",
                shot.start,
                shot.start_velocity,
            );
        }

        SecondaryGunComponent::show_shots(ctx, self.entity, &shots);
        shots

    }

    /// Tell its client, if a client drives it, once `driven`'s turret is locked, or free
    /// again, see `Turret::is_locked`: the client locks its gun too.
    pub fn show_gun_lock(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle) {

        let locked = driven.turret.is_locked();
        if locked == self.gun_locked {
            return;
        }

        self.gun_locked = locked;
        let Some(driver) = self.client_driver() else { return };
        ctx.set(driver.avatar(), Avatar::IS_GUN_LOCKED, locked);

    }

    /// Its client changes one of its settings at game time `now`: the shell its gun loads
    /// next, or the one it is loaded with, which the gun then reloads, or it reloads its
    /// magazine, or resets it full, see [`Gun::reload_magazine`]. The client predicts the
    /// change, so it is given the gun back even when it doesn't change, to undo what it
    /// predicted then. Its battle does the others: its siege mode, its hull auto-rotation and its
    /// consumables.
    pub fn change_setting(
        &mut self,
        ctx: &mut Ctx<Battle>,
        avatar: EntityRef<Avatar>,
        now: f64,
        setting: VehicleSettingCode,
        value: i32,
    ) {

        let vehicle = self.entity;
        let reloads = match setting {
            VehicleSettingCode::NextShells => {
                if !self.gun.select_next(value.into()) {
                    warn!(%avatar, "Refused the next shell: none left of {value}");
                }
                false
            }
            VehicleSettingCode::CurrentShells => {
                let reloads = self.with_gun(ctx, |gun, _, components| gun.change_loaded(components, now, value.into()));
                info!(%avatar, reloads, "Changed the loaded shell: {value}");
                reloads
            }
            VehicleSettingCode::ReloadPartialClip |
            VehicleSettingCode::ResetFullClip => {
                let reloads = self.with_gun(ctx, |gun, _, components| gun.reload_magazine(components, now));
                info!(%avatar, reloads, "Reloaded the magazine");
                reloads
            }
            VehicleSettingCode::Autorotation |
            VehicleSettingCode::SiegeMode |
            VehicleSettingCode::UseConsumable => {
                debug!(%avatar, "Ignored a setting: {setting:?} = {value}");
                return;
            }
        };

        if reloads {
            self.with_gun(ctx, |gun, ctx, components| gun.show(ctx, components, vehicle, now));
        } else if ctx.is_component_shown::<OwnVehicle>(vehicle) {
            ctx.set(vehicle, OwnVehicle::VEHICLE_SETTINGS, VehicleSetting::of_shells(vehicle.entity_id(), &self.gun));
        }

    }

    // -- Its consumables --

    /// Its client uses the consumable of this id, its battle fighting: one that it carries, ready, and that has
    /// something to do, else it is kept. Its garage has it until the battle is over, see [`Self::battle_result`].
    pub fn use_consumable(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, consumable_id: i32) {

        let entity_id = self.entity.entity_id();
        if !step.fights() {
            debug!(%entity_id, "Refused a consumable: destroyed, or the battle is not on");
            return;
        }

        let ready = u16::try_from(consumable_id).ok()
            .and_then(|id| Some((id, self.consumables.ready_kind(id)?)));
        let Some((consumable_id, kind)) = ready else {
            debug!(%entity_id, "Refused a consumable: not carried, or not ready: {consumable_id}");
            return;
        };

        // The passive ones aren't used by hand.
        let useful = match kind {
            ConsumableKind::RepairKit => {
                self.modules.repair_all(ctx, step)
            }
            ConsumableKind::FirstAidKit => {
                self.heal_crew(ctx, step)
            }
            ConsumableKind::Extinguisher => {
                ctx.component::<VehicleFire>(self.entity).is_some_and(|mut fire| fire.extinguish())
            }
            ConsumableKind::Fuel |
            ConsumableKind::CrewBonus => {
                false
            }
        };

        if !useful {
            debug!(%entity_id, "Refused a consumable: nothing to do: {kind:?}");
            return;
        }

        self.consumables.used(ctx, step, &self.gun, consumable_id);
        info!(%entity_id, "Used a consumable: {kind:?}");

    }

    /// Its automatic extinguisher puts out its fire, if it burns and carries one that is ready.
    fn use_automatic_extinguisher(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) {

        let Some(extinguisher_id) = self.consumables.ready_automatic_extinguisher_id() else { return };
        let burns_on = ctx.component::<VehicleFire>(self.entity).is_some_and(|fire| !fire.is_ending());
        if burns_on {
            self.use_consumable(ctx, step, extinguisher_id.into());
        }

    }

    /// Its crew is healed, nobody being injured nor stunned anymore. Whether that changes anything.
    fn heal_crew(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep) -> bool {

        let mut healed = false;
        while let Some(kind) = self.crew.heal_next() {
            self.modules.show_crew_member(ctx, self.entity, kind, None);
            healed = true;
        }

        if self.stun.take().is_some() {
            ctx.set(self.entity, Self::STUN_INFO, 0.0);
            healed = true;
        }

        step.modifiers_changed |= healed;
        healed

    }

    /// Its battle starts fighting: its fuel and its crew's bonus are used, see [`Consumables::use_passive`].
    pub fn use_passive_consumables(&mut self) {
        self.consumables.use_passive();
    }

    /// Which vehicle of which garage it is, none for a bot's.
    pub fn garage_vehicle_id(&self) -> Option<GarageVehicleId> {
        self.garage_vehicle_id
    }

    /// What its battle comes to for its player until now, none for a bot.
    pub fn battle_result(&self) -> Option<BattleResult> {
        let garage_vehicle_id = self.garage_vehicle_id?;
        Some(BattleResult::new(garage_vehicle_id, self.consumables.used_descrs().collect()))
    }

    /// What the length of a new stun of its crew is multiplied by, its consumables and its optional devices shortening it.
    pub fn stun_duration_factor(&self) -> f32 {
        self.consumables.stun_duration_factor() * self.devices.stun_duration_factor(self.stun.is_some())
    }

    // -- Its crew and mobility --

    /// Stun its crew, alive, until game time `until`, at this share of the full stun's
    /// `effects`, see `StunDef::of_damage`, a longer or stronger stun it is under kept:
    /// `driven` in the world moves and aims as stunned, see [`Self::apply_modifiers`], and its
    /// clients see when it ends. Whether it started a stun, its crew not stunned before.
    pub fn stun(
        &mut self,
        ctx: &mut Ctx<Battle>,
        driven: &mut physics::Vehicle,
        until: f64,
        effect: f32,
        effects: StunEffects,
    ) -> bool {

        if !self.alive() {
            return false;
        }

        let started = self.stun.is_none();
        let (until, effect) = match &self.stun {
            Some(stun) => (stun.until.max(until), stun.effect.max(effect)),
            None => (until, effect),
        };

        self.stun = Some(CrewStun { until, effect, effects });

        ctx.set(self.entity, Self::STUN_INFO, until);
        info!(battle = %ctx.me(), entity_id = %self.entity.entity_id(), until, effect, "Stunned a vehicle's crew");
        self.apply_modifiers(ctx, driven);
        started

    }

    /// End its crew's stun at game time `now`, if it is due to end: `driven` in the world
    /// moves and aims unstunned again, see [`Self::apply_modifiers`].
    pub fn end_stun(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle, now: f64) {

        if self.stun.take_if(|stun| stun.until <= now).is_none() {
            return;
        }

        ctx.set(self.entity, Self::STUN_INFO, 0.0);
        info!(battle = %ctx.me(), entity_id = %self.entity.entity_id(), "Ended a vehicle's stun");
        self.apply_modifiers(ctx, driven);

    }

    /// Have its engine's power, its top speeds and its traverse, how fast its hull turns,
    /// multiplied by these factors from now on, `driven` in the world, through its stuns
    /// and siege mode switches too.
    pub fn set_mobility_factors(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle, factors: MobilityFactors) {
        self.mobility_factors = factors;
        self.apply_modifiers(ctx, driven);
    }

    /// Have `driven` in the world move and aim, and its gun reload, as all that changes how it does
    /// has it now, see [`Self::modifiers`], and tell its client, if a client drives it, how it aims
    /// and how far it sees.
    fn apply_modifiers(&mut self, ctx: &mut Ctx<Battle>, driven: &mut physics::Vehicle) {

        let modifiers = self.modifiers(ctx);
        driven.hull.mobility_def = modifiers.mobility_def;
        driven.turret.aiming_def = modifiers.aiming_def;
        self.gun.set_reload_factor(modifiers.reload_factor);

        if !ctx.is_component_shown::<OwnVehicle>(self.entity) {
            return;
        }

        let turret = &driven.turret;
        ctx.set(self.entity, OwnVehicle::TARGETING_INFO, Some(TargetingInfo::of(
            &turret.aiming_def,
            modifiers.client_dispersion_factor,
            turret.yaw,
            turret.pitch,
        )));
        ctx.set(self.entity, OwnVehicle::SYNC_VEHICLE_ATTRS, VehicleSyncAttrs {
            circularVisionRadius: self.view_range() as u16,
            gunPiercing: 1.0,
            gunShotsSpeed: 1.0,
        });

    }

    /// Its gun reloads as all that changes how fast it does has it now, see [`Self::modifiers`].
    fn apply_reload_factor(&mut self, ctx: &Ctx<Battle>) {
        let modifiers = self.modifiers(ctx);
        self.gun.set_reload_factor(modifiers.reload_factor);
    }

    /// How it moves, aims and reloads: as its definitions have it, or its siege mode's, its crew's
    /// stun, its mobility factors, its modules, its crew, its consumables and each of its mechanics changing it. None
    /// of its components may be in use meanwhile.
    fn modifiers(&self, ctx: &Ctx<Battle>) -> VehicleModifiers {

        let mut modifiers = self.siege.as_ref()
            .and_then(Siege::own_modifiers)
            .unwrap_or_else(|| VehicleModifiers::new(self.mobility_def.clone(), self.aiming_def.clone()));

        self.devices.modify(&mut modifiers);
        if let Some(stun) = &self.stun {
            stun.modify(&mut modifiers);
        }
        self.mobility_factors.modify(&mut modifiers);
        self.modules.modify(&mut modifiers);
        self.crew.modify(&mut modifiers);
        self.consumables.modify(&mut modifiers);

        if let Some(siege) = &self.siege {
            siege.modify(&mut modifiers);
        }
        if let Some(boosters) = ctx.component::<RocketAccelerationController>(self.entity) {
            boosters.modify(&mut modifiers);
        }
        if let Some(staged_boosters) = ctx.component::<StagedJetBoostersController>(self.entity) {
            staged_boosters.modify(&mut modifiers);
        }
        if let Some(liquid_boosters) = ctx.component::<LiquidBoosters>(self.entity) {
            liquid_boosters.modify(&mut modifiers);
        }
        if let Some(scanner) = ctx.component::<InfraredScanner>(self.entity) {
            scanner.modify(&mut modifiers);
        }
        if let Some(fury) = ctx.component::<BattleFury>(self.entity) {
            fury.modify(&mut modifiers);
        }
        if let Some(accuracy_stacks) = ctx.component::<GunAccuracyStacks>(self.entity) {
            accuracy_stacks.modify(&mut modifiers);
        }
        if let Some(overheat_stacks) = ctx.component::<GunOverheatStacks>(self.entity) {
            overheat_stacks.modify(&mut modifiers);
        }
        if let Some(propellant) = ctx.component::<GunPropellant>(self.entity) {
            propellant.modify(&mut modifiers);
        }
        if let Some(dual_accuracy) = ctx.component::<GunDualAccuracy>(self.entity) {
            dual_accuracy.modify(&mut modifiers);
        }
        if let Some(chargeable_burst) = ctx.component::<GunChargeableBurst>(self.entity) {
            chargeable_burst.modify(&mut modifiers);
        }
        if let Some(low_charge_shot) = ctx.component::<GunLowChargeShot>(self.entity) {
            low_charge_shot.modify(&mut modifiers);
        }
        if let Some(heat) = ctx.component::<GunHeat>(self.entity) {
            heat.modify(&mut modifiers);
        }

        modifiers

    }

    // -- Its siege mode --

    /// Its client switches its siege mode `on` or off, see [`Siege::switch_to`]. Without one, it
    /// stays as it is, as it does while it is switching already, which it finishes first, and for a
    /// gun firing early, whose low charge switches it, see [`Self::step_gun`].
    pub fn switch_siege(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, on: bool) {

        let entity_id = step.vehicle.entity_id();
        let low_charged = self.low_charged(ctx);
        match &mut self.siege {
            None => {
                warn!(%entity_id, on, "Ignored a siege mode switch without one");
            }
            Some(_) if low_charged.is_some() => {
                debug!(%entity_id, on, "Refused a siege mode switch: its low charge switches it");
            }
            Some(siege) if siege.is_switching() => {
                debug!(%entity_id, on, "Ignored a siege mode switch: it is switching already");
            }
            Some(siege) => {
                let mode = if on { SiegeMode::Siege } else { SiegeMode::Drive };
                siege.switch_to(ctx, step, &mut self.gun, mode);
            }
        }

    }

    /// Its client pressed its siege key, shortly or `held`, see [`Siege::press_key`].
    pub fn press_siege_key(&mut self, ctx: &mut Ctx<Battle>, step: &mut VehicleStep, held: bool) {
        if let Some(siege) = &mut self.siege {
            siege.press_key(ctx, step, &mut self.gun, held);
        }
    }

    // -- Its semi-automatic loading --

    /// It hit an enemy at game time `now`, destroying it if `killed`: its semi-automatic
    /// loading, if it has one, gains levels, see [`BattleFury::hit`], its gun reloading
    /// faster.
    pub fn fury_hit(&mut self, ctx: &mut Ctx<Battle>, now: f64, killed: bool) {

        let Some(mut fury) = ctx.component::<BattleFury>(self.entity) else { return };
        fury.hit(ctx, self.entity, now, killed);
        drop(fury);

        self.apply_reload_factor(ctx);

    }

    // -- Infrared scanners --

    /// Tell its clients, if a client drives it, whether some enemy is within its
    /// infrared scanner's sector, `under_scan`, and its client whether it is within an
    /// enemy's, `scanned`, once either changes.
    pub fn show_scan(&mut self, ctx: &mut Ctx<Battle>, under_scan: bool, scanned: bool) {

        let view_range = self.view_range();
        if let Some(mut scanner) = ctx.component::<InfraredScanner>(self.entity) {
            scanner.show_under_scan(ctx, self.entity, view_range, under_scan);
        }

        let Driver::Client(driver) = &mut self.driver else { return };
        if driver.scanned == scanned {
            return;
        }
        driver.scanned = scanned;

        if !ctx.is_component_shown::<OwnVehicle>(self.entity) {
            return;
        }
        debug!(avatar = %driver.avatar(), scanned, "Changed whether an enemy infrared scanner scans the vehicle");
        ctx.call(self.entity, OwnVehicle::ON_SIGHT_POINTER_IN_SECTOR_CHANGED, (scanned,));

    }

    /// Its infrared scanner spotted the `enemy`, hidden until then: its client's gauge
    /// flashes.
    pub fn scanner_spotted(&self, ctx: &mut Ctx<Battle>, enemy_id: EntityId) {
        if !ctx.is_component_shown::<OwnVehicle>(self.entity) {
            return;
        }
        ctx.call(self.entity, OwnVehicle::ON_SIGHT_POINTER_ENEMY_SPOTTED, (enemy_id,));
    }

    /// An enemy infrared scanner spotted it, hidden until then: its client's sixth
    /// sense lights.
    pub fn spotted_by_scanner(&self, ctx: &mut Ctx<Battle>) {
        if !ctx.is_component_shown::<OwnVehicle>(self.entity) {
            return;
        }
        ctx.call(self.entity, OwnVehicle::ON_SIGHT_POINTER_VEHICLE_DETECTED, ());
    }

    // -- In water --

    /// Whether it drowns at game time `now`, `driven` in the world: once its turret's
    /// ring is under water, it is counted down [`DROWN_TIME`], see [`Self::show_water`];
    /// out of it before, the countdown stops. It drowns once the countdown ends, see
    /// [`Self::drown`], unless it is invincible. Flying through everything, see
    /// `Hull::noclip`, it is never under water.
    pub fn drowns(&mut self, ctx: &mut Ctx<Battle>, driven: &physics::Vehicle, now: f64) -> bool {

        let under = driven.turret.is_ring_under_water() && !driven.hull.noclip;
        if under == self.under_water.is_some() {
            return self.invincible.is_none() && self.under_water.is_some_and(|since| now >= since + DROWN_TIME);
        }

        self.under_water = under.then_some(now);
        info!(
            battle = %ctx.me(),
            entity_id = %self.entity.entity_id(),
            "{} a vehicle",
            if under { "Submerged" } else { "Surfaced" },
        );
        self.show_water(ctx, now);
        false

    }

    /// Tell its client, if a client drives it, whether it is under water at game time
    /// `now`: its countdown to drowning, or none.
    fn show_water(&self, ctx: &mut Ctx<Battle>, now: f64) {
        if !ctx.is_component_shown::<OwnVehicle>(self.entity) {
            return;
        }
        let under = self.under_water.is_some();
        let (level, end) = if under { (DrownWarningLevel::Danger, now + DROWN_TIME) } else { (DrownWarningLevel::Safe, now) };
        ctx.set(self.entity, OwnVehicle::DROWN_LEVEL, Some(DrownLevel {
            level: level as u8,
            times: vec![now, end],
        }))
    }

    /// It drowns at game time `now`: its health drops to none, by its own
    /// doing, as the captured server shows a vehicle's fall, its
    /// countdown gone, and every client lists it destroyed, drowned, on each of these.
    pub fn drown(
        &mut self,
        ctx: &mut Ctx<Battle>,
        arenas: impl Iterator<Item = EntityRef<Arena>>,
        now: f64,
    ) {

        let entity_id = self.entity.entity_id();
        let old_health = self.health;
        self.health = 0;
        if ctx.is_component_shown::<OwnVehicle>(self.entity) {
            ctx.set(self.entity, OwnVehicle::VEHICLE_HEALTH_INFO, VehicleHealthInfo::of(entity_id, 0, true));
        }

        ctx.set(self.entity, Self::HEALTH, 0);
        ctx.call(self.entity, Self::ON_HEALTH_CHANGED, (0, old_health as i16, entity_id, AttackReason::Drowning as u8, -1));
        info!(battle = %ctx.me(), %entity_id, "Drowned a vehicle: {old_health} -> 0");

        self.under_water = None;
        self.show_water(ctx, now);
        self.mark_destroyed(ctx, arenas, entity_id, AttackReason::Drowning);

    }

    // -- Its damage --

    /// It takes a shell's damage at game time `now`, varied by up to
    /// [`DAMAGE_SPREAD`] either way: its health drops, in its `OwnVehicle` too
    /// when a client drives it, and the clients see the hit, as the captured server
    /// shows one. A damaging hit counts as taken, a shell it stopped, alive, as blocked, once a shell, see
    /// [`VehicleEfficiency`]. A wreck takes none, its clients only see the hit; an
    /// invincible vehicle its own, down to 1 health point at least, see
    /// [`Self::invincible`]. `module_damage` is what the shell did to its modules before, see
    /// [`Self::damage_modules`], none to a wreck: it takes all its health if its ammo bay exploded, and is destroyed whatever
    /// health it has left if nobody of its crew is unhurt. The damage it took, at most the health it had, which its
    /// shooter counts as dealt.
    pub fn take_damage(
        &mut self,
        ctx: &mut Ctx<Battle>,
        shooter_id: EntityId,
        shot: &Shot,
        impact: &ShellImpact,
        module_damage: Option<&ModuleDamage>,
        now: f64,
    ) -> i64 {

        let entity_id = self.entity.entity_id();
        let old_health = self.health;
        let alive = module_damage.is_some();
        let ammo_bay_exploded = module_damage.is_some_and(|module_damage| module_damage.ammo_bay_exploded);
        let income_factor = ctx.component::<DesignatedTarget>(self.entity)
            .map_or(1.0, |designated_target| designated_target.damage_income_factor(now));

        let amount = match self.invincible {
            _ if !alive => 0,
            _ if ammo_bay_exploded => old_health,
            Some(damage) => damage.min(old_health - 1).max(0),
            None => spread_damage(impact.damage * income_factor).min(old_health),
        };

        self.health = (old_health - amount).max(0);
        let new_health = self.health;
        let killed = new_health == 0;
        let bounds = self.collision.model(impact.hit.part).bounds;
        if ammo_bay_exploded {
            info!(battle = %ctx.me(), %entity_id, shooter = %shooter_id, "Exploded a vehicle's ammo bay: {old_health} -> 0");
        } else if amount > 0 {
            info!(
                battle = %ctx.me(),
                %entity_id,
                shooter = %shooter_id,
                "Damaged a vehicle: {amount}, {old_health} -> {new_health}{}",
                if killed { ", destroyed" } else { "" },
            );
        }
        if amount > 0 {
            if ctx.is_component_shown::<OwnVehicle>(self.entity) {
                ctx.set(self.entity, OwnVehicle::VEHICLE_HEALTH_INFO, VehicleHealthInfo::of(entity_id, new_health, true));
            }
            self.efficiency.took(shooter_id, amount, &shot.def);
        } else if alive && !impact.is_beside() && !impact.is_pierced() && !shot.ricocheted_off.contains(&entity_id) {
            // Its armour stopped the shell, all its damage, counted once: not again as it
            // ricochets off it into it.
            let blocked = shot.def.damage_at(shot.distance()).round() as i64;
            self.efficiency.blocked(shooter_id, blocked, &shot.def);
        }

        let damage = Damage {
            shooter_id,
            amount,
            max_health: self.max_health,
            old_health,
            new_health,
            ammo_bay_exploded,
        };
        self.show_damage(ctx, shot, impact, bounds, &damage);
        if let Some(sticker) = HitPoint::sticker(shot, impact, bounds) {
            self.add_sticker(ctx, sticker);
        }
        if alive && !killed && !self.crew.is_active() {
            self.show_crew_lost(ctx, shooter_id);
        }

        amount

    }

    /// Nobody of its crew is unhurt, a shell of `shooter_id` having injured the last one: every client shows it destroyed, with
    /// the health it has left.
    fn show_crew_lost(&mut self, ctx: &mut Ctx<Battle>, shooter_id: EntityId) {

        let entity_id = self.entity.entity_id();
        info!(battle = %ctx.me(), %entity_id, shooter = %shooter_id, "Destroyed a vehicle: nobody left of its crew");

        self.modules.show_crew_lost(ctx, self.entity, shooter_id);
        if ctx.is_component_shown::<OwnVehicle>(self.entity) {
            ctx.set(self.entity, OwnVehicle::VEHICLE_HEALTH_INFO, VehicleHealthInfo::of(entity_id, self.health, false));
        }
        ctx.set(self.entity, Self::IS_CREW_ACTIVE, false);

    }

    /// Its modules and its crew that a shell of `shooter_id` hit take its damage at game time `now`, by chance for
    /// some, each varied as its own is, see [`Self::take_damage`], its clients shown those it destroys: alive, even if it is
    /// invincible, but for the last of its crew then. A decisive shell piercing it with less health than its damage destroys
    /// its ammunition rack for sure, see [`Shot::decisive`].
    pub fn damage_modules(
        &mut self,
        ctx: &mut Ctx<Battle>,
        shooter_id: EntityId,
        shot: &Shot,
        impact: &ShellImpact,
        now: f64,
    ) -> ModuleDamage {

        // As they are when the shell comes: a track that it destroys still protects the one behind.
        let debugging = debug::draws(DebugChannel::Shells);
        let mut trace = Vec::new();
        let mut damages = Vec::new();
        for module_hit in &impact.module_hits {

            if self.modules.is_protected(module_hit.kind) {
                if debugging {
                    trace.push(debug_module_hit(module_hit, "protected by the outer one"));
                }
                continue;
            }

            let roll = rand::thread_rng().gen_range(0.0..1.0);
            let chance =
                if module_hit.kind.is_crew_member() {
                    self.crew.hit_chance(module_hit)
                } else {
                    self.modules.hit_chance(module_hit)
                };

            let draw = self.modules.draw_hit(module_hit, chance, roll);
            let damage = spread_damage(module_hit.damage) as f32;
            if debugging {
                trace.push(debug_module_hit(module_hit, &debug_module_draw(draw, roll, chance, damage)));
            }

            match draw {
                ModuleHitDraw::Damages => damages.push((module_hit, damage)),
                ModuleHitDraw::Misses => {}
                ModuleHitDraw::Stops => break,
            }

        }

        let decisive_hit = ModuleHit {
            kind: VehicleModuleKind::AmmoBay,
            damage: f32::INFINITY,
            point: impact.hit.local_point,
            by_explosion: false,
        };
        
        if shot.decisive && impact.is_pierced() && (self.health as f32) < impact.damage {
            damages.push((&decisive_hit, decisive_hit.damage));
            if debugging {
                trace.push("Decisive: destroyed the ammo rack".to_string());
            }
        }

        let mut module_damage = ModuleDamage {
            flags: VehicleHitFlags::empty(),
            ammo_bay_exploded: false,
            burning_module: None,
            trace,
        };

        for (module_hit, damage) in damages {

            let kind = module_hit.kind;
            if kind.is_crew_member() {
                if self.crew.injure(kind, self.invincible.is_some()) {
                    info!(
                        battle = %ctx.me(),
                        entity_id = %self.entity.entity_id(),
                        shooter = %shooter_id,
                        "Injured a vehicle's crew member: {}",
                        kind.name(),
                    );
                    self.modules.show_crew_member(ctx, self.entity, kind, Some(shooter_id));
                    self.modifiers_due = true;
                }
                continue;
            }

            let explodes = kind == VehicleModuleKind::AmmoBay && self.invincible.is_none() && self.gun.has_shells();
            let changed = self.modules.damage(
                ctx,
                self.entity,
                shooter_id,
                kind,
                damage,
                module_hit.point,
                explodes,
                now,
            );

            let fire_roll = rand::thread_rng().gen_range(0.0..1.0);
            if self.modules.catches_fire(kind, damage, changed, fire_roll) {
                module_damage.burning_module = Some(kind);
                if debugging {
                    module_damage.trace.push(format!("Set the {} on fire", kind.name()));
                }
            }

            self.modifiers_due |= changed.is_some();
            if changed != Some(ModuleState::Destroyed) {
                continue;
            }

            module_damage.ammo_bay_exploded |= explodes;
            module_damage.flags |= match (kind, module_hit.by_explosion) {
                (VehicleModuleKind::Gun, false) => VehicleHitFlags::GUN_DESTROYED,
                (VehicleModuleKind::Gun, true) => VehicleHitFlags::GUN_DESTROYED_BY_EXPLOSION,
                (_, false) if kind.is_track() => VehicleHitFlags::TRACK_DESTROYED,
                (_, true) if kind.is_track() => VehicleHitFlags::TRACK_DESTROYED_BY_EXPLOSION,
                _ => VehicleHitFlags::empty(),
            };

        }

        module_damage

    }

    /// This module of it, which a shell of `shooter_id` hit at game time `now`, sets it on fire, unless it burns already,
    /// see [`VehicleFire`]. Whether it does.
    pub fn catch_fire(
        &mut self,
        ctx: &mut Ctx<Battle>,
        shooter_id: EntityId,
        module_kind: VehicleModuleKind,
        now: f64,
    ) -> bool {

        let spread = rand::thread_rng().gen_range(1.0 - DAMAGE_SPREAD..=1.0 + DAMAGE_SPREAD);
        let started = VehicleFire::start(ctx, self.entity, shooter_id, module_kind, self.max_health, spread, now);
        if started {
            info!(
                battle = %ctx.me(),
                entity_id = %self.entity.entity_id(),
                shooter = %shooter_id,
                module = module_kind.name(),
                "Set a vehicle on fire",
            );
        }
        started

    }

    /// It burns at game time `now`, if it is on fire: when due, its health drops, every client shown, an invincible
    /// vehicle losing what its hits deal it at most, and never its last health point, see [`Self::invincible`].
    /// Destroyed by it, every client lists it so, on each of these. Burnt or put out, it is no longer on fire. What it
    /// took, if it did.
    pub fn burn(
        &mut self,
        ctx: &mut Ctx<Battle>,
        arenas: impl Iterator<Item = EntityRef<Arena>>,
        now: f64,
    ) -> Option<Burn> {

        let mut fire = ctx.component::<VehicleFire>(self.entity)?;
        let due_damage = fire.take_due_damage(now)?;
        let attacker_id = fire.attacker_id();
        let over = fire.is_over();
        drop(fire);

        let entity_id = self.entity.entity_id();
        if over {
            ctx.remove_component::<VehicleFire>(self.entity);
            info!(battle = %ctx.me(), %entity_id, "Ended a vehicle's fire");
        }

        let old_health = self.health;
        let damage = match self.invincible {
            Some(most) => due_damage.min(most).min(old_health - 1).max(0),
            None => due_damage.min(old_health),
        };

        if damage == 0 {
            return None;
        }

        self.health = old_health - damage;
        
        let new_health = self.health;
        if ctx.is_component_shown::<OwnVehicle>(self.entity) {
            ctx.set(self.entity, OwnVehicle::VEHICLE_HEALTH_INFO, VehicleHealthInfo::of(entity_id, new_health, true));
        }

        ctx.set(self.entity, Self::HEALTH, new_health as i16);
        ctx.call(self.entity, Self::ON_HEALTH_CHANGED, (
            new_health as i16,
            old_health as i16,
            attacker_id,
            AttackReason::Fire as u8,
            -1,
        ));

        let killed = new_health == 0;
        info!(
            battle = %ctx.me(),
            %entity_id,
            attacker = %attacker_id,
            "Burnt a vehicle: {damage}, {old_health} -> {new_health}{}",
            if killed { ", destroyed" } else { "" },
        );

        self.efficiency.took_from_fire(attacker_id, damage, now);
        if killed {
            self.mark_destroyed(ctx, arenas, attacker_id, AttackReason::Fire);
        }

        Some(Burn { attacker_id, damage })

    }

    /// Show the clients it taking a shell's damage: from a shot, one hit point, its segment
    /// encoded over the hit part's `bounds`, its params as `HitParamsEncoder` encodes them,
    /// its hit effect as its context, which the clients play the impact from once, or from
    /// an explosion beside it, its center; and the damage, also as a fraction of its
    /// maximum health out of 255. Then, when it took damage, its new health, and its ammo
    /// bay exploding once the shell destroyed it.
    fn show_damage(&self, ctx: &mut Ctx<Battle>, shot: &Shot, impact: &ShellImpact, bounds: [Vec3; 2], damage: &Damage) {

        let def = &shot.def;
        let damage_factor = (damage.amount * 255 / damage.max_health.max(1)).clamp(0, 255) as u8;
        if impact.is_beside() {
            ctx.call(self.entity, Self::SHOW_DAMAGE_FROM_EXPLOSION, (
                damage.shooter_id,
                shot.end,
                def.effects_index,
                damage.amount as i32,
                damage_factor,
                shot.installation as u8,
            ));
        } else {
            ctx.call(self.entity, Self::SHOW_DAMAGE_FROM_SHOT, (
                damage.shooter_id,
                vec![HitPoint::of_impact(shot, impact, bounds)],
                def.effects_index,
                def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS),
                damage.amount as i32,
                damage_factor,
                0, // The last material is not a shield.
                shot.end_velocity.length(),
                shot.installation as u8,
            ));
        }

        if damage.amount == 0 {
            return;
        }

        let new_health = if damage.ammo_bay_exploded { AMMO_BAY_DESTROYED_HEALTH } else { damage.new_health as i16 };
        ctx.set(self.entity, Self::HEALTH, new_health);
        // No extended reason.
        ctx.call(self.entity, Self::ON_HEALTH_CHANGED, (
            new_health,
            damage.old_health as i16,
            damage.shooter_id,
            AttackReason::Shot as u8,
            -1,
        ));

        if damage.ammo_bay_exploded {
            ctx.call(self.entity, Self::SHOW_AMMO_BAY_EFFECT, (AMMO_BAY_POWDER_EXPLOSION, AMMO_BAY_FIREBALL_VOLUME, 0.0));
        }

    }

    /// A shell left this damage sticker on it, which every client keeps showing: appended
    /// to its stickers, or, once it has [`MAX_DAMAGE_STICKERS`], in place of its oldest
    /// one. Its clients get that sticker only, as the real server sends them, a slice
    /// appending it or a nested update replacing one.
    fn add_sticker(&mut self, ctx: &mut Ctx<Battle>, sticker: HitPoint) {

        if self.stickers < MAX_DAMAGE_STICKERS {
            self.stickers += 1;
            ctx.push(self.entity, Self::DAMAGE_STICKERS, sticker);
            return;
        }

        let index = self.oldest_sticker;
        self.oldest_sticker = (index + 1) % MAX_DAMAGE_STICKERS;
        ctx.set(self.entity, Self::DAMAGE_STICKERS.at(index), sticker);

    }

    /// Every client lists it destroyed by a shot, by whom, see [`Self::mark_destroyed`].
    pub fn mark_killed(
        &mut self,
        ctx: &mut Ctx<Battle>,
        arenas: impl Iterator<Item = EntityRef<Arena>>,
        killer_id: EntityId,
    ) {
        self.mark_destroyed(ctx, arenas, killer_id, AttackReason::Shot);
    }

    /// Every client lists it destroyed, by whom and why, in its `vehiclesInfo` entry, on
    /// each of these: the entry's changes apply once its generation changes too. Its own client's postmortem tells it too, see
    /// [`VehicleEfficiency::destroyed`].
    fn mark_destroyed(
        &mut self,
        ctx: &mut Ctx<Battle>,
        arenas: impl Iterator<Item = EntityRef<Arena>>,
        killer_id: EntityId,
        reason: AttackReason,
    ) {

        self.efficiency.destroyed(killer_id, reason);
        let info = &mut self.info;
        let death = DeathInfo {
            victimID: info.vehicleID,
            killerID: killer_id,
            reasonID: reason as i8,
            equipmentID: 0,
            numVehiclesAffected: 0,
        };
        info.deathInfo = Some(death.clone());
        info.isAlive = false;
        info.__generation += 1;
        let entry = AvatarVehiclesInfo::VEHICLES_INFO.at(self.info_index as usize);
        for arena in arenas {
            ctx.set(arena, entry.field(VehicleInfo::DEATH_INFO), Some(death.clone()));
            ctx.set(arena, entry.field(VehicleInfo::IS_ALIVE), false);
            ctx.set(arena, entry.field(VehicleInfo::GENERATION), info.__generation);
        }

        // A wreck's crew is no longer stunned, nor does it burn, nor its gun shoot on.
        if self.stun.take().is_some() {
            ctx.set(self.entity, Self::STUN_INFO, 0.0);
        }
        
        if ctx.is_component_shown::<VehicleFire>(self.entity) {
            ctx.remove_component::<VehicleFire>(self.entity);
        }

        if let Some(mut auto_shoot) = ctx.component::<AutoShootGun>(self.entity) {
            auto_shoot.destroyed(ctx, self.entity);
        }

    }

    /// It destroyed an enemy, `target_id`: its client is told, see
    /// [`VehicleEfficiency::killed`], and every client counts it one more kill, which
    /// their scoreboard shows, in its `vehiclesInfo` entry, on each of these.
    pub fn count_kill(
        &mut self,
        ctx: &mut Ctx<Battle>,
        arenas: impl Iterator<Item = EntityRef<Arena>>,
        target_id: EntityId,
    ) {

        self.efficiency.killed(target_id);

        let info = &mut self.info;
        info.frags += 1;
        info.__generation += 1;
        let entry = AvatarVehiclesInfo::VEHICLES_INFO.at(self.info_index as usize);
        for arena in arenas {
            ctx.set(arena, entry.field(VehicleInfo::FRAGS), info.frags);
            ctx.set(arena, entry.field(VehicleInfo::GENERATION), info.__generation);
        }

    }

    /// Show it on the minimap of the client of this `arena`, at this position in
    /// the world, or no longer: the client shows there the vehicles it knows of beyond
    /// its view area, which it has no entity of. The entry's change applies once its
    /// generation is set again, to the same.
    pub fn show_on_minimap(
        &self,
        ctx: &mut Ctx<Battle>,
        arena: EntityRef<Arena>,
        position: Option<Vec3>,
    ) {

        let position = position.map_or(NONE_POSITION, |position| [position.x as i16, position.z as i16]);
        let entry = AvatarVehiclesInfo::VEHICLES_INFO.at(self.info_index as usize);

        ctx.set(arena, entry.field(VehicleInfo::POSITION), position);
        ctx.set(arena, entry.field(VehicleInfo::GENERATION), self.info.__generation);

    }

}

/// How a vehicle is in its space as it starts there: seen only by the clients it is shown to,
/// controlled by its driver's avatar, if any.
fn vehicle_init(start: TeamStart, controlled_by: Option<EntityRef<AnyEntity>>) -> EntityInit {
    EntityInit {
        position: start.position,
        direction: start.direction,
        alias: true,
        controlled_by,
        visibility: Visibility::Interest,
        ..EntityInit::default()
    }
}

/// A shell's damage, varied by up to [`DAMAGE_SPREAD`] either way.
fn spread_damage(damage: f32) -> i64 {
    use rand::Rng;
    if damage <= 0.0 {
        return 0;
    }
    (damage * rand::thread_rng().gen_range(1.0 - DAMAGE_SPREAD..=1.0 + DAMAGE_SPREAD)).round() as i64
}

/// The colour of a module or a crew member of this kind in the debug drawing, see
/// [`Vehicle::debug_draw_modules`].
fn debug_module_color(kind: VehicleModuleKind) -> Vec4 {
    match kind {
        VehicleModuleKind::LeftTrack |
        VehicleModuleKind::RightTrack |
        VehicleModuleKind::OuterLeftTrack |
        VehicleModuleKind::OuterRightTrack |
        VehicleModuleKind::Gun |
        VehicleModuleKind::Optics => DEBUG_EXTERNAL,
        VehicleModuleKind::Engine |
        VehicleModuleKind::Transmission => DEBUG_ENGINE,
        VehicleModuleKind::AmmoBay => DEBUG_AMMO_BAY,
        VehicleModuleKind::FuelTank => DEBUG_FUEL_TANK,
        VehicleModuleKind::Radio |
        VehicleModuleKind::TurretRotator => DEBUG_EQUIPMENT,
        VehicleModuleKind::Commander |
        VehicleModuleKind::Driver |
        VehicleModuleKind::Gunner1 |
        VehicleModuleKind::Gunner2 |
        VehicleModuleKind::Loader1 |
        VehicleModuleKind::Loader2 |
        VehicleModuleKind::Radioman1 |
        VehicleModuleKind::Radioman2 => DEBUG_CREW,
    }
}

/// A shell's damage to a vehicle.
struct Damage {
    /// The vehicle that fired the shell.
    shooter_id: EntityId,
    /// How much health the shell took, after its spread.
    amount: i64,
    /// The vehicle's health in full, which the client shows the damage as a share of.
    max_health: i64,
    /// The vehicle's health before the shell.
    old_health: i64,
    /// The vehicle's health after it.
    new_health: i64,
    /// Whether the shell had its ammo bay explode: it is shown so, its health special.
    ammo_bay_exploded: bool,
}

/// What a vehicle on fire took of it, see [`Vehicle::burn`].
pub struct Burn {
    /// The vehicle whose shell started the fire.
    pub attacker_id: EntityId,
    /// The damage it took.
    pub damage: i64,
}

/// What a shell did to a vehicle's modules, see [`Vehicle::damage_modules`].
pub struct ModuleDamage {
    /// What its shooter learns of it.
    pub flags: VehicleHitFlags,
    /// Whether it had its ammo bay explode, which destroys it.
    pub ammo_bay_exploded: bool,
    /// The module that it set on fire, if it did, its vehicle then burning if it survives.
    pub burning_module: Option<VehicleModuleKind>,
    /// What it did to each that it met, one line each, to be debugged: none unless the shells are drawn.
    pub trace: Vec<String>,
}

/// A line of [`ModuleDamage::trace`]: a module that a shell met, its damage to it before its spread, and what came of
/// it, `result`.
fn debug_module_hit(module_hit: &ModuleHit, result: &str) -> String {
    format!("Met the {}: {:.0} damage, {result}", module_hit.kind.name(), module_hit.damage)
}

/// What came of a shell meeting a module, see [`debug_module_hit`]: its `roll` and the module's `chance` to be damaged,
/// both from 0 to 1, none if shells don't damage it, and the `damage` it took if they do.
fn debug_module_draw(draw: ModuleHitDraw, roll: f32, chance: Option<f32>, damage: f32) -> String {

    let Some(chance) = chance else {
        return "which it never takes".to_string();
    };

    let result = match draw {
        ModuleHitDraw::Damages => format!("took {damage:.0}"),
        ModuleHitDraw::Misses => "missed".to_string(),
        ModuleHitDraw::Stops => "missed and stopped".to_string(),
    };
    format!("rolled {:.0} for under {:.0}: {result}", roll * 100.0, chance * 100.0)

}

script_dict! {
    /// `PUBLIC_VEHICLE_INFO`: what every client knows of a vehicle.
    #[derive(Debug, Clone)]
    pub struct PublicVehicleInfo {
        /// Its player's name.
        pub name: String,
        /// Its descriptor.
        pub compDescr: Bytes,
        /// Its outfit's descriptor.
        pub outfit: Bytes,
        /// How much of its outfit is shown.
        pub outfitLevel: u8,
        /// Its index among its player's.
        pub index: u16,
        /// Its team.
        pub team: u8,
        /// The prebattle or platoon it is of, 0 for none.
        pub prebattleID: EntityId,
        /// How many marks of excellence its gun has.
        pub marksOnGun: u8,
        /// The group each of its crew is of.
        pub crewGroups: Vec<u16>,
        /// Its commander's skin, 0 for none.
        pub commanderSkinID: u16,
        /// Its health in full.
        pub maxHealth: u16,
        /// Its respawn.
        pub respawnID: u32,
        /// How many it destroyed in a Steel Hunter battle.
        pub stFrags: u32,
    }
}

impl PublicVehicleInfo {

    /// That of a vehicle of the given name, descriptor, team, health and crew size: no
    /// camouflage, marks, crew skins nor frags.
    pub fn new(name: String, descr: &[u8], team: Team, max_health: u16, crew: usize) -> Self {
        Self {
            name,
            compDescr: Bytes(descr.to_vec()),
            outfit: Bytes::default(),
            outfitLevel: 0,
            index: 0,
            team: team as u8,
            prebattleID: EntityId(0),
            marksOnGun: 0,
            crewGroups: vec![0; crew],
            commanderSkinID: 0,
            maxHealth: max_health,
            respawnID: 0,
            stFrags: 0,
        }
    }

}

script_dict! {
    /// `BATTLE_DOG_TAG`: the dog tag a vehicle's player shows, and its default one.
    #[derive(Debug, Clone)]
    pub struct BattleDogTag {
        /// The one it shows.
        pub dogTag: DogTag,
        /// Its default one.
        pub defaultDogTag: DogTag,
        /// Whether who destroys it is shown it.
        pub showDogTagToKiller: bool,
    }
}

script_dict! {
    /// `DOG_TAG`: a dog tag, as its components.
    #[derive(Debug, Clone)]
    pub struct DogTag {
        /// Its components.
        pub components: Vec<DogTagComponent>,
    }
}

impl DogTag {

    /// The default one, of [`DEFAULT_DOG_TAG`]'s components.
    pub fn default_one() -> Self {
        Self {
            components: DEFAULT_DOG_TAG.iter()
                .map(|&(id, grade)| DogTagComponent { id, progress: 0.0, grade })
                .collect(),
        }
    }

}

script_dict! {
    /// `DOG_TAG_COMPONENT`: a dog tag's background, engraving or badge.
    #[derive(Debug, Clone)]
    pub struct DogTagComponent {
        /// Its id.
        pub id: i32,
        /// How far it is toward its next grade.
        pub progress: f32,
        /// Its grade.
        pub grade: i8,
    }
}

script_dict! {
    /// `PERK_EFFECTS`: the equipment the vehicle's perks affect.
    #[derive(Debug, Clone, Default)]
    pub struct PerkEffects {
        /// The equipment's descriptors.
        pub equipment: Vec<Bytes>,
    }
}

script_dict! {
    /// `OWN_VEHICLE_POSITION`: where the server last placed the vehicle, for its client.
    #[derive(Debug, Clone)]
    pub struct OwnVehiclePosition {
        /// Where it is.
        pub position: Vec3,
        /// Its yaw, pitch and roll, in radians.
        pub direction: Vec3,
        /// Its speed, in m/s.
        pub speed: f32,
        /// How fast it turns, in radians per second.
        pub rotationSpeed: f32,
    }
}

