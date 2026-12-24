//! The members of WoT's entities that the server uses, bound against the loaded
//! script when it starts, see [`wgtk::app::entity`]. After them comes what the base apps tell
//! each other, with the `cluster` section of the accounts, see [`entity_schema!`].

use std::collections::HashMap;

use glam::{Vec3, Vec4};

use wgtk::app::entity::{BindError, Bytes, EncodedCall, EntityId, Pickle};
use wgtk::{component_schema, entity_schema, enum_codec, script_dict, struct_codec};
use wgtk::script::Value;
use wgtk::db::AccountId;
use wgtk::app::base;

use crate::base::{
    ArenaBonusType, ArenaGuiType, ClientSettings, Garage, GlobalName, Player, PrebattleAccountState, PrebattleCommand,
    PrebattleListing, PrebattleMemberControl, PrebattleRoles, PrebattleRoster, PrebattleSettings, PrebattleTeamState,
    PrebattleType, Team,
};

use super::arena_def::ArenaGameplay;
use super::item_def::VehicleClass;


/// Register every schema of this module with the given app.
pub fn register(app: &mut base::App) -> Result<(), BindError> {
    app.register_entity::<Account>()?;
    app.register_entity::<Avatar>()?;
    app.register_entity::<Vehicle>()?;
    app.register_entity::<AvatarInfo>()?;
    app.register_entity::<AreaDestructibles>()?;
    app.register_entity::<DebugDrawEntity>()?;
    app.register_entity::<TeamInfo>()?;
    app.register_component::<AvatarVehiclesInfo>()?;
    app.register_component::<OwnVehicle>()?;
    app.register_component::<GunMarkerComponent>()?;
    app.register_component::<Fire>()?;
    app.register_component::<AutoShootGunController>()?;
    app.register_component::<TemperatureGunController>()?;
    app.register_component::<OverheatGunComponent>()?;
    app.register_component::<DualAccuracy>()?;
    app.register_component::<ShellParamsSwitcherController>()?;
    app.register_component::<PillboxSiegeComponent>()?;
    app.register_component::<BattleFuryController>()?;
    app.register_component::<ChargeableBurstComponent>()?;
    app.register_component::<ChargeShotComponent>()?;
    app.register_component::<AutoreloaderSurgeController>()?;
    app.register_component::<AccuracyStacksController>()?;
    app.register_component::<OverheatStacksController>()?;
    app.register_component::<StationaryReloadController>()?;
    app.register_component::<ExtraShotClipComponent>()?;
    app.register_component::<PropellantGunController>()?;
    app.register_component::<SecondaryGunComponent>()?;
    app.register_component::<AuxiliaryRocketLauncherComponent>()?;
    app.register_component::<SupportWeaponComponent>()?;
    app.register_component::<LowChargeShotController>()?;
    app.register_component::<LowChargeShotPublicController>()?;
    app.register_component::<RocketAccelerationController>()?;
    app.register_component::<RechargeableNitroController>()?;
    app.register_component::<StagedJetBoostersController>()?;
    app.register_component::<SightPointerComponent>()?;
    app.register_component::<TargetDesignatorController>()?;
    app.register_component::<TargetDesignatorTargetController>()?;
    app.register_component::<TargetDesignatorTeamController>()?;
    app.register_component::<NetworkReplicationPointComponent>()?;
    app.register_component::<NetworkVehicleHierarchy>()?;
    Ok(())
}

entity_schema! {
    pub Account {
        client {
            fn showGUI(ctx: Pickle);
            fn onArenaCreated();
            fn onCmdResponse(request_id: i16, result_id: i16, error: String);
            fn onCmdResponseExt(request_id: i16, result_id: i16, error: String, ext: Pickle);
            fn update(diff: Pickle);
            fn receiveServerStats(stats: ServerStats);
            fn receiveQueueInfo(info: Pickle);
            fn onEnqueued(queue_type: u8);
            /// It could not join the queue of this type, why as `JOIN_FAILURE`, and an
            /// error text.
            fn onEnqueueFailure(queue_type: u8, error_code: u8, error: String);
            /// A notification of the notification center (WGNC), as its XML document.
            fn receiveNotification(notification: String);
            fn onDequeued(queue_type: u8);
            /// It is no longer in the queue of this type, which its player is told.
            fn onKickedFromQueue(queue_type: u8);
            fn onTokenReceived(request_id: u16, token_type: u8, data: Pickle);
            fn onKickedFromServer(reason: String, kick_reason_type: u8, expiry_time: u32);
            fn onPrebattleJoined(prebattle_id: EntityId);
            /// It could not join a prebattle, why as `JOIN_FAILURE`.
            fn onPrebattleJoinFailure(reason: u8);
            fn onPrebattleLeft();
            fn onKickedFromPrebattle(reason: u8);
            fn updatePrebattle(update_type: u8, data: Bytes);
            /// An action of the old chat (`chat_shared`), answering one of its
            /// requests.
            fn onChatAction(data: ChatActionData);
            /// A chat action of the server, `MESSENGER_ACTION_IDS`, for the client's
            /// request of this id, 0 for none, see the prebattle's `chat` module.
            fn messenger_onActionByServer_chat2(action_id: i16, request_id: u16, args: ChatArgs);
        }
        base {
            fn doCmdNoArgs(request_id: i16, cmd: i16);
            fn doCmdStr(request_id: i16, cmd: i16, arg: String);
            fn doCmdInt(request_id: i16, cmd: i16, arg: i64);
            fn doCmdInt2(request_id: i16, cmd: i16, arg0: i64, arg1: i64);
            fn doCmdInt3(request_id: i16, cmd: i16, arg0: i64, arg1: i64, arg2: i64);
            fn doCmdInt4(request_id: i16, cmd: i16, arg0: i64, arg1: i64, arg2: i64, arg3: i64);
            fn doCmdIntStr(request_id: i16, cmd: i16, int: i64, string: String);
            fn doCmdInt2Str(request_id: i16, cmd: i16, int0: i64, int1: i64, string: String);
            fn doCmdInt3Str(request_id: i16, cmd: i16, int0: i64, int1: i64, int2: i64, string: String);
            fn doCmdIntArr(request_id: i16, cmd: i16, args: Vec<i32>);
            fn doCmdStrArr(request_id: i16, cmd: i16, args: Vec<String>);
            fn doCmdIntStrArr(request_id: i16, cmd: i16, int: i64, strings: Vec<String>);
            fn doCmdIntArrStrArr(request_id: i16, cmd: i16, ints: Vec<i64>, strings: Vec<String>);
            fn requestToken(request_id: u16, token_type: u8);
            fn accountPrebattle_createTraining(arena_type_id: i32, round_length: i32, opened: bool, comment: String);
            fn chatCommandFromClient(
                request_id: i64,
                action: u8,
                channel: EntityId,
                int_arg: i64,
                short_arg: i16,
                str_arg: String,
                str_arg2: String,
            );
            /// A chat action of the client, `MESSENGER_ACTION_IDS`, as its request of
            /// this id, see the prebattle's `chat` module.
            fn messenger_onActionByClient_chat2(action_id: i16, request_id: u16, args: ChatArgs);
        }
        cluster {
            /// A call of one of its client's methods.
            fn call(
                /// The call.
                call: EncodedCall,
            );
            /// The answer to a command of its client, to stream to it.
            fn stream(
                /// The id of the request it answers.
                request_id: i16,
                /// The data, compressed as the client reads it.
                data: Vec<u8>,
            );
            /// Its player joined a global.
            fn joined(
                /// The global's name.
                global: GlobalName,
            );
            /// Its player left a global.
            fn left(
                /// The global's name.
                global: GlobalName,
            );
            /// Its player fights a battle placed on a base app: the one of the account switches it
            /// there.
            fn fight(
                /// The battle's id.
                battle: u32,
                /// The inventory id of the vehicle it fights in.
                vehicle_id: i64,
            );
            /// Its player logs in again, from another client, as the login app tells once it
            /// checked its account: the client it has here is kicked.
            fn logged_in_again();
        }
    }
}

script_dict! {
    /// `CHAT_ACTION_DATA`: an action of the old chat, as `chat_shared` builds it.
    #[derive(Debug, Clone)]
    pub struct ChatActionData {
        /// The request it answers, -1 for none.
        pub requestID: i64,
        /// The action, by `CHAT_ACTIONS` index.
        pub action: u8,
        /// How it went, by `CHAT_RESPONSES` index, 0 for success.
        pub actionResponse: u8,
        /// When it happened, in seconds since the epoch.
        pub time: f64,
        /// When it was sent, in seconds since the epoch.
        pub sentTime: f64,
        /// Its channel, 0 for none.
        pub channel: EntityId,
        /// The account it is from, -1 for none.
        pub originator: i64,
        /// The name of the account it is from.
        pub originatorNickName: String,
        /// Its originator's group in the channel, by `CHAT_MEMBER_GROUP` index.
        pub group: u8,
        /// What the action carries.
        pub data: Pickle,
        /// The action's flags.
        pub flags: u8,
    }
}

script_dict! {
    /// How many players are online, on the player's cluster and the whole region.
    #[derive(Debug, Clone)]
    pub struct ServerStats {
        pub clusterCCU: u32,
        pub regionCCU: u32,
    }
}

entity_schema! {
    pub Avatar {
        client {
            fn onCmdResponse(request_id: i16, result_id: i16, error: String);
            /// What changed of its account's data, only its settings in a battle.
            fn update(diff: Pickle);
            fn onKickedFromServer(reason: String, kick_reason_type: u8, expiry_time: u32);
            fn updateArena(update_type: u8, data: Bytes);
            fn showTracer(
                shooter: EntityId,
                shot_id: i32,
                is_ricochet: u8,
                effects_index: u8,
                prefab_effects_index: u8,
                shell_kind: u8,
                caliber: f32,
                start: Vec3,
                velocity: Vec3,
                gravity: f32,
                max_distance: f32,
                gun_index: u8,
                gun_installation_index: u8,
            );
            fn stopTracer(shot_id: i32, end: Vec3);
            fn explodeProjectile(
                shot_id: i32,
                effects_index: u8,
                prefab_effects_index: u8,
                effect_material: u8,
                shell_kind: u8,
                caliber: f32,
                position: Vec3,
                // The shell's last step, along which the client projects the crater.
                step: Vec3,
                speed: f32,
                // What it broke, each `chunk id << 16 | index << 8 | material kind`, so
                // that the client breaks it as it explodes, see `unpackChunkObstacles`.
                damaged_destructibles: Vec<u32>,
            );
            fn showShotResults(results: Vec<ShotResult>);
            /// The battle is over: won by a team, none for a draw, and why, as
            /// `FINISH_REASON`.
            fn onRoundFinished(winner_team: i8, reason: u8);
            /// A chat action of the server, `MESSENGER_ACTION_IDS`, for the client's
            /// request of this id, 0 for none, see the battle's `chat` module.
            fn messenger_onActionByServer_chat2(action_id: i16, request_id: u16, args: ChatArgs);
            /// Its auto-aim's target is lost, why as `TARGET_LOST_FLAGS`: the client
            /// unlocks it.
            fn onAutoAimVehicleLost(flags: u8);
            /// Its camera switched to a vehicle, or with -1 to a viewpoint at this
            /// position, as it asked, see `switchViewPointOrBindToVehicle`.
            fn onSwitchViewpoint(vehicle: EntityId, position: Vec3);
        }
        base {
            fn setClientReady();
            fn leaveArena();
            /// A command of the account the client gives from its battle, as the account's.
            fn doCmdIntArr(request_id: i16, cmd: i16, args: Vec<i32>);
            /// A chat action of the client, `MESSENGER_ACTION_IDS`, as its request of
            /// this id, see the battle's `chat` module.
            fn messenger_onActionByClient_chat2(action_id: i16, request_id: u16, args: ChatArgs);
        }
        cell {
            fn vehicle_shoot();
            fn vehicle_moveWith(flags: u8);
            fn vehicle_stopTrackingWithGun(yaw: f32, pitch: f32);
            /// Change one of the vehicle's settings, by `VEHICLE_SETTING` code.
            fn vehicle_changeSetting(code: u8, value: i32);
            /// Lock its auto-aim on a vehicle, or unlock it with 0; magnetic when the
            /// client's magnetic aim picked it.
            fn autoAim(target: EntityId, magnetic: bool);
            /// Its vehicle destroyed, watch another, by its entity id, or a viewpoint,
            /// by its index, or with vehicle 0 its free camera: answered with
            /// `onSwitchViewpoint`.
            fn switchViewPointOrBindToVehicle(is_viewpoint: bool, id: EntityId);
            /// Bind its avatar to a vehicle, or with 0 to none, as its free camera does.
            fn bindToVehicle(vehicle: EntityId);
            /// Move its avatar to where its free camera is.
            fn moveTo(position: Vec3);
            /// Charge its vehicle's dual gun's volley, or stop charging it, as a
            /// `DUALGUN_CHARGER_ACTION_TYPE`: answered with `dualGunStatus`.
            fn setDualGunCharger(action: u8);
            // What the client aims from, so it must turn with the hull, and the engine's
            // RPM.
            ownVehicleAuxPhysicsData: u64,
            ownVehicleGear: u8,
            /// How far its vehicle's suspension tilts its hull for its gun to pitch, a Strv
            /// 103's in siege mode, see `packHullAimingPitch`.
            ownVehicleHullAimingPitchPacked: u16,
            /// Whether its vehicle's gun is locked, under water say: the client neither
            /// turns it nor fires it.
            isGunLocked: bool,
        }
    }
}

entity_schema! {
    pub Vehicle {
        client {
            fn showShooting(burst_count: u8, gun_index: i8, shell_kind: u8);
            fn showDamageFromShot(
                attacker: EntityId,
                points: Vec<HitPoint>,
                effects_index: u8,
                prefab_effects_index: u8,
                damage: i32,
                // The damage as a fraction of the maximum health, out of 255.
                damage_factor: u8,
                last_material_is_shield: u8,
                speed: f32,
                gun_installation_index: u8,
            );
            // An explosion beside the vehicle, its damage as `showDamageFromShot`'s.
            fn showDamageFromExplosion(attacker: EntityId, center: Vec3, effects_index: u8, damage: i32, damage_factor: u8, gun_installation_index: u8);
            fn onHealthChanged(new_health: i16, old_health: i16, attacker: EntityId, attack_reason: u8, extended_reason: i8);
            // Its ammo bay burning off or exploding, an `AMMOBAY_DESTRUCTION_MODE`, its
            // fireball's volume choosing the explosion's effect.
            fn showAmmoBayEffect(mode: u8, fireball_volume: f32, projected_turret_speed: f32);
        }
        cell {
            fn trackRelativePointWithGun(point: Vec3);
            fn stopTrackingWithGun(yaw: f32, pitch: f32);
            health: i16,
            damageStickers: Vec<HitPoint>,
            gunAnglesPacked: u16,
            engineMode: [u8; 2],
            avatarID: EntityId,
            vehPostProgression: Vec<i32>,
            publicInfo: PublicVehicleInfo,
            isStrafing: bool,
            isCrewActive: bool,
            // Its general wheels' steering and speeds, see `GeneralWheels`.
            steeringAngles: Vec<u8>,
            wheelsScroll: Vec<u8>,
            // `VEHICLE_SIEGE_STATE`: where it is in switching its siege mode.
            siegeState: u8,
            // `STUN_INFO`: the game time its crew's stun ends at, 0 when not stunned.
            stunInfo: f64,
            publicStateModifiers: Vec<u8>,
            dogTag: BattleDogTag,
            // Its `MY_VEHICLE` level of detail, which only its own client gets.
            isMyVehicle: bool,
            quickShellChangerFactor: f32,
            onRespawnReloadTimeFactor: f32,
            perkEffects: PerkEffects,
            perks: Vec<Value>,
            perksRibbonNotify: Vec<Value>,
            crewCompactDescrs: Vec<Bytes>,
            enhancements: Pickle,
            setups: Pickle,
            setupsIndexes: Pickle,
            vehPerks: Pickle,
            disabledSwitches: Vec<i32>,
            ownVehiclePosition: Option<OwnVehiclePosition>,
        }
    }
}

entity_schema! {
    /// The arena's info entity, which the arena's vehicles are told of with.
    pub AvatarInfo {
        cell {
            avatarID: EntityId,
        }
    }
}

entity_schema! {
    /// A team's info entity, which only its clients know: the client keeps it as its
    /// arena's team info, see `ClientArena.registerTeamInfo`.
    pub TeamInfo {
        cell {
            /// Its team, numbered as `Team` is.
            teamID: i32,
        }
    }
}

entity_schema! {
    /// A map chunk's destructibles, those destroyed in it, each encoded as the client's
    /// `DestructiblesCache.py` does: its index in the chunk, high byte first, then what
    /// its kind tells, see the client's `AreaDestructibles.py`.
    pub AreaDestructibles {
        cell {
            destroyedModules: Vec<[u8; 3]>,
            destroyedFragiles: Vec<[u8; 3]>,
            fallenColumns: Vec<[u8; 3]>,
            fallenTrees: Vec<[u8; 5]>,
        }
    }
}

entity_schema! {
    /// What the server draws in its clients' world to be debugged, groups of lines,
    /// boxes, spheres and texts: the client's `DebugDrawEntity.py`, which redraws a group
    /// once its version changes. The retail client lacks the models of its lines, boxes
    /// and spheres, `helpers/models/unit_cube.model` and `unit_sphere.model`: our client
    /// mod gives it others the game has, see its `debug_draw`.
    pub DebugDrawEntity {
        cell {
            drawObjects: Vec<DebugDrawObject>,
        }
    }
}

script_dict! {
    /// A group of what a [`DebugDrawEntity`] draws, by its name.
    #[derive(Debug, Clone, Default)]
    pub struct DebugDrawObject {
        pub name: String,
        /// Changed, the client draws the group again.
        pub version: u32,
        /// Unused by the client, -1.
        pub destroyTime: f32,
        pub lines: Vec<DebugLine>,
        pub boxes: Vec<DebugBox>,
        pub spheres: Vec<DebugSphere>,
        pub texts: Vec<DebugText>,
    }
}

script_dict! {
    /// A line of a [`DebugDrawObject`] between its two points, as wide as `width`, in
    /// metres: our client mod draws it thin, its width its colour, see its `debug_draw`.
    /// The client's takes any number of points, joining them with spheres as big.
    #[derive(Debug, Clone)]
    pub struct DebugLine {
        pub points: [Vec3; 2],
        pub width: f32,
    }
}

script_dict! {
    /// A box of a [`DebugDrawObject`]: its size, its yaw, pitch and roll, and where the
    /// middle of its top is, as our client mod's model of it draws it, see its
    /// `debug_draw`.
    #[derive(Debug, Clone)]
    pub struct DebugBox {
        pub position: Vec3,
        pub size: Vec3,
        pub rotation: Vec3,
    }
}

script_dict! {
    /// A sphere of a [`DebugDrawObject`], its radius along each axis.
    #[derive(Debug, Clone)]
    pub struct DebugSphere {
        pub position: Vec3,
        pub radius: Vec3,
    }
}

script_dict! {
    /// A text of a [`DebugDrawObject`], facing the camera, its bottom at `position`: of
    /// several lines, its colour red, green, blue and alpha, of 255.
    #[derive(Debug, Clone)]
    pub struct DebugText {
        pub position: Vec3,
        pub text: String,
        pub color: Vec4,
        pub textSize: f32,
    }
}

component_schema! {
    /// The arena's vehicles, on its info entity.
    pub AvatarVehiclesInfo {
        cell {
            vehiclesInfo: Vec<VehicleInfo>,
        }
    }
}

component_schema! {
    /// What the client knows of its own vehicle, on that vehicle.
    pub OwnVehicle {
        client {
            /// The enemies spot the vehicle, as a `DIRECT_DETECTION_TYPE`: its sixth
            /// sense's lamp.
            fn onObservedByEnemy(detection_type: i16);
            /// The vehicle came into an enemy infrared scanner's sector, or left it: a
            /// lamp of its sixth sense.
            fn onSightPointerInSectorChanged(scanned: bool);
            /// An enemy infrared scanner spotted the vehicle, hidden until then: a lamp
            /// of its sixth sense.
            fn onSightPointerVehicleDetected();
            /// The vehicle's infrared scanner spotted this enemy, hidden until then: its
            /// gauge flashes.
            fn onSightPointerEnemySpotted(vehicle_id: EntityId);
            /// What the vehicle did and took since, for its ribbons and damage log.
            fn onBattleEvents(events: Vec<BattleEvent>);
        }
        cell {
            syncVehicleAttrs: VehicleSyncAttrs,
            /// How its turret and gun aim.
            targetingInfo: Option<TargetingInfo>,
            vehicleAmmoList: Vec<VehicleAmmo>,
            /// The shell loaded, then the next one.
            vehicleSettings: Vec<VehicleSetting>,
            vehicleGunReloadTime: GunReloadTime,
            /// Its magazine's next shell loading, for a magazine loading one shell at a
            /// time.
            vehicleClipReloadTime: ClipReloadTime,
            vehicleHealthInfo: VehicleHealthInfo,
            siegeStateStatus: Option<SiegeStateStatus>,
            /// Its dual gun's volley, while it charges.
            dualGunStatus: Option<DualGunStatus>,
            /// Its dual gun's barrels.
            dualGunState: Option<DualGunState>,
            /// Its countdown to drowning, if any.
            drownLevel: Option<DrownLevel>,
            /// Its totals, which its counters show, and who destroyed it.
            battleEventsSummary: BattleEventsSummary,
            /// The angles its gun is held at, a stationary reload's, which its client
            /// then aims at, if any.
            fixAngles: Option<GunRotatorFixAngles>,
        }
    }
}

script_dict! {
    /// `BATTLE_EVENT`: what its own vehicle did to another vehicle, or took from it, for
    /// its client's ribbons and damage log: a `BATTLE_EVENT_TYPE`, the other vehicle,
    /// what the type packs in its details, a damage as `BATTLE_EVENT_TYPE.packDamage`
    /// does, and how many.
    #[derive(Debug, Clone)]
    pub struct BattleEvent {
        pub eventType: u8,
        pub targetID: EntityId,
        pub details: u64,
        pub count: u16,
    }
}

script_dict! {
    /// `BATTLE_EVENTS_SUMMARY`: the totals of its own vehicle, in health points, which its
    /// client's counters show, and who destroyed it and why, an `ATTACK_REASONS` index,
    /// which its postmortem panel tells.
    #[derive(Debug, Clone)]
    pub struct BattleEventsSummary {
        pub damage: u32,
        pub trackAssist: u32,
        pub radioAssist: u32,
        pub stunAssist: u32,
        pub smokeAssist: u32,
        pub inspireAssist: u32,
        pub tankings: u32,
        pub lastKillerID: EntityId,
        pub lastDeathReasonID: u8,
        pub attackReasonExtID: i8,
    }
}

component_schema! {
    /// The server's reticle of the client's own vehicle, on that vehicle.
    pub GunMarkerComponent {
        cell {
            gunMarker: Option<GunMarker>,
        }
    }
}

component_schema! {
    /// A fire on a vehicle, burning while the vehicle has it.
    pub Fire {
        cell {
            /// A `FIRE_INFO` dict, or none as captured.
            fireInfo: Option<FireInfo>,
        }
    }
}

component_schema! {
    /// The automatic gun of a vehicle tagged `autoShoot`: the client fires it through
    /// it, and shows its shooting and its growing dispersion from it.
    pub AutoShootGunController {
        client {
            fn onDiscreteShot();
        }
        cell {
            /// Seconds between two groups of shells, `groupSize / defaultShotRate`
            /// groups a second to the client.
            defaultShotRate: f32,
            /// Whether it shoots, discretely or continuously.
            stateStatus: Option<AutoShootGunStateStatus>,
            /// What its shells add to its dispersion, and how fast that grows.
            dispersionStatus: Option<AutoShootGunDispersionStatus>,
            /// The trigger is held, sent again every `BURST_CONFIRMATION_DELTA` 0.5 s
            /// while it is.
            fn activateShooting();
            /// The trigger is let go.
            fn deactivateShooting();
        }
    }
}

script_dict! {
    /// `AUTO_SHOOT_GUN_STATE_STATUS`: whether an automatic gun shoots, an
    /// `AutoShootGunState`, and its rate's factor, which divides its rate.
    #[derive(Debug, Clone)]
    pub struct AutoShootGunStateStatus {
        /// An `AutoShootGunState`.
        pub state: u8,
        /// What divides its rate.
        pub rateMultFactor: f32,
    }
}

script_dict! {
    /// `AUTO_SHOOT_GUN_DISPERSION_STATUS`: what an automatic gun's shells add to its
    /// dispersion factor, as of `updateTime` in server time, growing by
    /// `shotDispersionPerSec` up to `maxShotDispersion`.
    #[derive(Debug, Clone)]
    pub struct AutoShootGunDispersionStatus {
        /// What its shells add to its dispersion factor at `updateTime`.
        pub dispersionFactor: f32,
        /// The server time `dispersionFactor` is as of.
        pub updateTime: f32,
        /// How much it grows by a second from there.
        pub shotDispersionPerSec: f32,
        /// The most it grows to.
        pub maxShotDispersion: f32,
    }
}

component_schema! {
    /// The temperature of a vehicle's gun that heats as it fires, which its clients show
    /// on its gun and in their reticle.
    pub TemperatureGunController {
        cell {
            /// Its temperature, as of a time, and how it changes from there.
            stateStatus: Option<TemperatureGunStateStatus>,
        }
    }
}

script_dict! {
    /// `TEMPERATURE_GUN_STATE_STATUS`: whether a gun cools, a `TEMPERATURE_GUN_STATE`,
    /// its thermal state, and its temperature as of `updateTime` in server time,
    /// changing by `directionFactor` a `SERVER_TICK_LENGTH` while it heats or cools, as
    /// fast as `coolingPerSecFactor` has its cooling.
    #[derive(Debug, Clone)]
    pub struct TemperatureGunStateStatus {
        /// A `TEMPERATURE_GUN_STATE`: idle, heating, cooling, or waiting to cool.
        pub state: u8,
        /// Its thermal state, an index in its gun's, coolest first.
        pub thermalStateID: u8,
        /// The server time `currentTemperature` is as of.
        pub updateTime: f32,
        /// How much its temperature changes by a `SERVER_TICK_LENGTH` from there, while
        /// it heats or cools: negative while it cools.
        pub directionFactor: f32,
        /// Its temperature at `updateTime`, in degrees.
        pub currentTemperature: f32,
        /// What its cooling is multiplied by: less than 1 while overheated.
        pub coolingPerSecFactor: f32,
    }
}

component_schema! {
    /// Whether a vehicle's heating gun is overheated, an `OVERHEAT_GUN_STATE`: its
    /// client fires it not while it is.
    pub OverheatGunComponent {
        cell {
            /// An `OVERHEAT_GUN_STATE`: idle, warned, or overheated.
            state: u8,
        }
    }
}

component_schema! {
    /// The gun of two accuracies of a vehicle, tagged `dualAccuracy`: its clients draw
    /// its two reticles from its state, its dispersion after a shot or its own.
    pub DualAccuracy {
        cell {
            /// A `DUAL_ACCURACY_STATE`: hot after a shot, `ACTIVE`, or cooled.
            state: u8,
        }
    }
}

component_schema! {
    /// The semi-automatic loading of a vehicle, its `mechanics/battleFury`: its clients
    /// show its level and how long it lasts from it.
    pub BattleFuryController {
        cell {
            /// Its level and how long it lasts, see [`BattleFuryState`].
            abilityState: BattleFuryState,
        }
    }
}

component_schema! {
    /// The burst of a vehicle firing it only once charged, its gun's
    /// `mechanics/chargeableBurst`: its clients show its charges and its burst, and fire
    /// single shells until it is charged.
    pub ChargeableBurstComponent {
        cell {
            /// The enemies its shells pierced since its last burst.
            charges: u32,
            /// The shells of its burst it has yet to fire, while charged.
            shots: u32,
            /// Whether it is charged: its next shot fires its burst.
            isBurstActive: bool,
        }
    }
}

component_schema! {
    /// The shot of a vehicle heating up before it is fired, its `mechanics/chargeShot`:
    /// its client starts it through it, and every client shows it from it.
    pub ChargeShotComponent {
        cell {
            /// Its flags and level, for every client, see [`ChargeShotPublicState`].
            publicState: Option<ChargeShotPublicState>,
            /// Its flags, level and when its phase ends, for its own client, see
            /// [`ChargeShotPrivateState`].
            privateState: Option<ChargeShotPrivateState>,
            /// Its shot is to start heating up, sent while its gun is loaded.
            fn tryCharge();
        }
    }
}

script_dict! {
    /// `CHARGE_SHOT_PUBLIC_STATE`: a charge shot as every client sees it.
    #[derive(Debug, Clone)]
    pub struct ChargeShotPublicState {
        /// Its `CHARGE_SHOT_FLAGS` within `PUBLIC_MASK`.
        pub flags: u8,
        /// Its level.
        pub level: u8,
    }
}

script_dict! {
    /// `CHARGE_SHOT_PRIVATE_STATE`: a charge shot as its own client sees it.
    #[derive(Debug, Clone)]
    pub struct ChargeShotPrivateState {
        /// Its `CHARGE_SHOT_FLAGS`.
        pub flags: u16,
        /// Its level.
        pub level: u8,
        /// The game time its level, or its gun's block, ends at, 0 idle.
        pub endTime: f32,
    }
}

script_dict! {
    /// `BATTLE_FURY_STATE`: a semi-automatic loading's level, and how long it lasts.
    #[derive(Debug, Clone)]
    pub struct BattleFuryState {
        /// Its level.
        pub currentLevel: u8,
        /// Its highest level.
        pub maxLevel: u8,
        /// When its level started and ends, see [`TimeInterval`].
        pub timeInterval: TimeInterval,
    }
}

component_schema! {
    /// The surge of a vehicle hurrying its magazine's shell loading on demand, its
    /// `mechanics/autoreloaderSurge`: its client spends a charge through it, and every
    /// client shows its charges from it.
    pub AutoreloaderSurgeController {
        cell {
            /// Its state, charges and restrictions, see [`AutoreloaderSurgeState`].
            abilityState: AutoreloaderSurgeState,
            /// A charge is to be spent, sent once its client finds no restriction.
            fn activate();
        }
    }
}

script_dict! {
    /// `AUTORELOADER_SURGE_STATE`: a surge as its clients show it.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AutoreloaderSurgeState {
        /// Its `AUTORELOADER_SURGE_STATE`.
        pub state: u8,
        /// The charges it holds.
        pub charges: u8,
        /// Its `AUTORELOADER_SURGE_RESTRICTION` flags.
        pub restrictions: u16,
        /// When its next charge started coming back and comes back, both 0 while none
        /// does, see [`TimeInterval`].
        pub chargeTimeInterval: TimeInterval,
    }
}

component_schema! {
    /// The accuracy levels of a vehicle more accurate the longer it stays slow, its
    /// `mechanics/accuracyStacks`: every client shows its level from it, and its own
    /// client its progress.
    pub AccuracyStacksController {
        cell {
            /// Its level and progress, see [`AccuracyStacksState`].
            abilityState: AccuracyStacksState,
        }
    }
}

script_dict! {
    /// `ACCURACY_STACKS_STATE`: accuracy levels as their clients show them.
    #[derive(Debug, Clone)]
    pub struct AccuracyStacksState {
        /// Its level.
        pub curLevel: u8,
        /// Its top level.
        pub maxLevel: u8,
        /// Its progress toward its next level banked while paused, in seconds.
        pub timeElapsed: f32,
        /// When it gains again since and gains its next level at, both 0 while paused,
        /// see [`TimeInterval`].
        pub timeNextGain: TimeInterval,
        /// The fastest it gains levels at, in km/h.
        pub gainMaxSpdKmh: f32,
        /// How long a level takes to gain, in seconds.
        pub gainTime: f32,
        /// How much less its gun disperses per level, a share of its dispersion.
        pub aimLevelBonus: f32,
    }
}

component_schema! {
    /// The heated shot of a vehicle whose shot heats up the longer it stays slow, its
    /// `mechanics/overheatStacks`: every client shows its state and level from it, and
    /// its own client runs its delay and step's progress on from it.
    pub OverheatStacksController {
        cell {
            /// Its `OVERHEAT_GAIN_STATE`.
            gainState: u8,
            /// Its level, of 255.
            curLevel: u8,
            /// How full its delay was at `timeNextGain`'s start, in seconds.
            delayTimerElapsed: f32,
            /// Its progress toward its next step at `timeNextGain`'s start, in seconds.
            timeElapsed: f32,
            /// When its state started or last stepped, and when its next step or end is
            /// due, see [`TimeInterval`]: its end 0 while none is.
            timeNextGain: TimeInterval,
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

component_schema! {
    /// The charge of a vehicle's gun boosting its shells' damage, its gun's
    /// `mechanics/propellantAfterburnerGun`: every client shows it from its status, and
    /// its own client lifts or sets its limit through it.
    pub PropellantGunController {
        cell {
            /// Where it is, see [`PropellantGunStatus`].
            status: Option<PropellantGunStatus>,
            /// Its limit is to be lifted, or set again, sent unless its switch cools
            /// down.
            fn switchOvercharge();
        }
    }
}

script_dict! {
    /// `PROPELLANT_GUN_STATUS`: a gun's charge as its clients show it, which they run
    /// on from its time at its rates.
    #[derive(Debug, Clone, PartialEq)]
    pub struct PropellantGunStatus {
        /// Its `PROPELLANT_GUN_STATE`.
        pub state: u8,
        /// The index of the stage its charge is in.
        pub chargeStageID: u8,
        /// Its charge at `updateTimestamp`.
        pub chargeProgress: f32,
        /// Whether its limit is lifted.
        pub isOverchargeEnabled: bool,
        /// Whether its limit can't be switched yet.
        pub isSwitchCooldownActive: bool,
        /// The server time its charge was at `chargeProgress`.
        pub updateTimestamp: f32,
        /// Whether the shell loaded is one it boosts none of.
        pub isForbiddenShell: bool,
        /// The server time of its last shot it boosted, 0 before any.
        pub lastShotTimestamp: f32,
        /// Its charge as that shot was fired.
        pub lastShotCharge: f32,
    }
}

component_schema! {
    /// A vehicle's secondary gun, its second gun installation: every client shows it
    /// firing from it.
    pub SecondaryGunComponent {
        client {
            fn onDiscreteShot(gun_index: u8);
        }
        cell {
            /// Its gun installation's index, 1.
            gunInstallationIndex: u8,
        }
    }
}

component_schema! {
    /// The coaxial rocket launcher of a vehicle, its secondary gun of
    /// `mechanics/auxiliaryRocketLauncher`: every client shows it from it, and its own
    /// client launches its rocket through it.
    pub AuxiliaryRocketLauncherComponent {
        cell {
            /// Where it is, see [`AuxiliaryRocketLauncherStatus`].
            status: Option<AuxiliaryRocketLauncherStatus>,
            /// How its prefab shows it, see [`AuxiliaryRocketLauncherVisualStatus`].
            visualStatus: AuxiliaryRocketLauncherVisualStatus,
            /// Its gun installation's index, 1.
            gunInstallationIndex: u8,
            /// Its rocket is to be launched, sent while it is ready.
            fn tryActivate();
        }
    }
}

script_dict! {
    /// `AUXILIARY_ROCKET_LAUNCHER_STATUS`: where a rocket launcher is, its reload's
    /// progress run on by its clients from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AuxiliaryRocketLauncherStatus {
        /// Its `SECONDARY_GUN_STATE`.
        pub state: u8,
        /// The length of its reload, in seconds, 0 while ready.
        pub baseTime: f32,
        /// The server time its reload ends at, -1 while ready.
        pub endTime: f32,
    }
}

script_dict! {
    /// `AUXILIARY_ROCKET_LAUNCHER_VISUAL_STATUS`: whether a rocket launcher's prefab
    /// shows its rocket, which it posts as `vehicle/secondaryGun` variables.
    #[derive(Debug, Clone, PartialEq)]
    pub struct AuxiliaryRocketLauncherVisualStatus {
        /// Whether it holds its rocket.
        pub isReloaded: bool,
        /// The server time its reload started at, while it reloads, else 0.
        pub reloadStartTime: f32,
    }
}

component_schema! {
    /// The support weapon of a vehicle of `mechanics/supportWeapon`, its secondary gun:
    /// every client shows it from it, and its own client fires its burst through it.
    pub SupportWeaponComponent {
        cell {
            /// Where it is, see [`SupportWeaponStatus`].
            status: Option<SupportWeaponStatus>,
            /// Its burst is to be fired, sent while it is ready.
            fn tryActivate();
        }
    }
}

script_dict! {
    /// `SUPPORT_WEAPON_STATUS`: where a support weapon is, its burst's or its reload's
    /// progress run on by its clients from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct SupportWeaponStatus {
        /// Its `SECONDARY_GUN_STATE`.
        pub state: u8,
        /// The length of its burst or its reload, in seconds, 0 while ready.
        pub baseTime: f32,
        /// The server time its burst or its reload ends at, -1 while ready.
        pub endTime: f32,
        /// Its gun installation's index, 1, which its client draws its markers from.
        pub gunInstallationIndex: u8,
    }
}

component_schema! {
    /// The low-charge shot of a vehicle whose gun fires early during its reload, its
    /// gun's `mechanics/lowChargeShot`: its own client fires it from it, and takes its
    /// gun's reload time from it.
    pub LowChargeShotController {
        cell {
            /// Where it is in its reload, see [`LowChargeShotState`].
            stateStatus: Option<LowChargeShotState>,
        }
    }
}

script_dict! {
    /// `LOW_CHARGE_SHOT_STATE`: where a gun firing early is in its reload, its progress
    /// run on by its client from its end.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LowChargeShotState {
        /// Its `LowChargeShotReloadingState`.
        pub reloadingState: u8,
        /// The length of its reload, in seconds.
        pub baseTime: f32,
        /// How long is left of its reload, in seconds, 0 once loaded.
        pub timeLeft: f32,
        /// The server time its reload ends at, 0 once loaded.
        pub endTime: f32,
        /// How long into its reload it fires early from, in seconds.
        pub lowChargeTime: f32,
    }
}

component_schema! {
    /// How every client shows the gun of a vehicle firing early during its reload, its
    /// `lowChargeShot` variables.
    pub LowChargeShotPublicController {
        cell {
            /// What it shows, see [`LowChargeShotPublicState`].
            stateStatus: Option<LowChargeShotPublicState>,
        }
    }
}

script_dict! {
    /// `LOW_CHARGE_SHOT_PUBLIC_STATE`: whether a gun firing early shows its low-charge
    /// shot ready or its full shot.
    #[derive(Debug, Clone, PartialEq)]
    pub struct LowChargeShotPublicState {
        /// Its `LowChargeShotVisualState`.
        pub visualState: u8,
        /// The server time it last started or stopped showing its full shot at.
        pub fullShotChangeTime: f32,
    }
}

component_schema! {
    /// The magazine of a vehicle reloading it holding its last shell, its gun's
    /// `mechanics/extraShotClip`: its own client fires that shell during the reload, and
    /// takes the reload's time from it.
    pub ExtraShotClipComponent {
        cell {
            /// Its `ExtraShotClipStates` flags: `EXTRA_FULL_RELOAD` while it reloads
            /// holding its last shell, `FULL_RELOAD_WITH_EXTRA_TIME` too once that shell
            /// is fired.
            reloadState: u8,
        }
    }
}

component_schema! {
    /// The stationary reload of a vehicle whose magazine reloads only with its turret
    /// locked, its gun's `mechanics/stationaryReload`: every client shows it from it, and
    /// its own client fires only while it is idle.
    pub StationaryReloadController {
        cell {
            /// Where it is, see [`StationaryReloadStatus`].
            status: Option<StationaryReloadStatus>,
        }
    }
}

script_dict! {
    /// `STATIONARY_RELOAD_STATUS`: a stationary reload as its clients show it.
    #[derive(Debug, Clone)]
    pub struct StationaryReloadStatus {
        /// Its `STATIONARY_RELOAD_STATE`.
        pub state: u8,
        /// How long the shells it loads take in all, in seconds, while it reloads, else
        /// 0.
        pub baseTime: f32,
        /// How long they take still, in seconds, while it reloads, else 0.
        pub timeLeft: f32,
        /// Its `GUN_LOCK_REASONS` flags.
        pub gunLockMask: u8,
        /// The game time its preparing or finishing delay ends at, while it waits one,
        /// else 0.
        pub sequenceEndTime: f32,
    }
}

script_dict! {
    /// `TIME_INTERVAL`: a span of game time.
    #[derive(Debug, Clone, PartialEq)]
    pub struct TimeInterval {
        /// The game time it starts at.
        pub startTime: f32,
        /// The game time it ends at.
        pub endTime: f32,
    }
}

component_schema! {
    /// The shell switcher of a vehicle whose siege mode calibrates its shells, its gun's
    /// `mechanics/shellParamsSwitcher`: its clients show where it is from it.
    pub ShellParamsSwitcherController {
        cell {
            /// Where it is, switching or not, see [`ShellParamsSwitcherStatus`].
            status: ShellParamsSwitcherStatus,
            /// Whether its shells are calibrated, see
            /// [`ShellParamsSwitcherPublicStatus`].
            publicStatus: ShellParamsSwitcherPublicStatus,
        }
    }
}

script_dict! {
    /// `SHELL_PARAMS_SWITCHER_STATUS`: where a shell switcher is.
    #[derive(Debug, Clone)]
    pub struct ShellParamsSwitcherStatus {
        /// A `SHELL_PARAMS_SWITCHER_STATE`, its `SHELL_PARAMS_SWITCHER_MASK` shifted
        /// left by 2 over it.
        pub state: u8,
        /// The game time its switching ends at, 0 while it doesn't switch.
        pub endTime: f32,
    }
}

script_dict! {
    /// `SHELL_PARAMS_SWITCHER_PUBLIC_STATUS`: whether a shell switcher's shells are
    /// calibrated, as every client shows its gun.
    #[derive(Debug, Clone)]
    pub struct ShellParamsSwitcherPublicStatus {
        /// Its shells are calibrated.
        pub isActive: bool,
        /// The game time it last fired a calibrated shell at, 0 before it does.
        pub lastActiveShotTimestamp: f32,
    }
}

component_schema! {
    /// The siege modes of a vehicle of `mechanics/pillboxSiegeMode`, driving, its siege
    /// mode and its pillbox mode: the client binds its siege key through it, switching
    /// them, and shows them from it.
    pub PillboxSiegeComponent {
        cell {
            /// How long its switching takes, none while it doesn't switch, for its own
            /// client only.
            status: Option<PillboxSiegeStatus>,
            /// The mode it is in, and the one it switches to.
            publicStatus: PillboxSiegePublicStatus,
            /// Its siege key was pressed shortly.
            fn handleShortKeyEvent();
            /// Its siege key was held.
            fn handleLongKeyEvent();
        }
    }
}

script_dict! {
    /// `PILLBOX_SIEGE_STATUS`: how long a pillbox siege mode's switching takes.
    #[derive(Debug, Clone)]
    pub struct PillboxSiegeStatus {
        /// How long it takes in all, in seconds.
        pub baseTime: f32,
        /// The game time it ends at.
        pub endTime: f32,
    }
}

script_dict! {
    /// `PILLBOX_SIEGE_PUBLIC_STATUS`: the mode a pillbox siege mode is in, and the one
    /// it switches to, the same while it doesn't switch.
    #[derive(Debug, Clone)]
    pub struct PillboxSiegePublicStatus {
        /// The mode it is in, its `VEHICLE_SIEGE_STATE`: disabled, enabled or
        /// pillbox enabled.
        pub state: u8,
        /// The mode it switches to, as `state`.
        pub nextState: u8,
    }
}

component_schema! {
    /// The rocket boosters of a vehicle tagged `rocketAcceleration`: the client lights
    /// them through it, and shows them and their flames from it.
    pub RocketAccelerationController {
        cell {
            /// The vehicle's type, as an integer compact descriptor: the client shows the
            /// boosters' flames, its `mechanicEffects` prefab, only on a vehicle of it.
            vehTypeCD: u32,
            /// Where the boosters are: deploying, ready, burning, reloading or spent.
            stateStatus: Option<RocketAccelerationStateStatus>,
            /// The boosters are to light, sent while they are ready.
            fn tryActivate();
        }
    }
}

component_schema! {
    /// The staged jet boosters of a vehicle of `mechanics/stagedJetBoosters`: the client
    /// lights them through it, and shows them, and which of their rockets burn, from
    /// it, on the game object of their replicated prefab it belongs to.
    pub StagedJetBoostersController {
        cell {
            /// The network id of the replicated game object it belongs to, the
            /// `ReplicableComponent` interface's: their prefab's `normal` one.
            game_object_network_id: u32,
            /// Where the boosters are: deploying, ready, burning, reloading or spent,
            /// `PHASED_MECHANIC_STATE`, numbered as `ROCKET_ACCELERATION_STATE`.
            stateStatus: Option<RocketAccelerationStateStatus>,
            /// Which of their rockets burn, an `AcceleratorStatus`: none, the left, the
            /// right, or both.
            acceleratorStatus: u8,
            /// The boosters are to light, sent while they are ready.
            fn tryActivate();
        }
    }
}

component_schema! {
    /// The infrared scanner of a vehicle of `mechanics/sightPointer`: the client switches
    /// it on and off through it, and its clients show it, its sector and its gauge from
    /// it.
    pub SightPointerComponent {
        cell {
            /// Where the scanner is: deploying, ready, scanning or cooling down.
            status: SightPointerStatus,
            /// Its scan, while it scans.
            abilityInfo: SightPointerAbilityInfo,
            /// The scanner is to scan, sent while it is ready.
            fn tryActivate();
            /// The scanner is to stop scanning, sent while it scans, once it has for
            /// `MIN_ACTIVE_DURATION`.
            fn tryDeactivate();
        }
    }
}

script_dict! {
    /// `SIGHT_POINTER_STATUS`: where a vehicle's infrared scanner is.
    #[derive(Debug, Clone)]
    pub struct SightPointerStatus {
        /// A `SIGHT_POINTER_STATE`.
        pub state: u8,
        /// The `SIGHT_POINTER_STATE` after this one.
        pub nextState: u8,
        /// The game time its state started at, 0 for none.
        pub baseTime: f32,
        /// The game time its state ends at, 0 for one that doesn't, those its clients
        /// animate after short of their `ANIMATION_DELAY`.
        pub endTime: f32,
    }
}

script_dict! {
    /// `SIGHT_POINTER_ABILITY_INFO`: a vehicle's infrared scanner's scan.
    #[derive(Debug, Clone)]
    pub struct SightPointerAbilityInfo {
        /// Some enemy is within its sector.
        pub vehiclesUnderScan: bool,
        /// How wide its sector is, side to side, in degrees.
        pub angle: f32,
        /// How far its sector reaches, in metres.
        pub distance: f32,
        /// The stage it is at, from 0.
        pub stage: u8,
    }
}

component_schema! {
    /// The laser target designator of a vehicle of `mechanics/targetDesignator`: the
    /// client switches it on through it, and shows it from it.
    pub TargetDesignatorController {
        cell {
            /// Where it is, none before the battle starts, see
            /// [`TargetDesignatorState`].
            abilityState: Option<TargetDesignatorState>,
            /// The designator is to mark the next shot's target, sent while it is
            /// ready.
            fn tryActivate();
        }
    }
}

script_dict! {
    /// `TARGET_DESIGNATOR_STATE`: where a vehicle's laser target designator is.
    #[derive(Debug, Clone)]
    pub struct TargetDesignatorState {
        /// A `TARGET_DESIGNATOR_STATE`.
        pub state: u8,
        /// The game time its state started at.
        pub startTime: f32,
        /// The game time its state ends at, 0 for one that doesn't.
        pub endTime: f32,
    }
}

component_schema! {
    /// A vehicle a laser target designator's shot marked: every client shows the
    /// marker of a spotted one, and the vehicle's own client a hidden one's warning.
    pub TargetDesignatorTargetController {
        cell {
            /// Its mark as a spotted vehicle, none once over, see
            /// [`TargetDesignatorSpottedMarker`].
            spottedMarker: Option<TargetDesignatorSpottedMarker>,
            /// Whether it is shown to its enemies where a shot hit it hidden, which its
            /// own client warns of, as its `MY_VEHICLE` level of detail.
            hasUnspottedIndicator: bool,
        }
    }
}

script_dict! {
    /// `TARGET_DESIGNATOR_SPOTTED_MARKER`: a vehicle's mark as a spotted vehicle.
    #[derive(Debug, Clone)]
    pub struct TargetDesignatorSpottedMarker {
        /// The vehicle whose shot marked it.
        pub creatorID: EntityId,
        /// The game time it was marked at.
        pub startTime: f32,
        /// The game time its mark ends at.
        pub endTime: f32,
    }
}

component_schema! {
    /// A team's markers of the enemies its laser target designators' shots hit hidden,
    /// on its [`TeamInfo`]: its clients show them where they were hit.
    pub TargetDesignatorTeamController {
        cell {
            /// Its markers, see [`TargetDesignatorUnspottedMarker`].
            unspottedMarkers: Vec<TargetDesignatorUnspottedMarker>,
        }
    }
}

script_dict! {
    /// `TARGET_DESIGNATOR_UNSPOTTED_MARKER`: where a designator's shot hit an enemy
    /// hidden.
    #[derive(Debug, Clone, PartialEq)]
    pub struct TargetDesignatorUnspottedMarker {
        /// The vehicle whose shot hit it.
        pub creatorID: EntityId,
        /// The enemy it hit.
        pub targetID: EntityId,
        /// Where it hit, in the world, then the game time its marker ends at, which the
        /// client doesn't read.
        pub point: Vec4,
    }
}

script_dict! {
    /// `ROCKET_ACCELERATION_STATE_STATUS`: where a vehicle's rocket boosters are.
    #[derive(Debug, Clone)]
    pub struct RocketAccelerationStateStatus {
        /// A `ROCKET_ACCELERATION_STATE`.
        pub status: u8,
        /// The game time its state ends at, 0 for one that doesn't.
        pub endTime: f32,
        /// How long its state lasts in all, in whole seconds, 0 for one that doesn't
        /// end.
        pub timeLeft: u16,
        /// How many times they light still, -1 for no end.
        pub reuseCount: i8,
    }
}

component_schema! {
    /// The liquid fuel boosters of a vehicle of `mechanics/rechargeableNitro`: the
    /// client lights them and puts them out through it, and shows them, their fuel and
    /// their flames from it.
    pub RechargeableNitroController {
        cell {
            /// Where the boosters are: deploying, ready, burning, cooling down or
            /// refilling.
            stateStatus: Option<RechargeableNitroStateStatus>,
            /// The boosters are to light, sent while they are ready or primed.
            fn tryActivate();
            /// The boosters are to go out, sent while they burn.
            fn tryDeactivate();
        }
    }
}

script_dict! {
    /// `RECHARGEABLE_NITRO_STATE_STATUS`: where a vehicle's liquid fuel boosters are.
    #[derive(Debug, Clone)]
    pub struct RechargeableNitroStateStatus {
        /// A `RECHARGEABLE_NITRO_STATE`.
        pub status: u8,
        /// The game time its state ends at: their fuel burnt out while they burn, their
        /// cooldown over while preparing, their fuel full while primed; 0 for a state
        /// that doesn't end.
        pub endTime: f32,
        /// How long their fuel burns still as the state starts, in seconds.
        pub remainingTime: f32,
        /// Their fuel is full.
        pub isCharged: bool,
        /// Their fuel is burnt out: they overheated.
        pub isEmpty: bool,
        /// Their fuel is under the share they need to light again.
        pub isBelowThreshold: bool,
    }
}

component_schema! {
    /// The CGF game objects an entity replicates to its clients, which create each from
    /// its prefab, under its network id, see the client's `cgf_network`.
    pub NetworkReplicationPointComponent {
        cell {
            status: Vec<GameObjectStateInfo>,
            /// The network ids of those removed since.
            removed: Vec<u32>,
        }
    }
}

script_dict! {
    /// `GAME_OBJECT_STATE_INFO`: a replicated game object, of its prefab, created as its
    /// `cgf_network.RecreateMethod`, under its network id, a child of its parent's, or
    /// of none, and whether it is active.
    #[derive(Debug, Clone)]
    pub struct GameObjectStateInfo {
        pub prefabPath: String,
        pub recreateMethod: u8,
        pub networkID: u32,
        pub parentID: u32,
        pub active: bool,
    }
}

component_schema! {
    /// Where a vehicle's replicated game objects go: each into one of its slots, as the
    /// client's `createClientVehicleHierarchy` puts it there once its appearance is
    /// ready.
    pub NetworkVehicleHierarchy {
        cell {
            /// Its type's integer compact descriptor.
            vehTypeCD: u32,
            hierarchyInfo: Vec<VehicleHierarchyInfo>,
        }
    }
}

script_dict! {
    /// `VEHICLE_HIERARCHY_INFO`: the slot of a vehicle that a replicated game object, by
    /// its network id, goes into.
    #[derive(Debug, Clone)]
    pub struct VehicleHierarchyInfo {
        pub slotName: String,
        pub networkID: u32,
    }
}

script_dict! {
    /// `PUBLIC_VEHICLE_INFO`: what every client knows of a vehicle.
    #[derive(Debug, Clone)]
    pub struct PublicVehicleInfo {
        pub name: String,
        pub compDescr: Bytes,
        pub outfit: Bytes,
        pub outfitLevel: u8,
        pub index: u16,
        pub team: u8,
        pub prebattleID: EntityId,
        pub marksOnGun: u8,
        pub crewGroups: Vec<u16>,
        pub commanderSkinID: u16,
        pub maxHealth: u16,
        pub respawnID: u32,
        pub stFrags: u32,
    }
}

script_dict! {
    /// `DEATH_INFO`: who destroyed a vehicle, and how.
    #[derive(Debug, Clone)]
    pub struct DeathInfo {
        pub victimID: EntityId,
        pub killerID: EntityId,
        /// The `ATTACK_REASON` index.
        pub reasonID: i8,
        pub equipmentID: i16,
        pub numVehiclesAffected: i16,
    }
}

script_dict! {
    /// `FIRE_INFO`: what set a vehicle on fire, and when.
    #[derive(Debug, Clone)]
    pub struct FireInfo {
        /// The vehicle's fire, among its extras.
        pub deviceExtraIndex: u8,
        pub notificationIndex: u8,
        pub attackerID: EntityId,
        pub equipmentID: u16,
        pub startTime: f64,
    }
}

script_dict! {
    /// `VEHICLE_SYNC_ATTRS`: the vehicle's view range, and its shells' piercing and
    /// speed factors.
    #[derive(Debug, Clone)]
    pub struct VehicleSyncAttrs {
        pub circularVisionRadius: u16,
        pub gunPiercing: f32,
        pub gunShotsSpeed: f32,
    }
}

script_dict! {
    /// `DROWN_LEVEL`: how near its own vehicle is to drowning, a `DROWN_WARNING_LEVEL`,
    /// and its countdown, the times it starts and ends at.
    #[derive(Debug, Clone)]
    pub struct DrownLevel {
        pub level: u8,
        pub times: Vec<f64>,
    }
}

script_dict! {
    /// `SIEGE_STATE_STATUS`: where its own vehicle is in switching its siege mode, a
    /// `VEHICLE_SIEGE_STATE`, the time it ends at, and how long is left of it, in seconds.
    #[derive(Debug, Clone)]
    pub struct SiegeStateStatus {
        pub status: u8,
        pub endTime: f32,
        pub timeLeft: f32,
    }
}

script_dict! {
    /// `DUAL_GUN_STATUS`: where its own vehicle's dual gun is in charging its volley, a
    /// `DUALGUN_CHARGER_STATUS`, and how long it takes.
    #[derive(Debug, Clone)]
    pub struct DualGunStatus {
        pub status: u8,
        pub times: DualGunStatusTimes,
    }
}

script_dict! {
    /// `DUAL_GUN_STATUS_TIMES`: how long a dual gun's volley charges, in seconds, how
    /// long is left of it, and the time it ends at.
    #[derive(Debug, Clone)]
    pub struct DualGunStatusTimes {
        pub baseTime: f32,
        pub timeLeft: f32,
        pub endTime: f32,
    }
}

script_dict! {
    /// `DUAL_GUN_STATE`: its own vehicle's dual gun's barrels, the one that fires next, a
    /// `DUAL_GUN.ACTIVE_GUN`, each one's `DUAL_GUN.GUN_STATE`, and its cooldowns, by
    /// `DUAL_GUN.COOLDOWNS` id: each barrel's reload, the switch between them, and the
    /// wait after a volley.
    #[derive(Debug, Clone)]
    pub struct DualGunState {
        pub activeGun: u8,
        pub gunStates: Vec<u8>,
        pub cooldowns: Vec<CooldownInfo>,
    }
}

script_dict! {
    /// `COOLDOWN_INFO`: one of a dual gun's cooldowns, by `DUAL_GUN.COOLDOWNS` id, the
    /// time it ends at, how long it lasts and how long is left of it, in seconds.
    #[derive(Debug, Clone)]
    pub struct CooldownInfo {
        pub id: u8,
        pub endTime: f32,
        pub baseTime: f32,
        pub leftTime: f32,
    }
}

script_dict! {
    /// `TARGETING_INFO`: where the turret and gun point, how fast they turn, and how
    /// the gun's dispersion grows and shrinks.
    #[derive(Debug, Clone)]
    pub struct TargetingInfo {
        pub turretYaw: f32,
        pub gunPitch: f32,
        pub maxTurretRotationSpeed: f32,
        pub maxGunRotationSpeed: f32,
        pub shotDispMultiplierFactor: f32,
        pub gunShotDispersionFactorsTurretRotation: f32,
        pub chassisShotDispersionFactorsMovement: f32,
        pub chassisShotDispersionFactorsRotation: f32,
        pub aimingTime: f32,
        pub gunShotDispersionFactorsAfterShot: f32,
    }
}

script_dict! {
    /// `VEHICLES_INFO`: a vehicle of the arena, as every client lists it.
    #[derive(Debug, Clone)]
    pub struct VehicleInfo {
        pub vehicleID: EntityId,
        pub isAlive: bool,
        pub outfitCD: Bytes,
        pub compDescr: Bytes,
        pub fakeName: String,
        pub name: String,
        pub team: i8,
        pub isAvatarReady: bool,
        pub isTeamKiller: bool,
        pub accountDBID: u64,
        pub clanAbbrev: String,
        pub clanDBID: i64,
        pub prebattleID: EntityId,
        pub isPrebattleCreator: bool,
        pub forbidInBattleInvitations: bool,
        pub igrType: i8,
        pub avatarSessionID: String,
        pub overriddenBadge: i8,
        pub customRoleSlotTypeId: i8,
        pub botDisplayStatus: i8,
        pub teamPanelMode: u8,
        pub maxHealth: i16,
        pub prestigeLevel: i32,
        pub prestigeGradeMarkID: i32,
        pub vehPostProgression: Vec<i32>,
        pub personalMissionIDs: Vec<i32>,
        pub personalMissionInfo: Pickle,
        pub events: Pickle,
        pub badges: Pickle,
        pub ranked: Vec<u16>,
        pub deathInfo: Option<DeathInfo>,
        pub respawnID: u32,
        pub stFrags: u32,
        pub frags: i16,
        pub activePetID: i32,
        pub tkills: i16,
        pub fogOfWar: u8,
        pub position: [i16; 2],
        pub __generation: u32,
    }
}

script_dict! {
    /// `BATTLE_DOG_TAG`: the dog tag a vehicle's player shows, and its default one.
    #[derive(Debug, Clone)]
    pub struct BattleDogTag {
        pub dogTag: DogTag,
        pub defaultDogTag: DogTag,
        pub showDogTagToKiller: bool,
    }
}

script_dict! {
    /// `DOG_TAG`: a dog tag, as its components.
    #[derive(Debug, Clone)]
    pub struct DogTag {
        pub components: Vec<DogTagComponent>,
    }
}

script_dict! {
    /// `DOG_TAG_COMPONENT`: a dog tag's background, engraving or badge.
    #[derive(Debug, Clone)]
    pub struct DogTagComponent {
        pub id: i32,
        pub progress: f32,
        pub grade: i8,
    }
}

script_dict! {
    /// `PERK_EFFECTS`: the equipment the vehicle's perks affect.
    #[derive(Debug, Clone, Default)]
    pub struct PerkEffects {
        pub equipment: Vec<Bytes>,
    }
}

script_dict! {
    /// `OWN_VEHICLE_POSITION`: where the server last placed the vehicle, for its client.
    #[derive(Debug, Clone)]
    pub struct OwnVehiclePosition {
        pub position: Vec3,
        pub direction: Vec3,
        pub speed: f32,
        pub rotationSpeed: f32,
    }
}

script_dict! {
    /// `VEHICLE_HIT_POINT`: where a shell hit a vehicle.
    #[derive(Debug, Clone)]
    pub struct HitPoint {
        pub networkID: u32,
        /// Encoded over the hit part's bounds, see `VehicleIntersection::encode_segment`.
        pub segment: u64,
        pub params: u32,
    }
}

script_dict! {
    /// What a shell did to a vehicle, as its shooter sees it.
    #[derive(Debug, Clone)]
    pub struct ShotResult {
        pub gunInstallationIndex: u8,
        pub hitFlags: u32,
        pub vehicleID: EntityId,
    }
}

script_dict! {
    /// A shell or a consumable of a vehicle.
    #[derive(Debug, Clone)]
    pub struct VehicleAmmo {
        pub compactDescr: i32,
        pub endTime: f32,
        pub index: u8,
        pub previousStage: u16,
        pub quantity: u16,
        pub quantityInClip: u16,
        pub totalTime: i16,
    }
}

script_dict! {
    /// `VEHICLE_SETTING`: one of a vehicle's settings, by code, the shell loaded say.
    #[derive(Debug, Clone)]
    pub struct VehicleSetting {
        pub code: u8,
        pub value: i32,
        pub vehicleID: EntityId,
    }
}

script_dict! {
    /// How long a gun takes to reload, and when it is loaded: both 0 once it is, -1
    /// before the battle.
    #[derive(Debug, Clone)]
    pub struct GunReloadTime {
        pub baseTime: f32,
        pub clipTime: f32,
        pub endTime: f32,
        pub timeLeft: f32,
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

script_dict! {
    #[derive(Debug, Clone)]
    pub struct VehicleHealthInfo {
        pub deathReasonExtID: i8,
        pub deathReasonID: i8,
        pub health: i16,
        pub id: EntityId,
        pub isCrewActive: bool,
        pub isRespawnActive: bool,
    }
}

script_dict! {
    /// Where the gun fires from, the shell's velocity and the dispersion angle.
    #[derive(Debug, Clone)]
    pub struct GunMarker {
        pub gunPosition: Vec3,
        pub shotVector: Vec3,
        pub dispersion: f32,
    }
}

script_dict! {
    /// The `Account`'s base data, which its client gets as it is created: its player,
    /// the client version it requires and the server's settings.
    #[derive(Debug, Clone)]
    pub struct AccountData {
        pub name: String,
        /// How many sessions the player had, the client telling new players by it.
        pub incarnationID: u64,
        /// The client version the server requires, refusing others.
        pub requiredVersion_2420: String,
        /// A dict of the server's settings, of every feature the client reads at login.
        pub initialServerSettings: Pickle,
    }
}

script_dict! {
    /// The `Avatar`'s base data, which its client gets as it is created: its battle,
    /// what it may do in it, and its player.
    #[derive(Debug, Clone)]
    pub struct AvatarData {
        pub name: String,
        /// Unused by the client.
        pub sessionID: String,
        pub arenaUniqueID: u64,
        /// The map and gameplay, an index in `arena_defs/_list_.xml`.
        pub arenaTypeID: i32,
        /// The `ARENA_BONUS_TYPE`.
        pub arenaBonusType: u8,
        /// The `ARENA_GUI_TYPE`.
        pub arenaGuiType: u8,
        /// A dict the client reads with defaults: `battleLevel`, `bonusCapsOverrides`,
        /// `battleModifiersDescr`, `postmortemSettings`...
        pub arenaExtraData: Pickle,
        pub weatherPresetID: u8,
        /// How many players it may still report.
        pub denunciationsLeft: i16,
        pub clientCtx: String,
        pub tkillIsSuspected: bool,
        pub playLimits: PlayLimits,
        pub battleChatRestriction: BattleChatRestriction,
        /// `BATTLE_GOODIES_LIST`, its active boosters.
        pub goodiesSnapshot: Vec<Value>,
    }
}

script_dict! {
    /// `PLAY_LIMITS`: the seconds left to play, -1 for none.
    #[derive(Debug, Clone)]
    pub struct PlayLimits {
        pub curfew: i32,
        pub weeklyPlayLimit: i32,
        pub dailyPlayLimit: i32,
        pub sessionLimit: i32,
    }
}

script_dict! {
    /// `GENERIC_MESSENGER_ARGS_chat2`: the arguments of a chat action, each meaning what
    /// its action says, see the battle's `chat` module. Its strings are bytes: a text in
    /// UTF-8, or a zlib-compressed pickle.
    #[derive(Debug, Clone, Default)]
    pub struct ChatArgs {
        pub int32Arg1: i32,
        pub int64Arg1: i64,
        pub floatArg1: f64,
        pub strArg1: Bytes,
        pub strArg2: Bytes,
        pub int8Arg1: i8,
    }
}

script_dict! {
    /// `BATTLE_CHAT_RESTRICTION`.
    #[derive(Debug, Clone)]
    pub struct BattleChatRestriction {
        pub isBattleChatDisabled: bool,
        pub restrictionReasonID: i8,
    }
}

script_dict! {
    /// The `Avatar`'s cell data, which its client gets with its cell part: its team and
    /// vehicle, and its vehicle's state that the client predicts.
    #[derive(Debug, Clone)]
    pub struct AvatarCellData {
        pub team: u8,
        pub playerVehicleID: EntityId,
        pub isGunLocked: bool,
        pub ownVehicleGear: u8,
        pub ownVehicleAuxPhysicsData: u64,
        pub ownVehicleHullAimingPitchPacked: u16,
        pub ammoViews: AmmoViews,
        pub customizationDisplayType: u8,
        pub isObserverBothTeams: bool,
        pub isObserverFPV: bool,
        pub numOfObservers: u8,
        pub observableTeamID: u8,
        pub remoteCamera: RemoteCamera,
        pub shouldSendKillcamSimulationData: bool,
    }
}

script_dict! {
    /// `AVATAR_AMMO_VIEWS`.
    #[derive(Debug, Clone, Default)]
    pub struct AmmoViews {
        pub vehTypeCompDescrs: Vec<i32>,
        pub compDescrs: Vec<Vec<i32>>,
    }
}

script_dict! {
    /// `REMOTE_CAMERA_DATA`: where an observed player aims.
    #[derive(Debug, Clone, Default)]
    pub struct RemoteCamera {
        pub time: f64,
        pub shotPoint: Vec3,
        pub zoom: u8,
        pub mode: u8,
    }
}

script_dict! {
    /// The cell data of the `Avatar`'s static components, as one dict: the in-battle
    /// vehicle switch's spawns, and an application point check, all unused in a random
    /// battle.
    #[derive(Debug, Clone, Default)]
    pub struct AvatarComponentsData {
        pub isPositionValid: bool,
        pub wrongApplicationPoint: Vec3,
        pub isVehicleConfirmed: bool,
        /// `RESPAWN_INFO_VEHICLE`, none.
        pub spawnInfoForVehicle: Option<Value>,
        /// `SPAWN_POINT_INFO`s.
        pub spawnPoints: Vec<Value>,
        /// `SPAWN_AVAILABLE_VEHICLE`s.
        pub vehicleSpawnList: Vec<Value>,
    }
}


// ===================== //
// BETWEEN THE BASE APPS //
// ===================== //

// What the base apps of a cluster tell each other, which the game knows nothing of: the entities
// living once in the cluster, and what those and the accounts' `cluster` section carry. A
// `…State` is what its entity is moved with to another base app, apart from how a base app keeps
// it.

// -- The clients --

struct_codec! {
    /// What a client is moved with to another base app, see [`App::move_client`]. The login app
    /// hands over a client logging in with the same, only its player, its settings and its garage.
    ///
    /// [`App::move_client`]: wgtk::app::base::App::move_client
    #[derive(Debug)]
    pub struct ClientState {
        /// Its player.
        pub player: Player,
        /// Its settings.
        pub settings: ClientSettings,
        /// Its garage.
        pub garage: Garage,
        /// The globals it is in, as its base app knew them.
        pub globals_joined: Vec<GlobalName>,
        /// The battle it fights, none for one going to its account.
        pub fighter: Option<BattleFighter>,
        /// What it is told once on its account, why it is back there say.
        pub notice: Option<String>,
    }
}

struct_codec! {
    /// A client fighting a battle, on the base app hosting it.
    #[derive(Debug, Clone, Copy)]
    pub struct BattleFighter {
        /// The battle's id, see [`GlobalName::Battle`].
        pub battle: u32,
        /// The inventory id of the vehicle it fights in, on every base app the same.
        pub vehicle_id: i64,
    }
}


// -- The random queue --

entity_schema! {
    pub RandomQueue {
        cluster {
            /// A player enters the queue.
            fn enqueue(
                /// The player's account id.
                account_id: AccountId,
                /// The inventory id of the vehicle it is to fight in.
                vehicle_id: i64,
                /// The class of that vehicle.
                vehicle_class: VehicleClass,
            );
            /// A player leaves the queue. It is told that it left whether it was in it or not,
            /// so that its client shows it out.
            fn dequeue(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A player asks who is in the queue.
            fn info(
                /// The player's account id.
                account_id: AccountId,
            );
            /// The client of a player is gone, and is told nothing.
            fn gone(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A battle it launched is ready for its fighters, or can't be hosted.
            fn battle_placed(
                /// The battle's id.
                battle: u32,
                /// Whether it is ready.
                placed: bool,
            );
            /// The players in it, the first to enter it first.
            players: Vec<QueuedPlayerState>,
        }
    }
}

struct_codec! {
    /// A player in the queue, moved with it: it then waits as if it just entered it.
    #[derive(Debug)]
    pub struct QueuedPlayerState {
        /// The player's account id.
        pub account_id: AccountId,
        /// The inventory id of the vehicle it is to fight in.
        pub vehicle_id: i64,
        /// The class of that vehicle.
        pub vehicle_class: VehicleClass,
    }
}


// -- The training list --

entity_schema! {
    pub Training {
        cluster {
            /// A player creates a prebattle, out of any other.
            fn create(
                /// The player.
                player: Player,
                /// The prebattle's settings.
                settings: PrebattleSettings,
            );
            /// A player joins a prebattle, out of any other.
            fn join(
                /// The player.
                player: Player,
                /// The prebattle's id.
                prebattle: EntityId,
            );
            /// A player asks the list, streamed to its account.
            fn list(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the request the list answers.
                request_id: i16,
                /// What it asks, `[prebattle type, sort key, idle only, first, last]`.
                args: Vec<i32>,
            );
            /// A prebattle tells what the list shows of it, after it changed.
            fn listed(
                /// What the list shows of it.
                listing: PrebattleListing,
            );
            /// A prebattle closed.
            fn closed(
                /// The prebattle's id.
                prebattle: EntityId,
            );
            /// What the list shows of each prebattle.
            listings: Vec<PrebattleListing>,
        }
    }
}


// -- The prebattles --

entity_schema! {
    pub Prebattle {
        cluster {
            /// It is created, by the `training` global. It is its first call, the only one that
            /// starts it.
            fn create(
                /// Its kind.
                prebattle_type: PrebattleType,
                /// What its creator chose for it.
                settings: PrebattleSettings,
                /// Its creator's player.
                creator: Player,
            );
            /// A player joins it.
            fn join(
                /// The player.
                player: Player,
            );
            /// A player leaves it.
            fn leave(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A player gives a command on it.
            fn command(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the request it answers.
                request_id: i16,
                /// The command.
                command: PrebattleCommand,
            );
            /// A player writes in its chat.
            fn chat(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the chat request it answers.
                request_id: u16,
                /// The message's text.
                text: String,
            );
            /// A player came back from its battle, on its account.
            fn back(
                /// The player's account id.
                account_id: AccountId,
            );
            /// The client of a player is gone, from its garage or the prebattle's battle.
            fn gone(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A battle it launched is ready for its fighters, or can't be hosted.
            fn battle_placed(
                /// The battle's id.
                battle: u32,
                /// Whether it is ready.
                placed: bool,
            );
            /// Its kind.
            prebattle_type: PrebattleType,
            /// What its creator chose for it.
            settings: PrebattleSettings,
            /// When it was created, in seconds since the Unix epoch.
            created: f64,
            /// Its creator's player.
            creator: Player,
            /// Those in it, its creator first.
            members: Vec<PrebattleMemberState>,
            /// Each team's state, team one's first.
            team_states: [PrebattleTeamState; 2],
            /// The number the next bot added is named after.
            next_bot: u32,
            /// The last messages of its chat, oldest first.
            messages: Vec<PrebattleMessageState>,
        }
    }
}

struct_codec! {
    /// A member of a prebattle, moved with it.
    #[derive(Debug)]
    pub struct PrebattleMemberState {
        /// Its id in the prebattle.
        pub id: EntityId,
        /// Who plays it.
        pub control: PrebattleMemberControl,
        /// Its player.
        pub player: Player,
        /// Where it is in the prebattle.
        pub roster: PrebattleRoster,
        /// Its state in the prebattle.
        pub state: PrebattleAccountState,
        /// What it may do in the prebattle.
        pub roles: PrebattleRoles,
        /// When it joined, in seconds since the Unix epoch.
        pub joined: f64,
        /// The inventory id of the vehicle it readied with last, if any.
        pub vehicle_id: Option<i64>,
        /// That vehicle's descriptor, empty without one.
        pub vehicle_descr: Vec<u8>,
    }
}

struct_codec! {
    /// A message of a prebattle's chat, moved with it.
    #[derive(Debug)]
    pub struct PrebattleMessageState {
        /// When it was sent, in seconds since the Unix epoch.
        pub sent: f64,
        /// The account id of who sent it.
        pub sender_id: AccountId,
        /// The name of who sent it.
        pub sender_name: String,
        /// Its text.
        pub text: String,
    }
}


// -- The battles --

entity_schema! {
    pub Battle {
        cluster {
            /// It is created, to gather its fighters. It is its only call. What launched it is told
            /// whether its fighters may come.
            fn create(
                /// The global that launched it, the random queue or a prebattle.
                starter: GlobalName,
                /// What it is.
                placement: BattlePlacement,
            );
        }
    }
}

struct_codec! {
    /// A battle placed on a base app, by the first call to its global, see
    /// [`BattleCluster::Create`].
    #[derive(Debug)]
    pub struct BattlePlacement {
        /// The arena type id of its map.
        pub arena_type_id: i32,
        /// The gameplay it is of.
        pub gameplay: ArenaGameplay,
        /// Who fights it besides its fighters, and on which team.
        pub lineup: PlacedLineup,
        /// Its bonus type, as its clients know it.
        pub bonus_type: ArenaBonusType,
        /// How its clients show it.
        pub gui_type: ArenaGuiType,
        /// How many fighters are switched into it.
        pub fighters: u32,
    }
}

enum_codec! {
    /// Who fights a placed battle besides its fighters, its bots by their vehicle's descriptor:
    /// the base app hosting it reads their definitions again.
    #[derive(Debug)]
    pub enum PlacedLineup {
        /// A battle of a queue.
        Queue,
        /// A battle of a prebattle.
        Prebattle {
            /// Each player's team, by its account id.
            teams: HashMap<AccountId, Team>,
            /// Its bots.
            bots: Vec<PlacedBot>,
        },
    }
}

struct_codec! {
    /// A bot of a placed battle.
    #[derive(Debug)]
    pub struct PlacedBot {
        /// Its team.
        pub team: Team,
        /// Its name, which the others see.
        pub name: String,
        /// Its vehicle's descriptor, with its modules.
        pub vehicle_descr: Vec<u8>,
    }
}


#[cfg(test)]
mod tests {

    use std::collections::BTreeMap;

    use wgtk::net::codec::SimpleCodec;

    use crate::base::{DeliveredVehicle, Money, PlayerRole};

    use super::*;

    /// A placement reads back as it was written.
    #[test]
    fn placements_round_trip() {

        let placement = BattlePlacement {
            arena_type_id: 42,
            gameplay: ArenaGameplay::Ctf,
            lineup: PlacedLineup::Prebattle { teams: HashMap::from([(AccountId(7), Team::Two)]), bots: Vec::new() },
            bonus_type: ArenaBonusType::Training,
            gui_type: ArenaGuiType::Training,
            fighters: 1,
        };

        let mut data = Vec::new();
        placement.write(&mut data).unwrap();
        let read = BattlePlacement::read(&mut &data[..]).unwrap();
        assert_eq!(read.arena_type_id, 42);
        assert_eq!(read.fighters, 1);
        assert!(matches!(read.lineup, PlacedLineup::Prebattle { ref teams, .. } if teams[&AccountId(7)] == Team::Two));

    }

    /// A client's state reads back as it was written.
    #[test]
    fn client_states_round_trip() {

        let mut garage = Garage::default();
        let delivered = DeliveredVehicle::sample(4);
        garage.depot_shells.insert(delivered.vehicle.shells[0].0, 30);
        garage.buy(delivered, Money::default());

        let state = ClientState {
            player: Player::new(AccountId(7), "Player", PlayerRole::Dev),
            settings: ClientSettings::new(BTreeMap::from([(59, -7)])),
            garage,
            globals_joined: vec![GlobalName::Battle(3)],
            fighter: Some(BattleFighter { battle: 3, vehicle_id: 12 }),
            notice: Some("Back".to_string()),
        };

        let mut data = Vec::new();
        state.write(&mut data).unwrap();
        let read = ClientState::read(&mut &data[..]).unwrap();
        assert_eq!(read.player.id, AccountId(7));
        assert_eq!(read.player.role, PlayerRole::Dev);
        assert_eq!(read.settings, state.settings);
        assert_eq!(read.garage, state.garage);
        assert_eq!(read.globals_joined, [GlobalName::Battle(3)]);
        assert_eq!(read.fighter.map(|fighter| fighter.vehicle_id), Some(12));
        assert_eq!(read.notice.as_deref(), Some("Back"));

    }

}
