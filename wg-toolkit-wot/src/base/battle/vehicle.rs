//! A vehicle of a battle, whoever drives it: created as a player's or a bot's, shown to
//! the clients as it moves, firing and reloading, its settings changed by the client
//! driving it, and taking damage.

use std::f32::consts::PI;
use std::sync::Arc;
use std::io;

use tracing::{debug, info, warn};
use glam::Vec3;

use wgtk::app::entity::{Audience, Bytes, Component, ComponentKey, Entity, EntityId, EntityKey, PathStep, Pickle};
use wgtk::app::base::{self, ClientKey, EntityInit, SpaceKey, Visibility};
use wgtk::pickle::Value as PickleValue;
use wgtk::db::AccountId;

use crate::base::{
    ammo_list, gun_reload_time, targeting_info, vehicle_health_info, vehicle_settings, VehicleLoadout,
    VehicleSettingCode, NO_PREFAB_EFFECTS,
};
use crate::game::item_def::{
    AimingDef, GeneralWheels, MobilityDef, PillboxSiegeDef, SecondaryGunKind, ShotDef, SiegeDef, StunEffects, VehicleDef,
    VisionDef,
};
use crate::base::ballistics::stationary_reload::{GunStationaryReload, StationaryReloadState};
use crate::base::ballistics::charge_shot::{ChargeShotFlags, CHARGE_SHOT_PUBLIC_FLAGS};
use crate::base::physics::{GunAim, Hull, HullThrust, Vehicle, VehicleId, World};
use crate::base::ballistics::shot::{GunInstallation, Shot, ShotTarget};
use crate::base::ballistics::dual::{DualGun, DualGunChargerStatus};
use crate::base::ballistics::overheat_stack::GunOverheatStacks;
use crate::base::ballistics::accuracy_stack::GunAccuracyStacks;
use crate::base::ballistics::low_charge_shot::GunLowChargeShot;
use crate::game::collision::{VehicleCollision, VehiclePart};
use crate::base::ballistics::propellant_gun::GunPropellant;
use crate::base::ballistics::secondary_gun::SecondaryGun;
use crate::game::item_descr::IntCompactDescr;
use crate::base::ballistics::heat::GunHeat;
use crate::base::garage::player::Player;
use crate::base::ballistics::gun::Gun;
use crate::game::schema;

use super::designator::{TargetDesignator, TargetDesignatorMark};
use super::efficiency::{AttackReason, VehicleEfficiency};
use super::scanner::{InfraredScanner, ScanSector};
use super::rocket::RocketBoosters;
use super::nitro::LiquidBoosters;
use super::spawn::TeamStart;
use super::fury::BattleFury;
use super::hit::ShellHit;
use super::view_delay;
use super::team::Team;
use super::bot::Bot;


/// The most gun installations a vehicle has: its gun, and a secondary one.
const GUN_INSTALLATIONS: usize = 2;

/// The slots of a vehicle that its guns' prefabs go into, by gun installation: the
/// client's `getPartSlotNameByIndex`, its main gun's then its secondary one's.
const GUN_SLOTS: [&str; GUN_INSTALLATIONS] = ["gun", "gun1"];

/// How many network ids a vehicle's gun prefab takes: its gun slot's, its root's, and its
/// `normal` child's, the root's next one, as the client numbers a prefab's replicable
/// objects. Every gun prefab of the game holds these two only, its damaged and critical
/// states none, its secondary guns' too.
const GUN_PREFAB_IDS: u32 = 3;

/// The hull slot staged jet boosters' prefab goes into: `slotPrefabs/rocket_joint`.
const ROCKETS_SLOT: &str = "rocket_joint";

/// How many network ids staged jet boosters' prefab takes: its slot's, its root's, its
/// `normal` child's, which their component belongs to, then its `right_rocket` and
/// `left_rocket`, active while they burn, the root's next ones, as the client numbers a
/// prefab's replicable objects.
const ROCKETS_PREFAB_IDS: u32 = 5;

/// The first network id of staged jet boosters' prefabs, past every gun prefab's: our
/// choice.
const ROCKETS_FIRST_ID: u32 = 0x0100_0000;

/// The fastest a wheel rolls as `wheelsScroll` packs it, in m/s, either way.
const WHEEL_SCROLL_MAX: f32 = 25.0;

/// The client's `SERVER_TICK_LENGTH`, in seconds: a gun temperature's `directionFactor`
/// is its change over one.
const SERVER_TICK_LENGTH: f32 = 0.1;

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
const MOVING_SPEED: f32 = 0.1;

/// How long a vehicle is easier to see after it fired, in seconds. Our choice, about
/// how long the game's shows a shooter.
const SHOT_REVEAL_TIME: f64 = 3.0;

/// How much a shell's damage varies, either way, as a share of it.
const DAMAGE_SPREAD: f32 = 0.25;

/// How long a vehicle burns after its last hit, in seconds.
const FIRE_DURATION: f64 = 5.0;

/// `SPECIAL_VEHICLE_HEALTH.AMMO_BAY_DESTROYED`: the health a vehicle destroyed by its
/// ammo bay is shown with, which its clients show it burnt out from.
const AMMO_BAY_DESTROYED_HEALTH: i16 = -5;

/// `AMMOBAY_DESTRUCTION_MODE.POWDER_EXPLOSION`: an ammo bay's powder exploding.
const AMMO_BAY_POWDER_EXPLOSION: u8 = 1;

/// The fireball of a vehicle's ammo bay exploding, its `showAmmoBayEffect` volume: under
/// the common `miscParams/explosionCandleVolumes`' first, the clients play its
/// `explosion` effect. Our choice.
const AMMO_BAY_FIREBALL_VOLUME: f32 = 0.0;

/// The most damage stickers a vehicle keeps, see [`BattleVehicle::stick`]: past it, each
/// new one replaces its oldest. Our choice, for a vehicle hit all over to show it.
const MAX_DAMAGE_STICKERS: usize = 128;

/// How long after the enemies start spotting a vehicle its commander's sixth sense
/// lights, in seconds: `commander_sixthSense`'s `delay` in `tankmen/tankmen.xml`, a skill
/// every commander has.
const SIXTH_SENSE_DELAY: f64 = 3.0;
/// `DIRECT_DETECTION_TYPE.RAYTRACE`: spotted in sight, which the sixth sense lights for.
const DETECTION_RAYTRACE: i16 = 0;

/// How long a vehicle lasts under water, its turret's ring under the surface, before it
/// drowns, in seconds. Our choice, as the game is said to: no capture has one drowning.
const DROWN_TIME: f64 = 10.0;

/// The `position` of a `vehiclesInfo` entry its client's minimap doesn't show:
/// `ClientArena.NONE_POSITION`.
const NONE_POSITION: [i16; 2] = [i16::MIN; 2];

/// The first shot id of the first bot, of the next one twice that, and so on, apart from
/// the player's.
const BOT_FIRST_SHOT_ID: i32 = 1_000_000;

/// The `quickShellChangerFactor` of a vehicle, as captured: how much faster it changes
/// shells, from its crew and equipment.
const QUICK_SHELL_CHANGER_FACTOR: f32 = 0.268;

/// How far off its stationary reload's fixed angles a gun points, in radians, for its
/// turret to count as fixed there, see [`BattleVehicle::step_stationary_reload`]. Our
/// choice.
const STATIONARY_FIX_TOLERANCE: f32 = 0.5f32.to_radians();

/// The default dog tag's components, as captured: their ids and grades.
const DEFAULT_DOG_TAG: [(i32, i8); 2] = [(300, 9), (66, 0)];

/// Where a vehicle is in switching its siege mode, numbered as the clients know it,
/// `VEHICLE_SIEGE_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiegeState {
    /// Out of its siege mode.
    Disabled = 0,
    /// Switching to its siege mode, or to its pillbox mode.
    SwitchingOn = 1,
    /// In its siege mode.
    Enabled = 2,
    /// Switching out of its siege mode, or out of its pillbox mode.
    SwitchingOff = 3,
    /// In its pillbox mode.
    PillboxEnabled = 4,
}

/// A mode a vehicle with a siege mode is in, or switches to, numbered as the clients
/// know its steady `VEHICLE_SIEGE_STATE`s, in their order: switching to a later one
/// switches on, to an earlier one off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SiegeMode {
    /// Driving, out of its siege mode.
    Drive = 0,
    /// In its siege mode.
    Siege = 2,
    /// In its pillbox mode, see [`PillboxSiegeDef`].
    Pillbox = 4,
}

/// How near a vehicle is to drowning, numbered as the clients know it,
/// `DROWN_WARNING_LEVEL`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrownLevel {
    /// Out of water: no countdown.
    Safe = 0,
    /// Under water: its countdown to drowning.
    Danger = 2,
}

/// How a client creates a replicated game object, numbered as it knows it,
/// `cgf_network.RecreateMethod`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrefabRecreateMethod {
    /// Created as the root of its prefab.
    Root = 1,
    /// Found among its parent's prefab's objects.
    Child = 2,
}

/// `SHELL_PARAMS_SWITCHER_STATE`: where a shell switcher is, its shells as its siege
/// mode has them, whose state it follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellSwitcherState {
    /// Its shells are their own, out of siege mode.
    NotCharged = 0,
    /// Its shells are calibrated, in siege mode.
    Charged = 1,
    /// It switches back to their own, switching out of siege mode.
    SwitchingOff = 2,
    /// It calibrates them, switching to siege mode.
    SwitchingOn = 3,
}


/// A vehicle of a battle, whoever drives it, with its entry in `vehiclesInfo`.
#[derive(Debug)]
pub struct BattleVehicle {
    /// Its entity, which the clients see it as.
    pub entity: EntityKey<schema::Vehicle>,
    /// Its team, one of the battle's `TEAMS`.
    pub team: Team,
    /// Its `vehiclesInfo` entry.
    pub info: schema::VehicleInfo,
    /// Its entry's index in `vehiclesInfo`, which a kill updates.
    pub info_index: u32,
    /// Who drives it.
    pub driver: Driver,
    /// The vehicle the server simulates, in the battle's world.
    pub id: VehicleId,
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
    /// it and where they didn't, [`MAX_DAMAGE_STICKERS`] at most, see [`Self::stick`].
    stickers: usize,
    /// The index of its oldest damage sticker, which its next one replaces once it has
    /// [`MAX_DAMAGE_STICKERS`].
    oldest_sticker: usize,
    /// Its fire, with the game time it goes out at, see [`FIRE_DURATION`].
    fire: Option<(ComponentKey<schema::Fire>, f64)>,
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
    /// Its rocket boosters, if it has some.
    boosters: Option<RocketBoosters>,
    /// Its liquid fuel boosters, if it has some: a BZ-79's.
    liquid_boosters: Option<LiquidBoosters>,
    /// Its staged jet boosters' replicated rockets, if it has some.
    replicated_rockets: Option<ReplicatedRockets>,
    /// Its infrared scanner, if it has one: a WZ-219's.
    scanner: Option<InfraredScanner>,
    /// Its laser target designator, if it has one: a Borkenkäfer's.
    designator: Option<TargetDesignator>,
    /// Its mark by an enemy designator's shot, which hit it spotted, while it lasts.
    designator_mark: Option<TargetDesignatorMark>,
    /// The game time its enemies stop being shown where an enemy designator's shot hit
    /// it hidden, while they are shown it.
    unspotted_until: Option<f64>,
    /// Its component of the enemy designators' shots that hit it, once one did, which
    /// every client shows its mark from, and its own client its warning.
    designator_target: Option<ComponentKey<schema::TargetDesignatorTargetController>>,
    /// Its semi-automatic loading, if it has one: a T803's.
    fury: Option<BattleFury>,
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
/// `/boost`, see [`BattleVehicle::set_mobility_factors`].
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

/// A vehicle's crew's stun, see [`BattleVehicle::stun`].
#[derive(Debug, Clone)]
struct CrewStun {
    /// The game time it ends at.
    until: f64,
    /// Its share of the full stun's effect.
    effect: f32,
    /// What the full stun does.
    effects: StunEffects,
}

/// A vehicle's siege mode, see [`SiegeDef`], how it moves and aims out of it, and where
/// it is in switching it.
#[derive(Debug, Clone)]
struct Siege {
    /// How it moves and aims in siege mode, and how switching goes.
    def: SiegeDef,
    /// How it moves out of siege mode.
    default_mobility_def: MobilityDef,
    /// How it aims out of siege mode.
    default_aiming_def: AimingDef,
    /// The mode it is in, the one it switched from while it switches.
    mode: SiegeMode,
    /// The mode it switches to, its mode while it doesn't switch.
    next_mode: SiegeMode,
    /// How long its last switching took, in seconds.
    switch_time: f32,
    /// The game time it ends switching at.
    until: f64,
    /// Its gun's shells out of siege mode.
    default_shot_defs: Vec<ShotDef>,
    /// The game time its gun last fired in siege mode at, 0 before it does: a shell
    /// switcher's last calibrated shell.
    last_siege_shot: f64,
}

impl Siege {

    /// The siege mode of this definition, out of it, moving as `default_mobility_def`,
    /// aiming as `default_aiming_def` and firing `default_shot_defs` out of it.
    fn new(
        def: SiegeDef,
        default_mobility_def: MobilityDef,
        default_aiming_def: AimingDef,
        default_shot_defs: Vec<ShotDef>,
    ) -> Self {
        Self {
            def,
            default_mobility_def,
            default_aiming_def,
            mode: SiegeMode::Drive,
            next_mode: SiegeMode::Drive,
            switch_time: 0.0,
            until: 0.0,
            default_shot_defs,
            last_siege_shot: 0.0,
        }
    }

    /// Where it is in switching, as its clients know it: switching on to a later mode,
    /// off to an earlier one.
    fn state(&self) -> SiegeState {
        if self.mode == self.next_mode {
            match self.mode {
                SiegeMode::Drive => SiegeState::Disabled,
                SiegeMode::Siege => SiegeState::Enabled,
                SiegeMode::Pillbox => SiegeState::PillboxEnabled,
            }
        } else if self.next_mode > self.mode {
            SiegeState::SwitchingOn
        } else {
            SiegeState::SwitchingOff
        }
    }

    /// Whether it is in its siege mode or its pillbox mode, not switching.
    fn sieged(&self) -> bool {
        self.mode == self.next_mode && self.mode != SiegeMode::Drive
    }

    /// How long switching from its mode to the given one takes, in seconds: its pillbox
    /// mode's own times from and to it, see [`PillboxSiegeDef`].
    fn switch_time_to(&self, mode: SiegeMode) -> f32 {
        let pillbox_def = self.def.pillbox_def.as_ref();
        match (self.mode, mode) {
            (SiegeMode::Drive, SiegeMode::Pillbox) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.drive_to_pillbox),
            (SiegeMode::Siege, SiegeMode::Pillbox) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.siege_to_pillbox),
            (SiegeMode::Pillbox, SiegeMode::Siege) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.pillbox_to_siege),
            (SiegeMode::Pillbox, SiegeMode::Drive) => pillbox_def.map_or(0.0, |pillbox_def| pillbox_def.pillbox_to_drive),
            (_, SiegeMode::Siege) => self.def.switch_on,
            (_, SiegeMode::Drive) => self.def.switch_off,
            (SiegeMode::Pillbox, SiegeMode::Pillbox) => 0.0,
        }
    }

    /// The pillbox mode's definition, while it is in it.
    fn pillbox_def(&self) -> Option<&PillboxSiegeDef> {
        self.def.pillbox_def.as_ref().filter(|_| self.sieged() && self.mode == SiegeMode::Pillbox)
    }

    /// The mode it is in and the one it switches to, as all clients show a pillbox
    /// siege mode.
    fn pillbox_public_status(&self) -> schema::PillboxSiegePublicStatus {
        schema::PillboxSiegePublicStatus {
            state: self.mode as u8,
            nextState: self.next_mode as u8,
        }
    }

    /// How long its switching takes, as its own client shows a pillbox siege mode, none
    /// while it doesn't switch.
    fn pillbox_status(&self) -> Option<schema::PillboxSiegeStatus> {
        (self.mode != self.next_mode).then(|| schema::PillboxSiegeStatus {
            baseTime: self.switch_time,
            endTime: self.until as f32,
        })
    }

    /// Where its shell switcher is, as its clients show it: its state follows its
    /// siege mode's, ending at the game time its switching does, 0 while it doesn't
    /// switch.
    fn switcher_status(&self) -> schema::ShellParamsSwitcherStatus {

        let (state, switching) = match self.state() {
            SiegeState::SwitchingOn => (ShellSwitcherState::SwitchingOn, true),
            SiegeState::Enabled |
            SiegeState::PillboxEnabled => (ShellSwitcherState::Charged, false),
            SiegeState::SwitchingOff => (ShellSwitcherState::SwitchingOff, true),
            SiegeState::Disabled => (ShellSwitcherState::NotCharged, false),
        };

        schema::ShellParamsSwitcherStatus {
            state: state as u8,
            endTime: if switching { self.until as f32 } else { 0.0 },
        }

    }

    /// Whether its shells are calibrated, in siege mode, and when it last fired one, as
    /// all clients show its gun.
    fn switcher_public_status(&self) -> schema::ShellParamsSwitcherPublicStatus {
        schema::ShellParamsSwitcherPublicStatus {
            isActive: self.sieged(),
            lastActiveShotTimestamp: self.last_siege_shot as f32,
        }
    }

}

/// Who drives a vehicle: its controls and its aim.
#[derive(Debug)]
pub enum Driver {
    /// A client of the battle, through its avatar's and the vehicle's cell methods.
    Client(ClientDriver),
    /// The server, see [`Bot`].
    Bot(Bot),
    /// Nobody: the client driving it left the battle, and it stands where it stopped.
    Nobody,
}

/// The client driving a vehicle, and what only it knows of it, once it has it, see
/// [`BattleVehicle::enter`].
#[derive(Debug)]
pub struct ClientDriver {
    /// The client, which calls the vehicle's and its avatar's cell methods.
    client: ClientKey,
    /// Its avatar, which the vehicle belongs to.
    avatar: EntityKey<schema::Avatar>,
    /// The vehicle's component of what only its driver knows of it: its gun, its ammo,
    /// its view range.
    own_vehicle: Option<ComponentKey<schema::OwnVehicle>>,
    /// The vehicle's component of where the server has its gun aim, its server reticle.
    gun_marker: Option<ComponentKey<schema::GunMarkerComponent>>,
    /// The vehicle's component of its automatic gun, which the client fires it through,
    /// and every client shows it shoot from.
    auto_shoot: Option<ComponentKey<schema::AutoShootGunController>>,
    /// The vehicle's component of its gun's temperature, for a gun that heats as it
    /// fires, which every client shows it hot from.
    temperature_gun: Option<ComponentKey<schema::TemperatureGunController>>,
    /// The vehicle's component of whether its gun is overheated, for one that
    /// overheats: the client fires it not while it is.
    overheat_gun: Option<ComponentKey<schema::OverheatGunComponent>>,
    /// The vehicle's component of its gun's two accuracies, for a gun that has them,
    /// which every client draws its reticles from.
    dual_accuracy: Option<ComponentKey<schema::DualAccuracy>>,
    /// The vehicle's component of its burst, for a gun firing it only once charged,
    /// which every client shows its charges from, and its client fires it from.
    chargeable_burst: Option<ComponentKey<schema::ChargeableBurstComponent>>,
    /// The vehicle's component of its shot heating up, for one whose shot does, which
    /// the client starts it through, and every client shows it from.
    charge_shot: Option<ComponentKey<schema::ChargeShotComponent>>,
    /// Its charge shot's private state last sent, sent again only once it changes.
    charge_shot_state: Option<(ChargeShotFlags, u8)>,
    /// The vehicle's component of its surge, for one hurrying its magazine's shell
    /// loading on demand, which the client spends its charges through, and every client
    /// shows them from.
    auto_reload_surge: Option<ComponentKey<schema::AutoreloaderSurgeController>>,
    /// Its surge's state last sent, sent again only once it changes.
    auto_reload_surge_state: Option<schema::AutoreloaderSurgeState>,
    /// The vehicle's component of its accuracy levels, for one more accurate the longer
    /// it stays slow, which every client shows them from.
    accuracy_stacks: Option<ComponentKey<schema::AccuracyStacksController>>,
    /// The vehicle's component of its heated shot, for one whose shot heats up the
    /// longer it stays slow, which every client shows it from.
    overheat_stacks: Option<ComponentKey<schema::OverheatStacksController>>,
    /// The vehicle's component of its stationary reload, for one whose magazine reloads
    /// only with its turret locked, which every client shows it from.
    stationary_reload: Option<ComponentKey<schema::StationaryReloadController>>,
    /// The vehicle's component of its last shell, for one whose magazine reloads whole
    /// while it holds it, which the client fires it from.
    extra_shot_clip: Option<ComponentKey<schema::ExtraShotClipComponent>>,
    /// The vehicle's component of its gun's charge, for one whose charge boosts its
    /// shells' damage, which the client switches its limit through, and every client
    /// shows it from.
    propellant_gun: Option<ComponentKey<schema::PropellantGunController>>,
    /// Its gun's charge's status last sent, sent again only once it changes.
    propellant_gun_status: Option<schema::PropellantGunStatus>,
    /// The vehicle's component of its gun's coaxial rocket launcher, for one that has
    /// one, which the client launches its rocket through, and every client shows it
    /// from.
    rocket_launcher: Option<ComponentKey<schema::AuxiliaryRocketLauncherComponent>>,
    /// The vehicle's component of its gun's support weapon, for one that has one, which
    /// the client fires its burst through, and every client shows it from.
    support_weapon: Option<ComponentKey<schema::SupportWeaponComponent>>,
    /// The vehicle's component of its secondary gun, its rocket launcher's or its
    /// support weapon's, which every client shows it firing from.
    secondary_gun: Option<ComponentKey<schema::SecondaryGunComponent>>,
    /// The vehicle's component of its low-charge shot, for one whose gun fires early
    /// during its reload, which the client fires it from.
    low_charge_shot: Option<ComponentKey<schema::LowChargeShotController>>,
    /// The vehicle's component of how its gun firing early shows, which every client
    /// shows it from.
    low_charge_shot_public: Option<ComponentKey<schema::LowChargeShotPublicController>>,
    /// The vehicle's component of its shell switcher, for one whose siege mode
    /// calibrates its shells, which every client shows it from.
    shell_switcher: Option<ComponentKey<schema::ShellParamsSwitcherController>>,
    /// The vehicle's component of its siege modes, for one with a pillbox mode, which
    /// the client switches them through, and every client shows them from.
    pillbox_siege: Option<ComponentKey<schema::PillboxSiegeComponent>>,
    /// The vehicle's component of its rocket boosters, for one that has some, which the
    /// client lights them through, and every client shows them from.
    rocket_acceleration: Option<ComponentKey<schema::RocketAccelerationController>>,
    /// The vehicle's component of its staged jet boosters, for one that has some, which
    /// the client lights them through, and every client shows them and their rockets
    /// from.
    staged_jet_boosters: Option<ComponentKey<schema::StagedJetBoostersController>>,
    /// The vehicle's component of its liquid fuel boosters, for one that has some,
    /// which the client lights them and puts them out through, and every client shows
    /// them from.
    rechargeable_nitro: Option<ComponentKey<schema::RechargeableNitroController>>,
    /// The vehicle's component of its infrared scanner, for one that has one, which
    /// the client switches it on and off through, and every client shows it from.
    sight_pointer: Option<ComponentKey<schema::SightPointerComponent>>,
    /// The vehicle's component of its laser target designator, for one that has one,
    /// which the client switches it on through, and every client shows it from.
    target_designator: Option<ComponentKey<schema::TargetDesignatorController>>,
    /// Whether the vehicle was within an enemy infrared scanner's sector as its client
    /// was last told.
    scanned: bool,
    /// The vehicle's component of its semi-automatic loading, for one that has it,
    /// which every client shows its level from.
    battle_fury: Option<ComponentKey<schema::BattleFuryController>>,
    /// The avatar's `ownVehicleGear` last sent, sent again only once it changes.
    engine_gear: Option<u8>,
    /// The avatar's `ownVehicleHullAimingPitchPacked` last sent, its hull's tilt, sent
    /// again only once it changes.
    hull_tilt: Option<u16>,
    /// Since when, in game time, the enemies spot the vehicle, while they do, and whether
    /// its sixth sense lit since, see [`ClientDriver::sense`].
    observed: Option<(f64, bool)>,
}

impl BattleVehicle {

    // -- Made --

    /// The vehicle of a battle's player, created in its space at `start`, of the given
    /// configuration: it belongs to the player's avatar, and its client drives it once
    /// it has it, see [`Self::enter`].
    #[allow(clippy::too_many_arguments)]
    pub fn player(
        app: &mut base::App,
        world: &mut World,
        client: ClientKey,
        avatar: EntityKey<schema::Avatar>,
        space: SpaceKey,
        loadout: &VehicleLoadout,
        player: Player,
        team: Team,
        start: TeamStart,
        info_index: u32,
    ) -> io::Result<Self> {

        let public = public_info(player.name, &loadout.descr, team, loadout.max_health as u16, loadout.crew.len());
        let vehicle = app.create_entity::<schema::Vehicle>(space, EntityInit {
            position: start.position,
            direction: start.direction,
            alias: true,
            controlled_by: Some(avatar.any()),
            visibility: Visibility::Interest,
            ..EntityInit::default()
        })?;
        info!(%avatar, entity_id = %vehicle.id(), "Created the vehicle, at {:?}", start.position);

        let driven = Vehicle::new(start.position, start.direction, loadout.mobility_def.clone(), loadout.aiming_def.clone());
        let info = vehicle_info(vehicle.id(), &public, player.id);
        let mut entity = app.entity(vehicle)?;
        init_vehicle(&mut entity, avatar.id(), public, driven.turret.gun_angles_packed())?;

        let gun_prefabs = [
            loadout.gun_prefab.as_deref(),
            loadout.secondary_gun_def.as_ref().and_then(|def| def.prefab.as_deref()),
        ];
        let rockets_prefab = loadout.rocket_acceleration_def.as_ref().and_then(|def| def.prefab.as_deref());
        let replicated_rockets = replicate_prefabs(&mut entity, info_index, loadout.type_descr, gun_prefabs, rockets_prefab)?;

        entity.set_isMyVehicle(true)?;
        entity.set_quickShellChangerFactor(QUICK_SHELL_CHANGER_FACTOR)?;
        entity.set_onRespawnReloadTimeFactor(1.0)?;
        entity.set_perkEffects(schema::PerkEffects::default())?;
        entity.set_perks(Vec::new())?;
        entity.set_perksRibbonNotify(Vec::new())?;
        entity.set_crewCompactDescrs(loadout.crew.iter().cloned().map(Bytes).collect())?;
        entity.set_enhancements(empty_dict())?;
        entity.set_setups(Pickle(loadout.setups.clone()))?;
        entity.set_setupsIndexes(Pickle(loadout.setup_indexes.clone()))?;
        entity.set_vehPerks(empty_dict())?;
        entity.set_disabledSwitches(Vec::new())?;
        entity.set_ownVehiclePosition(None)?;

        let ammo = loadout.shot_defs.iter().cloned().zip(loadout.ammo.iter().map(|&(_, count)| count)).collect();
        Ok(Self {
            entity: vehicle,
            team,
            info,
            info_index,
            driver: Driver::Client(ClientDriver {
                client,
                avatar,
                own_vehicle: None,
                gun_marker: None,
                auto_shoot: None,
                temperature_gun: None,
                overheat_gun: None,
                dual_accuracy: None,
                chargeable_burst: None,
                charge_shot: None,
                charge_shot_state: None,
                auto_reload_surge: None,
                auto_reload_surge_state: None,
                accuracy_stacks: None,
                overheat_stacks: None,
                stationary_reload: None,
                extra_shot_clip: None,
                propellant_gun: None,
                propellant_gun_status: None,
                rocket_launcher: None,
                support_weapon: None,
                secondary_gun: None,
                low_charge_shot: None,
                low_charge_shot_public: None,
                shell_switcher: None,
                pillbox_siege: None,
                rocket_acceleration: None,
                staged_jet_boosters: None,
                rechargeable_nitro: None,
                sight_pointer: None,
                target_designator: None,
                scanned: false,
                battle_fury: None,
                engine_gear: None,
                hull_tilt: None,
                observed: None,
            }),
            id: world.add(driven),
            gun: Gun::new(ammo, loadout.aiming_def.reload_time)
                .with_magazine(loadout.magazine_def.clone())
                .with_secondary_gun(loadout.secondary_gun_def.clone(), loadout.aiming_def.dispersion_angle)
                .with_quick_change_factor(QUICK_SHELL_CHANGER_FACTOR),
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
            fire: None,
            invincible: None,
            mobility_factors: MobilityFactors::default(),
            stun: None,
            siege: loadout.siege_def.clone().map(|siege_def| {
                Siege::new(
                    siege_def,
                    loadout.mobility_def.clone(),
                    loadout.aiming_def.clone(),
                    loadout.shot_defs.clone(),
                )
            }),
            boosters: loadout.rocket_acceleration_def.clone().map(RocketBoosters::new),
            liquid_boosters: loadout.rechargeable_nitro_def.clone().map(LiquidBoosters::new),
            scanner: loadout.sight_pointer_def.clone().map(InfraredScanner::new),
            designator: loadout.target_designator_def.clone().map(TargetDesignator::new),
            designator_mark: None,
            unspotted_until: None,
            designator_target: None,
            replicated_rockets,
            fury: loadout.battle_fury_def.clone().map(BattleFury::new),
            under_water: None,
            gun_locked: false,
            efficiency: VehicleEfficiency::default(),
        })

    }

    /// A bot, created in a battle's space at `start`, of this definition and descriptor,
    /// in this team, no avatar, with its `vehiclesInfo` entry at the given index: the
    /// `index`th bot, its shots numbered apart from the others'.
    #[allow(clippy::too_many_arguments)]
    pub fn bot(
        app: &mut base::App,
        world: &mut World,
        space: SpaceKey,
        def: &VehicleDef,
        compact_descr: &[u8],
        team: Team,
        name: String,
        start: TeamStart,
        info_index: u32,
        index: i32,
    ) -> io::Result<Self> {

        let ammo = def.shot_defs.iter().cloned().zip(def.default_ammo().into_iter().map(|(_, count)| count)).collect();
        let gun = Gun::new(ammo, def.aiming_def.reload_time)
            .with_magazine(def.magazine_def.clone())
            .with_secondary_gun(def.secondary_gun_def.clone(), def.aiming_def.dispersion_angle)
            .with_shot_ids_from(BOT_FIRST_SHOT_ID * (index + 1));

        let driven = Vehicle::new(start.position, start.direction, def.mobility_def.clone(), def.aiming_def.clone());
        let gun_angles = driven.turret.gun_angles_packed();

        let public = public_info(name, compact_descr, team, def.max_health as u16, def.crew_roles.len());

        let vehicle = app.create_entity::<schema::Vehicle>(space, EntityInit {
            position: start.position,
            direction: start.direction,
            alias: true,
            controlled_by: None,
            visibility: Visibility::Interest,
            ..EntityInit::default()
        })?;
        info!(entity_id = %vehicle.id(), ?team, "Created a bot: {}, at {:?}", def.name, start.position);
        let info = vehicle_info(vehicle.id(), &public, AccountId(0));
        let mut entity = app.entity(vehicle)?;
        init_vehicle(&mut entity, EntityId(0), public, gun_angles)?;

        let gun_prefabs = [
            def.gun_prefab.as_deref(),
            def.secondary_gun_def.as_ref().and_then(|def| def.prefab.as_deref()),
        ];
        let rockets_prefab = def.rocket_acceleration_def.as_ref().and_then(|def| def.prefab.as_deref());
        let replicated_rockets = replicate_prefabs(&mut entity, info_index, def.descr.int_descr(), gun_prefabs, rockets_prefab)?;

        Ok(Self {
            entity: vehicle,
            team,
            info,
            info_index,
            driver: Driver::Bot(Bot::default()),
            id: world.add(driven),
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
            fire: None,
            invincible: None,
            mobility_factors: MobilityFactors::default(),
            stun: None,
            siege: def.siege_def.clone().map(|siege_def| {
                Siege::new(siege_def, def.mobility_def.clone(), def.aiming_def.clone(), def.shot_defs.clone())
            }),
            boosters: def.rocket_acceleration_def.clone().map(RocketBoosters::new),
            liquid_boosters: def.rechargeable_nitro_def.clone().map(LiquidBoosters::new),
            scanner: def.sight_pointer_def.clone().map(InfraredScanner::new),
            designator: def.target_designator_def.clone().map(TargetDesignator::new),
            designator_mark: None,
            unspotted_until: None,
            designator_target: None,
            replicated_rockets,
            fury: def.battle_fury_def.clone().map(BattleFury::new),
            under_water: None,
            gun_locked: false,
            efficiency: VehicleEfficiency::default(),
        })

    }

    /// Its client has it, of the given configuration: from there on it drives it. Then
    /// its `schema::OwnVehicle` component: the client only turns its turret once it
    /// knows how fast it can. Its `schema::GunMarkerComponent` too, for the client's
    /// server reticle, the `schema::AutoShootGunController` of an automatic gun, which
    /// the client fires it through, and the `schema::TemperatureGunController` and
    /// `schema::OverheatGunComponent` of a gun that heats as it fires, which its clients
    /// show it hot from, the `schema::DualAccuracy` of a gun of two accuracies, which its
    /// clients draw its reticles from, the `schema::ShellParamsSwitcherController` of a
    /// shell switcher, which its clients show it from, the
    /// `schema::PillboxSiegeComponent` of a pillbox mode, which the client switches its
    /// modes through, and its clients show them from, and the
    /// `schema::RocketAccelerationController` of rocket boosters, or the
    /// `schema::StagedJetBoostersController` of staged ones, on their replicated prefab,
    /// which the client lights them through, and its clients show them from, the
    /// `schema::RechargeableNitroController` of liquid fuel boosters, which the client
    /// lights them and puts them out through, and its clients show them from, the
    /// `schema::SightPointerComponent` of an infrared scanner, which the client switches
    /// it on and off through, and its clients show it from, and the
    /// `schema::BattleFuryController` of a semi-automatic loading, which its clients show
    /// its level from, the `schema::StationaryReloadController` of a stationary reload,
    /// which its clients show it from, the `schema::ExtraShotClipComponent` of a
    /// magazine reloading while it holds its last shell, which the client fires it from,
    /// the `schema::PropellantGunController` of a gun's charge, which the client
    /// switches its limit through, and its clients show it from, and the
    /// `schema::AuxiliaryRocketLauncherComponent` of a rocket launcher, or the
    /// `schema::SupportWeaponComponent` of a support weapon, and the
    /// `schema::SecondaryGunComponent` of either, which the client fires it through,
    /// and its clients show it from, and the `schema::LowChargeShotController` and
    /// `schema::LowChargeShotPublicController` of a gun firing early during its reload,
    /// which the client fires it from, and its clients show it from, and the
    /// `schema::TargetDesignatorController` of a laser target designator, which the
    /// client switches it on through, and its clients show it from.
    pub fn enter(&mut self, app: &mut base::App, loadout: &VehicleLoadout) -> io::Result<()> {

        let Driver::Client(driver) = &mut self.driver else { return Ok(()) };
        let entity_id = self.entity.id();
        let mut entity = app.entity(self.entity)?;

        // A component's changes of a tick go out after those of the components added
        // before it: the client reads its last shell's state, or its low-charge shot's,
        // as its reload's time comes.
        if let Some(extra_shot_clip) = self.gun.extra_shot_clip() {
            let mut component = entity.add_component::<schema::ExtraShotClipComponent>(Audience::AllClients)?;
            component.set_reloadState(extra_shot_clip.state() as u8)?;
            driver.extra_shot_clip = Some(component.key());
        }
        if let Some(low_charge_shot) = self.gun.low_charge_shot() {
            let state = low_charge_shot_state(low_charge_shot, self.gun.reload_time(), 0.0);
            let mut component = entity.add_component::<schema::LowChargeShotController>(Audience::AllClients)?;
            component.set_stateStatus(Some(state))?;
            driver.low_charge_shot = Some(component.key());
            let mut component = entity.add_component::<schema::LowChargeShotPublicController>(Audience::AllClients)?;
            component.set_stateStatus(Some(low_charge_shot_public_state(low_charge_shot)))?;
            driver.low_charge_shot_public = Some(component.key());
        }

        let mut own_vehicle = entity.add_component::<schema::OwnVehicle>(Audience::OwnClient)?;
        // Its own view range, which its minimap circles, no crew or equipment bonus.
        own_vehicle.set_syncVehicleAttrs(schema::VehicleSyncAttrs {
            circularVisionRadius: self.vision_def.view_range as u16,
            gunPiercing: 1.0,
            gunShotsSpeed: 1.0,
        })?;
        own_vehicle.set_targetingInfo(Some(targeting_info(&loadout.aiming_def, 1.0, 0.0, 0.0)))?;
        // What the real server sends right after, as updates: the ammunition, the
        // shells loaded, the reload and the health.
        own_vehicle.set_vehicleAmmoList(gun_ammo_list(&self.gun))?;
        own_vehicle.set_vehicleSettings(vehicle_settings(entity_id, &self.gun))?;
        own_vehicle.set_vehicleGunReloadTime(gun_reload_time(loadout.aiming_def.reload_time, 0.0, 0.0))?;
        if self.gun.auto_reloads() {
            own_vehicle.set_vehicleClipReloadTime(clip_reload_time(&self.gun, 0.0))?;
        }
        own_vehicle.set_vehicleHealthInfo(vehicle_health_info(entity_id, self.health))?;
        if let Some(dual_gun) = self.gun.dual_gun() {
            own_vehicle.set_dualGunState(Some(dual_gun_state(dual_gun, 0.0)))?;
        }
        let own_vehicle = own_vehicle.key();
        let mut marker = entity.add_component::<schema::GunMarkerComponent>(Audience::OwnClient)?;
        marker.set_gunMarker(None)?;
        driver.own_vehicle = Some(own_vehicle);
        driver.gun_marker = Some(marker.key());

        if loadout.magazine_def.auto_shoot_def.is_some() {
            let mut auto_shoot = entity.add_component::<schema::AutoShootGunController>(Audience::AllClients)?;
            auto_shoot.set_defaultShotRate(loadout.magazine_def.interval)?;
            auto_shoot.set_stateStatus(None)?;
            auto_shoot.set_dispersionStatus(None)?;
            driver.auto_shoot = Some(auto_shoot.key());
        }

        if let Some(heat) = self.gun.heat() {
            let mut temperature = entity.add_component::<schema::TemperatureGunController>(Audience::AllClients)?;
            temperature.set_stateStatus(Some(temperature_status(heat)))?;
            driver.temperature_gun = Some(temperature.key());
            if heat.overheats() {
                let mut overheat = entity.add_component::<schema::OverheatGunComponent>(Audience::AllClients)?;
                overheat.set_state(heat.overheat() as u8)?;
                driver.overheat_gun = Some(overheat.key());
            }
        }

        if let Some(dual_accuracy) = self.gun.dual_accuracy() {
            let mut component = entity.add_component::<schema::DualAccuracy>(Audience::AllClients)?;
            component.set_state(dual_accuracy.state() as u8)?;
            driver.dual_accuracy = Some(component.key());
        }

        if let Some(chargeable_burst) = self.gun.chargeable_burst() {
            let mut component = entity.add_component::<schema::ChargeableBurstComponent>(Audience::AllClients)?;
            component.set_charges(chargeable_burst.charges())?;
            component.set_shots(chargeable_burst.shots())?;
            component.set_isBurstActive(chargeable_burst.charged())?;
            driver.chargeable_burst = Some(component.key());
        }

        if self.gun.charge_shot().is_some() {
            let component = entity.add_component::<schema::ChargeShotComponent>(Audience::AllClients)?;
            driver.charge_shot = Some(component.key());
            driver.charge_shot_state = None;
        }

        if let Some(state) = auto_reload_surge_state(&self.gun, 0.0) {
            let mut component = entity.add_component::<schema::AutoreloaderSurgeController>(Audience::AllClients)?;
            component.set_abilityState(state.clone())?;
            driver.auto_reload_surge = Some(component.key());
            driver.auto_reload_surge_state = Some(state);
        }

        if let Some(accuracy_stacks) = self.gun.accuracy_stacks() {
            let mut component = entity.add_component::<schema::AccuracyStacksController>(Audience::AllClients)?;
            component.set_abilityState(accuracy_stacks_state(accuracy_stacks))?;
            driver.accuracy_stacks = Some(component.key());
        }

        if let Some(overheat_stacks) = self.gun.overheat_stacks() {
            let mut component = entity.add_component::<schema::OverheatStacksController>(Audience::AllClients)?;
            show_overheat_stacks(&mut component, overheat_stacks)?;
            driver.overheat_stacks = Some(component.key());
        }

        if let Some(stationary_reload) = self.gun.stationary_reload() {
            let mut component = entity.add_component::<schema::StationaryReloadController>(Audience::AllClients)?;
            component.set_status(Some(stationary_reload_status(stationary_reload, 0.0)))?;
            driver.stationary_reload = Some(component.key());
        }

        if let Some(status) = propellant_gun_status(&self.gun, 0.0) {
            let mut component = entity.add_component::<schema::PropellantGunController>(Audience::AllClients)?;
            component.set_status(Some(status.clone()))?;
            driver.propellant_gun = Some(component.key());
            driver.propellant_gun_status = Some(status);
        }

        if let Some(secondary_gun) = self.gun.secondary_gun_mut() {
            secondary_gun.take_changed();
            match secondary_gun.def().kind {
                SecondaryGunKind::RocketLauncher => {
                    let (status, visual_status) = rocket_launcher_status(secondary_gun);
                    let mut component = entity.add_component::<schema::AuxiliaryRocketLauncherComponent>(Audience::AllClients)?;
                    component.set_status(Some(status))?;
                    component.set_visualStatus(visual_status)?;
                    component.set_gunInstallationIndex(GunInstallation::Secondary as u8)?;
                    driver.rocket_launcher = Some(component.key());
                }
                SecondaryGunKind::SupportWeapon => {
                    let mut component = entity.add_component::<schema::SupportWeaponComponent>(Audience::AllClients)?;
                    component.set_status(Some(support_weapon_status(secondary_gun)))?;
                    driver.support_weapon = Some(component.key());
                }
            }
            let mut component = entity.add_component::<schema::SecondaryGunComponent>(Audience::AllClients)?;
            component.set_gunInstallationIndex(GunInstallation::Secondary as u8)?;
            driver.secondary_gun = Some(component.key());
        }

        if let Some(siege) = self.siege.as_ref().filter(|siege| siege.def.shell_switcher) {
            let mut switcher = entity.add_component::<schema::ShellParamsSwitcherController>(Audience::AllClients)?;
            switcher.set_status(siege.switcher_status())?;
            switcher.set_publicStatus(siege.switcher_public_status())?;
            driver.shell_switcher = Some(switcher.key());
        }

        if let Some(siege) = self.siege.as_ref().filter(|siege| siege.def.pillbox_def.is_some()) {
            let mut component = entity.add_component::<schema::PillboxSiegeComponent>(Audience::AllClients)?;
            component.set_status(siege.pillbox_status())?;
            component.set_publicStatus(siege.pillbox_public_status())?;
            driver.pillbox_siege = Some(component.key());
        }

        if let Some(boosters) = self.boosters.as_ref().filter(|boosters| boosters.def.staged) {
            let mut rockets = entity.add_component::<schema::StagedJetBoostersController>(Audience::AllClients)?;
            rockets.set_game_object_network_id(rockets_first_id(self.info_index) + 2)?;
            rockets.set_stateStatus(Some(boosters.status()))?;
            rockets.set_acceleratorStatus(boosters.sides() as u8)?;
            driver.staged_jet_boosters = Some(rockets.key());
        } else if let Some(boosters) = &self.boosters {
            let mut rockets = entity.add_component::<schema::RocketAccelerationController>(Audience::AllClients)?;
            rockets.set_vehTypeCD(loadout.type_descr.to_int() as u32)?;
            rockets.set_stateStatus(Some(boosters.status()))?;
            driver.rocket_acceleration = Some(rockets.key());
        }

        if let Some(liquid_boosters) = &self.liquid_boosters {
            let mut nitro = entity.add_component::<schema::RechargeableNitroController>(Audience::AllClients)?;
            nitro.set_stateStatus(Some(liquid_boosters.status()))?;
            driver.rechargeable_nitro = Some(nitro.key());
        }

        if let Some(scanner) = &self.scanner {
            let mut sight_pointer = entity.add_component::<schema::SightPointerComponent>(Audience::AllClients)?;
            sight_pointer.set_status(scanner.status())?;
            sight_pointer.set_abilityInfo(scanner.ability_info(self.vision_def.view_range))?;
            driver.sight_pointer = Some(sight_pointer.key());
        }

        if let Some(fury) = &self.fury {
            let mut component = entity.add_component::<schema::BattleFuryController>(Audience::AllClients)?;
            component.set_abilityState(fury.status())?;
            driver.battle_fury = Some(component.key());
        }

        if let Some(designator) = &self.designator {
            let mut component = entity.add_component::<schema::TargetDesignatorController>(Audience::AllClients)?;
            component.set_abilityState(designator.ability_state())?;
            driver.target_designator = Some(component.key());
        }

        Ok(())

    }

    // -- What it is --

    pub fn alive(&self) -> bool {
        self.health > 0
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
    /// one, cut to its share at a shot if it fired, when the foliage near it hides it
    /// less too, see the `spotting` module.
    pub fn camouflage(&self, driven: &Vehicle, now: f64) -> (f32, bool) {

        let camouflage = if self.moving(driven) {
            self.vision_def.camouflage_moving
        } else {
            self.vision_def.camouflage_still
        };

        let fired = self.last_shot.is_some_and(|at| now - at <= SHOT_REVEAL_TIME);
        if fired {
            (camouflage * self.vision_def.camouflage_at_shot, true)
        } else {
            (camouflage, false)
        }

    }

    /// Whether it moves, `driven` in the world: faster than [`MOVING_SPEED`].
    pub fn moving(&self, driven: &Vehicle) -> bool {
        let hull = &driven.hull;
        hull.speed.hypot(hull.slide) > MOVING_SPEED
    }

    /// The sector its infrared scanner scans, if it has one and it scans, alive, from
    /// its turret ahead, as it stands in `world`, see [`InfraredScanner::sector`].
    pub fn scan_sector(&self, world: &World) -> Option<ScanSector> {

        let scanner = self.scanner.as_ref().filter(|_| self.alive())?;
        let transforms = world.vehicle(self.id).part_transforms(self.collision.hull_position);
        let turret = transforms[VehiclePart::Turret as usize];

        scanner.sector(
            Vec3::from(turret.translation),
            Vec3::from(turret.matrix3.z_axis),
            self.view_range(),
        )

    }

    /// Where its hull is in the world.
    pub fn hull_center(&self, world: &World) -> Vec3 {
        Vec3::from(world.vehicle(self.id).part_transforms(self.collision.hull_position)[VehiclePart::Hull as usize].translation)
    }

    /// It as shells hit it: its collision models where its parts are.
    pub fn shot_target(&self, world: &World) -> ShotTarget {
        let collision = self.collision.clone();
        ShotTarget {
            entity_id: self.entity.id(),
            transforms: world.vehicle(self.id).part_transforms(collision.hull_position),
            collision,
        }
    }

    /// What its engine's power, top speeds and traverse are multiplied by, see
    /// [`Self::set_mobility_factors`].
    pub fn mobility_factors(&self) -> MobilityFactors {
        self.mobility_factors
    }

    /// How far it sees, in metres, its crew's stun shortening it.
    pub fn view_range(&self) -> f32 {
        let factor = self.stun.as_ref().map_or(1.0, |stun| stun.effects.scaled(stun.effect).view_distance);
        self.vision_def.view_range * factor
    }

    // -- Shown to its clients --

    /// Give the clients it as it is, `driven` in the world, at game time `now`: where it
    /// is, its gun's angles, and its engine's mode, whether it slides sideways, and how
    /// its general wheels steer and roll, once they change.
    pub fn show(&mut self, app: &mut base::App, driven: &Vehicle, now: f64) -> io::Result<()> {

        app.set_position(self.entity, driven.hull.position, driven.hull.shown_direction())?;
        let mut view = app.entity(self.entity)?;
        view.set_gunAnglesPacked(driven.turret.gun_angles_packed())?;

        let mode = driven.hull.engine_mode();
        if self.engine_mode != Some(mode) {
            self.engine_mode = Some(mode);
            view.set_engineMode(mode)?;
        }

        let strafing = driven.hull.slide.abs() > STRAFING_SLIDE;
        if self.strafing != strafing {
            self.strafing = strafing;
            view.set_isStrafing(strafing)?;
        }

        self.show_wheels(app, &driven.hull, now)

    }

    /// Show a wreck where it is, `driven` in the world, at game time `now`, once it was
    /// shoved, and its general wheels rolling as it moves, still once it stops.
    pub fn show_wreck(&mut self, app: &mut base::App, driven: &Vehicle, now: f64) -> io::Result<()> {

        let hull = &driven.hull;
        if app.position(self.entity) != Some((hull.position, hull.direction())) {
            app.set_position(self.entity, hull.position, hull.direction())?;
        }

        self.show_wheels(app, hull, now)

    }

    /// Give the clients how its general wheels steer and roll, `hull` in the world, at
    /// game time `now`, see [`wheels_motion`]: once they change, and again after
    /// [`WHEELS_REFRESH`] unchanged.
    fn show_wheels(&mut self, app: &mut base::App, hull: &Hull, now: f64) -> io::Result<()> {

        let Some(wheels) = &hull.mobility_def.general_wheels else { return Ok(()) };
        let (steering, scroll) = wheels_motion(hull, wheels);
        let mut view = app.entity(self.entity)?;

        let refresh = now - self.wheels_shown >= WHEELS_REFRESH;
        if refresh || self.steering != steering {
            view.set_steeringAngles(steering.clone())?;
            self.steering = steering;
            self.wheels_shown = now;
        }
        if refresh || self.scroll != scroll {
            view.set_wheelsScroll(scroll.clone())?;
            self.scroll = scroll;
            self.wheels_shown = now;
        }

        Ok(())

    }

    /// Give its client, if a client drives it, what only it knows of it, `driven` in the
    /// world, its gun aimed so, see [`ClientDriver::show`].
    pub fn show_own(&mut self, app: &mut base::App, driven: &Vehicle, aim: GunAim) -> io::Result<()> {
        match &mut self.driver {
            Driver::Client(driver) => driver.show(app, driven, aim),
            Driver::Bot(_) | 
            Driver::Nobody => Ok(()),
        }
    }

    /// Its commander's sixth sense, the enemies spotting it or not at game time `now`, see
    /// [`ClientDriver::sense`]: a client's, while it is alive.
    pub fn sense(&mut self, app: &mut base::App, observed: bool, now: f64) -> io::Result<()> {
        let alive = self.alive();
        match &mut self.driver {
            Driver::Client(driver) => driver.sense(app, alive && observed, now),
            Driver::Bot(_) |
            Driver::Nobody => Ok(()),
        }
    }

    /// Its client, if a client drives it, is shown what it did and took since last time,
    /// see [`VehicleEfficiency::show`].
    pub fn show_efficiency(&mut self, app: &mut base::App) -> io::Result<()> {
        let own_vehicle = self.client_driver().and_then(|driver| driver.own_vehicle);
        self.efficiency.show(app, own_vehicle)
    }

    // -- Its gun --

    /// Its gun, empty until then, starts loading at game time `now`, as the battle starts
    /// fighting, see [`Gun::start_loading`], or is loaded at once if `at_once`, see
    /// [`Gun::fill`]: its client is told.
    pub fn load_gun(&mut self, app: &mut base::App, now: f64, at_once: bool) -> io::Result<()> {
        if at_once { self.gun.fill(now) } else { self.gun.start_loading(now) }
        self.show_gun(app, now)
    }

    /// Its gun fired these shells at game time `now`, `driven` in the world: the first
    /// one by its trigger pulled if `pulled`, see [`Gun::fire`], else all of them on
    /// their own, see [`Gun::fire_due`]. It is easier to see for a while, see
    /// [`Self::camouflage`]; each shell meets the vehicles as late as its client shows
    /// them; its turret's dispersion widens, but an automatic gun's, which grows on its
    /// own; and its client is told its gun, see [`Self::show_shells`], after its last
    /// shell's state, see [`Self::show_extra_shot_clip`].
    pub fn fired(
        &mut self,
        app: &mut base::App,
        battle: u32,
        driven: &mut Vehicle,
        shots: &mut [Shot],
        now: f64,
        pulled: bool,
    ) -> io::Result<()> {

        let Some(volley) = shots.first().map(|shot| shot.volley) else { return Ok(()) };
        self.last_shot = Some(now);
        self.fired_in_siege(app, now)?;

        let rewind = self.client_driver().map_or(0.0, |driver| view_delay(app, driver.client()));
        for shot in shots.iter_mut() {
            shot.rewind = rewind;
            info!(
                battle,
                entity_id = %self.entity.id(),
                shot = shot.id,
                burst = shot.burst,
                rewind,
                "Fired a shell from {:?} at {:?}",
                shot.start,
                shot.start_velocity,
            );
        }

        self.fired_designator(app, shots, now)?;
        if self.gun.auto_shoot().is_none() {
            driven.turret.fired(&driven.hull);
        }
        if volley {
            self.show_volley(app, DualGunChargerStatus::Applied, now)?;
        }
        self.show_extra_shot_clip(app)?;
        self.show_shells(app, now, pulled)

    }

    /// Its gun fired at game time `now`: in siege mode, its shell switcher's clients are
    /// told it fired a calibrated shell.
    fn fired_in_siege(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(siege) = self.siege.as_mut().filter(|siege| siege.sieged()) else {
            return Ok(());
        };
        siege.last_siege_shot = now;

        let Some(switcher) = self.client_driver().and_then(|driver| driver.shell_switcher) else {
            return Ok(());
        };
        let Some(siege) = &self.siege else { return Ok(()) };
        app.component(switcher)?.set_publicStatus(siege.switcher_public_status())

    }

    /// Its gun fired these shells at game time `now`: if its laser target designator was
    /// on, they mark the enemy they hit, see [`TargetDesignator::fired`], and its clients
    /// are told it cools down.
    fn fired_designator(&mut self, app: &mut base::App, shots: &mut [Shot], now: f64) -> io::Result<()> {

        if !self.designator.as_mut().is_some_and(|designator| designator.fired(now)) {
            return Ok(());
        }

        for shot in shots.iter_mut() {
            shot.designating = true;
        }
        info!(entity_id = %self.entity.id(), "Fired a designating shell");
        self.show_designator(app)

    }

    /// Its client, if a client drives it, is told where its dual gun's volley is at game
    /// time `now`: charging, with how long is left of it, fired, cancelled or not
    /// possible.
    pub fn show_volley(&self, app: &mut base::App, status: DualGunChargerStatus, now: f64) -> io::Result<()> {

        let own_vehicle = self.client_driver().and_then(|driver| driver.own_vehicle);
        let (Some(own_vehicle), Some(dual_gun)) = (own_vehicle, self.gun.dual_gun()) else {
            return Ok(());
        };

        // Only a charge lasts: a cancel's time would hold the client's next shot as long.
        let times = match (status, dual_gun.fires_at()) {
            (DualGunChargerStatus::Preparing, Some(fires_at)) => schema::DualGunStatusTimes {
                baseTime: dual_gun.charge_time(),
                timeLeft: (fires_at - now).max(0.0) as f32,
                endTime: fires_at as f32,
            },
            _ => schema::DualGunStatusTimes { baseTime: 0.0, timeLeft: 0.0, endTime: 0.0 },
        };
        info!(entity_id = %self.entity.id(), ?status, "Gave the volley's charge: {times:?}");
        app.component(own_vehicle)?.set_dualGunStatus(Some(schema::DualGunStatus { status: status as u8, times }))

    }

    /// Tell its client its last shell's state once it changed, for a magazine reloading
    /// whole while it holds it, before its gun's reload: the client takes the reload's
    /// time and its last shell from it.
    fn show_extra_shot_clip(&mut self, app: &mut base::App) -> io::Result<()> {

        let Some(extra_shot_clip) = self.gun.extra_shot_clip_mut() else { return Ok(()) };
        if !extra_shot_clip.take_changed() {
            return Ok(());
        }

        let state = extra_shot_clip.state();
        info!(entity_id = %self.entity.id(), ?state, "Changed the extra shot clip's state");
        match self.client_driver().and_then(|driver| driver.extra_shot_clip) {
            Some(component) => app.component(component)?.set_reloadState(state as u8),
            None => Ok(()),
        }

    }

    /// Its client, if a client drives it, is told its gun after it fired at game time
    /// `now`: all of it, its reload included, when its trigger was pulled or an
    /// automatic gun's magazine emptied; else only its shells and their settings, its
    /// reload having started with its burst, see [`Gun::fire`], and the reload a charged
    /// burst's shell started, see [`Gun::take_burst_reload_started`]. An automatic gun's
    /// interval between two shells is no reload to its client: it would take its gun as
    /// reloading, and stop confirming its trigger.
    fn show_shells(&mut self, app: &mut base::App, now: f64, pulled: bool) -> io::Result<()> {

        let emptied = self.gun.auto_shoot().is_some() && self.gun.magazine_empty();
        let burst_reload_started = self.gun.take_burst_reload_started();
        if pulled || emptied {
            return self.show_gun(app, now);
        }

        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else {
            return Ok(());
        };
        let mut own_vehicle = app.component(own_vehicle)?;
        own_vehicle.set_vehicleAmmoList(gun_ammo_list(&self.gun))?;
        own_vehicle.set_vehicleSettings(vehicle_settings(self.entity.id(), &self.gun))?;
        if burst_reload_started {
            own_vehicle.set_vehicleGunReloadTime(reload_time(&self.gun, now))?;
        }
        Ok(())

    }

    /// Give its client its gun as it is at game time `now`, if a client drives it.
    pub fn show_gun(&self, app: &mut base::App, now: f64) -> io::Result<()> {
        match self.client_driver().and_then(|driver| driver.own_vehicle) {
            Some(own_vehicle) => show_gun(app, own_vehicle, self.entity.id(), &self.gun, now),
            None => Ok(()),
        }
    }

    /// Its gun loaded at game time `now`, its magazine full again, or a shell loaded
    /// into a magazine loading one at a time: its client is told, its last shell's state
    /// and the shells first, as it expects.
    pub fn show_loaded(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let shell_loaded = self.gun.take_shell_loaded(now);
        let loaded = self.gun.take_loaded(now);
        self.show_extra_shot_clip(app)?;
        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else {
            return Ok(());
        };

        let mut own_vehicle = app.component(own_vehicle)?;
        if shell_loaded || (loaded && self.gun.has_magazine()) {
            own_vehicle.set_vehicleAmmoList(gun_ammo_list(&self.gun))?;
        }
        if shell_loaded {
            own_vehicle.set_vehicleClipReloadTime(clip_reload_time(&self.gun, now))?;
        }
        if loaded {
            own_vehicle.set_vehicleGunReloadTime(reload_time(&self.gun, now))?;
        }
        Ok(())

    }

    /// Step its gun's parts at game time `now`, `driven` in the world, those it has: its
    /// dual gun's barrels, its automatic gun's trigger, its temperature, its two
    /// accuracies, its burst charged, its shot heating up, its surge's charges, its
    /// accuracy levels, its heated shot, its stationary reload, its charge, its secondary
    /// gun, its low-charge shot.
    pub fn step_gun(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {
        self.step_dual_gun(app, now)?;
        self.step_auto_shoot(app, driven, now)?;
        self.step_gun_heat(app, driven, now)?;
        self.step_dual_accuracy(app, driven, now)?;
        self.step_chargeable_burst(app, driven, now)?;
        self.step_charge_shot(app, now)?;
        self.step_auto_reload_surge(app, now)?;
        self.step_accuracy_stacks(app, driven, now)?;
        self.step_overheat_stacks(app, driven, now)?;
        self.step_stationary_reload(app, driven, now)?;
        self.step_propellant_gun(app, driven, now)?;
        self.step_secondary_gun(app, now)?;
        self.step_low_charge_shot(app, driven, now)
    }

    /// Step its dual gun, if it has one, at game time `now`: its client is told its volley
    /// starts charging, its trigger held long enough, and its barrels once they change.
    fn step_dual_gun(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(dual_gun) = self.gun.dual_gun_mut() else { return Ok(()) };
        let charging = dual_gun.starts_charging(now);
        let changed = dual_gun.take_changed(now);

        if charging {
            self.show_volley(app, DualGunChargerStatus::Preparing, now)?;
        }
        let own_vehicle = self.client_driver().and_then(|driver| driver.own_vehicle);
        let (Some(own_vehicle), Some(dual_gun), true) = (own_vehicle, self.gun.dual_gun(), changed) else {
            return Ok(());
        };

        let state = dual_gun_state(dual_gun, now);
        info!(
            entity_id = %self.entity.id(),
            active = state.activeGun,
            states = ?state.gunStates,
            "Gave the dual gun's barrels",
        );
        app.component(own_vehicle)?.set_dualGunState(Some(state))

    }

    /// Step its automatic gun, if it has one, at game time `now`, `driven` in the world:
    /// its trigger lapses or it shoots on continuously, see
    /// [`AutoShootGun::settle`](crate::base::ballistics::auto_shoot::AutoShootGun::settle),
    /// its turret's dispersion takes what its shells add, and every client is shown it
    /// shoot, see [`Self::show_auto_shoot`].
    fn step_auto_shoot(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(auto_shoot) = self.gun.auto_shoot_mut() else { return Ok(()) };
        auto_shoot.settle(now);
        driven.turret.set_shot_factor(auto_shoot.dispersion().at(now), &driven.hull);

        let shots = auto_shoot.take_shots();
        self.show_auto_shoot(app, shots)

    }

    /// Every client is shown its automatic gun, if a client drives it: whether it
    /// shoots, and what its shells add to its dispersion, once they changed, and that it
    /// fired discrete shots, if it did, once a tick however many `shots`: the client
    /// plays the shots of one tick together. Continuous fire is heard in its own sound
    /// loop, which the client plays while it shoots continuously.
    fn show_auto_shoot(&mut self, app: &mut base::App, shots: u32) -> io::Result<()> {

        let component = self.client_driver().and_then(|driver| driver.auto_shoot);
        let entity_id = self.entity.id();
        let (Some(component), Some(auto_shoot)) = (component, self.gun.auto_shoot_mut()) else {
            return Ok(());
        };
        let changed = auto_shoot.take_changed();
        let mut component = app.component(component)?;

        if changed {
            let state = auto_shoot.state();
            let dispersion = auto_shoot.dispersion();
            info!(%entity_id, ?state, "Gave the automatic gun's state: {dispersion:?}");
            component.set_stateStatus(Some(schema::AutoShootGunStateStatus {
                state: state as u8,
                rateMultFactor: 1.0,
            }))?;
            component.set_dispersionStatus(Some(schema::AutoShootGunDispersionStatus {
                dispersionFactor: dispersion.factor,
                updateTime: dispersion.since as f32,
                shotDispersionPerSec: dispersion.rate,
                maxShotDispersion: dispersion.max,
            }))?;
        }
        if shots > 0 {
            component.onDiscreteShot()?;
        }
        Ok(())

    }

    /// Step its gun's temperature, if it heats as it fires, at game time `now`, `driven`
    /// in the world: it cools, see [`GunHeat::settle`], its dispersion follows its
    /// thermal state, see [`Self::apply_modifiers`], and every client is shown it once
    /// it changed, see [`Self::show_gun_heat`].
    fn step_gun_heat(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(heat) = self.gun.heat_mut() else { return Ok(()) };
        heat.settle(now);
        let changed = heat.take_changed();

        if heat.take_thermal_changed() {
            self.apply_modifiers(app, driven)?;
        }
        if changed {
            self.show_gun_heat(app)?;
        }
        Ok(())

    }

    /// Every client is shown its gun's temperature, if a client drives it, and whether
    /// it is overheated, for a gun that overheats.
    fn show_gun_heat(&self, app: &mut base::App) -> io::Result<()> {

        let (Some(driver), Some(heat)) = (self.client_driver(), self.gun.heat()) else { return Ok(()) };
        let status = temperature_status(heat);
        debug!(
            entity_id = %self.entity.id(),
            overheat = ?heat.overheat(),
            "Gave the gun's temperature: {status:?}",
        );

        if let Some(component) = driver.temperature_gun {
            app.component(component)?.set_stateStatus(Some(status))?;
        }
        if let Some(component) = driver.overheat_gun {
            app.component(component)?.set_state(heat.overheat() as u8)?;
        }
        Ok(())

    }

    /// Step its gun's two accuracies, if it has them, at game time `now`, `driven` in the
    /// world: hot after a shot, cooled once its cooling delay is over, it disperses as
    /// its state has it, see [`Self::apply_modifiers`], and every client is told it.
    fn step_dual_accuracy(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(dual_accuracy) = self.gun.dual_accuracy_mut() else { return Ok(()) };
        dual_accuracy.settle(now);
        if !dual_accuracy.take_changed() {
            return Ok(());
        }

        let state = dual_accuracy.state();
        debug!(entity_id = %self.entity.id(), ?state, "Changed the gun's accuracy");
        self.apply_modifiers(app, driven)?;
        let Some(component) = self.client_driver().and_then(|driver| driver.dual_accuracy) else { return Ok(()) };
        app.component(component)?.set_state(state as u8)

    }

    /// Step its gun's burst, if it fires it only once charged, at game time `now`,
    /// `driven` in the world: once charged or fired, it aims as its charge has it, see
    /// [`Self::apply_modifiers`], every client is told its charges, and its client its
    /// shells, its magazine holding its whole burst once charged.
    fn step_chargeable_burst(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(chargeable_burst) = self.gun.chargeable_burst_mut() else { return Ok(()) };
        if !chargeable_burst.take_changed() {
            return Ok(());
        }

        let charges = chargeable_burst.charges();
        let shots = chargeable_burst.shots();
        let charged = chargeable_burst.charged();
        debug!(entity_id = %self.entity.id(), charges, shots, "Changed the gun's burst");
        self.apply_modifiers(app, driven)?;

        let Some(component) = self.client_driver().and_then(|driver| driver.chargeable_burst) else { return Ok(()) };
        let mut component = app.component(component)?;
        component.set_charges(charges)?;
        component.set_shots(shots)?;
        component.set_isBurstActive(charged)?;
        self.show_shells(app, now, false)

    }

    /// Its client started heating up its shot at game time `now`, the battle `fighting`
    /// or not: it starts, if its gun is loaded, see [`Gun::charge`], and every client is
    /// told, its own client told it didn't otherwise.
    pub fn charge_shot(&mut self, app: &mut base::App, now: f64, fighting: bool) -> io::Result<()> {

        let started = fighting && self.alive() && self.gun.charge(now);
        if !started {
            debug!(entity_id = %self.entity.id(), "Refused a charge shot: the gun is not ready");
            // Its client shows it charging as soon as it asks: it is told it is not.
            if let Driver::Client(driver) = &mut self.driver {
                driver.charge_shot_state = None;
            }
        }
        self.step_charge_shot(app, now)

    }

    /// Step its gun's shot heating up, if it does, at game time `now`: it climbs its
    /// levels, its gun blocked once held too long, see
    /// [`GunChargeShot::settle`](crate::base::ballistics::charge_shot::GunChargeShot::settle), and
    /// every client is told it once it changed, its own client its gun reloading too.
    fn step_charge_shot(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let loaded = self.gun.is_loaded(now);
        let left = self.gun.shells().0.is_some();
        let Some(charge_shot) = self.gun.charge_shot_mut() else { return Ok(()) };
        charge_shot.settle(now);

        let flags = charge_shot.flags(loaded, left);
        let level = charge_shot.level();
        let end = charge_shot.end();
        let entity_id = self.entity.id();
        let Driver::Client(driver) = &mut self.driver else { return Ok(()) };
        let Some(component) = driver.charge_shot else { return Ok(()) };
        if driver.charge_shot_state == Some((flags, level)) {
            return Ok(());
        }
        driver.charge_shot_state = Some((flags, level));

        debug!(%entity_id, ?flags, level, end, "Gave the charge shot's state");
        let mut component = app.component(component)?;
        component.set_publicState(Some(schema::ChargeShotPublicState {
            flags: (flags & CHARGE_SHOT_PUBLIC_FLAGS).bits() as u8,
            level,
        }))?;
        component.set_privateState(Some(schema::ChargeShotPrivateState {
            flags: flags.bits(),
            level,
            endTime: end as f32,
        }))

    }

    /// Its client spent its surge's charge at game time `now`, the battle `fighting` or
    /// not: its shell loading is hurried, if not restricted, see [`Gun::surge`], and its
    /// client told its gun, and every client its surge.
    pub fn auto_reload_surge(&mut self, app: &mut base::App, now: f64, fighting: bool) -> io::Result<()> {

        let spent = fighting && self.alive() && self.gun.surge(now);
        if spent {
            info!(entity_id = %self.entity.id(), "Spent a surge's charge");
            self.show_gun(app, now)?;
        } else {
            let restrictions = self.gun.surge_restrictions(now);
            debug!(entity_id = %self.entity.id(), "Refused a surge: restricted: {restrictions:?}");
        }
        self.step_auto_reload_surge(app, now)

    }

    /// Step its surge, if it hurries its magazine's shell loading on demand, at game time
    /// `now`: every client is told its state once it changed, its charges coming back
    /// and its restrictions as its magazine has them.
    fn step_auto_reload_surge(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(state) = auto_reload_surge_state(&self.gun, now) else { return Ok(()) };
        let Driver::Client(driver) = &mut self.driver else { return Ok(()) };
        let Some(component) = driver.auto_reload_surge else { return Ok(()) };
        if driver.auto_reload_surge_state.as_ref() == Some(&state) {
            return Ok(());
        }

        debug!(entity_id = %self.entity.id(), "Gave the surge's state: {state:?}");
        driver.auto_reload_surge_state = Some(state.clone());
        app.component(component)?.set_abilityState(state)

    }

    /// Step its gun's accuracy levels, if it has them, at game time `now`, `driven` in the
    /// world: gained while slow enough, see [`GunAccuracyStacks::settle`], its gun then
    /// aims as its level has it, see [`Self::apply_modifiers`], and every client is told
    /// once they changed.
    fn step_accuracy_stacks(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let speed_kmh = driven.hull.speed.hypot(driven.hull.slide) * 3.6;
        let Some(accuracy_stacks) = self.gun.accuracy_stacks_mut() else { return Ok(()) };
        accuracy_stacks.settle(now, speed_kmh);
        if !accuracy_stacks.take_changed() {
            return Ok(());
        }

        let state = accuracy_stacks_state(accuracy_stacks);
        debug!(entity_id = %self.entity.id(), level = state.curLevel, "Changed the gun's accuracy level");
        self.apply_modifiers(app, driven)?;
        let Some(component) = self.client_driver().and_then(|driver| driver.accuracy_stacks) else { return Ok(()) };
        app.component(component)?.set_abilityState(state)

    }

    /// Step its gun's heated shot, if it has one, at game time `now`, `driven` in the
    /// world: heating while slow enough with a shell loaded, see
    /// [`GunOverheatStacks::settle`], its gun then aiming as its level has it, see
    /// [`Self::apply_modifiers`], and every client is told once it changed.
    fn step_overheat_stacks(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let speed_kmh = driven.hull.speed.hypot(driven.hull.slide) * 3.6;
        let loaded = self.gun.is_loaded(now);
        let Some(overheat_stacks) = self.gun.overheat_stacks_mut() else { return Ok(()) };
        overheat_stacks.settle(now, speed_kmh, loaded);
        if !overheat_stacks.take_changed() {
            return Ok(());
        }

        let state = overheat_stacks.state();
        let level = overheat_stacks.level();
        debug!(entity_id = %self.entity.id(), ?state, level, "Changed the gun's heated shot");
        self.apply_modifiers(app, driven)?;

        let Some(component) = self.client_driver().and_then(|driver| driver.overheat_stacks) else { return Ok(()) };
        let Some(overheat_stacks) = self.gun.overheat_stacks() else { return Ok(()) };
        show_overheat_stacks(&mut app.component(component)?, overheat_stacks)

    }

    /// Step its gun's stationary reload, if it has one, at game time `now`, `driven` in
    /// the world: its turret is held at its fixed angles unless idle, and the reload
    /// waits its preparing delay once it is there, see [`GunStationaryReload::gun_fixed`];
    /// every client is told its state once it changed, and its client the angles its
    /// gun is held at and its shell loading, and its gun loaded once its reload ends,
    /// full or stopped, and once idle: the client takes its gun as reloading until told
    /// so.
    fn step_stationary_reload(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(stationary_reload) = self.gun.stationary_reload_mut() else { return Ok(()) };
        driven.turret.fix(stationary_reload.fix_angles());
        let fixing = stationary_reload.state() == StationaryReloadState::FixingGun;
        if fixing && driven.turret.aim_error(&driven.hull) < STATIONARY_FIX_TOLERANCE {
            stationary_reload.gun_fixed(now);
        }
        if !stationary_reload.take_changed() {
            return Ok(());
        }

        let status = stationary_reload_status(stationary_reload, now);
        let ended = matches!(
            stationary_reload.state(),
            StationaryReloadState::Finishing |
            StationaryReloadState::Idle
        );
        let fix_angles = stationary_reload.fix_angles().map(|(yaw, pitch)| schema::GunRotatorFixAngles {
            turretYaw: yaw,
            gunPitch: pitch,
        });
        info!(
            entity_id = %self.entity.id(),
            state = ?stationary_reload.state(),
            "Changed the stationary reload's state",
        );

        let Some(driver) = self.client_driver() else { return Ok(()) };
        if let Some(component) = driver.stationary_reload {
            app.component(component)?.set_status(Some(status))?;
        }
        if let Some(own_vehicle) = driver.own_vehicle {
            let mut own_vehicle = app.component(own_vehicle)?;
            own_vehicle.set_fixAngles(fix_angles)?;
            own_vehicle.set_vehicleClipReloadTime(clip_reload_time(&self.gun, now))?;
            if ended {
                own_vehicle.set_vehicleGunReloadTime(reload_time(&self.gun, now))?;
            }
        }
        Ok(())

    }

    /// Step its gun's charge, if it has one, at game time `now`, `driven` in the world:
    /// settled, see [`GunPropellant::settle`], every client is told its status once it
    /// changed, and its gun aims as the stage its charge is in has it once that changed,
    /// see [`Self::apply_modifiers`].
    fn step_propellant_gun(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(propellant) = self.gun.propellant_gun_mut() else { return Ok(()) };
        propellant.settle(now);
        let Some(status) = propellant_gun_status(&self.gun, now) else { return Ok(()) };

        let Driver::Client(driver) = &mut self.driver else { return Ok(()) };
        let Some(component) = driver.propellant_gun else { return Ok(()) };
        let last_status = driver.propellant_gun_status.replace(status.clone());
        if last_status.as_ref() == Some(&status) {
            return Ok(());
        }

        debug!(entity_id = %self.entity.id(), "Gave the gun's charge: {status:?}");
        app.component(component)?.set_status(Some(status.clone()))?;
        if last_status.is_none_or(|last_status| last_status.chargeStageID != status.chargeStageID) {
            self.apply_modifiers(app, driven)?;
        }
        Ok(())

    }

    /// Step its gun's secondary gun, if it has one, at game time `now`: settled, see
    /// [`SecondaryGun::settle`], every client is told it once it changed.
    fn step_secondary_gun(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {
        let Some(secondary_gun) = self.gun.secondary_gun_mut() else { return Ok(()) };
        secondary_gun.settle(now);
        self.show_secondary_gun(app)
    }

    /// Tell every client its gun's secondary gun, if it has one and it changed since
    /// they were last told: a rocket launcher's status and how its prefab shows it, a
    /// support weapon's status.
    fn show_secondary_gun(&mut self, app: &mut base::App) -> io::Result<()> {

        let Some(secondary_gun) = self.gun.secondary_gun_mut() else { return Ok(()) };
        if !secondary_gun.take_changed() {
            return Ok(());
        }
        let Driver::Client(driver) = &self.driver else { return Ok(()) };
        let entity_id = self.entity.id();

        if let Some(component) = driver.rocket_launcher {
            let (status, visual_status) = rocket_launcher_status(secondary_gun);
            debug!(%entity_id, "Gave the rocket launcher: {status:?}");
            let mut component = app.component(component)?;
            component.set_status(Some(status))?;
            component.set_visualStatus(visual_status)?;
        }

        if let Some(component) = driver.support_weapon {
            let status = support_weapon_status(secondary_gun);
            debug!(%entity_id, "Gave the support weapon: {status:?}");
            app.component(component)?.set_status(Some(status))?;
        }

        Ok(())

    }

    /// Step its gun's low-charge shot, if it has one, at game time `now`, `driven` in the
    /// world: settled, see [`Gun::settle_low_charge_shot`], once it changed, its siege
    /// mode, its low-charge shells and dispersion, is on while its next shot is a
    /// low-charge one, see [`GunLowChargeShot::low_charged`], and its clients are told.
    fn step_low_charge_shot(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        self.gun.settle_low_charge_shot(now);
        let Some(low_charge_shot) = self.gun.low_charge_shot_mut() else { return Ok(()) };
        if !low_charge_shot.take_changed() {
            return Ok(());
        }

        let low_charged = low_charge_shot.low_charged();
        let in_siege = self.siege.as_ref().is_some_and(Siege::sieged);
        if low_charged != in_siege {
            let mode = if low_charged { SiegeMode::Siege } else { SiegeMode::Drive };
            self.start_switching(app, driven, now, mode)?;
        }
        self.show_low_charge_shot(app, now)

    }

    /// Tell its clients its gun's low-charge shot as it is at game time `now`, if it has
    /// one and a client drives it: where it is in its reload, and how its gun shows it.
    fn show_low_charge_shot(&self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(low_charge_shot) = self.gun.low_charge_shot() else { return Ok(()) };
        let Some(driver) = self.client_driver() else { return Ok(()) };

        let state = low_charge_shot_state(low_charge_shot, self.gun.reload_time(), now);
        debug!(entity_id = %self.entity.id(), "Gave the low-charge shot: {state:?}");
        if let Some(component) = driver.low_charge_shot {
            app.component(component)?.set_stateStatus(Some(state))?;
        }
        if let Some(component) = driver.low_charge_shot_public {
            app.component(component)?.set_stateStatus(Some(low_charge_shot_public_state(low_charge_shot)))?;
        }
        Ok(())

    }

    /// Its client lifts or sets again its gun's charge's limit at game time `now`, the
    /// battle `fighting` or not: switched unless its switch cools down, see
    /// [`GunPropellant::switch_overcharge`], its clients told as the gun steps next.
    pub fn switch_overcharge(&mut self, now: f64, fighting: bool) {

        let alive = self.alive();
        let Some(propellant) = self.gun.propellant_gun_mut() else { return };
        if fighting && alive && propellant.switch_overcharge(now) {
            info!(entity_id = %self.entity.id(), overcharge = propellant.overcharge(), "Switched the gun's charge limit");
        } else {
            debug!(entity_id = %self.entity.id(), "Refused a charge limit switch: cooling down or not fighting");
        }

    }

    /// Fire its gun's secondary gun's shells due by game time `now`, `driven` in the
    /// world, see [`Gun::fire_secondary_due`], each from its barrel: it is easier to
    /// see for a while, see [`Self::camouflage`]; the shells meet the vehicles as late
    /// as its client shows them; and every client is shown each barrel firing, and the
    /// secondary gun firing, and reloading. The shells fired.
    pub fn fire_secondary_due(&mut self, app: &mut base::App, battle: u32, driven: &Vehicle, now: f64) -> io::Result<Vec<Shot>> {

        if self.gun.secondary_gun().is_none() {
            return Ok(Vec::new());
        }

        let aim = driven.turret.gun_aim(&driven.hull);
        let mut shots = self.gun.fire_secondary_due(now, &aim, |barrel| driven.turret.barrel_start(&driven.hull, barrel));
        if shots.is_empty() {
            return Ok(shots);
        }

        self.last_shot = Some(now);
        let rewind = match &self.driver {
            Driver::Client(driver) => view_delay(app, driver.client()),
            Driver::Bot(_) |
            Driver::Nobody => 0.0,
        };
        let secondary_gun = self.client_driver().and_then(|driver| driver.secondary_gun);

        for shot in &mut shots {
            shot.rewind = rewind;
            info!(
                battle,
                entity_id = %self.entity.id(),
                shot = shot.id,
                barrel = shot.barrel,
                rewind = shot.rewind,
                "Fired the secondary gun from {:?} at {:?}",
                shot.start,
                shot.start_velocity,
            );
            if let Some(component) = secondary_gun {
                app.component(component)?.onDiscreteShot(shot.barrel)?;
            }
        }

        self.show_secondary_gun(app)?;
        Ok(shots)

    }

    /// Tell its client, if a client drives it, once `driven`'s turret is locked, or free
    /// again, see `Turret::locked`: the client locks its gun too.
    pub fn show_gun_lock(&mut self, app: &mut base::App, driven: &Vehicle) -> io::Result<()> {

        let locked = driven.turret.locked();
        if locked == self.gun_locked {
            return Ok(());
        }

        self.gun_locked = locked;
        let Some(driver) = self.client_driver() else { return Ok(()) };
        app.entity(driver.avatar)?.set_isGunLocked(locked)

    }

    /// Its client changes one of its settings at game time `now`: the shell its gun loads
    /// next, or the one it is loaded with, which the gun then reloads, or it reloads its
    /// magazine, or resets it full, see [`Gun::reload_magazine`]. The client predicts the
    /// change, so it is given the gun back even when it doesn't change, to undo what it
    /// predicted then. Its battle switches the others, its siege mode and its hull
    /// auto-rotation.
    pub fn change_setting(
        &mut self,
        app: &mut base::App,
        client: ClientKey,
        now: f64,
        setting: VehicleSettingCode,
        value: i32,
    ) -> io::Result<()> {

        let gun = &mut self.gun;
        let reloads = match setting {
            VehicleSettingCode::NextShells => {
                if !gun.select_next(value.into()) {
                    warn!(%client, "Refused the next shell: none left of {value}");
                }
                false
            }
            VehicleSettingCode::CurrentShells => {
                let reloads = gun.change_loaded(now, value.into());
                info!(%client, reloads, "Changed the loaded shell: {value}");
                reloads
            }
            VehicleSettingCode::ReloadPartialClip |
            VehicleSettingCode::ResetFullClip => {
                let reloads = gun.reload_magazine(now);
                info!(%client, reloads, "Reloaded the magazine");
                reloads
            }
            VehicleSettingCode::Autorotation |
            VehicleSettingCode::SiegeMode => {
                debug!(%client, "Ignored a setting: {setting:?} = {value}");
                return Ok(());
            }
        };

        self.show_extra_shot_clip(app)?;
        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else { return Ok(()) };
        if reloads {
            show_gun(app, own_vehicle, self.entity.id(), &self.gun, now)
        } else {
            app.component(own_vehicle)?.set_vehicleSettings(vehicle_settings(self.entity.id(), &self.gun))
        }

    }

    // -- Its crew and mobility --

    /// Stun its crew, alive, until game time `until`, at this share of the full stun's
    /// `effects`, see `StunDef::of_damage`, a longer or stronger stun it is under kept:
    /// `driven` in the world moves and aims as stunned, see [`Self::apply_modifiers`], and its
    /// clients see when it ends. Whether it started a stun, its crew not stunned before.
    pub fn stun(
        &mut self,
        app: &mut base::App,
        battle: u32,
        driven: &mut Vehicle,
        until: f64,
        effect: f32,
        effects: StunEffects,
    ) -> io::Result<bool> {

        if !self.alive() {
            return Ok(false);
        }

        let started = self.stun.is_none();
        let (until, effect) = match &self.stun {
            Some(stun) => (stun.until.max(until), stun.effect.max(effect)),
            None => (until, effect),
        };
        self.stun = Some(CrewStun { until, effect, effects });

        app.entity(self.entity)?.set_stunInfo(until)?;
        info!(battle, entity_id = %self.entity.id(), until, effect, "Stunned a vehicle's crew");
        self.apply_modifiers(app, driven)?;
        Ok(started)

    }

    /// End its crew's stun at game time `now`, if it is due to end: `driven` in the world
    /// moves and aims unstunned again, see [`Self::apply_modifiers`].
    pub fn end_stun(&mut self, app: &mut base::App, battle: u32, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        if self.stun.take_if(|stun| stun.until <= now).is_none() {
            return Ok(());
        }

        app.entity(self.entity)?.set_stunInfo(0.0)?;
        info!(battle, entity_id = %self.entity.id(), "Ended a vehicle's stun");
        self.apply_modifiers(app, driven)

    }

    /// Have its engine's power, its top speeds and its traverse, how fast its hull turns,
    /// multiplied by these factors from now on, `driven` in the world, through its stuns
    /// and siege mode switches too.
    pub fn set_mobility_factors(&mut self, app: &mut base::App, driven: &mut Vehicle, factors: MobilityFactors) -> io::Result<()> {
        self.mobility_factors = factors;
        self.apply_modifiers(app, driven)
    }

    /// Have `driven` in the world move and aim as its crew's stun has it, or as it does
    /// unstunned, see [`StunEffects`], its engine's power, top speeds and traverse
    /// multiplied as set, see [`Self::set_mobility_factors`], and as its rocket boosters
    /// or its liquid fuel boosters have them while they burn, see [`RocketBoosters`] and
    /// [`LiquidBoosters`], its turret as slow as its infrared scanner's stage has it,
    /// see [`InfraredScanner`], its gun reload as long, its
    /// gun as dispersed as its temperature's thermal state has it too, see
    /// [`GunHeat::dispersion_factor`], and as its two accuracies have it, see
    /// [`GunDualAccuracy::dispersion_factor`], its gun aiming as its burst charged has
    /// it, see [`ChargeableBurstDef::aiming`], and as its accuracy level has it, see
    /// [`GunAccuracyStacks::dispersion_factor`] and [`AccuracyStacksDef::stabilized`],
    /// and as its heated shot's level has it, see
    /// [`GunOverheatStacks::dispersion_factor`], and as its next shot being a low-charge one has it, see
    /// [`GunLowChargeShot::dispersion_factor`], and tell its client, if a client drives
    /// it, how it aims and how far it sees now.
    ///
    /// [`GunDualAccuracy::dispersion_factor`]: crate::base::ballistics::dual_accuracy::GunDualAccuracy::dispersion_factor
    /// [`ChargeableBurstDef::aiming`]: crate::game::item_def::ChargeableBurstDef::aiming
    /// [`AccuracyStacksDef::stabilized`]: crate::game::item_def::AccuracyStacksDef::stabilized
    fn apply_modifiers(&mut self, app: &mut base::App, driven: &mut Vehicle) -> io::Result<()> {

        let effects = self.stun.as_ref().map(|stun| stun.effects.scaled(stun.effect));
        driven.hull.mobility_def = match &effects {
            Some(effects) => effects.mobility(&self.mobility_def),
            None => self.mobility_def.clone(),
        };

        let factors = self.mobility_factors;
        let pillbox_def = self.siege.as_ref().and_then(Siege::pillbox_def).cloned();
        let pillbox_def = pillbox_def.as_ref();
        let mobility = &mut driven.hull.mobility_def;
        mobility.engine_power *= factors.engine_power;
        mobility.speed_forward *= factors.top_speed * pillbox_def.map_or(1.0, |pillbox_def| pillbox_def.speed_forward);
        mobility.speed_backward *= factors.top_speed * pillbox_def.map_or(1.0, |pillbox_def| pillbox_def.speed_backward);

        let pillbox_rotation = pillbox_def.map_or(1.0, |pillbox_def| pillbox_def.rotation_speed);
        for speed in &mut mobility.rotation_speed {
            *speed *= factors.traverse * pillbox_rotation;
        }

        if let Some(boosters) = self.boosters.as_ref().filter(|boosters| boosters.burning()) {
            *mobility = boosters.def.boost_def.boosted(mobility);
        }

        if let Some(liquid_boosters) = self.liquid_boosters.as_ref().filter(|boosters| boosters.burning()) {
            *mobility = liquid_boosters.def.boost_def.boosted(mobility);
        }

        let scan_stage_def = self.scanner.as_ref().and_then(InfraredScanner::stage_def);
        let turret_rotation_factor = scan_stage_def.map_or(1.0, |stage_def| stage_def.turret_rotation_speed);

        let heat_dispersion = self.gun.heat().map_or(1.0, GunHeat::dispersion_factor);
        // Its clients apply the dual accuracy themselves, from its state.
        let dual_dispersion = self.gun.dual_accuracy()
            .map_or(1.0, |dual_accuracy| dual_accuracy.dispersion_factor(self.aiming_def.dispersion_angle));
        driven.turret.aiming_def = match &effects {
            Some(effects) => effects.aiming(&self.aiming_def),
            None => self.aiming_def.clone(),
        };
        if let Some(chargeable_burst) = self.gun.chargeable_burst().filter(|burst| burst.charged()) {
            driven.turret.aiming_def = chargeable_burst.def().aiming(&driven.turret.aiming_def);
        }
        let stacks_dispersion = self.gun.accuracy_stacks().map_or(1.0, GunAccuracyStacks::dispersion_factor)
            * self.gun.overheat_stacks().map_or(1.0, GunOverheatStacks::dispersion_factor);
        if let Some(accuracy_stacks) = self.gun.accuracy_stacks().filter(|stacks| stacks.stabilized()) {
            driven.turret.aiming_def = accuracy_stacks.def().stabilized(&driven.turret.aiming_def);
        }
        let propellant_stage_def = self.gun.propellant_gun().map(GunPropellant::stage_def);
        let propellant_dispersion = propellant_stage_def.map_or(1.0, |stage_def| stage_def.dispersion_factor);
        let low_charge_dispersion = self.gun.low_charge_shot().map_or(1.0, GunLowChargeShot::dispersion_factor);
        let pillbox_dispersion = pillbox_def.map_or(1.0, |pillbox_def| pillbox_def.dispersion);
        driven.turret.aiming_def.aiming_time *= propellant_stage_def.map_or(1.0, |stage_def| stage_def.aiming_time_factor);
        driven.turret.aiming_def.turret_rotation_speed *= turret_rotation_factor;
        driven.turret.aiming_def.dispersion_angle *= heat_dispersion
            * dual_dispersion
            * stacks_dispersion
            * propellant_dispersion
            * low_charge_dispersion
            * pillbox_dispersion;
        self.apply_reload_factor();

        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else { return Ok(()) };
        let turret = &driven.turret;
        let stun_dispersion = effects.as_ref().map_or(1.0, |effects| effects.min_dispersion);
        let dispersion_factor = stun_dispersion
            * heat_dispersion
            * stacks_dispersion
            * propellant_dispersion
            * low_charge_dispersion
            * pillbox_dispersion;

        let mut own_vehicle = app.component(own_vehicle)?;
        own_vehicle.set_targetingInfo(Some(targeting_info(&turret.aiming_def, dispersion_factor, turret.yaw, turret.pitch)))?;
        own_vehicle.set_syncVehicleAttrs(schema::VehicleSyncAttrs {
            circularVisionRadius: self.view_range() as u16,
            gunPiercing: 1.0,
            gunShotsSpeed: 1.0,
        })

    }

    // -- Its siege mode --

    /// Step its siege mode at game time `now`, `driven` in the world: one that switches
    /// on its own, see [`AutoSiegeDef`](crate::game::item_def::AutoSiegeDef), switches
    /// on below its speed and off above its own, then its switching ends once due, see
    /// [`Self::finish_switching`].
    pub fn step_siege(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let auto = self.siege.as_ref()
            .and_then(|siege| siege.def.auto_siege_def.as_ref().map(|auto| (siege.state(), auto.on_below, auto.off_above)));

        if let Some((state, on_below, off_above)) = auto {
            let speed = driven.hull.speed.abs();
            if state == SiegeState::Disabled && speed < on_below {
                self.start_switching(app, driven, now, SiegeMode::Siege)?;
            } else if state == SiegeState::Enabled && speed > off_above {
                self.start_switching(app, driven, now, SiegeMode::Drive)?;
            }
        }

        self.finish_switching(app, driven, now)

    }

    /// Its client switches its siege mode on or off at game time `now`, `driven` in the
    /// world, see [`Self::start_switching`]. Without one, it stays as it is, as it does
    /// for a gun firing early, whose low charge switches it, see
    /// [`Self::step_low_charge_shot`].
    pub fn switch_siege(&mut self, app: &mut base::App, driven: &mut Vehicle, client: ClientKey, now: f64, on: bool) -> io::Result<()> {
        if self.siege.is_none() {
            warn!(%client, on, "Ignored a siege mode switch without one");
            return Ok(());
        }
        if self.gun.low_charge_shot().is_some() {
            debug!(%client, on, "Refused a siege mode switch: its low charge switches it");
            return Ok(());
        }
        let mode = if on { SiegeMode::Siege } else { SiegeMode::Drive };
        self.start_switching(app, driven, now, mode)
    }

    /// Its client pressed its siege key, shortly or held, at game time `now`, `driven`
    /// in the world: a vehicle with a pillbox mode switches from the mode it is in, or
    /// switches to, as its client's hints tell, see [`Self::start_switching`].
    ///
    /// ```text
    /// from      short    held
    /// drive     siege    pillbox
    /// siege     drive    pillbox
    /// pillbox   siege    drive
    /// ```
    pub fn switch_pillbox_siege(
        &mut self,
        app: &mut base::App,
        driven: &mut Vehicle,
        client: ClientKey,
        now: f64,
        held: bool,
    ) -> io::Result<()> {

        let Some(siege) = self.siege.as_ref().filter(|siege| siege.def.pillbox_def.is_some()) else {
            warn!(%client, held, "Ignored a pillbox mode switch without one");
            return Ok(());
        };

        let mode = match (siege.next_mode, held) {
            (SiegeMode::Drive, false) => SiegeMode::Siege,
            (SiegeMode::Siege, false) => SiegeMode::Drive,
            (SiegeMode::Pillbox, false) => SiegeMode::Siege,
            (SiegeMode::Pillbox, true) => SiegeMode::Drive,
            (_, true) => SiegeMode::Pillbox,
        };

        self.start_switching(app, driven, now, mode)

    }

    /// Switch to the given mode at game time `now`, `driven` in the world, unless it
    /// switches to it already: it takes its definition's time from the mode it is in,
    /// from the one it switched to if it switched, see [`Siege::switch_time_to`],
    /// stopped meanwhile if its definition stops its engine, its gun at its static yaw
    /// and pitch, then moves and aims as in its new mode, see [`Self::finish_switching`].
    fn start_switching(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64, mode: SiegeMode) -> io::Result<()> {

        let entity_id = self.entity.id();
        let Some(siege) = &mut self.siege else { return Ok(()) };

        if siege.next_mode != mode {
            siege.mode = siege.next_mode;
            let time = siege.switch_time_to(mode);
            siege.next_mode = mode;
            siege.switch_time = time;
            siege.until = now + f64::from(time);
            if mode == SiegeMode::Drive {
                self.gun.set_shot_defs(&siege.default_shot_defs);
            }
            driven.hull.engine_stopped = siege.def.stop_engine;
            driven.turret.switching = true;
            // Out of its pillbox mode, it no longer moves and aims as in it.
            self.apply_modifiers(app, driven)?;
            info!(%entity_id, ?mode, time, "Switched the siege mode");
        }

        self.show_siege(app, now)?;
        self.finish_switching(app, driven, now)

    }

    /// Tell the clients where it is in switching its siege mode at game time `now`, its
    /// own client how long is left of it too.
    fn show_siege(&self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(siege) = &self.siege else { return Ok(()) };
        app.entity(self.entity)?.set_siegeState(siege.state() as u8)?;

        if let Some(switcher) = self.client_driver().and_then(|driver| driver.shell_switcher) {
            let mut switcher = app.component(switcher)?;
            switcher.set_status(siege.switcher_status())?;
            switcher.set_publicStatus(siege.switcher_public_status())?;
        }

        if let Some(component) = self.client_driver().and_then(|driver| driver.pillbox_siege) {
            let mut component = app.component(component)?;
            component.set_status(siege.pillbox_status())?;
            component.set_publicStatus(siege.pillbox_public_status())?;
        }

        let Some(own_vehicle) = self.client_driver()
            .and_then(|driver| driver.own_vehicle) else { return Ok(()) };

        app.component(own_vehicle)?.set_siegeStateStatus(Some(schema::SiegeStateStatus {
            status: siege.state() as u8,
            endTime: siege.until as f32,
            timeLeft: (siege.until - now).max(0.0) as f32,
        }))

    }

    /// Once its siege mode's switching ends, by game time `now`, `driven` in the world
    /// moves and aims as in its new mode, as its crew's stun has it, see
    /// [`Self::apply_modifiers`], its engine on again, its gun free, and the clients are
    /// told.
    fn finish_switching(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64) -> io::Result<()> {

        let Some(siege) = &mut self.siege else { return Ok(()) };
        if now < siege.until || siege.mode == siege.next_mode {
            return Ok(());
        }

        siege.mode = siege.next_mode;
        if siege.mode == SiegeMode::Drive {
            self.mobility_def = siege.default_mobility_def.clone();
            self.aiming_def = siege.default_aiming_def.clone();
        } else {
            self.gun.set_shot_defs(&siege.def.shot_defs);
            self.mobility_def = siege.def.mobility_def.clone();
            self.aiming_def = siege.def.aiming_def.clone();
        }
        driven.hull.engine_stopped = false;
        driven.turret.switching = false;
        self.apply_modifiers(app, driven)?;
        self.show_siege(app, now)

    }

    // -- Its semi-automatic loading --

    /// Step its semi-automatic loading, if it has one, at game time `now`: once it loses
    /// a level, see [`BattleFury::step`], its gun reloads slower, and its clients are
    /// told.
    pub fn step_fury(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let Some(fury) = &mut self.fury else { return Ok(()) };
        if !fury.step(now) {
            return Ok(());
        }

        self.apply_reload_factor();
        self.show_fury(app)

    }

    /// It hit an enemy at game time `now`, destroying it if `killed`: its semi-automatic
    /// loading, if it has one, gains levels, see [`BattleFury::hit`], its gun reloading
    /// faster, and its clients are told.
    pub fn fury_hit(&mut self, app: &mut base::App, now: f64, killed: bool) -> io::Result<()> {

        let Some(fury) = &mut self.fury else { return Ok(()) };
        fury.hit(now, killed);

        self.apply_reload_factor();
        self.show_fury(app)

    }

    /// Its gun reloads as its crew's stun and its semi-automatic loading's level have
    /// it.
    fn apply_reload_factor(&mut self) {
        let stun_reload = self.stun.as_ref().map_or(1.0, |stun| stun.effects.scaled(stun.effect).reload_time);
        let fury_reload = self.fury.as_ref().map_or(1.0, BattleFury::reload_factor);
        let pillbox_reload = self.siege.as_ref()
            .and_then(Siege::pillbox_def)
            .map_or(1.0, |pillbox_def| pillbox_def.reload_time);
        self.gun.set_reload_factor(stun_reload * fury_reload * pillbox_reload);
    }

    /// Tell the clients its semi-automatic loading's level, if a client drives it.
    fn show_fury(&self, app: &mut base::App) -> io::Result<()> {
        let Some(fury) = &self.fury else { return Ok(()) };
        let Some(component) = self.client_driver().and_then(|driver| driver.battle_fury) else { return Ok(()) };
        app.component(component)?.set_abilityState(fury.status())
    }

    // -- Its rocket boosters --

    /// Step its rocket boosters, if it has some, at game time `now`, while the battle is
    /// `fighting` or not, `driven` in the world, see [`RocketBoosters::step`]: out of
    /// use once it is destroyed, they push it as they light, within their speed limits,
    /// staged ones' rockets burn as it is driven, see [`RocketBoosters::steer`], and its
    /// clients are told where they are as that changes, it moving as they have it, see
    /// [`Self::apply_modifiers`].
    pub fn step_boosters(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64, fighting: bool) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();
        let Some(boosters) = &mut self.boosters else { return Ok(()) };

        let changed = if alive { 
            boosters.step(now, fighting) 
        } else { 
            boosters.disable(now)
        };
        let steered = boosters.steer(driven.hull.flags);

        let push_def = &boosters.def.push_def;
        let pushing = boosters.pushing(now) && push_def.pushes_at(driven.hull.speed);
        driven.hull.thrust = pushing.then(|| HullThrust {
            force: Vec3::Z * push_def.force,
            point: push_def.point,
        });

        if steered {
            debug!(%entity_id, sides = ?boosters.sides(), "Changed the burning jet boosters' sides");
        }
        if !changed && !steered {
            return Ok(());
        }

        if changed {
            debug!(%entity_id, state = ?boosters.state(), "Changed the rocket boosters' state");
            self.apply_modifiers(app, driven)?;
        }
        self.show_boosters(app)

    }

    /// Tell the clients where its rocket boosters are: if a client drives it, their
    /// state, staged ones' burning rockets too, and staged ones' rockets active in their
    /// replicated prefab while they burn.
    fn show_boosters(&mut self, app: &mut base::App) -> io::Result<()> {

        let Some(boosters) = &self.boosters else { return Ok(()) };

        if let Some(replicated_rockets) = &mut self.replicated_rockets {
            replicated_rockets.show(app, boosters.burning())?;
        }

        let Some(driver) = self.client_driver() else { return Ok(()) };
        if let Some(rockets) = driver.rocket_acceleration {
            app.component(rockets)?.set_stateStatus(Some(boosters.status()))?;
        }
        if let Some(rockets) = driver.staged_jet_boosters {
            let mut rockets = app.component(rockets)?;
            rockets.set_stateStatus(Some(boosters.status()))?;
            rockets.set_acceleratorStatus(boosters.sides() as u8)?;
        }
        Ok(())

    }

    /// Its client lights its rocket boosters at game time `now`, `driven` in the world,
    /// while the battle is `fighting` and it is alive, if they are ready, see
    /// [`RocketBoosters::light`]: it moves as they have it, see
    /// [`Self::apply_modifiers`], they push it from its next step, see
    /// [`Self::step_boosters`], and its clients are told.
    pub fn light_boosters(
        &mut self,
        app: &mut base::App,
        driven: &mut Vehicle,
        client: ClientKey,
        now: f64,
        fighting: bool,
    ) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();

        let Some(boosters) = &mut self.boosters else {
            warn!(%client, "Ignored rocket boosters without any");
            return Ok(());
        };

        if !fighting || !alive {
            debug!(%client, "Refused rocket boosters: the battle is not on, or the vehicle is destroyed");
            return Ok(());
        }

        if !boosters.light(now) {
            debug!(%client, state = ?boosters.state(), "Refused rocket boosters: they are not ready");
            return Ok(());
        }

        info!(%client, %entity_id, uses = boosters.status().reuseCount, "Lit the rocket boosters");
        self.apply_modifiers(app, driven)?;
        self.show_boosters(app)

    }

    // -- Its liquid fuel boosters --

    /// Step its liquid fuel boosters, if it has some, at game time `now`, while the
    /// battle is `fighting` or not, `driven` in the world, see [`LiquidBoosters::step`]:
    /// out of use once it is destroyed, they push it as they light, and its clients are
    /// told where they are as that changes, it moving as they have it, see
    /// [`Self::apply_modifiers`].
    pub fn step_liquid_boosters(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64, fighting: bool) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();
        let Some(liquid_boosters) = &mut self.liquid_boosters else { return Ok(()) };

        let changed = if alive {
            liquid_boosters.step(now, fighting)
        } else {
            liquid_boosters.disable(now)
        };

        driven.hull.thrust = liquid_boosters.pushing(now).then(|| HullThrust {
            force: Vec3::Z * liquid_boosters.def.push_def.force,
            point: liquid_boosters.def.push_def.point,
        });

        if !changed {
            return Ok(());
        }

        debug!(%entity_id, state = ?liquid_boosters.state(), "Changed the liquid fuel boosters' state");
        self.apply_modifiers(app, driven)?;
        self.show_liquid_boosters(app)

    }

    /// Tell the clients where its liquid fuel boosters are, if a client drives it.
    fn show_liquid_boosters(&self, app: &mut base::App) -> io::Result<()> {
        let Some(liquid_boosters) = &self.liquid_boosters else { return Ok(()) };
        let Some(nitro) = self.client_driver().and_then(|driver| driver.rechargeable_nitro) else { return Ok(()) };
        app.component(nitro)?.set_stateStatus(Some(liquid_boosters.status()))
    }

    /// Its client lights its liquid fuel boosters at game time `now`, or puts them out
    /// as `lit` says, `driven` in the world, while the battle is `fighting` and it is
    /// alive, see [`LiquidBoosters::light`] and [`LiquidBoosters::put_out`]: it moves as
    /// they have it, see [`Self::apply_modifiers`], they push it from its next step as
    /// they light, see [`Self::step_liquid_boosters`], and its clients are told.
    pub fn switch_liquid_boosters(
        &mut self,
        app: &mut base::App,
        driven: &mut Vehicle,
        client: ClientKey,
        lit: bool,
        now: f64,
        fighting: bool,
    ) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();

        let Some(liquid_boosters) = &mut self.liquid_boosters else {
            warn!(%client, "Ignored liquid fuel boosters without any");
            return Ok(());
        };

        if !fighting || !alive {
            debug!(%client, lit, "Refused liquid fuel boosters: the battle is not on, or the vehicle is destroyed");
            return Ok(());
        }

        let switched = if lit { liquid_boosters.light(now) } else { liquid_boosters.put_out(now) };
        if !switched {
            debug!(%client, lit, state = ?liquid_boosters.state(), "Refused liquid fuel boosters: not in a state to switch");
            return Ok(());
        }

        info!(%client, %entity_id, lit, status = ?liquid_boosters.status(), "Switched the liquid fuel boosters");
        self.apply_modifiers(app, driven)?;
        self.show_liquid_boosters(app)

    }

    // -- Its infrared scanner --

    /// Step its infrared scanner, if it has one, at game time `now`, while the battle is
    /// `fighting` or not, `driven` in the world, see [`InfraredScanner::step`]: out of
    /// use once it is destroyed, and its clients are told where it is as that changes,
    /// its turret turning as it has it, see [`Self::apply_modifiers`].
    pub fn step_scanner(&mut self, app: &mut base::App, driven: &mut Vehicle, now: f64, fighting: bool) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();
        let Some(scanner) = &mut self.scanner else { return Ok(()) };

        let changed = if alive {
            scanner.step(now, fighting)
        } else {
            scanner.disable(now)
        };
        if !changed {
            return Ok(());
        }

        debug!(%entity_id, state = ?scanner.state(), "Changed the infrared scanner's state");
        self.apply_modifiers(app, driven)?;
        self.show_scanner(app)

    }

    /// Tell the clients where its infrared scanner is and its scan, if a client drives
    /// it.
    fn show_scanner(&self, app: &mut base::App) -> io::Result<()> {

        let Some(scanner) = &self.scanner else { return Ok(()) };
        let Some(sight_pointer) = self.client_driver().and_then(|driver| driver.sight_pointer) else { return Ok(()) };

        let mut component = app.component(sight_pointer)?;
        component.set_status(scanner.status())?;
        component.set_abilityInfo(scanner.ability_info(self.view_range()))

    }

    /// Its client switches its infrared scanner on at game time `now`, or off as `on`
    /// says, `driven` in the world, while the battle is `fighting` and it is alive, see
    /// [`InfraredScanner::switch_on`] and [`InfraredScanner::switch_off`]: its turret
    /// turns as it has it, see [`Self::apply_modifiers`], and its clients are told.
    pub fn switch_scanner(
        &mut self,
        app: &mut base::App,
        driven: &mut Vehicle,
        client: ClientKey,
        on: bool,
        now: f64,
        fighting: bool,
    ) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();

        let Some(scanner) = &mut self.scanner else {
            warn!(%client, "Ignored an infrared scanner without any");
            return Ok(());
        };

        if !fighting || !alive {
            debug!(%client, on, "Refused an infrared scanner: the battle is not on, or the vehicle is destroyed");
            return Ok(());
        }

        let switched = if on { scanner.switch_on(now) } else { scanner.switch_off(now) };
        if !switched {
            debug!(%client, on, state = ?scanner.state(), "Refused an infrared scanner: not in a state to switch");
            return Ok(());
        }

        info!(%client, %entity_id, on, status = ?scanner.status(), "Switched the infrared scanner");
        self.apply_modifiers(app, driven)?;
        self.show_scanner(app)

    }

    /// Tell its clients, if a client drives it, whether some enemy is within its
    /// infrared scanner's sector, `under_scan`, and its client whether it is within an
    /// enemy's, `scanned`, once either changes.
    pub fn show_scan(&mut self, app: &mut base::App, under_scan: bool, scanned: bool) -> io::Result<()> {

        if self.scanner.as_mut().is_some_and(|scanner| scanner.set_under_scan(under_scan)) {
            self.show_scanner(app)?;
        }

        let Driver::Client(driver) = &mut self.driver else { return Ok(()) };
        if driver.scanned == scanned {
            return Ok(());
        }
        driver.scanned = scanned;

        let Some(own_vehicle) = driver.own_vehicle else { return Ok(()) };
        debug!(client = %driver.client, scanned, "Changed whether an enemy infrared scanner scans the vehicle");
        app.component(own_vehicle)?.onSightPointerInSectorChanged(scanned)

    }

    /// Its infrared scanner spotted the `enemy`, hidden until then: its client's gauge
    /// flashes.
    pub fn scanner_spotted(&self, app: &mut base::App, enemy: EntityId) -> io::Result<()> {
        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else { return Ok(()) };
        app.component(own_vehicle)?.onSightPointerEnemySpotted(enemy)
    }

    /// An enemy infrared scanner spotted it, hidden until then: its client's sixth
    /// sense lights.
    pub fn spotted_by_scanner(&self, app: &mut base::App) -> io::Result<()> {
        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else { return Ok(()) };
        app.component(own_vehicle)?.onSightPointerVehicleDetected()
    }

    // -- Its laser target designator --

    /// Step its laser target designator at game time `now`, while the battle is
    /// `fighting`, see [`TargetDesignator::step`], its clients told once it changes
    /// state, and end its marks by enemy designators once over, or once it is destroyed.
    pub fn step_designator(&mut self, app: &mut base::App, now: f64, fighting: bool) -> io::Result<()> {

        self.end_designator_marks(app, now)?;

        let alive = self.alive();
        let Some(designator) = self.designator.as_mut().filter(|_| alive) else { return Ok(()) };
        if !designator.step(now, fighting) {
            return Ok(());
        }

        debug!(entity_id = %self.entity.id(), state = ?designator.ability_state(), "Changed the laser target designator's state");
        self.show_designator(app)

    }

    /// End its marks by enemy designators over at game time `now`, or all of them once
    /// it is destroyed: its clients are told.
    fn end_designator_marks(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        let alive = self.alive();
        let Some(component) = self.designator_target else { return Ok(()) };

        if self.designator_mark.is_some_and(|mark| !alive || now >= mark.until) {
            self.designator_mark = None;
            app.component(component)?.set_spottedMarker(None)?;
        }

        if self.unspotted_until.is_some_and(|until| !alive || now >= until) {
            self.unspotted_until = None;
            app.component(component)?.set_hasUnspottedIndicator(false)?;
        }

        Ok(())

    }

    /// Tell the clients where its laser target designator is, if a client drives it.
    fn show_designator(&self, app: &mut base::App) -> io::Result<()> {

        let Some(designator) = &self.designator else { return Ok(()) };
        let Some(component) = self.client_driver().and_then(|driver| driver.target_designator) else { return Ok(()) };

        app.component(component)?.set_abilityState(designator.ability_state())

    }

    /// Its client switches its laser target designator on at game time `now`, while
    /// the battle is `fighting` and it is alive, see [`TargetDesignator::switch_on`]:
    /// its clients are told.
    pub fn switch_designator(&mut self, app: &mut base::App, client: ClientKey, now: f64, fighting: bool) -> io::Result<()> {

        let entity_id = self.entity.id();
        let alive = self.alive();

        let Some(designator) = &mut self.designator else {
            warn!(%client, "Ignored a laser target designator without any");
            return Ok(());
        };

        if !fighting || !alive {
            debug!(%client, "Refused a laser target designator: the battle is not on, or the vehicle is destroyed");
            return Ok(());
        }

        if !designator.switch_on(now) {
            debug!(%client, state = ?designator.ability_state(), "Refused a laser target designator: not ready");
            return Ok(());
        }

        info!(%client, %entity_id, "Switched the laser target designator on");
        self.show_designator(app)

    }

    /// Whether it has a laser target designator.
    pub fn has_designator(&self) -> bool {
        self.designator.is_some()
    }

    /// The mark its laser target designator's shot leaves at game time `now` on an
    /// enemy spotted as it hits, if it has one, see [`TargetDesignator::spotted_mark`].
    pub fn designator_spotted_mark(&self, now: f64) -> Option<TargetDesignatorMark> {
        self.designator.as_ref().map(|designator| designator.spotted_mark(self.entity.id(), now))
    }

    /// How long its laser target designator's shot shows its team an enemy it hits
    /// hidden, in seconds, if it has one.
    pub fn designator_unspotted_time(&self) -> Option<f32> {
        self.designator.as_ref().map(|designator| designator.def.unspotted_mark_time)
    }

    /// An enemy designator's shot hit it spotted: it is marked, its clients told, see
    /// [`TargetDesignatorMark`].
    pub fn mark_designated(&mut self, app: &mut base::App, mark: TargetDesignatorMark) -> io::Result<()> {
        self.designator_mark = Some(mark);
        let component = self.designator_target(app)?;
        app.component(component)?.set_spottedMarker(Some(mark.spotted_marker()))
    }

    /// An enemy designator's shot hit it hidden: its enemies are shown where until
    /// game time `until`, which its own client warns of.
    pub fn mark_designated_hidden(&mut self, app: &mut base::App, until: f64) -> io::Result<()> {
        self.unspotted_until = Some(until);
        let component = self.designator_target(app)?;
        app.component(component)?.set_hasUnspottedIndicator(true)
    }

    /// Its component of the enemy designators' shots that hit it, added the first
    /// time.
    fn designator_target(&mut self, app: &mut base::App) -> io::Result<ComponentKey<schema::TargetDesignatorTargetController>> {

        if let Some(component) = self.designator_target {
            return Ok(component);
        }

        let mut entity = app.entity(self.entity)?;
        let mut component = entity.add_component::<schema::TargetDesignatorTargetController>(Audience::AllClients)?;
        component.set_spottedMarker(None)?;
        component.set_hasUnspottedIndicator(false)?;
        let key = component.key();
        self.designator_target = Some(key);
        Ok(key)

    }

    // -- In water --

    /// Whether it drowns at game time `now`, `driven` in the world: once its turret is
    /// under water, see `Turret::under_water`, it is counted down [`DROWN_TIME`], see
    /// [`Self::show_water`]; out of it before, the countdown stops. It drowns once the
    /// countdown ends, see [`Self::drown`], unless it is invincible. Flying through
    /// everything, see `Hull::noclip`, it is never under water.
    pub fn drowns(&mut self, app: &mut base::App, battle: u32, driven: &Vehicle, now: f64) -> io::Result<bool> {

        let under = driven.turret.under_water() && !driven.hull.noclip;
        if under == self.under_water.is_some() {
            return Ok(self.invincible.is_none() && self.under_water.is_some_and(|since| now >= since + DROWN_TIME));
        }

        self.under_water = under.then_some(now);
        info!(battle, entity_id = %self.entity.id(), "{} a vehicle", if under { "Submerged" } else { "Surfaced" });
        self.show_water(app, now)?;
        Ok(false)

    }

    /// Tell its client, if a client drives it, whether it is under water at game time
    /// `now`: its countdown to drowning, or none.
    fn show_water(&self, app: &mut base::App, now: f64) -> io::Result<()> {
        let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) else { return Ok(()) };
        let under = self.under_water.is_some();
        let (level, end) = if under { (DrownLevel::Danger, now + DROWN_TIME) } else { (DrownLevel::Safe, now) };
        app.component(own_vehicle)?.set_drownLevel(Some(schema::DrownLevel {
            level: level as u8,
            times: vec![now, end],
        }))
    }

    /// It drowns at game time `now`, in this battle: its health drops to none, by its own
    /// doing, as the captured server shows a vehicle's fall, its fire put out and its
    /// countdown gone, and every client lists it destroyed, drowned, on each of these.
    pub fn drown(
        &mut self,
        app: &mut base::App,
        battle: u32,
        vehicles_infos: impl Iterator<Item = ComponentKey<schema::AvatarVehiclesInfo>>,
        now: f64,
    ) -> io::Result<()> {

        let entity_id = self.entity.id();
        let old_health = self.health;
        self.health = 0;
        if let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) {
            app.component(own_vehicle)?.set_vehicleHealthInfo(vehicle_health_info(entity_id, 0))?;
        }

        let mut entity = app.entity(self.entity)?;
        entity.set_health(0)?;
        entity.onHealthChanged(0, old_health as i16, entity_id, AttackReason::Drowning as u8, -1)?;
        if let Some((fire, _)) = self.fire.take() {
            app.remove_component(fire)?;
        }
        info!(battle, %entity_id, "Drowned a vehicle: {old_health} -> 0");

        self.under_water = None;
        self.show_water(app, now)?;
        self.mark_destroyed(app, vehicles_infos, entity_id, AttackReason::Drowning)

    }

    // -- Its damage --

    /// Put out its fire at game time `now`, if it is due to go out, in this battle.
    pub fn put_out_fire(&mut self, app: &mut base::App, battle: u32, now: f64) -> io::Result<()> {
        if let Some((fire, _)) = self.fire.take_if(|&mut (_, until)| until <= now) {
            app.remove_component(fire)?;
            info!(battle, entity_id = %self.entity.id(), "Put out a vehicle's fire");
        }
        Ok(())
    }

    /// It takes a shell's damage at game time `now`, in this battle, varied by up to
    /// [`DAMAGE_SPREAD`] either way: its health drops, in its `schema::OwnVehicle` too
    /// when a client drives it, and the clients see the hit, as the captured server
    /// shows one. A damaging hit sets it on fire, which a kill puts out, and counts as
    /// taken, a shell it stopped, alive, as blocked, once a shell, see
    /// [`VehicleEfficiency`]. A wreck takes none, its clients only see the hit; an
    /// invincible vehicle its own, down to 1 health point at least, see
    /// [`Self::invincible`]. A decisive shell piercing it with less health than its
    /// damage, before its spread, destroys its ammo bay, and it with it, see
    /// [`Shot::decisive`]. The damage it took, at most the health it had, which its
    /// shooter counts as dealt.
    pub fn take_damage(
        &mut self,
        app: &mut base::App,
        battle: u32,
        shooter: EntityId,
        shot: &Shot,
        shell_hit: &ShellHit,
        now: f64,
    ) -> io::Result<i64> {

        let entity_id = self.entity.id();
        let old_health = self.health;
        let alive = self.alive();
        let decisive = shot.decisive && shell_hit.pierced() && (old_health as f32) < shell_hit.damage;
        let ammo_bay_destroyed = alive && decisive && self.invincible.is_none();
        let amount = match self.invincible {
            _ if !alive => 0,
            _ if ammo_bay_destroyed => old_health,
            Some(damage) => damage.min(old_health - 1).max(0),
            None => spread_damage(shell_hit.damage * self.damage_income_factor(now)).min(old_health),
        };
        self.health = (old_health - amount).max(0);
        let new_health = self.health;
        let killed = new_health == 0;
        let bounds = self.collision.parts[shell_hit.hit.part as usize].bounds;
        if ammo_bay_destroyed {
            info!(battle, %entity_id, %shooter, "Destroyed a vehicle's ammo bay: {old_health} -> 0");
        } else if amount > 0 {
            info!(battle, %entity_id, %shooter, "Damaged a vehicle: {amount}, {old_health} -> {new_health}{}", if killed { ", destroyed" } else { "" });
        }
        if amount > 0 {
            if let Some(own_vehicle) = self.client_driver().and_then(|driver| driver.own_vehicle) {
                app.component(own_vehicle)?.set_vehicleHealthInfo(vehicle_health_info(entity_id, new_health))?;
            }
            self.efficiency.took(shooter, amount, &shot.def);
        } else if alive && !shell_hit.beside && !shell_hit.pierced() && !shot.ricocheted_off.contains(&entity_id) {
            // Its armour stopped the shell, all its damage, counted once: not again as it
            // ricochets off it into it.
            let blocked = shot.def.damage_at(shot.distance()).round() as i64;
            self.efficiency.blocked(shooter, blocked, &shot.def);
        }

        let damage = Damage {
            shooter,
            amount,
            max_health: self.max_health,
            old_health,
            new_health,
            ammo_bay_destroyed,
        };
        show_damage(&mut app.entity(self.entity)?, shot, shell_hit, bounds, &damage)?;
        if let Some(sticker) = shell_hit.sticker(shot, bounds) {
            self.stick(app, sticker)?;
        }

        match (self.fire.take(), killed) {
            (Some((fire, _)), true) => app.remove_component(fire)?,
            (Some((fire, _)), false) => self.fire = Some((fire, now + FIRE_DURATION)),
            (None, true) => {}
            (None, false) if amount == 0 => {}
            (None, false) => {
                let mut entity = app.entity(self.entity)?;
                let mut fire = entity.add_component::<schema::Fire>(Audience::AllClients)?;
                fire.set_fireInfo(None)?;
                self.fire = Some((fire.key(), now + FIRE_DURATION));
                info!(battle, %entity_id, "Set a vehicle on fire");
            }
        }
        Ok(amount)

    }

    /// What the damage of the shells it takes at game time `now` is multiplied by: its
    /// designator mark's factor while it lasts, else 1.
    fn damage_income_factor(&self, now: f64) -> f32 {
        self.designator_mark
            .filter(|mark| now < mark.until)
            .map_or(1.0, |mark| mark.damage_income_factor)
    }

    /// A shell left this damage sticker on it, which every client keeps showing: appended
    /// to its stickers, or, once it has [`MAX_DAMAGE_STICKERS`], in place of its oldest
    /// one. Its clients get that sticker only, as the real server sends them, a slice
    /// appending it or a nested update replacing one.
    fn stick(&mut self, app: &mut base::App, sticker: schema::HitPoint) -> io::Result<()> {

        let mut entity = app.entity(self.entity)?;
        let count = self.stickers as u32;
        if self.stickers < MAX_DAMAGE_STICKERS {
            self.stickers += 1;
            return entity.splice_damageStickers(count, count, vec![sticker]);
        }

        let index = self.oldest_sticker;
        self.oldest_sticker = (index + 1) % MAX_DAMAGE_STICKERS;
        entity.set_damageStickers_at(vec![PathStep::Index(index as u32)], sticker)

    }

    /// Every client lists it destroyed by a shot, by whom, see [`Self::mark_destroyed`].
    pub fn mark_killed(
        &mut self,
        app: &mut base::App,
        vehicles_infos: impl Iterator<Item = ComponentKey<schema::AvatarVehiclesInfo>>,
        killer: EntityId,
    ) -> io::Result<()> {
        self.mark_destroyed(app, vehicles_infos, killer, AttackReason::Shot)
    }

    /// Every client lists it destroyed, by whom and why, in its `vehiclesInfo` entry, on
    /// each of these: the entry's changes apply once its generation changes too. Its own client's postmortem tells it too, see
    /// [`VehicleEfficiency::destroyed`].
    fn mark_destroyed(
        &mut self,
        app: &mut base::App,
        vehicles_infos: impl Iterator<Item = ComponentKey<schema::AvatarVehiclesInfo>>,
        killer: EntityId,
        reason: AttackReason,
    ) -> io::Result<()> {

        self.efficiency.destroyed(killer, reason);
        let info = &mut self.info;
        let death = schema::DeathInfo {
            victimID: info.vehicleID,
            killerID: killer,
            reasonID: reason as i8,
            equipmentID: 0,
            numVehiclesAffected: 0,
        };
        info.deathInfo = Some(death.clone());
        info.isAlive = false;
        info.__generation += 1;
        let index = self.info_index;
        for vehicles_info in vehicles_infos {
            let mut vehicles_info = app.component(vehicles_info)?;
            vehicles_info.set_vehiclesInfo_at(info_path(index, "deathInfo"), Some(death.clone()))?;
            vehicles_info.set_vehiclesInfo_at(info_path(index, "isAlive"), false)?;
            vehicles_info.set_vehiclesInfo_at(info_path(index, "__generation"), info.__generation)?;
        }

        // A wreck's crew is no longer stunned, nor does its gun shoot on.
        if self.stun.take().is_some() {
            app.entity(self.entity)?.set_stunInfo(0.0)?;
        }
        if let Some(auto_shoot) = self.gun.auto_shoot_mut() {
            auto_shoot.stop();
            self.show_auto_shoot(app, 0)?;
        }
        Ok(())

    }

    /// It destroyed an enemy, `target`: its client is told, see
    /// [`VehicleEfficiency::killed`], and every client counts it one more kill, which
    /// their scoreboard shows, in its `vehiclesInfo` entry, on each of these.
    pub fn count_kill(
        &mut self,
        app: &mut base::App,
        vehicles_infos: impl Iterator<Item = ComponentKey<schema::AvatarVehiclesInfo>>,
        target: EntityId,
    ) -> io::Result<()> {

        self.efficiency.killed(target);

        let info = &mut self.info;
        info.frags += 1;
        info.__generation += 1;
        let index = self.info_index;
        for vehicles_info in vehicles_infos {
            let mut vehicles_info = app.component(vehicles_info)?;
            vehicles_info.set_vehiclesInfo_at(info_path(index, "frags"), info.frags)?;
            vehicles_info.set_vehiclesInfo_at(info_path(index, "__generation"), info.__generation)?;
        }
        Ok(())

    }

    /// Show it on the minimap of the client of this `vehiclesInfo`, at this position in
    /// the world, or no longer: the client shows there the vehicles it knows of beyond
    /// its view area, which it has no entity of. The entry's change applies once its
    /// generation is set again, to the same.
    pub fn show_on_minimap(
        &self,
        app: &mut base::App,
        vehicles_info: ComponentKey<schema::AvatarVehiclesInfo>,
        position: Option<Vec3>,
    ) -> io::Result<()> {

        let position = position.map_or(NONE_POSITION, |position| [position.x as i16, position.z as i16]);
        let index = self.info_index;

        let mut vehicles_info = app.component(vehicles_info)?;
        vehicles_info.set_vehiclesInfo_at(info_path(index, "position"), position)?;
        vehicles_info.set_vehiclesInfo_at(info_path(index, "__generation"), self.info.__generation)

    }

}

impl ClientDriver {

    /// Its client.
    pub fn client(&self) -> ClientKey {
        self.client
    }

    /// The avatar of its client.
    pub fn avatar(&self) -> EntityKey<schema::Avatar> {
        self.avatar
    }

    /// Give its client what only it knows of its vehicle, `driven` in the world: its
    /// server reticle, its gun's marker from its `aim`, its avatar where it is, what it
    /// aims from, which must turn with the hull, and the engine's RPM, then its gear
    /// when it shifts, and its hull's tilt when it changes.
    fn show(&mut self, app: &mut base::App, driven: &Vehicle, aim: GunAim) -> io::Result<()> {

        let client = self.client;
        let avatar = self.avatar;
        if let Some(marker) = self.gun_marker {
            app.component(marker)?.set_gunMarker(Some(schema::GunMarker {
                gunPosition: aim.position,
                shotVector: aim.velocity,
                dispersion: aim.dispersion.angle,
            }))?;
        }
        // Every tick, to compare with what the client simulates.
        debug!(%client, "Stepped the vehicle: at {:?}, direction {:?}, speed {:.2}, turret {:.4} {:.4}",
            driven.hull.position, driven.hull.direction(), driven.hull.speed, driven.turret.yaw, driven.turret.pitch);
        app.set_position(avatar, driven.hull.position, Vec3::ZERO)?;
        let mut avatar_view = app.entity(avatar)?;
        avatar_view.set_ownVehicleAuxPhysicsData(driven.hull.aux_physics_data())?;
        let (gear, _) = driven.hull.engine();
        if self.engine_gear != Some(gear) {
            self.engine_gear = Some(gear);
            avatar_view.set_ownVehicleGear(gear)?;
        }
        let tilt = driven.hull.hull_aiming_pitch();
        if self.hull_tilt != Some(tilt) {
            self.hull_tilt = Some(tilt);
            avatar_view.set_ownVehicleHullAimingPitchPacked(tilt)?;
        }
        Ok(())
    }

    /// Its commander's sixth sense, the enemies spotting its vehicle or not at game time
    /// `now`: it lights [`SIXTH_SENSE_DELAY`] after they start, once until they lose it,
    /// as `onObservedByEnemy` shows it, the client keeping its lamp on for a while.
    fn sense(&mut self, app: &mut base::App, observed: bool, now: f64) -> io::Result<()> {

        if !observed {
            self.observed = None;
            return Ok(());
        }

        let (since, lit) = self.observed.get_or_insert((now, false));
        if *lit || now - *since < SIXTH_SENSE_DELAY {
            return Ok(());
        }
        *lit = true;

        let Some(own_vehicle) = self.own_vehicle else { return Ok(()) };
        info!(client = %self.client, "Lit the sixth sense");
        app.component(own_vehicle)?.onObservedByEnemy(DETECTION_RAYTRACE)

    }

}

/// Stop the gun where our turret is rather than at the client's angles, which its own
/// rotator computes slightly apart: the gun would move as it locks.
pub fn hold_gun(client: ClientKey, vehicle: &mut Vehicle, yaw: f32, pitch: f32) {
    let turret = &mut vehicle.turret;
    debug!(%client, "Held the gun: yaw {:.4}, pitch {:.4} (client: {yaw:.4}, {pitch:.4})", turret.yaw, turret.pitch);
    turret.hold(turret.yaw, turret.pitch);
}

/// The `vehiclesInfo` entry of a vehicle of the given id and public info, alive, as in
/// a random battle: no clan, badges nor missions.
fn vehicle_info(id: EntityId, public: &schema::PublicVehicleInfo, account_id: AccountId) -> schema::VehicleInfo {
    schema::VehicleInfo {
        vehicleID: id,
        isAlive: true,
        outfitCD: public.outfit.clone(),
        compDescr: public.compDescr.clone(),
        fakeName: public.name.clone(),
        name: public.name.clone(),
        team: public.team as i8,
        isAvatarReady: false,
        isTeamKiller: false,
        accountDBID: account_id.0,
        clanAbbrev: String::new(),
        clanDBID: 0,
        prebattleID: public.prebattleID,
        isPrebattleCreator: false,
        forbidInBattleInvitations: false,
        igrType: 0,
        avatarSessionID: id.0.to_string(),
        overriddenBadge: 0,
        customRoleSlotTypeId: 0,
        botDisplayStatus: 0,
        teamPanelMode: 0,
        maxHealth: public.maxHealth as i16,
        prestigeLevel: 0,
        prestigeGradeMarkID: 0,
        vehPostProgression: Vec::new(),
        personalMissionIDs: Vec::new(),
        personalMissionInfo: empty_dict(),
        events: empty_dict(),
        // Its badges, and its suffix badges.
        badges: Pickle(PickleValue::Tuple(vec![PickleValue::List(Vec::new()), PickleValue::List(Vec::new())])),
        ranked: vec![0, 0],
        deathInfo: None,
        respawnID: public.respawnID,
        stFrags: public.stFrags,
        frags: 0,
        activePetID: 0,
        tkills: 0,
        fogOfWar: 0,
        // Not on the minimap, see `BattleVehicle::show_on_minimap`.
        position: NONE_POSITION,
        __generation: 0,
    }
}

/// The path to a field of the `index`th entry of `vehiclesInfo`.
fn info_path(index: u32, field: &str) -> Vec<PathStep> {
    vec![PathStep::Index(index), PathStep::Field(field.into())]
}

/// An empty dict, as a pickle.
fn empty_dict() -> Pickle {
    Pickle(PickleValue::Dict(Default::default()))
}

/// The `publicInfo` of a vehicle of the given name, descriptor, team, health and crew
/// size: no camouflage, marks, crew skins nor frags.
fn public_info(name: String, descr: &[u8], team: Team, max_health: u16, crew: usize) -> schema::PublicVehicleInfo {
    schema::PublicVehicleInfo {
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

/// Set what every client gets of a fresh vehicle, before its creation on any: its
/// public info, its full health, its gun's angles, and its avatar if driven by a
/// client's. Its dog tag is the default one.
fn init_vehicle(entity: &mut Entity<'_, schema::Vehicle>, avatar: EntityId, public: schema::PublicVehicleInfo, gun_angles: u16) -> io::Result<()> {
    entity.set_avatarID(avatar)?;
    entity.set_gunAnglesPacked(gun_angles)?;
    entity.set_dogTag(schema::BattleDogTag {
        dogTag: default_dog_tag(),
        defaultDogTag: default_dog_tag(),
        showDogTagToKiller: false,
    })?;
    entity.set_health(public.maxHealth as i16)?;
    entity.set_publicInfo(public)?;
    entity.set_isStrafing(false)?;
    entity.set_isCrewActive(true)?;
    entity.set_damageStickers(Vec::new())?;
    entity.set_publicStateModifiers(Vec::new())?;
    entity.set_vehPostProgression(Vec::new())
}

/// Replicate the vehicle's guns' prefabs, of its type, to its clients, by gun
/// installation, those it has, which show its shots' flashes, recoil and sounds from
/// them, as the real server does: each gun's slot as a network object, a game object of
/// its prefab under it, and its `normal` child active, which holds them. The real
/// server's health observer switches each prefab to its normal state, which the
/// clients' prefab leaves to it. Their network ids, unique in the battle, follow from
/// the vehicle's index in `vehiclesInfo` and the gun installation, 0 being none.
/// Its staged jet boosters' prefab too, if it has one, in its [`ROCKETS_SLOT`], its
/// rockets inactive until they burn, see [`ReplicatedRockets`].
fn replicate_prefabs(
    entity: &mut Entity<'_, schema::Vehicle>,
    info_index: u32,
    type_descr: IntCompactDescr,
    gun_prefabs: [Option<&str>; GUN_INSTALLATIONS],
    rockets_prefab: Option<&str>,
) -> io::Result<Option<ReplicatedRockets>> {

    let mut objects = Vec::new();
    let mut slots = Vec::new();
    for (installation, prefab) in gun_prefabs.into_iter().enumerate() {

        let Some(prefab) = prefab else { continue };
        let slot_id = 1 + (info_index * GUN_INSTALLATIONS as u32 + installation as u32) * GUN_PREFAB_IDS;
        let root_id = slot_id + 1;

        objects.push(schema::GameObjectStateInfo {
            prefabPath: prefab.to_string(),
            recreateMethod: PrefabRecreateMethod::Root as u8,
            networkID: root_id,
            parentID: slot_id,
            active: true,
        });
        objects.push(schema::GameObjectStateInfo {
            prefabPath: String::new(),
            recreateMethod: PrefabRecreateMethod::Child as u8,
            networkID: root_id + 1,
            parentID: root_id,
            active: true,
        });
        slots.push(schema::VehicleHierarchyInfo {
            slotName: GUN_SLOTS[installation].to_string(),
            networkID: slot_id,
        });

    }

    let mut rockets_index = None;
    if let Some(prefab) = rockets_prefab {

        let slot_id = rockets_first_id(info_index);
        let root_id = slot_id + 1;

        objects.push(schema::GameObjectStateInfo {
            prefabPath: prefab.to_string(),
            recreateMethod: PrefabRecreateMethod::Root as u8,
            networkID: root_id,
            parentID: slot_id,
            active: true,
        });
        // Its `normal` child, then its right and left rockets.
        for (child_id, active) in [(root_id + 1, true), (root_id + 2, false), (root_id + 3, false)] {
            objects.push(schema::GameObjectStateInfo {
                prefabPath: String::new(),
                recreateMethod: PrefabRecreateMethod::Child as u8,
                networkID: child_id,
                parentID: root_id,
                active,
            });
        }
        rockets_index = Some(objects.len() - 2);
        slots.push(schema::VehicleHierarchyInfo {
            slotName: ROCKETS_SLOT.to_string(),
            networkID: slot_id,
        });

    }

    if slots.is_empty() {
        return Ok(None);
    }

    let mut point = entity.add_component::<schema::NetworkReplicationPointComponent>(Audience::AllClients)?;
    point.set_status(objects)?;
    point.set_removed(Vec::new())?;
    let point = point.key();

    let mut hierarchy = entity.add_component::<schema::NetworkVehicleHierarchy>(Audience::AllClients)?;
    hierarchy.set_vehTypeCD(type_descr.to_int() as u32)?;
    hierarchy.set_hierarchyInfo(slots)?;

    Ok(rockets_index.map(|index| ReplicatedRockets { point, index, burning: false }))

}

/// The first network id of the vehicle's staged jet boosters' prefab, its slot's, of
/// its index in `vehiclesInfo`, see [`ROCKETS_PREFAB_IDS`].
fn rockets_first_id(info_index: u32) -> u32 {
    ROCKETS_FIRST_ID + info_index * ROCKETS_PREFAB_IDS
}

/// A vehicle's staged jet boosters' rockets in their replicated prefab, see
/// [`replicate_prefabs`]: active while the boosters burn, each then cycling through its
/// nozzles, which burn or fail as `schema::StagedJetBoostersController` has it.
#[derive(Debug)]
struct ReplicatedRockets {
    /// The vehicle's component of its replicated game objects.
    point: ComponentKey<schema::NetworkReplicationPointComponent>,
    /// The index of its right rocket in the component's `status`, its left one's next.
    index: usize,
    /// Whether the rockets are active as last sent.
    burning: bool,
}

impl ReplicatedRockets {

    /// Tell the clients whether the rockets burn, if that changed.
    fn show(&mut self, app: &mut base::App, burning: bool) -> io::Result<()> {

        if burning == self.burning {
            return Ok(());
        }

        self.burning = burning;
        let mut point = app.component(self.point)?;
        for index in [self.index, self.index + 1] {
            point.set_status_at(vec![PathStep::Index(index as u32), PathStep::Field("active".into())], burning)?;
        }
        Ok(())

    }

}

/// The default dog tag, of [`DEFAULT_DOG_TAG`]'s components.
fn default_dog_tag() -> schema::DogTag {
    schema::DogTag {
        components: DEFAULT_DOG_TAG.iter()
            .map(|&(id, grade)| schema::DogTagComponent { id, progress: 0.0, grade })
            .collect(),
    }
}

/// Give the client its gun as it is: its shells and how many are left, in its magazine
/// too, the shells it loads, its reload if any, and its magazine's next shell loading
/// for one loading a shell at a time.
fn show_gun(app: &mut base::App, own: ComponentKey<schema::OwnVehicle>, entity_id: EntityId, gun: &Gun, now: f64) -> io::Result<()> {

    let mut own = app.component(own)?;
    own.set_vehicleAmmoList(gun_ammo_list(gun))?;
    own.set_vehicleSettings(vehicle_settings(entity_id, gun))?;

    if gun.reload().is_some() {
        own.set_vehicleGunReloadTime(reload_time(gun, now))?;
    }
    if gun.auto_reloads() {
        own.set_vehicleClipReloadTime(clip_reload_time(gun, now))?;
    }
    Ok(())

}

/// The `vehicleAmmoList` of a gun.
fn gun_ammo_list(gun: &Gun) -> Vec<schema::VehicleAmmo> {
    ammo_list(gun.ammo_state().map(|(def, count, in_magazine)| (def.compact_descr.to_int(), count, in_magazine)))
}

/// The `vehicleGunReloadTime` of a gun at game time `now`: the reload going on, else
/// its whole reload's length once loaded. The real server gives a quick shell change as
/// a whole reload first, then as its share, and back on loaded; the share alone is
/// enough here.
fn reload_time(gun: &Gun, now: f64) -> schema::GunReloadTime {
    match gun.reload() {
        Some(reload) => {
            // Just started, exactly its length, as the client checks it.
            let left = (reload.end - now).max(0.0) as f32;
            let left = if (reload.base_time - left).abs() < 1e-3 { reload.base_time } else { left };
            gun_reload_time(reload.base_time, reload.end as f32, left)
        }
        None => gun_reload_time(gun.reload_time(), 0.0, 0.0),
    }
}

/// The `vehicleClipReloadTime` of a magazine loading one shell at a time at game time
/// `now`: its next shell loading, as [`reload_time`] gives a reload, else both 0, full.
fn clip_reload_time(gun: &Gun, now: f64) -> schema::ClipReloadTime {

    let (base_time, end_time, time_left) = match gun.shell_loading() {
        Some(loading) => {
            let left = (loading.end - now).max(0.0) as f32;
            let left = if (loading.base_time - left).abs() < 1e-3 { loading.base_time } else { left };
            (loading.base_time, loading.end as f32, left)
        }
        None => (0.0, 0.0, 0.0),
    };

    schema::ClipReloadTime {
        baseTime: base_time,
        clipTime: 0.0,
        endTime: end_time,
        firstTime: gun.reload_time(),
        isBoostApplicable: false,
        stunned: gun.reload_slowed(),
        timeLeft: time_left,
    }

}

/// The `status` of a gun's stationary reload at game time `now`: its reload's times
/// while it reloads, and when its delay ends while it waits one.
fn stationary_reload_status(stationary_reload: &GunStationaryReload, now: f64) -> schema::StationaryReloadStatus {

    let (base_time, time_left) = match stationary_reload.reload() {
        Some(reload) => (reload.base_time, (reload.end - now).max(0.0) as f32),
        None => (0.0, 0.0),
    };

    schema::StationaryReloadStatus {
        state: stationary_reload.state() as u8,
        baseTime: base_time,
        timeLeft: time_left,
        gunLockMask: 0,
        sequenceEndTime: stationary_reload.delay_end().unwrap_or(0.0) as f32,
    }

}

/// The `status` of a gun's charge at game time `now`, for a gun of one: its charge as
/// of its last change, which its clients run on from, and whether the shell loaded is
/// one it boosts none of.
fn propellant_gun_status(gun: &Gun, now: f64) -> Option<schema::PropellantGunStatus> {

    let propellant = gun.propellant_gun()?;
    let (last_shot_time, last_shot_charge) = propellant.last_shot();
    Some(schema::PropellantGunStatus {
        state: propellant.state() as u8,
        chargeStageID: propellant.stage() as u8,
        chargeProgress: propellant.charge(),
        isOverchargeEnabled: propellant.overcharge(),
        isSwitchCooldownActive: propellant.switch_cooling(now),
        updateTimestamp: propellant.charge_time() as f32,
        isForbiddenShell: gun.propellant_forbidden(),
        lastShotTimestamp: last_shot_time as f32,
        lastShotCharge: last_shot_charge,
    })

}

/// A rocket launcher's status, and how its prefab shows it.
fn rocket_launcher_status(
    secondary_gun: &SecondaryGun,
) -> (schema::AuxiliaryRocketLauncherStatus, schema::AuxiliaryRocketLauncherVisualStatus) {

    let reload = secondary_gun.reload();
    let status = schema::AuxiliaryRocketLauncherStatus {
        state: secondary_gun.state() as u8,
        baseTime: reload.map_or(0.0, |reload| reload.base_time),
        endTime: reload.map_or(-1.0, |reload| reload.end as f32),
    };
    let visual_status = schema::AuxiliaryRocketLauncherVisualStatus {
        isReloaded: reload.is_none(),
        reloadStartTime: reload.map_or(0.0, |reload| (reload.end - f64::from(reload.base_time)) as f32),
    };
    (status, visual_status)

}

/// The `status` of a gun's support weapon: its burst going on, else its reload, their
/// length and end.
fn support_weapon_status(secondary_gun: &SecondaryGun) -> schema::SupportWeaponStatus {
    let timing = secondary_gun.burst().or(secondary_gun.reload());
    schema::SupportWeaponStatus {
        state: secondary_gun.state() as u8,
        baseTime: timing.map_or(0.0, |timing| timing.base_time),
        endTime: timing.map_or(-1.0, |timing| timing.end as f32),
        gunInstallationIndex: GunInstallation::Secondary as u8,
    }
}

/// The `stateStatus` of a gun's low-charge shot at game time `now`, its gun's whole
/// reload taking `reload_time` seconds once loaded.
fn low_charge_shot_state(low_charge_shot: &GunLowChargeShot, reload_time: f32, now: f64) -> schema::LowChargeShotState {

    let reload = low_charge_shot.reload();
    let base_time = reload.map_or(reload_time, |reload| reload.base_time);
    schema::LowChargeShotState {
        reloadingState: low_charge_shot.stage() as u8,
        baseTime: base_time,
        timeLeft: reload.map_or(0.0, |reload| (reload.end - now).max(0.0) as f32),
        endTime: reload.map_or(0.0, |reload| reload.end as f32),
        lowChargeTime: low_charge_shot.low_charge_time(base_time),
    }

}

/// The `stateStatus` every client shows a gun's low-charge shot from.
fn low_charge_shot_public_state(low_charge_shot: &GunLowChargeShot) -> schema::LowChargeShotPublicState {
    schema::LowChargeShotPublicState {
        visualState: low_charge_shot.visual() as u8,
        fullShotChangeTime: low_charge_shot.full_shot_change() as f32,
    }
}

/// Set a heated shot's properties to its `component`, as it is now.
fn show_overheat_stacks(
    component: &mut Component<'_, schema::OverheatStacksController>,
    overheat_stacks: &GunOverheatStacks,
) -> io::Result<()> {

    let start = overheat_stacks.state_start();
    let end = overheat_stacks.next_change().unwrap_or(0.0);
    component.set_gainState(overheat_stacks.state() as u8)?;
    component.set_curLevel(overheat_stacks.level())?;
    component.set_delayTimerElapsed(overheat_stacks.delay())?;
    component.set_timeElapsed(overheat_stacks.step_time())?;
    component.set_timeNextGain(schema::TimeInterval { startTime: start as f32, endTime: end as f32 })

}

/// The `abilityState` of a gun's accuracy levels.
fn accuracy_stacks_state(accuracy_stacks: &GunAccuracyStacks) -> schema::AccuracyStacksState {

    let def = accuracy_stacks.def();
    let (start, end) = accuracy_stacks.next_gain().unwrap_or((0.0, 0.0));
    schema::AccuracyStacksState {
        curLevel: accuracy_stacks.level(),
        maxLevel: def.max_level,
        timeElapsed: accuracy_stacks.banked_time(),
        timeNextGain: schema::TimeInterval { startTime: start as f32, endTime: end as f32 },
        gainMaxSpdKmh: def.max_gain_speed,
        gainTime: def.gain_time,
        aimLevelBonus: def.level_dispersion_bonus,
    }

}

/// The `abilityState` of a gun's surge, if it has one, at game time `now`: its state,
/// charges and restrictions, and its next charge coming back.
fn auto_reload_surge_state(gun: &Gun, now: f64) -> Option<schema::AutoreloaderSurgeState> {

    let restrictions = gun.surge_restrictions(now);
    let surge = gun.auto_reload_surge()?;
    let (start, end) = surge.charge_interval();
    Some(schema::AutoreloaderSurgeState {
        state: surge.state() as u8,
        charges: surge.charges(),
        restrictions: restrictions.bits(),
        chargeTimeInterval: schema::TimeInterval { startTime: start as f32, endTime: end as f32 },
    })

}

/// The `dualGunState` of a dual gun at game time `now`.
fn dual_gun_state(dual_gun: &DualGun, now: f64) -> schema::DualGunState {
    schema::DualGunState {
        activeGun: dual_gun.active(),
        gunStates: dual_gun.barrel_states().iter().map(|&state| state as u8).collect(),
        cooldowns: dual_gun.cooldowns().iter()
            .enumerate()
            .map(|(id, cooldown)| schema::CooldownInfo {
                id: id as u8,
                endTime: cooldown.end as f32,
                baseTime: cooldown.base_time,
                leftTime: cooldown.left(now),
            })
            .collect(),
    }
}

/// The `TEMPERATURE_GUN_STATE_STATUS` of a gun's temperature: its change over a
/// [`SERVER_TICK_LENGTH`], and its time in server time, the battle's game time.
fn temperature_status(heat: &GunHeat) -> schema::TemperatureGunStateStatus {
    schema::TemperatureGunStateStatus {
        state: heat.state() as u8,
        thermalStateID: heat.thermal() as u8,
        updateTime: heat.since() as f32,
        directionFactor: heat.rate() * SERVER_TICK_LENGTH,
        currentTemperature: heat.temperature(),
        coolingPerSecFactor: heat.cooling_factor(),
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

/// A shell's damage to a vehicle.
struct Damage {
    /// The vehicle that fired the shell.
    shooter: EntityId,
    /// How much health the shell took, after its spread.
    amount: i64,
    /// The vehicle's health in full, which the client shows the damage as a share of.
    max_health: i64,
    /// The vehicle's health before the shell.
    old_health: i64,
    /// The vehicle's health after it.
    new_health: i64,
    /// Whether the shell destroyed its ammo bay, see [`Shot::decisive`]: it is shown
    /// exploding, its health special.
    ammo_bay_destroyed: bool,
}

/// Show a vehicle taking a shell's damage: from a shot, one hit point, its segment
/// encoded over the hit part's `bounds`, its params as `HitParamsEncoder` encodes them,
/// its hit effect as its context, which the clients play the impact from once, or from
/// an explosion beside it, its center; and the damage, also as a fraction of its
/// maximum health out of 255. Then, when it took damage, its new health, and its ammo
/// bay exploding once the shell destroyed it.
fn show_damage(
    vehicle: &mut Entity<'_, schema::Vehicle>,
    shot: &Shot,
    shell_hit: &ShellHit,
    bounds: [Vec3; 2],
    damage: &Damage,
) -> io::Result<()> {

    let def = &shot.def;
    let damage_factor = (damage.amount * 255 / damage.max_health.max(1)).clamp(0, 255) as u8;
    if shell_hit.beside {
        vehicle.showDamageFromExplosion(
            damage.shooter,
            shot.end,
            def.effects_index,
            damage.amount as i32,
            damage_factor,
            shot.installation as u8,
        )?;
    } else {
        vehicle.showDamageFromShot(
            damage.shooter,
            vec![shell_hit.point(shot, bounds, shell_hit.effect as u8)],
            def.effects_index,
            def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS),
            damage.amount as i32,
            damage_factor,
            0, // The last material is not a shield.
            shot.end_velocity.length(),
            shot.installation as u8,
        )?;
    }

    if damage.amount == 0 {
        return Ok(());
    }

    let new_health = if damage.ammo_bay_destroyed { AMMO_BAY_DESTROYED_HEALTH } else { damage.new_health as i16 };
    vehicle.set_health(new_health)?;
    // No extended reason.
    vehicle.onHealthChanged(new_health, damage.old_health as i16, damage.shooter, AttackReason::Shot as u8, -1)?;

    if damage.ammo_bay_destroyed {
        vehicle.showAmmoBayEffect(AMMO_BAY_POWDER_EXPLOSION, AMMO_BAY_FIREBALL_VOLUME, 0.0)?;
    }
    Ok(())

}


/// How its general wheels steer and roll, as `steeringAngles` and `wheelsScroll` pack
/// them: those that steer, pointing where they go on the circle they steer it on,
/// `Hull::wheels_steer`, or, a chassis turning on the spot, as the hull turns, its
/// curvature its turning over its speed, straight under [`MOVING_SPEED`], see
/// [`GeneralWheels::angle`], by [`pack_wheel_steering`]; and each rolling as fast as its
/// centre goes along its heading, by [`pack_wheel_scroll`].
///
/// ```text
///   a wheel at (x, z) of a hull going `speed` ahead, `slide` right, turning `yaw_rate`
///   to the right, moves (slide + z · yaw_rate, speed - x · yaw_rate): to the right, and
///   ahead; turned δ, it rolls at right · sin δ + ahead · cos δ
/// ```
fn wheels_motion(hull: &Hull, wheels: &GeneralWheels) -> (Vec<u8>, Vec<u8>) {

    let curvature = if !wheels.turns_on_spot {
        wheels.curvature(hull.wheels_steer)
    } else if hull.speed.abs() < MOVING_SPEED {
        0.0
    } else {
        let tightest = wheels.turning(true);
        (hull.yaw_rate / hull.speed).clamp(-tightest, tightest)
    };
    let mut steering = Vec::new();
    let mut scroll = Vec::new();
    for wheel in wheels.all() {
        let right = hull.slide + wheel.center.z * hull.yaw_rate;
        let ahead = hull.speed - wheel.center.x * hull.yaw_rate;
        let angle = wheels.angle(wheel, curvature);
        if wheel.steers {
            steering.push(pack_wheel_steering(angle));
        }
        scroll.push(pack_wheel_scroll(right * angle.sin() + ahead * angle.cos()));
    }

    (steering, scroll)

}

/// A wheel's steering, in radians, positive to the right, as the client's
/// `WoT.unpackWheelSteering` reads it: over ±π/2, 0 at 127.5.
fn pack_wheel_steering(angle: f32) -> u8 {
    (angle * 255.0 / PI + 127.5).round().clamp(0.0, 255.0) as u8
}

/// A wheel's speed along its heading, in m/s, as the client's `WoT.unpackWheelScroll`
/// reads it: over ±25 m/s, 0 at 127.
fn pack_wheel_scroll(speed: f32) -> u8 {
    (speed * 127.5 / WHEEL_SCROLL_MAX + 127.0).round().clamp(0.0, 255.0) as u8
}



#[cfg(test)]
mod tests {

    use crate::base::physics::fixture::chieftain_mobility;
    use crate::game::item_def::GeneralWheel;
    use super::*;

    #[test]
    fn packs_wheels_as_the_client_reads_them() {

        // As the client's `WoT.packWheelSteering` and `WoT.packWheelScroll` pack them.
        assert_eq!([0.0, 1.0, -1.0, 0.1, 0.5].map(pack_wheel_steering), [128, 209, 46, 136, 168]);
        assert_eq!([0.0, 1.0, -1.0, 10.0, 0.1].map(pack_wheel_scroll), [127, 132, 122, 178, 128]);

    }

    #[test]
    fn steers_its_wheels_where_they_go() {

        // Six wheels, those in front and behind steering, the rear ones against the front
        // ones, 15° at their lock.
        let wheels = GeneralWheels::new(&[
            wheel(-1.1, -2.0, -15.0, -5.0),
            wheel(1.1, -2.0, -15.0, -5.0),
            wheel(-1.1, 0.0, 0.0, 0.0),
            wheel(1.1, 0.0, 0.0, 0.0),
            wheel(-1.1, 2.0, 15.0, 5.0),
            wheel(1.1, 2.0, 15.0, 5.0),
        ], false);
        let mut hull = Hull::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility());

        // Straight.
        let (steering, scroll) = wheels_motion(&hull, &wheels);
        assert!(steering.iter().all(|&steering| steering == pack_wheel_steering(0.0)), "{steering:?}");
        assert!(scroll.iter().all(|&scroll| scroll == 127), "{scroll:?}");

        // Turning right on its tightest circle: those in front steer right, the inner
        // right one at its lock, more than the outer left one; those behind left; the
        // right wheels roll slower.
        hull.speed = 5.0;
        hull.wheels_steer = wheels.steering(true);
        hull.yaw_rate = 5.0 * wheels.turning(true);
        let (steering, scroll) = wheels_motion(&hull, &wheels);
        assert_eq!(steering[3], pack_wheel_steering(15f32.to_radians()));
        assert!(steering[2] > 128 && steering[2] < steering[3], "{steering:?}");
        assert!(steering[0] < 127 && steering[1] < steering[0], "{steering:?}");
        assert!(scroll[0] > scroll[1] && scroll[2] > scroll[3] && scroll[4] > scroll[5], "{scroll:?}");

        // Backing up so, its hull turning left, they steer as they did, and all roll
        // backward.
        hull.speed = -5.0;
        hull.yaw_rate = -5.0 * wheels.turning(true);
        let (backing, scroll) = wheels_motion(&hull, &wheels);
        assert_eq!(backing, steering);
        assert!(scroll.iter().all(|&scroll| scroll < 127), "{scroll:?}");

    }

    /// A wheel `x` metres right and `z` ahead, 0.6 m up and as wide, its axle's lock and
    /// how far it steers driving, in degrees, steering if any.
    fn wheel(x: f32, z: f32, lock: f32, on_move: f32) -> GeneralWheel {
        GeneralWheel {
            center: Vec3::new(x, 0.6, z),
            radius: 0.6,
            width: 0.35,
            steers: lock != 0.0,
            lock: lock.to_radians(),
            on_move: on_move.to_radians(),
            rises: false,
        }
    }

}
