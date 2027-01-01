//! A player in a battle, see [`Avatar`].

use rsa::rand_core::{OsRng, RngCore};
use tracing::{debug, info, warn};
use glam::Vec3;

use wgtk::app::entity::{BaseMethod, CellMethod, ClientMethod, EntityId, EntityRef, Method, Property};
use wgtk::app::base::{Ctx, Entity, Registration};
use wgtk::script::{Bytes, Pickle, Value};
use wgtk::pickle::Value as PickleValue;
use wgtk::app::db::AccountId;
use wgtk::{pickle, script_dict};

use crate::res::account_command::{CMD_GET_AVATAR_SYNC, REQUEST_ID_NO_RESPONSE, RES_FAILURE, RES_SUCCESS};
use crate::base::account::{KICKED_LOGGED_IN_AGAIN, KICK_REASON_UNKNOWN};
use crate::base::garage::setting::ClientSettingChanges;
use crate::base::{pickle_dict, BaseState};
use crate::base::garage::player::Player;
use crate::base::messenger::ChatArgs;

use super::kind::{ArenaBonusType, ArenaGuiType};
use super::hit::ShotResult;
use super::team::Team;
use super::Battle;


/// The tier of every battle, as its client is told. Our choice.
const BATTLE_LEVEL: i64 = 10;

/// How many players a player may report each day. Our choice.
const DENUNCIATIONS: i16 = 10;

/// The avatar's `customizationDisplayType`, as captured.
const CUSTOMIZATION_DISPLAY_TYPE: u8 = 2;

/// The avatar's `ownVehicleHullAimingPitchPacked` for a level hull, see
/// `Hull::hull_aiming_pitch`: 0 on 16 bits over ±π/2, as `packHullAimingPitch` packs it.
const HULL_AIMING_PITCH_LEVEL: u16 = 32768;


/// A player in a battle, which its client plays from its account until it leaves the battle: made with
/// the battle, it gets into its space once its client is there. It does nothing by itself, its battle
/// doing what its client asks, see [`Battle`].
#[derive(Debug)]
pub struct Avatar {
    /// Its battle.
    battle: EntityRef<Battle>,
    /// The id of its player's account.
    account_id: AccountId,
}

impl Entity for Avatar {

    type State = BaseState;

    const NAME: &'static str = "Avatar";

    fn register(entity: &mut Registration<Self>) {

        entity
            .on_client_ready(Self::client_ready)
            .on_client_lost(Self::client_lost)
            .on_replaced(Self::replaced)
            .on_entered(Self::entered)
            .method(Self::ON_CMD_RESPONSE)
            .method(Self::UPDATE)
            .method(Self::ON_KICKED_FROM_SERVER)
            .method(Self::UPDATE_ARENA)
            .method(Self::SHOW_TRACER)
            .method(Self::STOP_TRACER)
            .method(Self::EXPLODE_PROJECTILE)
            .method(Self::SHOW_SHOT_RESULTS)
            .method(Self::ON_ROUND_FINISHED)
            .method(Self::MESSENGER_ON_ACTION_BY_SERVER_CHAT2)
            .method(Self::ON_AUTO_AIM_VEHICLE_LOST)
            .method(Self::ON_SWITCH_VIEWPOINT)
            .on(Self::SET_CLIENT_READY, Self::loaded)
            .on(Self::LEAVE_ARENA, Self::leave_arena)
            .on(Self::DO_CMD_STR, Self::command_str)
            .on(Self::DO_CMD_INT_ARR, Self::command)
            .on(Self::MESSENGER_ON_ACTION_BY_CLIENT_CHAT2, Self::chat)
            .on(Self::VEHICLE_SHOOT, Self::shoot)
            .on(Self::VEHICLE_MOVE_WITH, Self::drive)
            .on(Self::VEHICLE_STOP_TRACKING_WITH_GUN, Self::hold_gun)
            .on(Self::VEHICLE_CHANGE_SETTING, Self::change_vehicle_setting)
            .on(Self::AUTO_AIM, Self::auto_aim)
            .on(Self::SWITCH_VIEW_POINT_OR_BIND_TO_VEHICLE, Self::switch_viewpoint)
            .on(Self::BIND_TO_VEHICLE, Self::bind_to_vehicle)
            .on(Self::MOVE_TO, Self::move_free_camera)
            .on(Self::SET_DUAL_GUN_CHARGER, Self::charge_volley)
            .on(Self::SWITCH_OBSERVER_FPV, Self::switch_observer_view)
            .on(Self::SET_SEND_KILL_CAM_SIMULATION_DATA, Self::choose_kill_cam)
            .property(Self::OWN_VEHICLE_AUX_PHYSICS_DATA)
            .property(Self::OWN_VEHICLE_GEAR)
            .property(Self::OWN_VEHICLE_HULL_AIMING_PITCH_PACKED)
            .property(Self::IS_GUN_LOCKED)
            .property(Self::NAME)
            .property(Self::SESSION_ID)
            .property(Self::ARENA_UNIQUE_ID)
            .property(Self::ARENA_TYPE_ID)
            .property(Self::ARENA_BONUS_TYPE)
            .property(Self::ARENA_GUI_TYPE)
            .property(Self::ARENA_EXTRA_DATA)
            .property(Self::WEATHER_PRESET_ID)
            .property(Self::DENUNCIATIONS_LEFT)
            .property(Self::CLIENT_CTX)
            .property(Self::TKILL_IS_SUSPECTED)
            .property(Self::PLAY_LIMITS)
            .property(Self::BATTLE_CHAT_RESTRICTION)
            .property(Self::GOODIES_SNAPSHOT)
            .property(Self::TEAM)
            .property(Self::PLAYER_VEHICLE_ID)
            .property(Self::AMMO_VIEWS)
            .property(Self::CUSTOMIZATION_DISPLAY_TYPE)
            .property(Self::IS_OBSERVER_BOTH_TEAMS)
            .property(Self::IS_OBSERVER_FPV)
            .property(Self::NUM_OF_OBSERVERS)
            .property(Self::OBSERVABLE_TEAM_ID)
            .property(Self::REMOTE_CAMERA)
            .property(Self::SHOULD_SEND_KILLCAM_SIMULATION_DATA)
            .property(Self::IS_POSITION_VALID)
            .property(Self::WRONG_APPLICATION_POINT)
            .property(Self::IS_VEHICLE_CONFIRMED)
            .property(Self::SPAWN_INFO_FOR_VEHICLE)
            .property(Self::SPAWN_POINTS)
            .property(Self::VEHICLE_SPAWN_LIST);

    }

}

impl Avatar {

    /// How a command went, by its request id: a result id, and its error text.
    /// Its arguments: `request_id`, `result_id`, `error`.
    pub const ON_CMD_RESPONSE: ClientMethod<Self, (i16, i16, String)> = Method::client("onCmdResponse");
    /// What changed of its account's data, only its settings in a battle.
    pub const UPDATE: ClientMethod<Self, (Pickle,)> = Method::client("update");
    /// It is kicked, why, as this kind of kick, and until when, 0 for it to come back at once.
    /// Its arguments: `reason`, `kick_reason_type`, `expiry_time`.
    pub const ON_KICKED_FROM_SERVER: ClientMethod<Self, (String, u8, u32)> = Method::client("onKickedFromServer");
    /// Something changed in its arena, an `ARENA_UPDATE` and its data.
    pub const UPDATE_ARENA: ClientMethod<Self, (u8, Bytes)> = Method::client("updateArena");
    /// A shell is fired, or ricochets: its tracer.
    /// Its arguments: `shooter`, `shot_id`, `is_ricochet`, `effects_index`, `prefab_effects_index`,
    /// `shell_kind`, `caliber`, `start`, `velocity`, `gravity`, `max_distance`, `gun_index`,
    /// `gun_installation_index`.
    pub const SHOW_TRACER: ClientMethod<Self, (EntityId, i32, u8, u8, u8, u8, f32, Vec3, Vec3, f32, f32, u8, u8)> = Method::client("showTracer");
    /// A shell got to its end: its tracer stops there.
    pub const STOP_TRACER: ClientMethod<Self, (i32, Vec3)> = Method::client("stopTracer");
    /// A shell explodes on the ground or on a static model. Its step is its last one, along which the
    /// client projects the crater. What it broke is each `chunk id << 16 | index << 8 | material kind`,
    /// so that the client breaks it as it explodes, see `unpackChunkObstacles`.
    /// Its arguments: `shot_id`, `effects_index`, `prefab_effects_index`, `effect_material`,
    /// `shell_kind`, `caliber`, `position`, `step`, `speed`, `damaged_destructibles`.
    pub const EXPLODE_PROJECTILE: ClientMethod<Self, (i32, u8, u8, u8, u8, f32, Vec3, Vec3, f32, Vec<u32>)> = Method::client("explodeProjectile");
    /// What its shot did to the vehicles it sees.
    pub const SHOW_SHOT_RESULTS: ClientMethod<Self, (Vec<ShotResult>,)> = Method::client("showShotResults");
    /// The battle is over: won by a team, none for a draw, and why, as
    /// `FINISH_REASON`.
    pub const ON_ROUND_FINISHED: ClientMethod<Self, (i8, u8)> = Method::client("onRoundFinished");
    /// A chat action of the server, `MESSENGER_ACTION_IDS`, for the client's
    /// request of this id, 0 for none, see the battle's `chat` module.
    /// Its arguments: `action_id`, `request_id`, `args`.
    pub const MESSENGER_ON_ACTION_BY_SERVER_CHAT2: ClientMethod<Self, (i16, u16, ChatArgs)> = Method::client("messenger_onActionByServer_chat2");
    /// Its auto-aim's target is lost, why as `TARGET_LOST_FLAGS`: the client
    /// unlocks it.
    pub const ON_AUTO_AIM_VEHICLE_LOST: ClientMethod<Self, (u8,)> = Method::client("onAutoAimVehicleLost");
    /// Its camera switched to a vehicle, or with -1 to a viewpoint at this
    /// position, as it asked, see `switchViewPointOrBindToVehicle`.
    pub const ON_SWITCH_VIEWPOINT: ClientMethod<Self, (EntityId, Vec3)> = Method::client("onSwitchViewpoint");
    /// Its client is done loading its arena.
    pub const SET_CLIENT_READY: BaseMethod<Self, ()> = Method::base("setClientReady");
    /// Its client leaves its battle.
    pub const LEAVE_ARENA: BaseMethod<Self, ()> = Method::base("leaveArena");
    /// A command the client gives from its battle, as the account's, with a text.
    /// Its arguments: `request_id`, `cmd`, `text`.
    pub const DO_CMD_STR: BaseMethod<Self, (i16, i16, String)> = Method::base("doCmdStr");
    /// A command of the account the client gives from its battle, as the account's.
    /// Its arguments: `request_id`, `cmd`, `args`.
    pub const DO_CMD_INT_ARR: BaseMethod<Self, (i16, i16, Vec<i32>)> = Method::base("doCmdIntArr");
    /// A chat action of the client, `MESSENGER_ACTION_IDS`, as its request of
    /// this id, see the battle's `chat` module.
    /// Its arguments: `action_id`, `request_id`, `args`.
    pub const MESSENGER_ON_ACTION_BY_CLIENT_CHAT2: BaseMethod<Self, (i16, u16, ChatArgs)> = Method::base("messenger_onActionByClient_chat2");
    /// Fire its vehicle's gun.
    pub const VEHICLE_SHOOT: CellMethod<Self, ()> = Method::cell("vehicle_shoot");
    /// Drive its vehicle with these movement flags.
    pub const VEHICLE_MOVE_WITH: CellMethod<Self, (u8,)> = Method::cell("vehicle_moveWith");
    /// Stop its vehicle's gun at this yaw and pitch.
    pub const VEHICLE_STOP_TRACKING_WITH_GUN: CellMethod<Self, (f32, f32)> = Method::cell("vehicle_stopTrackingWithGun");
    /// Change one of the vehicle's settings, by `VEHICLE_SETTING` code.
    pub const VEHICLE_CHANGE_SETTING: CellMethod<Self, (u8, i32)> = Method::cell("vehicle_changeSetting");
    /// Lock its auto-aim on a vehicle, or unlock it with 0; magnetic when the
    /// client's magnetic aim picked it.
    pub const AUTO_AIM: CellMethod<Self, (EntityId, bool)> = Method::cell("autoAim");
    /// Its vehicle destroyed, watch another, by its entity id, or a viewpoint,
    /// by its index, or with vehicle 0 its free camera: answered with
    /// `onSwitchViewpoint`.
    pub const SWITCH_VIEW_POINT_OR_BIND_TO_VEHICLE: CellMethod<Self, (bool, EntityId)> = Method::cell("switchViewPointOrBindToVehicle");
    /// Bind its avatar to a vehicle, or with 0 to none, as its free camera does.
    pub const BIND_TO_VEHICLE: CellMethod<Self, (EntityId,)> = Method::cell("bindToVehicle");
    /// Move its avatar to where its free camera is.
    pub const MOVE_TO: CellMethod<Self, (Vec3,)> = Method::cell("moveTo");
    /// Charge its vehicle's dual gun's volley, or stop charging it, as a
    /// `DUALGUN_CHARGER_ACTION_TYPE`: answered with `dualGunStatus`.
    pub const SET_DUAL_GUN_CHARGER: CellMethod<Self, (u8,)> = Method::cell("setDualGunCharger");
    /// Observe through the eyes of the player of a vehicle, or stop doing so, as its client asks when it
    /// enters its battle.
    pub const SWITCH_OBSERVER_FPV: CellMethod<Self, (bool, EntityId)> = Method::cell("switchObserverFPV");
    /// Whether its player's settings want the kill cam, for the server to send its data.
    pub const SET_SEND_KILL_CAM_SIMULATION_DATA: CellMethod<Self, (bool,)> = Method::cell("setSendKillCamSimulationData");
    /// What the client aims from, so it must turn with the hull, and the engine's
    /// RPM.
    pub const OWN_VEHICLE_AUX_PHYSICS_DATA: Property<Self, u64> = Property::new("ownVehicleAuxPhysicsData");
    /// Its vehicle's gear.
    pub const OWN_VEHICLE_GEAR: Property<Self, u8> = Property::new("ownVehicleGear");
    /// How far its vehicle's suspension tilts its hull for its gun to pitch, a Strv
    /// 103's in siege mode, see `packHullAimingPitch`.
    pub const OWN_VEHICLE_HULL_AIMING_PITCH_PACKED: Property<Self, u16> = Property::new("ownVehicleHullAimingPitchPacked");
    /// Whether its vehicle's gun is locked, under water say: the client neither
    /// turns it nor fires it.
    pub const IS_GUN_LOCKED: Property<Self, bool> = Property::new("isGunLocked");
    /// Its player's name.
    pub const NAME: Property<Self, String> = Property::new("name");
    /// Unused by the client.
    pub const SESSION_ID: Property<Self, String> = Property::new("sessionID");
    /// Its battle's id, unique.
    pub const ARENA_UNIQUE_ID: Property<Self, u64> = Property::new("arenaUniqueID");
    /// Its map and gameplay, an index in `arena_defs/_list_.xml`.
    pub const ARENA_TYPE_ID: Property<Self, i32> = Property::new("arenaTypeID");
    /// Its battle's kind, an [`ArenaBonusType`].
    pub const ARENA_BONUS_TYPE: Property<Self, u8> = Property::new("arenaBonusType");
    /// How its client shows its battle, an [`ArenaGuiType`].
    pub const ARENA_GUI_TYPE: Property<Self, u8> = Property::new("arenaGuiType");
    /// A dict its client reads with defaults: `battleLevel`, `bonusCapsOverrides`,
    /// `battleModifiersDescr`, `postmortemSettings`…
    pub const ARENA_EXTRA_DATA: Property<Self, Pickle> = Property::new("arenaExtraData");
    /// Its map's weather, 0 for its own.
    pub const WEATHER_PRESET_ID: Property<Self, u8> = Property::new("weatherPresetID");
    /// How many players it may still report.
    pub const DENUNCIATIONS_LEFT: Property<Self, i16> = Property::new("denunciationsLeft");
    /// What its client kept from its garage, unused.
    pub const CLIENT_CTX: Property<Self, String> = Property::new("clientCtx");
    /// Whether its player is suspected of destroying allies.
    pub const TKILL_IS_SUSPECTED: Property<Self, bool> = Property::new("tkillIsSuspected");
    /// How long its player may still play.
    pub const PLAY_LIMITS: Property<Self, PlayLimits> = Property::new("playLimits");
    /// Whether its player may write in its battles.
    pub const BATTLE_CHAT_RESTRICTION: Property<Self, BattleChatRestriction> = Property::new("battleChatRestriction");
    /// `BATTLE_GOODIES_LIST`, its active boosters.
    pub const GOODIES_SNAPSHOT: Property<Self, Vec<Value>> = Property::new("goodiesSnapshot");
    /// Its team.
    pub const TEAM: Property<Self, u8> = Property::new("team");
    /// Its vehicle.
    pub const PLAYER_VEHICLE_ID: Property<Self, EntityId> = Property::new("playerVehicleID");
    /// How its player orders its vehicles' shells.
    pub const AMMO_VIEWS: Property<Self, AmmoViews> = Property::new("ammoViews");
    /// Which vehicles' customizations its client shows.
    pub const CUSTOMIZATION_DISPLAY_TYPE: Property<Self, u8> = Property::new("customizationDisplayType");
    /// Whether it observes both teams.
    pub const IS_OBSERVER_BOTH_TEAMS: Property<Self, bool> = Property::new("isObserverBothTeams");
    /// Whether it observes through the eyes of a player.
    pub const IS_OBSERVER_FPV: Property<Self, bool> = Property::new("isObserverFPV");
    /// How many observe it.
    pub const NUM_OF_OBSERVERS: Property<Self, u8> = Property::new("numOfObservers");
    /// The team it observes, 0 for none.
    pub const OBSERVABLE_TEAM_ID: Property<Self, u8> = Property::new("observableTeamID");
    /// Where the player it observes aims.
    pub const REMOTE_CAMERA: Property<Self, RemoteCamera> = Property::new("remoteCamera");
    /// Whether its client is to tell its shots for the kill cam.
    pub const SHOULD_SEND_KILLCAM_SIMULATION_DATA: Property<Self, bool> = Property::new("shouldSendKillcamSimulationData");
    /// Whether its application point is valid, unused in a random battle.
    pub const IS_POSITION_VALID: Property<Self, bool> = Property::new("isPositionValid");
    /// Its last application point refused, unused in a random battle.
    pub const WRONG_APPLICATION_POINT: Property<Self, Vec3> = Property::new("wrongApplicationPoint");
    /// Whether its vehicle to switch to is confirmed, unused in a random battle.
    pub const IS_VEHICLE_CONFIRMED: Property<Self, bool> = Property::new("isVehicleConfirmed");
    /// `RESPAWN_INFO_VEHICLE`: where its next vehicle spawns, none in a random battle.
    pub const SPAWN_INFO_FOR_VEHICLE: Property<Self, Option<Value>> = Property::new("spawnInfoForVehicle");
    /// `SPAWN_POINT_INFO`: where it may spawn, none in a random battle.
    pub const SPAWN_POINTS: Property<Self, Vec<Value>> = Property::new("spawnPoints");
    /// `SPAWN_AVAILABLE_VEHICLE`: the vehicles it may switch to, none in a random battle.
    pub const VEHICLE_SPAWN_LIST: Property<Self, Vec<Value>> = Property::new("vehicleSpawnList");

    /// The avatar of an account's player in a battle, no limits, boosters nor modifiers, and no kill
    /// cam, whose data the server sends.
    pub fn create(
        ctx: &mut Ctx<Battle>,
        player: &Player,
        arena_type_id: i32,
        bonus_type: ArenaBonusType,
        gui_type: ArenaGuiType,
    ) -> EntityRef<Self> {

        let extra_data = pickle_dict([
            ("battleLevel", PickleValue::I64(BATTLE_LEVEL)),
            ("bonusCapsOverrides", PickleValue::Dict(Default::default())),
            ("postmortemSettings", postmortem_settings()),
        ]);

        let avatar = ctx.create(Self { battle: ctx.me(), account_id: player.id });
        ctx.set(avatar, Self::NAME, player.name.clone());
        ctx.set(avatar, Self::SESSION_ID, String::new());
        ctx.set(avatar, Self::ARENA_UNIQUE_ID, OsRng.next_u64());
        ctx.set(avatar, Self::ARENA_TYPE_ID, arena_type_id);
        ctx.set(avatar, Self::ARENA_BONUS_TYPE, bonus_type as u8);
        ctx.set(avatar, Self::ARENA_GUI_TYPE, gui_type as u8);
        ctx.set(avatar, Self::ARENA_EXTRA_DATA, Pickle(extra_data));
        ctx.set(avatar, Self::WEATHER_PRESET_ID, 0);
        ctx.set(avatar, Self::DENUNCIATIONS_LEFT, DENUNCIATIONS);
        ctx.set(avatar, Self::CLIENT_CTX, String::new());
        ctx.set(avatar, Self::TKILL_IS_SUSPECTED, false);
        ctx.set(avatar, Self::PLAY_LIMITS, PlayLimits {
            curfew: -1,
            weeklyPlayLimit: -1,
            dailyPlayLimit: -1,
            sessionLimit: -1,
        });
        ctx.set(avatar, Self::BATTLE_CHAT_RESTRICTION, BattleChatRestriction {
            isBattleChatDisabled: false,
            restrictionReasonID: -1,
        });
        ctx.set(avatar, Self::GOODIES_SNAPSHOT, Vec::new());

        avatar

    }

    /// Give an avatar about to enter its battle's space all its client gets as it does, in this team
    /// on this vehicle: not observing nor observed, its vehicle at rest until it moves.
    pub fn set_cell_data(ctx: &mut Ctx<Battle>, avatar: EntityRef<Self>, team: Team, vehicle_id: EntityId) {

        ctx.set(avatar, Self::TEAM, team as u8);
        ctx.set(avatar, Self::PLAYER_VEHICLE_ID, vehicle_id);
        ctx.set(avatar, Self::IS_GUN_LOCKED, false);
        ctx.set(avatar, Self::OWN_VEHICLE_GEAR, 0);
        ctx.set(avatar, Self::OWN_VEHICLE_AUX_PHYSICS_DATA, 0);
        ctx.set(avatar, Self::OWN_VEHICLE_HULL_AIMING_PITCH_PACKED, HULL_AIMING_PITCH_LEVEL);
        ctx.set(avatar, Self::AMMO_VIEWS, AmmoViews::default());
        ctx.set(avatar, Self::CUSTOMIZATION_DISPLAY_TYPE, CUSTOMIZATION_DISPLAY_TYPE);
        ctx.set(avatar, Self::IS_OBSERVER_BOTH_TEAMS, false);
        ctx.set(avatar, Self::IS_OBSERVER_FPV, false);
        ctx.set(avatar, Self::NUM_OF_OBSERVERS, 0);
        ctx.set(avatar, Self::OBSERVABLE_TEAM_ID, 0);
        ctx.set(avatar, Self::REMOTE_CAMERA, RemoteCamera::default());
        ctx.set(avatar, Self::SHOULD_SEND_KILLCAM_SIMULATION_DATA, false);

        ctx.set(avatar, Self::IS_POSITION_VALID, false);
        ctx.set(avatar, Self::WRONG_APPLICATION_POINT, Vec3::ZERO);
        ctx.set(avatar, Self::IS_VEHICLE_CONFIRMED, false);
        ctx.set(avatar, Self::SPAWN_INFO_FOR_VEHICLE, None);
        ctx.set(avatar, Self::SPAWN_POINTS, Vec::new());
        ctx.set(avatar, Self::VEHICLE_SPAWN_LIST, Vec::new());

    }

    // -- Its client --

    /// Its client came to it, from its garage or its login.
    fn client_ready(&mut self, ctx: &mut Ctx<Self>) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.avatar_arrived(ctx, avatar));
    }

    /// Its client is gone, or never came: its battle goes on without it, keeping its place.
    fn client_lost(&mut self, ctx: &mut Ctx<Self>) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.avatar_lost(ctx, avatar));
    }

    /// Its player logged in again from another client: this one is told so, and is gone right after, the
    /// other one to come instead.
    fn replaced(&mut self, ctx: &mut Ctx<Self>) {
        ctx.call(ctx.me(), Self::ON_KICKED_FROM_SERVER, (KICKED_LOGGED_IN_AGAIN.to_string(), KICK_REASON_UNKNOWN, 0));
    }

    /// An entity of its battle was created on its client.
    fn entered(&mut self, ctx: &mut Ctx<Self>, entity_id: EntityId) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.entity_entered(ctx, avatar, entity_id));
    }

    // -- What its client asks --

    /// Its client is done loading.
    fn loaded(&mut self, ctx: &mut Ctx<Self>) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.avatar_ready(ctx, avatar));
    }

    /// Its client leaves the battle, going back to its account, as in the captured server.
    fn leave_arena(&mut self, ctx: &mut Ctx<Self>) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.avatar_leaves(ctx, avatar));
    }

    /// Only the changes of its player's settings are done, others refused. They are saved in the database,
    /// which its account is read from after the battle, and its client is answered once they are.
    fn command(&mut self, ctx: &mut Ctx<Self>, request_id: i16, code: i16, args: Vec<i32>) {

        let Some(changes) = ClientSettingChanges::of_command(code, &args) else {
            info!(avatar = %ctx.me(), code, "Refused a command from a battle: not about settings");
            self.answer_command(ctx, request_id, Err("This server can't do this yet from a battle"));
            return;
        };

        let account_id = self.account_id;
        let diff = changes.to_value();
        ctx.run_apart(
            move |state| state.database.settings_change(account_id, &changes),
            move |avatar, ctx, changed| match changed {
                Ok(()) => {
                    ctx.call(ctx.me(), Self::UPDATE, (Pickle(pickle_dict([("intUserSettings", diff)])),));
                    avatar.answer_command(ctx, request_id, Ok(()));
                }
                Err(e) => {
                    warn!(%account_id, "Failed to save a player's settings: {e}");
                    avatar.answer_command(ctx, request_id, Err("The server failed to save your settings"));
                }
            },
        );

    }

    /// Its client's command with a text: it asks for its settings if it came straight from its login, its
    /// garage not having given them.
    fn command_str(&mut self, ctx: &mut Ctx<Self>, request_id: i16, code: i16, _text: String) {

        if code != CMD_GET_AVATAR_SYNC {
            info!(avatar = %ctx.me(), code, "Refused a command from a battle: not known there");
            self.answer_command(ctx, request_id, Err("This server can't do this yet from a battle"));
            return;
        }

        let account_id = self.account_id;
        ctx.run_apart(
            move |state| state.database.settings(account_id),
            move |avatar, ctx, settings| match settings {
                Ok(settings) => {
                    // All of them, replacing those it has.
                    let data = pickle!({ ("intUserSettings", "_r"): (settings.to_value()) });
                    ctx.call(ctx.me(), Self::UPDATE, (Pickle(data),));
                    avatar.answer_command(ctx, request_id, Ok(()));
                }
                Err(e) => {
                    warn!(%account_id, "Failed to read a player's settings: {e}");
                    avatar.answer_command(ctx, request_id, Err("The server failed to read your settings"));
                }
            },
        );

    }

    /// Answer a command of its client, if it waits for its answer: done, or refused with why.
    fn answer_command(&self, ctx: &mut Ctx<Self>, request_id: i16, done: Result<(), &str>) {
        if request_id != REQUEST_ID_NO_RESPONSE {
            let result = if done.is_ok() { RES_SUCCESS } else { RES_FAILURE };
            let error = done.err().unwrap_or_default().to_string();
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, result, error));
        }
    }

    /// Its client's chat action.
    fn chat(&mut self, ctx: &mut Ctx<Self>, action_id: i16, request_id: u16, args: ChatArgs) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.receive_chat_message(ctx, avatar, action_id, request_id, args));
    }

    /// Its client fires its vehicle's gun.
    fn shoot(&mut self, ctx: &mut Ctx<Self>) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.shoot(ctx, avatar));
    }

    /// Its client drives its vehicle with these movement flags.
    fn drive(&mut self, ctx: &mut Ctx<Self>, flags: u8) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.drive(ctx, avatar, flags));
    }

    /// Its client's gun stops at this yaw and pitch.
    fn hold_gun(&mut self, ctx: &mut Ctx<Self>, yaw: f32, pitch: f32) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.hold_gun(ctx, avatar, yaw, pitch));
    }

    /// Its client changes a setting of its vehicle, by its code.
    fn change_vehicle_setting(&mut self, ctx: &mut Ctx<Self>, code: u8, value: i32) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.change_setting(ctx, avatar, code, value));
    }

    /// Its client locks its auto-aim on this vehicle, or unlocks it.
    fn auto_aim(&mut self, ctx: &mut Ctx<Self>, target_id: EntityId, _magnetic: bool) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.auto_aim(ctx, avatar, target_id));
    }

    /// Its client watches another vehicle. The battle has no viewpoint, which it is refused.
    fn switch_viewpoint(&mut self, ctx: &mut Ctx<Self>, is_viewpoint: bool, vehicle_id: EntityId) {
        if is_viewpoint {
            info!(avatar = %ctx.me(), viewpoint = vehicle_id.0, "Refused to switch the viewpoint: no viewpoints");
        } else {
            self.with_battle(ctx, |battle, ctx, avatar| battle.watch_vehicle(ctx, avatar, vehicle_id));
        }
    }

    /// Its client binds it to this vehicle, or to none.
    fn bind_to_vehicle(&mut self, ctx: &mut Ctx<Self>, vehicle_id: EntityId) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.bind_to_vehicle(ctx, avatar, vehicle_id));
    }

    /// Its client's free camera moves there.
    fn move_free_camera(&mut self, ctx: &mut Ctx<Self>, position: Vec3) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.move_free_camera(ctx, avatar, position));
    }

    /// Its client charges its dual gun's volley, or stops charging it.
    fn charge_volley(&mut self, ctx: &mut Ctx<Self>, action: u8) {
        self.with_battle(ctx, |battle, ctx, avatar| battle.charge_volley(ctx, avatar, action));
    }

    /// Its client observes through the eyes of a player, which it is refused, or stops doing so, which
    /// changes nothing.
    fn switch_observer_view(&mut self, ctx: &mut Ctx<Self>, is_first_person: bool, vehicle_id: EntityId) {
        if is_first_person {
            info!(avatar = %ctx.me(), %vehicle_id, "Refused to observe through a player's eyes: no observers");
        }
    }

    /// Its client wants the kill cam or not: there is none, whatever it wants.
    fn choose_kill_cam(&mut self, ctx: &mut Ctx<Self>, is_wanted: bool) {
        debug!(avatar = %ctx.me(), "Ignored the choice of the kill cam: {is_wanted}");
    }

    /// Have its battle do this for it.
    fn with_battle(&self, ctx: &mut Ctx<Self>, act: impl FnOnce(&mut Battle, &mut Ctx<Battle>, EntityRef<Self>)) {
        let avatar = ctx.me();
        ctx.with(self.battle, |battle, ctx| act(battle, ctx, avatar));
    }

}

script_dict! {
    /// `PLAY_LIMITS`: the seconds left to play, -1 for none.
    #[derive(Debug, Clone)]
    pub struct PlayLimits {
        /// Until its curfew.
        pub curfew: i32,
        /// Of its week.
        pub weeklyPlayLimit: i32,
        /// Of its day.
        pub dailyPlayLimit: i32,
        /// Of its session.
        pub sessionLimit: i32,
    }
}

script_dict! {
    /// `BATTLE_CHAT_RESTRICTION`.
    #[derive(Debug, Clone)]
    pub struct BattleChatRestriction {
        /// Whether it may not write in its battles.
        pub isBattleChatDisabled: bool,
        /// Why, -1 for none.
        pub restrictionReasonID: i8,
    }
}

script_dict! {
    /// `AVATAR_AMMO_VIEWS`.
    #[derive(Debug, Clone, Default)]
    pub struct AmmoViews {
        /// The types of the vehicles whose shells are ordered.
        pub vehTypeCompDescrs: Vec<i32>,
        /// The order of the shells of each.
        pub compDescrs: Vec<Vec<i32>>,
    }
}

script_dict! {
    /// `REMOTE_CAMERA_DATA`: where an observed player aims.
    #[derive(Debug, Clone, Default)]
    pub struct RemoteCamera {
        /// When this was so.
        pub time: f64,
        /// Where it aims.
        pub shotPoint: Vec3,
        /// How much it zooms.
        pub zoom: u8,
        /// Its camera's mode.
        pub mode: u8,
    }
}

/// The arena's `postmortemSettings`, which the client reads from its extra data, see its
/// `AvatarPostmortemComponent`: once its vehicle is destroyed, its free camera, its
/// `deathfreecam`; no kill cam, which needs the server's replay of the kill, nor looking
/// at the killer.
fn postmortem_settings() -> PickleValue {
    let features = [
        ("deathfreecam", true),
        ("killcam", false),
        ("lookAtKiller", false),
    ];
    let game_mode = features.into_iter()
        .map(|(name, enabled)| (PickleValue::Bytes(name.as_bytes().to_vec()), PickleValue::Bool(enabled)))
        .collect();

    PickleValue::Dict([
        (PickleValue::Bytes(b"gamemode".to_vec()), PickleValue::Dict(game_mode)),
    ].into_iter().collect())
}
