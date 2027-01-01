//! The battles of the server: each in a space of its own, with two teams of its clients'
//! vehicles and bots, see [`BattleOptions`]: every vehicle the same, but who drives it,
//! see `Driver`.
//!
//! What some vehicles alone have, a siege mode, a scanner, a gun heating as it fires, is a mechanic,
//! in a module of its own under `firing`, `reload`, `accuracy`, `damage`, `mobility` or `detection`.
//! Its type is the component that the clients see it from, or has several. It has all that there is
//! to know of it: what it is made of, its constants, what its client asks it, and its steps:
//!
//! ```text
//!   register   tells the app what the component has, and its functions its client calls
//!   appear     its client has its vehicle: the vehicle is given its components
//!   step       every tick, given the vehicle's `VehicleStep`: it goes on, and shows what changed
//!   modify     how its vehicle moves, aims and reloads for now, on its `VehicleModifiers`
//! ```
//!
//! The app holds them as components of the vehicle, boosters, a scanner, a charge shot, a secondary gun:
//! `ctx.component::<InfraredScanner>(vehicle)`. `Vehicle::step` steps them, or `Vehicle::step_gun` those of its
//! gun, which `Vehicle::fire` and `Vehicle::fired` have act on its shots. What the vehicle's client asks one is
//! called on it, given the vehicle, acting through `Vehicle::command_component`. Those that decide when its gun
//! fires or how it loads are lent to the gun as it is asked anything, `Vehicle::with_gun`, one of them at most,
//! see `GunMechanic`. What is no component to the clients is none here either: a siege mode is the vehicle's own,
//! and two barrels, or a magazine loading shell by shell, are its gun's.
//!
//! The app holds the vehicles, as it does all entities, and the battle their references. It takes them all
//! for as long as it needs them, a tick say, `ctx.entities(&self.vehicles)`, and hands them to its functions.
//! One whose client asks something, being run, gives itself to the battle, see `Vehicle::with_battle`.
//!
//! A battle is created by the random queue or a prebattle, on the least loaded base app, and stays
//! there. It is told all that fight it, see [`LineupData`], and is whole as soon as it exists: once its
//! map and their vehicles are loaded, its players' vehicles, avatars and arena infos are made, and its
//! bots. Each account is given its [`Avatar`], which its client goes to, and gets into the battle's
//! space as it is there. The account is destroyed then, so the battle no longer depends on the base app
//! that it was on. The vehicle of a client that never comes stands where it started.
//!
//! A player whose client is gone without leaving, closed or lost, is absent: its place is kept as long as
//! its vehicle is alive, standing where it stopped. As it logs in again, its client goes straight to its
//! avatar, and arrives as it first did.
//!
//! It counts down once its clients are all ready, done loading, or have been waited for long enough,
//! and goes on while any player is in it, a vehicle whose client left standing where it stopped, until
//! a team has no vehicle left alive or its time is up, or until all its players have been absent for
//! [`DESERTED_WAIT`]. Over, it tells its clients who won, then is done
//! with them a little later: what each player used is paid, whether it is still there or left before, see
//! [`result`], and they go back to their garage, see [`period`], logging in again to their
//! account, on the least loaded base app. The prebattle it comes from, if any, is then made again, see
//! the `prebattle` module.
//!
//! ```text
//!   queue or prebattle        battle                         its account and avatar
//!   ctx.create_anywhere  ->   Battle::load                   off the app's thread: its map, their vehicles
//!   Account::BATTLE_CREATED                              ->
//!                             Battle::from_data              its world, vehicles, avatars and bots
//!                                                        ->  Account::AVATAR_READY
//!                             Battle::avatar_arrived     <-  Avatar::client_ready, the account being gone
//!                             Battle::tick                   from the start, its vehicles moving once a
//!                                                            client has its own
//!                             Battle::avatar_lost        <-  Avatar::client_lost
//!                             Battle::avatar_arrived     <-  Avatar::client_ready, logged in again
//!                             Battle::send_participant_back  ->  Account::BATTLE_OVER, on the account
//!                               once it is over, or as a     made again
//!                               client leaves; it is
//!                               destroyed with its last one
//! ```
//!
//! ```text
//!   (here)       a battle: made, its players, what they ask, its tick, its shells landing
//!   avatar       a player in it: what its client asks
//!   lineup       who fights it, on which team
//!   loadout      what a client's vehicle is in it
//!   kind         its kind as the client knows it: random or training
//!   participant  a player in it: its avatar, its vehicle, what its client sees
//!   arena        what each client knows of all its vehicles
//!   spotting     what each team spots of the other's vehicles
//!   period       waiting, counting down, fighting
//!   vehicle      a vehicle of it, a player's or a bot's: driven, shown, damaged, with its gun, its
//!                mechanics and its components, and what its client asks it
//!   driver       who drives it: a client, and what that one alone is shown of it, a bot, or nobody
//!   wheel        how its general wheels steer and roll, as the clients are given it
//!   own_vehicle  what only the client driving a vehicle knows of it
//!   replication  a vehicle's guns' and rockets' prefabs, as its clients show them
//!   gun          a vehicle's gun: its ammunition, reloads and dispersion, and its special parts
//!   physics      how its vehicles move in its world, the ground and models of its map, and what breaks
//!   ballistics   what shells do once fired: their flights, armour
//!   firing       how some guns fire: dual, automatic, in charged bursts, a second one, heating
//!   reload       how some guns reload: shell by shell, hurried, turret locked, firing meanwhile
//!   accuracy     what makes some guns more or less accurate
//!   damage       what makes some guns' shells deal more
//!   mobility     siege modes, rocket boosters, liquid fuel boosters
//!   detection    infrared scanners, laser target designators
//!   module       a vehicle's modules that shells damage, its tracks, and its crew repairing them
//!   fire         a vehicle burning, its engine or its fuel tanks hit
//!   modifier     how a vehicle moves, aims and reloads, as all these change it
//!   step         a vehicle as they are stepped, or asked something by its client
//!   efficiency   what a vehicle did and took, as its client's counters show it
//!   team_info    each team's info entity, and its designators' markers
//!   bot          the server driving a vehicle as a dev orders it: where, at what
//!   shell        its shells in flight, and their tracers
//!   hit          what a shell does to a vehicle, as the clients are told
//!   area         what broke of its destructibles, by chunk
//!   spawn        where its vehicles start
//!   chat         its clients' messages, and the server's commands
//! ```

pub mod avatar;
pub mod lineup;
mod loadout;
pub mod kind;
mod participant;
pub mod arena;
mod spotting;
mod period;
pub mod vehicle;
mod driver;
mod wheel;
mod own_vehicle;
mod gun;
pub mod physics;
pub mod ballistics;
mod firing;
mod reload;
mod accuracy;
mod damage;
mod mobility;
mod detection;
mod module;
mod fire;
mod consumable;
mod modifier;
mod step;
mod replication;
pub mod team_info;
mod efficiency;
mod result;
mod bot;
mod shell;
mod hit;
pub mod area;
mod spawn;
mod chat;
mod team;

use std::net::{SocketAddr, SocketAddrV4};
use std::sync::Arc;
use std::io;

use glam::{Vec2, Vec3, Vec3Swizzles, Vec4};
use tracing::{debug, info, warn};

use wgtk::app::base::{Ctx, Entity, EntityData, EntityGuard, Interest, PlayerInit, Registration, SpaceKey};
use wgtk::app::entity::{ClusterMethod, EntityId, EntityRef, Method};
use wgtk::space::terrain::Terrain;
use wgtk::space::Space;
use wgtk::struct_codec;

use detection::designator::{DesignatedTarget, TargetDesignator};
use shell::{show_shot, show_tracer, Shells, NO_PREFAB_EFFECTS};
use lineup::{Lineup, LineupBot, LineupData, LineupPlayer};
use physics::{ground_at, MovementFlags, VehicleId, World};
use hit::{ShellHitResult, ShotResult, VehicleHitFlags};
use area::{explosion_obstacle, DestructibleAreas};
use kind::{ArenaBonusType, ArenaGuiType};
use firing::secondary_gun::SecondaryGun;
use firing::dual::DualGunChargerAction;
use own_vehicle::VehicleSettingCode;
use spawn::{TeamSpawn, TeamStart};
use participant::Participant;
use bot::{BotAlly, BotRoute};
use team_info::TeamInfos;
use period::ArenaPeriod;
use spotting::Spotting;
use step::VehicleStep;
use vehicle::Vehicle;
use driver::Driver;
use avatar::Avatar;
use arena::Arena;

use crate::base::debug::{self, DebugChannel, DebugChannels, DebugFrame};
use crate::base::messenger::{BattleChannel, ChatAction};
use crate::base::prebattle::{Prebattle, PrebattleData};
use crate::base::garage::account::GarageVehicleId;
use crate::base::{invalid_data, BaseState, TICK};
use crate::base::map::{Map, MapId, MapSpaceUse};
use crate::res::arena_def::ArenaGameplay;
use crate::res::collision::VehiclePart;
use crate::res::item_def::ShellKind;
use crate::base::account::Account;

use ballistics::shot::{Shot, ShotLanding, ShotObstacles, ShotTarget, DEBUG_SHOT_SECONDS};
use ballistics::ricochet::{self, GroundMaterial};
use ballistics::impact::{self, ShellImpact, ShellOutcome};
use ballistics::history::ShotTargetHistory;

pub use team::Team;


/// What a player still in its garage, or sent back there, is told when its battle failed to start. Our
/// choice.
const FAILED_BATTLE_TEXT: &str = "The server failed to start your battle: this is an error of the \
    server, you can try again.";
/// What a player is told when the vehicle it was to fight in can't be read. Our choice.
const FAILED_VEHICLE_TEXT: &str = "The server failed to read your vehicle: this is an error of the \
    server, try another one.";
/// What the players of a battle are told, in its chat, once its base app drains. Our choice.
const DRAINING_TEXT: &str = "This server is being replaced: you will be on the new one after this battle.";
/// What a player leaving the battle of a training room is told, back in its garage. Our choice.
const PREBATTLE_BACK_TEXT: &str = "Your training room opens again once its battle is over.";

/// How long a battle goes on while all its players are absent, in seconds. The user's choice.
const DESERTED_WAIT: f64 = 120.0;

/// The scale of the packed horizontal offsets in position updates, as captured: we only
/// send detailed ones.
const PACKED_XZ_SCALE: f32 = 0.007644442;

/// The farthest a vehicle spots others, in metres on the ground plane, whatever its own
/// view range: `VISIBILITY.MAX_RADIUS`. A bot fires at those it sees itself as far.
pub const VIEW_RANGE: f32 = 445.0;

/// How many updates late a client, its `AvatarFilter`, shows the vehicles, see
/// [`CLIENT_VIEW_DELAY`]. From the game.
const AVATAR_FILTER_UPDATES: f32 = 2.0;
/// The least a client shows the vehicles late by, in seconds, see
/// [`CLIENT_VIEW_DELAY`]. From the game.
const AVATAR_FILTER_MINIMUM: f32 = 0.1;
/// How long after the vehicles move a client shows them moved, besides its round trip, in
/// seconds, see [`view_delay`]: as long as it blends their moves over,
/// [`AVATAR_FILTER_UPDATES`] of our ticks, at least [`AVATAR_FILTER_MINIMUM`]. At 10 Hz,
/// the real server takes a client's relative aim from where its vehicle was 0.22 s before,
/// as captured, its round trip a few hundredths of a second.
pub const CLIENT_VIEW_DELAY: f32 = f32::max(AVATAR_FILTER_UPDATES * TICK.as_secs_f32(), AVATAR_FILTER_MINIMUM);

/// The properties of a battle's space, as captured, without the space's id that each starts with,
/// see [`space_properties`].
const SPACE_RECORDS: [&[u8]; 3] = [
    &[0, 0, 0, 0, 0, 1, 0, 0, 0],
    &[2, 0, 0, 0, 0, 0],
    &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
];

/// How high above where a shell hit a vehicle the text drawn to debug it is, in metres, in
/// [`DebugChannel::Shells`], see [`debug_hit`]. Our choice.
const DEBUG_HIT_RISE: f32 = 1.0;
/// The colour of that text, of 255: white.
const DEBUG_HIT_TEXT: Vec4 = Vec4::new(255.0, 255.0, 255.0, 255.0);

/// How many vehicles have their modules drawn at most, see [`Battle::debug_draw_modules`]: 12
/// lines a box, about 260 for most and 460 at most, the client's game ending once it has too many, see
/// the `debug` module. Our choice.
const DEBUG_MODULES_VEHICLES: usize = 3;

/// How long the last step `explodeProjectile` gives is, in seconds. The captured
/// server's are up to its 0.1 s ticks; the client projects the ground effects, the
/// crater with them, along that step, so it must reach the client's ground.
const EXPLOSION_STEP: f32 = 0.05;

/// The `ground` effect material, its index in `EFFECT_MATERIALS`: effect materials in the
/// order `system/data/material_kinds.xml` first names them.
const GROUND_EFFECT_MATERIAL: u8 = 0;


/// A battle, with its players, see the module's documentation.
#[derive(Debug)]
pub struct Battle {
    /// Its space, which its clients get into as they arrive.
    space: SpaceKey,
    /// The use of its map's space, which stays loaded as long as it is there.
    _space_use: MapSpaceUse,
    /// What the prebattle it comes from, if any, is made again from once it is over.
    prebattle: Option<PrebattleData>,
    /// Its bonus type, as its clients know it: whether it has all-chat say.
    bonus_type: ArenaBonusType,
    /// Its players, each driving one of its vehicles.
    participants: Vec<Participant>,
    /// Its period: waiting for its clients, counting down, fighting or over, see
    /// [`ArenaPeriod::next`].
    period: ArenaPeriod,
    /// Its vehicles, its players' first, then the bots on either side: their index here
    /// is their `vehiclesInfo` entry's. They are there as long as it is.
    vehicles: Vec<EntityRef<Vehicle>>,
    /// The world its vehicles move in, on its map's space: their hulls and turrets, and
    /// what broke of the map.
    world: World,
    /// What each team spots of the other's vehicles, which its clients see.
    spotting: Spotting,
    /// The route its bots follow, which its devs trace with `/route`.
    route: BotRoute,
    /// The shells in flight, until they land.
    shells: Shells,
    /// The destructibles' entities of its map's chunks, telling the clients what broke.
    areas: DestructibleAreas,
    /// Each team's info entity, which only its clients know, with its laser target
    /// designators' markers.
    team_infos: TeamInfos,
    /// What it draws in its clients' world to be debugged, none as it draws.
    debug: Option<DebugFrame>,
    /// Its vehicles as they were on its last ticks, which shells fly against as their
    /// shooters saw them, and clients aim from.
    history: ShotTargetHistory,
    /// Whether a client has its vehicle: its vehicles move from then on.
    running: bool,
    /// Whether it is over, and only there until what it comes to is settled, see [`Self::end`].
    ending: bool,
    /// Since when, in game time, all its players are absent, while they are, see [`DESERTED_WAIT`].
    deserted_since: Option<f64>,
}

/// How a battle starts, and what it draws to be debugged, as the server is launched with.
#[derive(Debug, Clone)]
pub struct BattleOptions {
    /// What it draws to be debugged in the world of its clients who may use `/debug` as it starts, see
    /// [`DebugFrame`]: each changes its own with it, see [`Battle::run_chat_command`].
    pub debug_draw: DebugChannels,
    /// How far in front of the first team the second starts, if not at its spawn.
    pub enemy_distance: Option<f32>,
    /// Where the first team starts, if not at its spawn, and its yaw in radians.
    pub spawn: Option<(Vec2, f32)>,
    /// Whether its guns are loaded as it starts fighting, instead of reloading whole from
    /// then.
    pub start_loaded: bool,
}

struct_codec! {
    /// What a battle is made from, as whoever launches it says.
    #[derive(Debug)]
    pub struct BattleData {
        /// Its map and gameplay, an index in `arena_defs/_list_.xml`.
        pub arena_type_id: i32,
        /// Its gameplay on that map.
        pub gameplay: ArenaGameplay,
        /// Who fights it, players and bots.
        pub lineup: LineupData,
        /// Its bonus type, as its clients know it.
        pub bonus_type: ArenaBonusType,
        /// How its clients show it.
        pub gui_type: ArenaGuiType,
        /// What the prebattle it comes from, if any, is made again from once it is over.
        pub prebattle: Option<PrebattleData>,
    }
}

/// What a battle is made from, once loaded. It is given even if that failed, for its players to be told, and
/// its prebattle to be made again.
#[derive(Debug)]
pub struct LoadedBattle {
    /// The accounts of its players.
    accounts: Vec<EntityRef<Account>>,
    /// What the prebattle it comes from, if any, is made again from once it is over.
    prebattle: Option<PrebattleData>,
    /// What it is made of, or why it can't be.
    setup: io::Result<BattleSetup>,
}

/// What a battle is made of.
#[derive(Debug)]
struct BattleSetup {
    /// Its map.
    map: MapId,
    /// Its map's space, which its vehicles move in: its terrain and static models.
    space: Arc<Space>,
    /// The use of that one.
    space_use: MapSpaceUse,
    /// Who fights it.
    lineup: Lineup,
    /// Its bonus type, as its clients know it.
    bonus_type: ArenaBonusType,
    /// How its clients show it.
    gui_type: ArenaGuiType,
}

impl Entity for Battle {

    type State = BaseState;

    const NAME: &'static str = "Battle";

    fn register(entity: &mut Registration<Self>) {
        entity
            .from_data()
            .on_tick(Self::tick)
            .on_drain(Self::draining)
            .on_gone(Self::account_gone)
            .on(Self::LEAVE, Self::leave);
    }

}

impl EntityData for Battle {

    type Data = BattleData;

    type Loaded = LoadedBattle;

    fn load(state: &BaseState, mut data: BattleData) -> io::Result<LoadedBattle> {
        Ok(LoadedBattle {
            accounts: data.lineup.players.iter().map(|player| player.account).collect(),
            prebattle: data.prebattle.take(),
            setup: BattleSetup::load(state, data),
        })
    }

    fn from_data(ctx: &mut Ctx<Self>, loaded: LoadedBattle) -> io::Result<Self> {
        match loaded.setup.and_then(|setup| Self::new(ctx, setup)) {
            Ok(battle) => {
                Ok(Self { prebattle: loaded.prebattle, ..battle })
            }
            Err(e) => {
                for account in loaded.accounts {
                    ctx.call(account, Account::BATTLE_OVER, (Some(FAILED_BATTLE_TEXT.to_string()),));
                }
                Self::make_prebattle_again(ctx, loaded.prebattle);
                Err(e)
            }
        }
    }

}

impl BattleSetup {

    /// Read all that a battle is made of: its map's space, unless loaded already, which takes seconds,
    /// and its vehicles.
    fn load(state: &BaseState, data: BattleData) -> io::Result<Self> {

        let map = state.maps.map_of_type(data.arena_type_id)
            .ok_or_else(|| invalid_data("its map isn't here"))?;
        let lineup = Lineup::load(data.lineup, &state.fs)?;
        let (space_use, space) = state.maps.use_space(map, data.gameplay)?;

        Ok(Self {
            map,
            space,
            space_use,
            lineup,
            bonus_type: data.bonus_type,
            gui_type: data.gui_type,
        })

    }

}

impl Battle {

    /// This account refuses it, or can't get to it: its player is out of it for good.
    pub const LEAVE: ClusterMethod<Self, (EntityRef<Account>,)> = Method::cluster("leave");

    // -- Made --

    /// A battle in its own space, with its map: its players' vehicles, on their team's spawn slots by
    /// class, then its bots', and each player's avatar and arena info. Each account is told its avatar.
    /// It fails if the vehicle of none of its players could be read.
    fn new(ctx: &mut Ctx<Self>, setup: BattleSetup) -> io::Result<Self> {

        let state = ctx.state();
        let options = &state.battle_options;
        let map = state.maps.map(setup.map);
        let SocketAddr::V4(entry_id) = ctx.addr()? else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "base app not on IPv4"));
        };

        if setup.lineup.players.is_empty() {
            return Err(invalid_data("the vehicle of none of its players could be read"));
        }
        for account in setup.lineup.refused {
            ctx.call(account, Account::BATTLE_OVER, (Some(FAILED_VEHICLE_TEXT.to_string()),));
        }

        let space = Self::create_space(ctx, entry_id, map);
        let mut world = World::new(setup.space, Some(map.def().bounds));
        let mut spawns = Self::team_spawns(options, map, &world.space().terrain);

        let mut vehicles = Vec::new();
        let mut players = Vec::new();
        for player in setup.lineup.players {

            let avatar = Avatar::create(
                ctx,
                &player.player,
                map.def().type_id,
                setup.bonus_type,
                setup.gui_type,
            );

            let vehicle = Self::create_player_vehicle(ctx, &mut world, &mut spawns, space, &player, avatar, vehicles.len());
            Avatar::set_cell_data(ctx, avatar, player.team, vehicle.entity_id());

            // Those of the second team start in front of it if the options say so.
            let first = players.iter().all(|(_, other): &(_, LineupPlayer)| other.team != player.team);
            if let (true, Some(vehicle)) = (first, ctx.entity(vehicle)) {
                let hull = &world.vehicle(vehicle.physics_id).hull;
                let settled = TeamStart {
                    position: hull.position,
                    direction: hull.direction(),
                };
                spawns[player.team.index()].first_settled(settled);
                if let Some(distance) = options.enemy_distance.filter(|_| player.team == Team::One) {
                    spawns[Team::Two.index()] = TeamSpawn::rows(settled.facing(distance, &world.space().terrain));
                }
            }

            vehicles.push(vehicle);
            players.push((avatar, player));

        }

        for (bot_index, lineup_bot) in setup.lineup.bots.into_iter().enumerate() {
            let bot = Self::create_bot_vehicle(ctx, &mut world, &mut spawns, space, lineup_bot, bot_index, vehicles.len());
            vehicles.push(bot);
        }

        let made = ctx.entities(&vehicles)
            .ok_or_else(|| invalid_data("its vehicles couldn't be made"))?;

        // Each team's info entity, its own clients' only, with the markers of its laser
        // target designators, for a team that has some.
        let designated = Team::ALL.map(|team| {
            made.iter().any(|vehicle| {
                vehicle.team == team && ctx.component::<TargetDesignator>(vehicle.entity).is_some()
            })
        });
        let team_infos = TeamInfos::new(ctx, space, designated);

        // Each player's arena info, its own only, created on its client right away as entities
        // without an alias are, with the vehicles, and its team's.
        let mut participants = Vec::with_capacity(players.len());
        let mut garage_vehicle_ids = Vec::with_capacity(players.len());
        for (vehicle_index, (avatar, player)) in players.into_iter().enumerate() {
            garage_vehicle_ids.push(GarageVehicleId { account_id: player.player.id, vehicle_id: player.loadout.vehicle_id });
            let infos = made.iter().map(|vehicle| vehicle.info.clone()).collect();
            let arena = Arena::create(ctx, space, avatar, infos);
            ctx.watch(player.account);
            ctx.call(player.account, Account::AVATAR_READY, (ctx.me(), avatar));
            participants.push(Participant::new(
                player.account,
                avatar,
                vehicle_index,
                arena,
                vehicles.len(),
                player.player.permissions,
                options.debug_draw,
            ));
        }

        let areas = DestructibleAreas::new(ctx, space, &world.space().statics);
        let center = (map.def().bounds.0 + map.def().bounds.1) / 2.0;
        let debug = DebugFrame::new(ctx, space, Vec3::new(center.x, 0.0, center.y));

        let battle = ctx.me();
        ctx.run_apart(
            move |state| state.database.garage_battle_started(battle, &garage_vehicle_ids),
            |_, ctx, locked| {
                if let Err(e) = locked {
                    warn!(battle = %ctx.me(), "Failed to lock the vehicles of a battle: {e}");
                }
            },
        );

        info!(
            battle = %ctx.me(),
            %space,
            players = participants.len(),
            vehicles = vehicles.len(),
            chunks = areas.len(),
            "Made a battle: {}",
            map.def().geometry,
        );

        Ok(Self {
            space,
            _space_use: setup.space_use,
            prebattle: None,
            bonus_type: setup.bonus_type,
            participants,
            period: ArenaPeriod::new(ctx.game_time()),
            spotting: Spotting::new(vehicles.len()),
            route: BotRoute::default(),
            vehicles,
            world,
            shells: Shells::default(),
            areas,
            team_infos,
            debug: Some(debug),
            history: ShotTargetHistory::default(),
            running: false,
            ending: false,
            deserted_since: None,
        })

    }

    /// The space of a battle on this map, its geometry mapped with this entry id.
    fn create_space(ctx: &mut Ctx<Self>, entry_id: SocketAddrV4, map: &Map) -> SpaceKey {

        // No `SetCellAppExtAddress`, which the captured server sends: given one, the
        // client opens a direct connection to the cell app and waits for a cell login we
        // can't answer yet, holding back its cell traffic. Without one, everything
        // comes through this base app. No arena updates either, which the client
        // defaults to, see the capture.
        let space = ctx.create_space();
        for data in space_properties(space.id()) {
            ctx.set_space_property(space, data);
        }

        ctx.add_space_geometry_mapping(space, entry_id, &map.def().geometry);
        space

    }

    /// Where the vehicles of each team start on this map: on its spawn slots by class, or, for the first
    /// team, in rows where the options spawn it.
    fn team_spawns(options: &BattleOptions, map: &Map, terrain: &Terrain) -> [TeamSpawn; 2] {

        let first = match options.spawn {
            Some((at, yaw)) => TeamSpawn::rows(TeamStart::at(at, yaw, terrain)),
            None => TeamSpawn::team(map, terrain, Team::One),
        };

        [first, TeamSpawn::team(map, terrain, Team::Two)]

    }

    /// The vehicle of a player, whose `vehiclesInfo` entry is the given one, on its team's next start.
    fn create_player_vehicle(
        ctx: &mut Ctx<Self>,
        world: &mut World,
        spawns: &mut [TeamSpawn; 2],
        space: SpaceKey,
        player: &LineupPlayer,
        avatar: EntityRef<Avatar>,
        info_index: usize,
    ) -> EntityRef<Vehicle> {
        let battle = ctx.me();
        let start = spawns[player.team.index()].next_start(player.loadout.class, &world.space().terrain);
        ctx.create_with(|ctx| Vehicle::player(
            ctx,
            battle,
            world,
            avatar,
            space,
            &player.loadout,
            player.player.clone(),
            player.team,
            start,
            info_index as u32,
        ))
    }

    /// The vehicle of the `bot_index`th bot, as [`Self::create_player_vehicle`].
    fn create_bot_vehicle(
        ctx: &mut Ctx<Self>,
        world: &mut World,
        spawns: &mut [TeamSpawn; 2],
        space: SpaceKey,
        bot: LineupBot,
        bot_index: usize,
        info_index: usize,
    ) -> EntityRef<Vehicle> {
        let battle = ctx.me();
        let start = spawns[bot.team.index()].next_start(bot.vehicle_def.class, &world.space().terrain);
        ctx.create_with(|ctx| Vehicle::bot(
            ctx,
            battle,
            world,
            space,
            &bot.vehicle_def,
            &bot.vehicle_descr,
            bot.team,
            bot.name,
            start,
            info_index as u32,
            bot_index as i32,
        ))
    }

    /// Make again, on any base app, the prebattle that a battle comes from, if any.
    fn make_prebattle_again(ctx: &mut Ctx<Self>, prebattle: Option<PrebattleData>) {
        if let Some(prebattle) = prebattle {
            ctx.create_anywhere::<Prebattle>(prebattle);
        }
    }

    // -- Its players --

    /// The client of this avatar is on it: it gets into its space, where its vehicle is. It sees its
    /// allies and the enemies its team spots, see [`Participant::show_spotted_vehicles`].
    fn avatar_arrived(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>) {

        let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) else { return };
        participant.arrived = true;
        participant.absent = false;

        let Some(vehicle) = ctx.entity(self.vehicles[participant.vehicle_index]) else { return };
        let hull = &self.world.vehicle(vehicle.physics_id).hull;
        ctx.enter_space_as_player(avatar, self.space, PlayerInit {
            vehicle_id: vehicle.entity.entity_id(),
            position: hull.position,
            direction: hull.direction(),
            packed_xz_scale: PACKED_XZ_SCALE,
        });
        ctx.set_interest(avatar, Interest::Manual);
        self.team_infos.show(ctx, avatar, vehicle.team);
        if let Some(frame) = &self.debug {
            frame.show_channels(ctx, avatar, participant.debug_channels);
        }

        let arrived = self.participants.iter().filter(|participant| participant.arrived).count();
        info!(battle = %ctx.me(), %avatar, arrived, players = self.participants.len(), "Brought a client into its battle");

    }

    /// Its base app drains: its players are told in its chat. It goes on until they leave.
    fn draining(&mut self, ctx: &mut Ctx<Self>) {
        let channel = self.server_channel();
        for avatar in self.avatars() {
            ChatAction::battle_server_message(channel, DRAINING_TEXT, false).send_to_avatar(ctx, avatar);
        }
    }

    /// The client of this avatar leaves it for good, back to its garage. The last one ends it, and goes back once what it used
    /// is paid.
    fn avatar_leaves(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>) {

        let participant_index = self.participants.iter().position(|participant| participant.avatar == avatar);
        let Some(participant_index) = participant_index else { return };

        if self.participants.len() == 1 && self.prebattle.is_none() {
            info!(battle = %ctx.me(), "Ended a battle: its last player leaves");
            self.end(ctx);
            return;
        }

        let notice = self.prebattle.as_ref().map(|_| PREBATTLE_BACK_TEXT.to_string());
        self.send_participant_back(ctx, participant_index, notice);
        self.end_if_no_participant_left(ctx);

    }

    /// An account refuses it, its client still in its garage: its player is out of it, but its vehicle stays.
    fn leave(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        if let Some(participant_index) = self.participants.iter().position(|participant| participant.account == account) {
            ctx.unwatch(account);
            let vehicle = self.vehicles[self.participants[participant_index].vehicle_index];
            if let Some(garage_vehicle_id) = ctx.entity(vehicle).and_then(|vehicle| vehicle.garage_vehicle_id()) {
                ctx.call(account, Account::VEHICLE_LEFT_IN_BATTLE, (ctx.me(), garage_vehicle_id.vehicle_id));
            }
            self.remove_participant(ctx, participant_index);
            self.end_if_no_participant_left(ctx);
        }
    }

    /// The account of a player is gone. That is expected once its client left it for its avatar, but if it
    /// didn't, that client will never come.
    fn account_gone(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        let avatar = self.participants.iter()
            .find(|participant| participant.account == account)
            .map(|participant| participant.avatar);

        if let Some(avatar) = avatar.filter(|&avatar| !ctx.is_played(avatar)) {
            self.avatar_lost(ctx, avatar);
        }
    }

    /// The client of this avatar is gone, or will never come. Its player is absent, its vehicle stopping where it is, until it
    /// logs in again. One whose vehicle is destroyed is out of the battle, see [`Self::forget_absent`].
    fn avatar_lost(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>) {

        let participant = self.participants.iter_mut()
            .find(|participant| participant.avatar == avatar && !participant.absent);
        let Some(participant) = participant else { return };

        ctx.unwatch(participant.account);
        participant.client_lost();
        if let Some(vehicle) = ctx.entity(self.vehicles[participant.vehicle_index]) {
            self.world.vehicle_mut(vehicle.physics_id).hull.flags = MovementFlags::empty();
        }

        info!(battle = %ctx.me(), %avatar, "Lost the client of a player in a battle");

    }

    /// The absent players whose vehicle is destroyed are out of it, and it is over at game time `now` if all its players have
    /// been absent for [`DESERTED_WAIT`].
    fn forget_absent(&mut self, ctx: &mut Ctx<Self>, now: f64) {

        while let Some(participant_index) = self.destroyed_absent_index(ctx) {
            self.remove_participant(ctx, participant_index);
        }

        if self.participants.iter().any(|participant| !participant.absent) {
            self.deserted_since = None;
        } else if self.participants.is_empty() {
            self.end_if_no_participant_left(ctx);
        } else if now - *self.deserted_since.get_or_insert(now) >= DESERTED_WAIT {
            info!(battle = %ctx.me(), "Ended a battle: its players have been absent for too long");
            self.end(ctx);
        }

    }

    /// An absent player whose vehicle is destroyed, by its index, if any.
    fn destroyed_absent_index(&self, ctx: &Ctx<Self>) -> Option<usize> {
        self.participants.iter().position(|participant| {
            participant.absent && ctx.entity(self.vehicles[participant.vehicle_index]).is_some_and(|vehicle| !vehicle.alive())
        })
    }

    /// Send a player back to its garage, told this there, if anything: its client logs in to its account
    /// again, unless it never left it.
    fn send_participant_back(&mut self, ctx: &mut Ctx<Self>, participant_index: usize, notice: Option<String>) {

        let participant = &self.participants[participant_index];
        ctx.unwatch(participant.account);
        if ctx.has_client(participant.avatar) {
            ctx.log_in_again(participant.avatar, Account::BATTLE_OVER, (notice,));
        } else {
            ctx.call(participant.account, Account::BATTLE_OVER, (notice,));
        }

        self.remove_participant(ctx, participant_index);

    }

    /// A player is no longer in it, nor its avatar: its vehicle stops, and stands there, nobody driving it.
    /// What it used is only paid once the battle is over, see [`Self::end`].
    fn remove_participant(&mut self, ctx: &mut Ctx<Self>, participant_index: usize) {

        let participant = self.participants.remove(participant_index);
        ctx.destroy(participant.avatar);

        if let Some(mut vehicle) = ctx.entity(self.vehicles[participant.vehicle_index]) {
            vehicle.driver = Driver::Nobody;
            self.world.vehicle_mut(vehicle.physics_id).hull.flags = MovementFlags::empty();
        }
        info!(battle = %ctx.me(), avatar = %participant.avatar, left = self.participants.len(), "Left a battle");

    }

    /// It is over once its last player left.
    fn end_if_no_participant_left(&mut self, ctx: &mut Ctx<Self>) {
        if self.participants.is_empty() {
            info!(battle = %ctx.me(), "Ended a battle: its last player left");
            self.end(ctx);
        }
    }

    /// It is over, and stops there: what it comes to is settled in the database for all those who fought it, those who left it
    /// before too, see [`BattleResult`], and their vehicles are no longer in it. Then it is gone, see [`Self::settled`]. The
    /// players of a prebattle use nothing up.
    fn end(&mut self, ctx: &mut Ctx<Self>) {

        if self.ending {
            return;
        }

        self.ending = true;
        let pays = self.prebattle.is_none();
        let results = self.vehicles.iter()
            .filter(|_| pays)
            .filter_map(|&vehicle| ctx.entity(vehicle)?.battle_result())
            .collect::<Vec<_>>();

        let battle = ctx.me();
        ctx.run_apart(
            move |state| {
                for result in results {
                    result.settle(state);
                }
                state.database.garage_battle_over(battle)
            },
            |battle, ctx, freed: io::Result<()>| {
                if let Err(e) = freed {
                    warn!(battle = %ctx.me(), "Failed to free the vehicles of a battle: {e}");
                }
                battle.settled(ctx);
            },
        );

    }

    /// What it comes to is settled: its players left go back to their garage, the prebattle it comes from is made again, and it
    /// is destroyed, with all it created. The players who left before, watching it since, read their garage again.
    fn settled(&mut self, ctx: &mut Ctx<Self>) {

        while !self.participants.is_empty() {
            self.send_participant_back(ctx, 0, None);
        }
        Self::make_prebattle_again(ctx, self.prebattle.take());
        ctx.destroy(ctx.me());

    }

    // -- What its clients ask --

    /// A client is ready, done loading: once all are, it counts down, see [`Self::tick`].
    /// One ready once it counted down already is told where it is.
    fn avatar_ready(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>) {
        let period = self.period;
        let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) else { return };
        participant.ready = true;
        participant.show_period(ctx, period);
        chat::init(ctx, participant.avatar);
    }

    /// An entity of it was created on a client: its own vehicle, the client drives it
    /// from there on, see [`Vehicle::client_entered`], and it runs.
    fn entity_entered(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, entity_id: EntityId) {
        debug!(battle = %ctx.me(), %avatar, %entity_id, "Created an entity on the client");
        let Some(participant) = self.participants.iter().find(|participant| participant.avatar == avatar) else { return };

        let own_vehicle = self.vehicles[participant.vehicle_index];
        if own_vehicle.entity_id() != entity_id {
            return;
        }

        let Some(mut own_vehicle) = ctx.entity(own_vehicle) else { return };
        let driven = self.world.vehicle_mut(own_vehicle.physics_id);
        own_vehicle.client_entered(ctx, driven);
        self.running = true;
    }

    /// A client drives its vehicle with these movement flags, see [`MovementFlags`].
    fn drive(&mut self, ctx: &Ctx<Self>, avatar: EntityRef<Avatar>, flags: u8) {
        let Some(own_vehicle) = self.own_vehicle(ctx, avatar) else { return };
        info!(%avatar, "Changed the movement flags: {flags:#04x}");
        self.world.vehicle_mut(own_vehicle.physics_id).hull.flags = MovementFlags::from_bits_retain(flags);
    }

    /// The vehicle that a client drives. None as well as that vehicle is being run: it gives itself then.
    fn own_vehicle(&self, ctx: &Ctx<Self>, avatar: EntityRef<Avatar>) -> Option<EntityGuard<Vehicle>> {
        let participant = self.participants.iter().find(|participant| participant.avatar == avatar)?;
        ctx.entity(self.vehicles[participant.vehicle_index])
    }

    /// A client's gun stops tracking a point, held at these angles.
    fn hold_gun(&mut self, ctx: &Ctx<Self>, avatar: EntityRef<Avatar>, yaw: f32, pitch: f32) {
        if let Some(own_vehicle) = self.own_vehicle(ctx, avatar) {
            self.hold_gun_of(&own_vehicle, yaw, pitch);
        }
    }

    /// See [`Self::hold_gun`], for the gun of this vehicle: it stops where our turret is rather than at the client's
    /// angles, which its own rotator computes slightly apart. The gun would move as it locks.
    fn hold_gun_of(&mut self, vehicle: &Vehicle, yaw: f32, pitch: f32) {
        let turret = &mut self.world.vehicle_mut(vehicle.physics_id).turret;
        debug!(
            entity_id = %vehicle.entity.entity_id(),
            "Held the gun: yaw {:.4}, pitch {:.4} (client: {yaw:.4}, {pitch:.4})",
            turret.yaw,
            turret.pitch,
        );
        turret.hold(turret.yaw, turret.pitch);
    }

    /// The gun of this vehicle tracks a point given from where the client driving it shows it, which is where
    /// it was [`view_delay`] ago, see [`ShotTargetHistory::position_at`].
    fn track_point(&mut self, ctx: &Ctx<Self>, vehicle: &Vehicle, point: Vec3) {

        let now = ctx.game_time();
        let Some(avatar) = vehicle.client_driver().map(|driver| driver.avatar()) else { return };

        let delay = view_delay(ctx, avatar);
        let seen = self.history.position_at(vehicle.entity.entity_id(), VehiclePart::Chassis, now - f64::from(delay));
        let driven = self.world.vehicle_mut(vehicle.physics_id);
        let seen = seen.unwrap_or(driven.hull.position);
        debug!(%avatar, delay, "Tracked a point with the gun: {point:?}, from {seen:?}, now at {:?}", driven.hull.position);
        driven.turret.track(seen + point);

    }

    /// Fire a client's gun, if loaded and the battle is on: the shell's tracer and the
    /// gun's effects, of its whole burst, then one shell fewer, the shell it loads next
    /// and the reload, once the burst's other shells are fired too, see [`Self::step`].
    /// Where the shell lands follows with [`Self::land_shell`].
    fn shoot(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>) {

        let now = ctx.game_time();
        if !self.period.fighting() {
            debug!(%avatar, "Refused a shot: the battle is not on");
            return;
        }
        let Some(mut own_vehicle) = self.own_vehicle(ctx, avatar).filter(|own_vehicle| own_vehicle.alive()) else { return };
        let avatars = self.avatars();
        let driven = self.world.vehicle_mut(own_vehicle.physics_id);
        if !driven.turret.can_fire() {
            debug!(%avatar, "Refused a shot: its gun is locked, under water or destroyed");
            return;
        }
        let Some(shot) = own_vehicle.fire(ctx, now, &driven.turret.gun_aim(&driven.hull)) else {
            debug!(%avatar, "Refused a shot: not loaded, or out of shells");
            return;
        };

        let mut shots = [shot];
        own_vehicle.fired(ctx, driven, &mut shots, now, true);
        for shot in shots {
            show_shot(ctx, &avatars, own_vehicle.entity, &shot);
            self.shells.fly(now, own_vehicle.entity.entity_id(), shot);
        }

    }

    /// A client charges its dual gun's volley, or stops charging it, as this
    /// `DUALGUN_CHARGER_ACTION_TYPE`, see
    /// [`DualGun::charge`](crate::base::battle::firing::dual::DualGun::charge): told
    /// where its volley is, if it changed. The volley fires once charged, see
    /// [`Self::step`].
    fn charge_volley(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, action: u8) {

        let now = ctx.game_time();
        let Some(action) = DualGunChargerAction::from_wire(action) else {
            warn!(%avatar, "Ignored a volley action: {action}");
            return;
        };
        if !self.period.fighting() {
            debug!(%avatar, "Refused a volley: the battle is not on");
            return;
        }

        let Some(mut own_vehicle) = self.own_vehicle(ctx, avatar).filter(|own_vehicle| own_vehicle.alive()) else { return };
        let vehicle = own_vehicle.entity;
        let status = own_vehicle.gun.charge_volley(now, action);
        info!(%avatar, ?action, "Received a volley's charge: {status:?}");
        if let Some(status) = status {
            own_vehicle.gun.show_volley(ctx, vehicle, status, now);
        }

    }

    /// The client driving this vehicle asks something of one of its mechanics, which `command` does, see
    /// [`Vehicle::run_step`].
    fn command_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicle: &mut Vehicle,
        command: impl FnOnce(&mut Vehicle, &mut Ctx<Self>, &mut VehicleStep),
    ) {
        let now = ctx.game_time();
        let driven = self.world.vehicle_mut(vehicle.physics_id);
        vehicle.run_step(ctx, driven, now, self.period.fighting(), command);
    }

    /// Start the burst of this secondary gun of this vehicle, if it is loaded and the battle is
    /// on, see [`SecondaryGun::activate`]: its shells due now are fired at once, see
    /// [`Vehicle::fire_secondary_gun`], each shown its tracer, the others as the battle steps.
    /// Where they land follows with [`Self::land_shell`].
    fn activate_secondary_gun(&mut self, ctx: &mut Ctx<Self>, vehicle: &mut Vehicle, secondary_gun: &mut SecondaryGun) {

        let now = ctx.game_time();
        let entity_id = vehicle.entity.entity_id();
        if !self.period.fighting() {
            debug!(%entity_id, "Refused a secondary gun: the battle is not on");
            return;
        }
        if !vehicle.alive() {
            return;
        }

        let driven = self.world.vehicle(vehicle.physics_id);
        if driven.turret.is_locked() {
            debug!(%entity_id, "Refused a secondary gun: its turret is locked");
            return;
        }
        if !secondary_gun.activate(now) {
            debug!(%entity_id, "Refused a secondary gun: not loaded");
            return;
        }

        let avatars = self.avatars();
        for shot in vehicle.fire_secondary_gun(ctx, driven, now, secondary_gun) {
            show_tracer(ctx, &avatars, entity_id, &shot, false);
            self.shells.fly(now, entity_id, shot);
        }

    }

    /// A client changes one of its vehicle's settings, by its `VEHICLE_SETTING` code,
    /// see [`Vehicle::change_setting`], switches its siege mode, see
    /// [`Vehicle::switch_siege`], uses one of its consumables, see
    /// [`Vehicle::use_consumable`], or switches its hull auto-rotation, see
    /// `Turret::hull_auto_rotate`.
    fn change_setting(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, code: u8, value: i32) {

        let now = ctx.game_time();
        let Some(setting) = VehicleSettingCode::from_wire(code) else {
            debug!(%avatar, "Ignored a setting: {code} = {value}");
            return;
        };
        let Some(mut own_vehicle) = self.own_vehicle(ctx, avatar) else {
            warn!(%avatar, "Ignored a setting without a vehicle: {setting:?} = {value}");
            return;
        };

        match setting {
            VehicleSettingCode::SiegeMode => {
                self.command_vehicle(ctx, &mut own_vehicle, |vehicle, ctx, step| vehicle.switch_siege(ctx, step, value != 0));
            }
            VehicleSettingCode::UseConsumable => {
                self.command_vehicle(ctx, &mut own_vehicle, |vehicle, ctx, step| vehicle.use_consumable(ctx, step, value));
            }
            VehicleSettingCode::Autorotation => {
                self.world.vehicle_mut(own_vehicle.physics_id).turret.hull_auto_rotate = value != 0;
                info!(%avatar, on = value != 0, "Switched the hull auto-rotation");
            }
            VehicleSettingCode::CurrentShells |
            VehicleSettingCode::NextShells |
            VehicleSettingCode::ReloadPartialClip |
            VehicleSettingCode::ResetFullClip => {
                own_vehicle.change_setting(ctx, avatar, now, setting, value);
            }
        }

    }

    /// A client, its vehicle destroyed, watches another vehicle, see [`Participant::watch_vehicle`].
    fn watch_vehicle(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, vehicle_id: EntityId) {
        let Some(vehicles) = ctx.entities(&self.vehicles) else { return };
        if let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) {
            participant.watch_vehicle(ctx, &vehicles, &self.world, vehicle_id);
        }
    }

    /// A client's avatar follows a vehicle, see [`Participant::bind_to_vehicle`].
    fn bind_to_vehicle(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, vehicle_id: EntityId) {
        let Some(vehicles) = ctx.entities(&self.vehicles) else { return };
        if let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) {
            participant.bind_to_vehicle(ctx, &vehicles, &self.world, vehicle_id);
        }
    }

    /// A client's avatar follows its free camera, there, see [`Participant::move_free_camera`].
    fn move_free_camera(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, position: Vec3) {
        let Some(vehicles) = ctx.entities(&self.vehicles) else { return };
        if let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) {
            participant.move_free_camera(ctx, &vehicles, position);
        }
    }

    /// A client locks its auto-aim on a vehicle, or unlocks it, see
    /// [`Participant::auto_aim`].
    fn auto_aim(&mut self, ctx: &mut Ctx<Self>, avatar: EntityRef<Avatar>, target_id: EntityId) {
        let Some(vehicles) = ctx.entities(&self.vehicles) else { return };
        if let Some(participant) = self.participants.iter_mut().find(|participant| participant.avatar == avatar) {
            participant.auto_aim(ctx, &vehicles, target_id);
        }
    }

    // -- Its tick --

    /// End a tick: go to its next period when due, over once a team is exterminated, see
    /// [`Self::extermination_winner`], step it, once a client has its vehicle, fly its shells on
    /// against its vehicles as their shooters saw them, see [`Shells::step`], breaking
    /// what they get through and landing those that hit something, then show each client
    /// what its vehicle did and took, see [`Vehicle::show_efficiency`], and tell
    /// what broke. All drawing to be debugged, see the `debug` module. It ends once it has been
    /// over for long enough, see [`ArenaPeriod::done`], or deserted, see [`Self::forget_absent`].
    fn tick(&mut self, ctx: &mut Ctx<Self>) {

        if self.ending {
            return;
        }

        let battle = ctx.me();
        let Some(mut vehicles) = ctx.entities(&self.vehicles) else { return };
        if let Some(frame) = self.debug.take() {
            let channels = self.participants.iter()
                .filter(|participant| participant.arrived)
                .map(|participant| participant.debug_channels)
                .collect();

            frame.begin(ctx.game_time(), channels);
        }

        let ready = self.participants.iter().all(|participant| participant.ready || participant.absent);
        if let Some(period) = self.period.next(ctx.game_time(), ready, self.extermination_winner(&vehicles)) {
            self.period = period;
            info!(%battle, ?period, "Changed the battle's period");
            for participant in self.participants.iter().filter(|participant| participant.ready) {
                participant.show_period(ctx, period);
            }
            if matches!(period, ArenaPeriod::Battle(_)) {
                self.start_fighting(ctx, &mut vehicles);
            }
        }

        if self.running {
            self.step(ctx, &mut vehicles);
        }

        // Ricochets fly on from where they start in the same tick, against the same
        // vehicles: those they ricocheted off as they were.
        let now = ctx.game_time();
        loop {

            let obstacles = ShotObstacles {
                space: self.world.space(),
                rubble: self.world.rubble(),
            };
            let (through, landed) = self.shells.step(now, obstacles, &self.history);

            for (piece, yaw) in through {
                self.world.break_shot(piece.instance, piece.piece, yaw);
            }
            if landed.is_empty() {
                break;
            }

            for (at, shooter, mut shot, landing) in landed {
                self.land_shell(ctx, &mut vehicles, at, shooter, &mut shot, landing);
            }

        }

        for vehicle in &mut vehicles {
            vehicle.show_efficiency(ctx, now);
        }

        let breakages = self.world.take_breakages().collect::<Vec<_>>();
        self.areas.show(ctx, breakages, &self.world);

        if let Some(frame) = DebugFrame::end() {
            self.debug.insert(frame).show(ctx, |physics_id| debug_entity_id(&vehicles, physics_id));
        }

        // Ending it, it has its vehicles stop.
        drop(vehicles);
        if self.period.done(now) {
            self.end(ctx);
        } else {
            self.forget_absent(ctx, now);
        }

    }

    /// Its winner once a team has no vehicle left alive: the other team, or nobody, a
    /// draw, if neither has. A draw too once none of its clients' vehicles is alive, only
    /// bots left to fight.
    fn extermination_winner(&self, vehicles: &[EntityGuard<Vehicle>]) -> Option<Option<Team>> {
        let [first, second] = Team::ALL.map(|team| vehicles.iter().any(|vehicle| vehicle.team == team && vehicle.alive()));
        let players_alive = self.participants
            .iter()
            .any(|participant| vehicles[participant.vehicle_index].alive());

        if !players_alive {
            Some(None)
        } else if first && second {
            None
        } else if first {
            Some(Some(Team::One))
        } else if second {
            Some(Some(Team::Two))
        } else {
            Some(None)
        }
    }

    /// It starts fighting: its guns, empty until now, reload whole from now, or are
    /// loaded at once if its options start them loaded, see [`Vehicle::load_gun`]. Their fuels and
    /// crew bonuses are used from now on, see [`Vehicle::use_passive_consumables`].
    fn start_fighting(&self, ctx: &mut Ctx<Self>, vehicles: &mut [EntityGuard<Vehicle>]) {

        let now = ctx.game_time();
        let loaded = ctx.state().battle_options.start_loaded;

        for vehicle in vehicles {
            vehicle.load_gun(ctx, now, loaded);
            vehicle.use_passive_consumables();
        }

    }

    /// Step it by a tick: every vehicle's mechanics step, see [`Vehicle::step`], and it
    /// moves as its driver drives it, a bot as it is ordered, see
    /// [`Bot::drive`](bot::Bot::drive), its fire order dropped once its target is destroyed,
    /// a wreck or one nobody drives stopping where it was shoved. Those that ran into each
    /// other are pushed apart, see [`World::step`], and are kept as they end it, see
    /// [`ShotTargetHistory::record`].
    /// Then the bots' route gets where its recorder is, see [`BotRoute::record`], each
    /// team spots the other's vehicles, see [`Spotting`], each client is shown those
    /// its team spots, and the infrared scanners' sectors and what they revealed, and
    /// each vehicle fires the rest of its burst, a bot as it is
    /// ordered too, while the battle fights, see [`Bot::fires`](bot::Bot::fires), and the rest of its
    /// secondary gun's, see [`Vehicle::fire_secondary_due`]. Those on fire burn before they fire, see
    /// [`Self::burn_vehicle`]. Its gun's mechanics step
    /// then, see [`Vehicle::step_gun`], and the clients see each where it is, see
    /// [`Vehicle::show`].
    fn step(&mut self, ctx: &mut Ctx<Self>, vehicles: &mut [EntityGuard<Vehicle>]) {

        let battle = ctx.me();
        let now = ctx.game_time();
        let fighting = self.period.fighting();
        let avatars = self.avatars();
        for vehicle in vehicles.iter_mut() {
            let driven = self.world.vehicle_mut(vehicle.physics_id);
            vehicle.step(ctx, driven, now, fighting);
        }

        for vehicle_index in 0..vehicles.len() {

            if !vehicles[vehicle_index].alive() {
                self.world.vehicle_mut(vehicles[vehicle_index].physics_id).hull.flags = MovementFlags::empty();
                continue;
            }
            if !matches!(vehicles[vehicle_index].driver, Driver::Bot(_)) {
                continue;
            }

            let allies = allies_of(vehicles, &self.world, vehicle_index);
            let lost = vehicles[vehicle_index].as_bot()
                .and_then(|bot| bot.target())
                .is_some_and(|target| {
                    !vehicles.iter().any(|vehicle| vehicle.physics_id == target && vehicle.alive())
                });

            let physics_id = vehicles[vehicle_index].physics_id;
            if let Some(bot) = vehicles[vehicle_index].as_bot_mut() {
                if lost {
                    bot.set_fire(None);
                }
                bot.drive(&mut self.world, physics_id, &allies, fighting);
            }

        }
        self.team_infos.step(ctx, now);
        self.world.step(TICK.as_secs_f32());
        self.history.record(now, vehicles.iter().map(|vehicle| vehicle.shot_target(&self.world)));

        if let Some(recorder_index) = self.route.recorder_index {
            let recorder = &vehicles[recorder_index];
            self.route.record(self.world.vehicle(recorder.physics_id).hull.position);
        }
        if debug::draws(DebugChannel::Bots) {
            self.route.debug_draw();
        }
        self.world.debug_draw_water();
        self.world.debug_draw_foliage(self.participants.iter()
            .map(|participant| self.world.vehicle(vehicles[participant.vehicle_index].physics_id).hull.position));
        self.debug_draw_modules(vehicles, now);

        self.spotting.update(ctx, now, vehicles, &self.world, &self.history);
        for participant in self.participants.iter_mut().filter(|participant| participant.arrived) {
            participant.show_spotted_vehicles(ctx, vehicles, &self.world, &self.spotting, now);
            participant.keep_auto_aim_lock(ctx, vehicles);
            participant.follow_watched_vehicle(ctx, vehicles, &self.world);
        }
        for (vehicle_index, vehicle) in vehicles.iter_mut().enumerate() {
            vehicle.update_sixth_sense(ctx, self.spotting.is_observed(vehicle_index, now), now);
            vehicle.show_scan(ctx, self.spotting.is_under_scan(vehicle_index), self.spotting.is_scanned(vehicle_index));
        }
        for reveal in self.spotting.scanner_reveals() {
            let enemy = vehicles[reveal.target_index].entity.entity_id();
            info!(
                %battle,
                reveal.scanner = %vehicles[reveal.scanner_index].entity.entity_id(),
                reveal.target = %enemy,
                "Revealed an enemy by an infrared scanner",
            );
            vehicles[reveal.scanner_index].scanner_spotted(ctx, enemy);
            vehicles[reveal.target_index].spotted_by_scanner(ctx);
        }

        self.spotting.debug_draw(vehicles, &self.world);

        for vehicle_index in 0..vehicles.len() {

            let shoved = &self.world.vehicle(vehicles[vehicle_index].physics_id).hull;
            if matches!(vehicles[vehicle_index].driver, Driver::Bot(_)) && (shoved.speed != 0.0 || shoved.slide != 0.0) {
                debug!(
                    %battle,
                    entity_id = %vehicles[vehicle_index].entity.entity_id(),
                    position = ?shoved.position,
                    yaw = shoved.yaw(),
                    speed = shoved.speed,
                    slide = shoved.slide,
                    "Shoved a bot",
                );
            }

            if !vehicles[vehicle_index].alive() {
                let driven = self.world.vehicle(vehicles[vehicle_index].physics_id);
                vehicles[vehicle_index].show_wreck(ctx, driven, now);
                continue;
            }

            let allies = allies_of(vehicles, &self.world, vehicle_index);
            let vehicle = &mut *vehicles[vehicle_index];
            vehicle.end_stun(ctx, self.world.vehicle_mut(vehicle.physics_id), now);
            let driven = self.world.vehicle(vehicle.physics_id);

            if vehicle.drowns(ctx, driven, now) {
                let arenas = self.participants.iter().map(|participant| participant.arena);
                vehicle.drown(ctx, arenas, now);
                continue;
            }
            
            if fighting && self.burn_vehicle(ctx, vehicles, vehicle_index, now) {
                continue;
            }

            let vehicle = &mut *vehicles[vehicle_index];
            vehicle.show_gun_lock(ctx, driven);

            vehicle.show_gun_loaded(ctx, now);

            // What its gun fires on its own, else a bot's trigger pulled.
            let aim = driven.turret.gun_aim(&driven.hull);
            let locked = !fighting || !driven.turret.can_fire();
            let mut shots = vehicle.with_gun(ctx, |gun, _, components| gun.fire_due(components, now, &aim, locked));
            let mut pulled = false;
            let pulls = shots.is_empty() && !locked && vehicle.as_bot().is_some_and(|bot| bot.fires(driven, &allies));
            if pulls {
                shots.extend(vehicle.fire(ctx, now, &aim));
                pulled = !shots.is_empty();
            }
            if pulled && let Some(bot) = vehicle.as_bot_mut() {
                bot.fired();
            }

            vehicle.fired(ctx, self.world.vehicle_mut(vehicle.physics_id), &mut shots, now, pulled);
            for shot in shots {
                show_shot(ctx, &avatars, vehicle.entity, &shot);
                self.shells.fly(now, vehicle.entity.entity_id(), shot);
            }
            for shot in vehicle.fire_secondary_due(ctx, self.world.vehicle(vehicle.physics_id), now) {
                show_tracer(ctx, &avatars, vehicle.entity.entity_id(), &shot, false);
                self.shells.fly(now, vehicle.entity.entity_id(), shot);
            }
            vehicle.step_gun(ctx, self.world.vehicle_mut(vehicle.physics_id), now, fighting);

            // As it is after its shot, its dispersion widened.
            let driven = self.world.vehicle(vehicle.physics_id);
            vehicle.show(ctx, driven, now);
            vehicle.show_to_own_client(ctx, driven, driven.turret.gun_aim(&driven.hull));

        }

    }

    /// The `vehicle_index`th vehicle burns at game time `now`, if it is on fire, see [`Vehicle::burn`]: an enemy that
    /// started it counts its damage, and the kill if it destroys it. Whether it does.
    fn burn_vehicle(
        &self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        vehicle_index: usize,
        now: f64,
    ) -> bool {

        let vehicle = &mut vehicles[vehicle_index];
        let arenas = self.participants.iter().map(|participant| participant.arena);
        let Some(burn) = vehicle.burn(ctx, arenas, now) else { return false };

        let team = vehicle.team;
        let killed = !vehicle.alive();
        let burnt_id = vehicle.entity.entity_id();
        let enemy_index = vehicles.iter()
            .position(|vehicle| vehicle.entity.entity_id() == burn.attacker_id && vehicle.team != team);

        if let Some(enemy_index) = enemy_index {
            let shown = self.sees_vehicle(enemy_index, vehicle_index);
            let enemy = &mut vehicles[enemy_index];
            enemy.efficiency.dealt_by_fire(burnt_id, burn.damage, shown, now);
            if killed {
                let arenas = self.participants.iter().map(|participant| participant.arena);
                enemy.count_kill(ctx, arenas, burnt_id);
            }
        }

        killed

    }

    /// Draw the modules and the crew of the vehicle of each participant that has [`DebugChannel::Modules`], lightly, and
    /// of the one under its gun marker, in full, at game time `now`, see [`Vehicle::debug_draw_modules`]: of
    /// [`DEBUG_MODULES_VEHICLES`] vehicles at most.
    fn debug_draw_modules(&self, vehicles: &[EntityGuard<Vehicle>], now: f64) {

        if !debug::draws(DebugChannel::Modules) {
            return;
        }

        // Each once, in full if any participant aims at it.
        let mut drawn_vehicles = self.participants.iter()
            .enumerate()
            .filter(|(_, participant)| participant.arrived && participant.debug_channels.contains(DebugChannel::Modules))
            .flat_map(|(participant_index, participant)| {
                let marked = self.marked_spot(vehicles, participant_index).map(|(vehicle_index, _, _)| vehicle_index);
                [Some((participant.vehicle_index, false)), marked.map(|vehicle_index| (vehicle_index, true))]
            })
            .flatten()
            .filter(|&(vehicle_index, _)| vehicles[vehicle_index].alive())
            .collect::<Vec<_>>();

        drawn_vehicles.sort_unstable_by_key(|&(vehicle_index, in_full)| (vehicle_index, !in_full));
        drawn_vehicles.dedup_by_key(|&mut (vehicle_index, _)| vehicle_index);

        for &(vehicle_index, in_full) in drawn_vehicles.iter().take(DEBUG_MODULES_VEHICLES) {
            vehicles[vehicle_index].debug_draw_modules(&self.world, now, in_full);
        }

    }

    // -- Its shells --

    /// A shell gets to its end, at game time `landed_at` (what it flew through broke as it got
    /// there, see [`Shot::through`]): what it does to the vehicle it hits, by its armour,
    /// see [`ShellImpact::new`], or it explodes on the ground or a static model, a destructible
    /// one taking its damage, see [`World::shoot`]. An HE shell exploding there, or on a
    /// vehicle's armour it doesn't pierce, damages the other vehicles and the
    /// destructibles in its explosion's reach too, see [`Self::splash_vehicles`] and
    /// [`Self::splash_rubble`]. A shell ricocheting off a vehicle or
    /// the ground goes on, see [`Self::ricochet_shell`]; a static model stops it whole.
    fn land_shell(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        landed_at: f64,
        shooter_id: EntityId,
        shot: &mut Shot,
        landing: ShotLanding,
    ) {

        // What it lost on the way it loses now, see `Shot::impact`. It explodes beside the
        // vehicles as its shooter saw them.
        shot.impact();
        let shot = &*shot;
        let seen_at = landed_at - f64::from(shot.rewind);
        let battle = ctx.me();
        let avatars = self.avatars();
        debug!(%battle, shot = shot.id, "Landed a shell at {:?} after {:.2} s", shot.end, shot.flight_time);

        // What a destructible hit breaks the clients break as the shell explodes.
        let mut damaged = Vec::new();
        if let ShotLanding::Static { piece: Some(hit), .. } = landing {
            let yaw = shot.end_velocity.x.atan2(shot.end_velocity.z);
            let damage = shot.def.damage_at(shot.distance());
            let broken = self.world.shoot(hit.instance, hit.piece, damage, yaw);
            info!(
                %battle,
                shot = shot.id,
                chunk_id = hit.piece.chunk_id,
                index = hit.piece.index,
                module = ?hit.piece.module,
                "Hit a destructible for {damage:.0} damage{}",
                if broken.is_empty() { "" } else { ", broke it" },
            );
            damaged.extend(broken.iter().filter_map(|breakage| explosion_obstacle(breakage.piece)));
        }

        let def = &shot.def;
        for &avatar in &avatars {
            ctx.call(avatar, Avatar::STOP_TRACER, (shot.id, shot.end));
        }

        match landing {
            ShotLanding::Vehicle { entity_id, hit, transforms } => {

                let vehicle = vehicles.iter().find(|vehicle| vehicle.entity.entity_id() == entity_id);
                let Some(collision) = vehicle.map(|vehicle| vehicle.collision.clone()) else { return };
                let Some(impact) = ShellImpact::new(
                    def,
                    shot.distance(),
                    shot.speed_factor,
                    shot.end,
                    shot.end_velocity,
                    &collision,
                    &transforms,
                    &mut rand::thread_rng(),
                ) else {
                    debug!(%battle, shot = shot.id, %entity_id, "Hit a vehicle where it has no armour: {:?}", hit.part);
                    return;
                };

                info!(%battle, shot = shot.id, %entity_id, "Hit a vehicle: {:?}, {:?} {} mm at {:?}, {:.0} damage{}",
                    impact.outcome, impact.hit.part, impact.hit.material.map_or(0.0, |m| m.armor), impact.hit.local_point,
                    impact.damage, if impact.exploded { ", exploded" } else { "" });

                let result = self.hit_vehicle(ctx, vehicles, shooter_id, entity_id, shot, &impact, shot.end);

                // An HE shell it stops explodes on it as on the ground: the others around
                // it and the destructibles take it too, which the clients break as they
                // are told. Pierced, it explodes inside, for it alone.
                let mut results: Vec<_> = result.into_iter().collect();
                if impact.outcome == ShellOutcome::Ricochet {
                    let velocity = ricochet::off_armor(shot.end_velocity, impact.hit.normal);
                    self.ricochet_shell(ctx, landed_at, shooter_id, shot, velocity, Some(entity_id));
                } else {
                    if impact.exploded {
                        self.splash_rubble(ctx, shot);
                        results.extend(self.splash_vehicles(ctx, vehicles, seen_at, shooter_id, shot, Some(entity_id)));
                    }
                    self.stun_vehicles(ctx, vehicles, seen_at, shot, &mut results);
                }

                self.show_shot_results(ctx, vehicles, shooter_id, shot, &results)

            }
            ShotLanding::Terrain |
            ShotLanding::Static { .. } => {

                if let ShotLanding::Static { normal, .. } = landing {
                    debug!(%battle, shot = shot.id, "Hit a static model at {:?}, facing {normal:?}", shot.end);
                }

                // Off the ground only: a static model stops a shell whole.
                let skims =
                    if let ShotLanding::Terrain = landing {
                        let space = self.world.space();
                        let normal = space.terrain.normal_at(shot.end.x, shot.end.z).unwrap_or(Vec3::Y);
                        let ground = GroundMaterial::of(ground_at(space, shot.end));
                        ricochet::off_ground(def, shot.end_velocity, normal, &ground, &mut rand::thread_rng())
                    } else {
                        None
                    };

                let explodes = skims.is_none() && def.kind() == ShellKind::HighExplosive;
                if explodes {
                    damaged.extend(self.splash_rubble(ctx, shot));
                }

                // EXPERIMENT: the explosion comes for a shot the client does not know, so
                // that it shows it from these arguments alone.
                for &avatar in &avatars {
                    ctx.call(avatar, Avatar::EXPLODE_PROJECTILE, (
                        shot.id | 0x4000_0000,
                        def.effects_index,
                        def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS),
                        GROUND_EFFECT_MATERIAL,
                        def.kind_index,
                        def.caliber,
                        shot.end,
                        // Its last step: the client projects the crater along it, both ways.
                        shot.end_velocity * EXPLOSION_STEP,
                        shot.end_velocity.length(),
                        damaged.clone(),
                    ));
                }

                if let Some(velocity) = skims {
                    self.ricochet_shell(ctx, landed_at, shooter_id, shot, velocity, None);
                } else if explodes {
                    let mut results = self.splash_vehicles(ctx, vehicles, seen_at, shooter_id, shot, None);
                    self.stun_vehicles(ctx, vehicles, seen_at, shot, &mut results);
                    self.show_shot_results(ctx, vehicles, shooter_id, shot, &results);
                }


            }
            ShotLanding::Range => {}
        }

    }

    /// A vehicle of it takes a shell's damage, see [`Vehicle::take_damage`], and its modules,
    /// see [`Vehicle::damage_modules`], hit at `point` in the world, every client listing it
    /// destroyed once killed, and an enemy shooter counting it, see [`Vehicle::count_kill`].
    /// A wreck takes none, its clients only see the hit. What it took, if it was alive, for
    /// its shooter's client, see [`Self::show_shot_results`].
    fn hit_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        shooter_id: EntityId,
        entity_id: EntityId,
        shot: &Shot,
        impact: &ShellImpact,
        point: Vec3,
    ) -> Option<ShellHitResult> {

        let now = ctx.game_time();
        let Some(vehicle_index) = vehicles.iter().position(|vehicle| vehicle.entity.entity_id() == entity_id) else {
            return None;
        };

        let vehicle = &mut vehicles[vehicle_index];
        let alive = vehicle.alive();
        let module_damage = alive.then(|| vehicle.damage_modules(ctx, shooter_id, shot, impact, now));
        let ammo_bay_exploded = module_damage.as_ref().is_some_and(|module_damage| module_damage.ammo_bay_exploded);
        let dealt = vehicle.take_damage(ctx, shooter_id, shot, impact, ammo_bay_exploded, now);

        let module_trace = module_damage.as_ref().map_or(&[][..], |module_damage| &module_damage.trace);
        debug_hit(point, impact, module_trace, alive.then_some(dealt));

        if !alive {
            return None;
        }

        let mut flags = VehicleHitFlags::of_impact(impact);
        let killed = !vehicle.alive();
        if killed {
            let arenas = self.participants.iter().map(|participant| participant.arena);
            vehicle.mark_killed(ctx, arenas, shooter_id);
            flags |= VehicleHitFlags::VEHICLE_KILLED;
        } else if let Some(module_damage) = module_damage {
            flags |= module_damage.flags;
            let burns = module_damage.burning_module
                .is_some_and(|module_kind| vehicle.catch_fire(ctx, shooter_id, module_kind, now));
            if burns {
                flags |= VehicleHitFlags::FIRE_STARTED;
            }
        }

        // An enemy shooter counts what it dealt and destroyed, its client shown the
        // damage only to the vehicles it sees, as it is shown the hits.
        let team = vehicle.team;
        let enemy_index = vehicles.iter()
            .position(|vehicle| vehicle.entity.entity_id() == shooter_id && vehicle.team != team);

        if let Some(enemy_index) = enemy_index {

            let shown = self.sees_vehicle(enemy_index, vehicle_index);
            let enemy = &mut vehicles[enemy_index];
            enemy.efficiency.dealt(entity_id, dealt, &shot.def, shown);
            if killed {
                let arenas = self.participants.iter().map(|participant| participant.arena);
                enemy.count_kill(ctx, arenas, entity_id);
            }

            // Its semi-automatic loading counts the enemies it sees, a bot's all of them,
            // once a shell: the first vehicle it hits, not those its ricochets hit after.
            let hit_before = !shot.ricocheted_off.is_empty();
            if !hit_before && (shown || enemy.client_driver().is_none()) {
                enemy.fury_hit(ctx, now, killed);
            }

            // Its gun's mechanics counting the enemies it pierces.
            if impact.is_pierced() {
                enemy.with_gun(ctx, |gun, _, components| gun.pierced(components, &shot, now));
            }

        }

        // A laser target designator's shell marks the enemy it hits, if it survives.
        if let Some(enemy_index) = enemy_index.filter(|_| shot.designating && !impact.is_beside() && !killed) {
            self.designate_vehicle(ctx, vehicles, enemy_index, vehicle_index, shot.end, now);
        }

        Some(ShellHitResult { entity_id, dealt, flags })

    }

    /// The `designator_index`th vehicle's laser target designator's shell hit the `target_index`th, its
    /// enemy, at `point` in the world, at game time `now`. Spotted by the designator's
    /// team, it is marked and kept spotted, see [`DesignatedTarget::mark_spotted`]; hidden,
    /// its team is shown where it was hit, which its own client is warned of, see
    /// [`TeamInfos::mark_unspotted`].
    fn designate_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        designator_index: usize,
        target_index: usize,
        point: Vec3,
        now: f64,
    ) {

        let battle = ctx.me();
        let team = vehicles[designator_index].team;
        let creator_id = vehicles[designator_index].entity.entity_id();
        let target = vehicles[target_index].entity;
        let target_id = target.entity_id();
        let Some(designator) = ctx.component::<TargetDesignator>(vehicles[designator_index].entity) else { return };

        if self.spotting.is_spotted(team, target_index, now) {
            let mark = designator.spotted_mark(creator_id, now);
            info!(
                %battle,
                entity_id = %target_id,
                %creator_id,
                "Marked a spotted vehicle by a laser target designator: until {:.1}",
                mark.until,
            );
            self.spotting.reveal_vehicle(target_index, team, mark.until);
            DesignatedTarget::mark_spotted(ctx, target, mark);
            return;
        }

        let until = now + f64::from(designator.unspotted_mark_time());
        info!(%battle, entity_id = %target_id, %creator_id, "Marked a hidden vehicle by a laser target designator: at {point:?}");
        self.team_infos.mark_unspotted(ctx, team, creator_id, target_id, point, until);
        DesignatedTarget::mark_hidden(ctx, target, until);

    }

    /// Whether the client driving the `viewer_index`th vehicle, if any, sees the `vehicle_index`th, see
    /// [`Participant::sees_vehicle`].
    fn sees_vehicle(&self, viewer_index: usize, vehicle_index: usize) -> bool {
        self.participants.iter()
            .find(|participant| participant.vehicle_index == viewer_index)
            .is_some_and(|participant| participant.sees_vehicle(vehicle_index))
    }

    /// A shell ricochets off what it landed on, the vehicle `vehicle_id` if it was one, at
    /// game time `landed_at`, at `velocity`, slower than it hit, its penetration following its
    /// speed, see [`Shot::ricochet`]:
    /// it flies on from there, and the players see it go on, as the server shows it,
    /// with a tracer of the same shot.
    fn ricochet_shell(
        &mut self,
        ctx: &mut Ctx<Self>,
        landed_at: f64,
        shooter_id: EntityId,
        shot: &Shot,
        velocity: Vec3,
        vehicle_id: Option<EntityId>,
    ) {

        let battle = ctx.me();
        let Some(next) = shot.ricochet(velocity, vehicle_id) else {
            debug!(%battle, shot = shot.id, ricochets = shot.ricochets, "Stopped a shell's ricochets: too many, or out of range");
            return;
        };

        info!(%battle, shot = next.id, ricochets = next.ricochets,
            "Ricocheted a shell from {:?} at {:.0}% of its speed", next.start, next.speed_factor * 100.0);
        show_tracer(ctx, &self.avatars(), shooter_id, &next, true);
        self.shells.fly(landed_at, shooter_id, next);

    }

    /// An HE shell explodes on the ground, a static model or a vehicle: the destructibles
    /// still standing within its splash radius take its damage, weaker the farther, see
    /// [`impact::splash_damage`], and those it breaks fall away from it, a tree knocked
    /// down, the one it hit the way it flew. What it broke, as its explosion lists it,
    /// see [`explosion_obstacle`].
    fn splash_rubble(&mut self, ctx: &Ctx<Self>, shot: &Shot) -> Vec<u32> {

        let mut damaged = Vec::new();
        for (instance, piece, nearest) in self.world.standing_within(shot.end, shot.def.splash_radius) {

            let distance = nearest.distance(shot.end);
            let damage = impact::splash_damage(&shot.def, distance);
            let away = (nearest - shot.end).xz().try_normalize().unwrap_or(shot.end_velocity.xz());
            let broken = self.world.shoot(instance, piece, damage, away.x.atan2(away.y));
            info!(
                battle = %ctx.me(),
                shot = shot.id,
                chunk_id = piece.chunk_id,
                index = piece.index,
                module = ?piece.module,
                "Exploded beside a destructible: {distance:.1} m away, {damage:.0} damage{}",
                if broken.is_empty() { "" } else { ", broke it" },
            );
            damaged.extend(broken.iter().filter_map(|breakage| explosion_obstacle(breakage.piece)));

        }

        damaged

    }

    /// An HE shell explodes on the ground or on the vehicle it hit, `hit_id`: the other vehicles
    /// in its reach as they were at game time `seen_at`, see [`Self::explosion_targets`],
    /// take its damage, the shooter's own too. What each alive took, see [`Self::hit_vehicle`].
    fn splash_vehicles(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        seen_at: f64,
        shooter_id: EntityId,
        shot: &Shot,
        hit_id: Option<EntityId>,
    ) -> Vec<ShellHitResult> {

        let impacts: Vec<_> = self.explosion_targets(vehicles, seen_at).into_iter()
            .filter(|target| Some(target.entity_id) != hit_id)
            .filter_map(|target| {
                let impact = ShellImpact::of_explosion(&shot.def, shot.end, &target.collision, &target.transforms)?;
                let reached = target.transforms[impact.hit.part.transform_index()].transform_point3(impact.hit.local_point);
                Some((target.entity_id, impact, reached))
            })
            .collect();

        let mut results = Vec::new();
        for (entity_id, impact, reached) in impacts {
            info!(
                battle = %ctx.me(),
                shot = shot.id,
                %entity_id,
                "Exploded beside a vehicle: {:.1} m away, {:.0} damage",
                shot.end.distance(reached),
                impact.damage,
            );
            results.extend(self.hit_vehicle(ctx, vehicles, shooter_id, entity_id, shot, &impact, reached));
        }

        results

    }

    /// The vehicles an explosion can reach, as they were at game time `seen_at`, see
    /// [`ShotTargetHistory::at`]: every one alive, its shooter's own too.
    fn explosion_targets(&self, vehicles: &[EntityGuard<Vehicle>], seen_at: f64) -> Vec<ShotTarget> {

        let mut targets = Vec::new();
        self.history.at(seen_at, &mut targets);
        targets.retain(|target| {
            vehicles.iter().any(|vehicle| vehicle.entity.entity_id() == target.entity_id && vehicle.alive())
        });
        targets

    }

    /// A stunning shell explodes where it ended, see
    /// [`StunDef`](crate::res::item_def::StunDef): the crews of the vehicles alive
    /// with main armour within its stun's radius as they were at game time `seen_at`, see
    /// [`Self::explosion_targets`], the shooter's own too, are stunned,
    /// each for the share of the shell's damage it took, as `results` has it, see
    /// [`StunDef::of_damage`](crate::res::item_def::StunDef::of_damage). Each newly
    /// stunned has its result flag the stun's start, a result of its own if undamaged.
    fn stun_vehicles(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicles: &mut [EntityGuard<Vehicle>],
        seen_at: f64,
        shot: &Shot,
        results: &mut Vec<ShellHitResult>,
    ) {

        let Some(stun) = &shot.def.stun_def else { return };
        let now = ctx.game_time();
        let targets = self.explosion_targets(vehicles, seen_at);

        for vehicle in vehicles {

            let Some(target) = targets.iter().find(|target| target.entity_id == vehicle.entity.entity_id()) else {
                continue;
            };
            let closest = target.collision.closest_point(&target.transforms, shot.end, |_, group| {
                group.material.is_some_and(|material| material.is_main_armor())
            });
            if closest.is_none_or(|(_, distance)| distance > stun.radius) {
                continue;
            }

            let result = results.iter_mut().find(|result| result.entity_id == target.entity_id);
            let took = result.as_ref().map_or(0, |result| result.dealt);
            let (duration, effect) = stun.of_damage(took as f32 / shot.def.damage_near);
            let duration = duration * vehicle.stun_duration_factor();
            let driven = self.world.vehicle_mut(vehicle.physics_id);
            if !vehicle.stun(ctx, driven, now + duration as f64, effect, stun.effects.clone()) {
                continue;
            }

            match result {
                Some(result) => result.flags |= VehicleHitFlags::STUN_STARTED,
                None => results.push(ShellHitResult::stunned(target.entity_id)),
            }

        }

    }

    /// The client that fired a shell, if any, learns what each vehicle it sees took of
    /// it, see [`Participant::sees_vehicle`], in one `showShotResults`, its crew calling each
    /// out, by the gun that fired it: nothing of a blind shot, but a kill, whose wreck
    /// it sees.
    fn show_shot_results(
        &self,
        ctx: &mut Ctx<Self>,
        vehicles: &[EntityGuard<Vehicle>],
        shooter_id: EntityId,
        shot: &Shot,
        results: &[ShellHitResult],
    ) {

        let participant = self.participants.iter()
            .find(|participant| vehicles[participant.vehicle_index].entity.entity_id() == shooter_id);
        let Some(participant) = participant else { return };

        let results: Vec<_> = results.iter()
            .filter(|result| {
                result.flags.contains(VehicleHitFlags::VEHICLE_KILLED) || vehicles.iter()
                    .position(|vehicle| vehicle.entity.entity_id() == result.entity_id)
                    .is_some_and(|vehicle_index| participant.sees_vehicle(vehicle_index))
            })
            .map(|result| ShotResult {
                gunInstallationIndex: shot.installation as u8,
                hitFlags: result.flags.bits(),
                vehicleID: result.entity_id,
            })
            .collect();

        if results.is_empty() {
            return;
        }

        ctx.call(participant.avatar, Avatar::SHOW_SHOT_RESULTS, (results,));

    }

    // -- What it has --

    /// The channel it tells its clients the server's messages on: all-chat if it has it,
    /// else their team's. The client drops a message on a channel it turned off: all-chat
    /// in a battle without it, the team's of a player alone on its team.
    fn server_channel(&self) -> BattleChannel {
        if self.bonus_type.has_common_chat() { BattleChannel::Common } else { BattleChannel::Team }
    }

    /// The avatars of its clients there, which are shown what happens.
    fn avatars(&self) -> Vec<EntityRef<Avatar>> {
        self.participants.iter()
            .filter(|participant| participant.arrived)
            .map(|participant| participant.avatar)
            .collect()
    }

}

/// How late a client shows the battle's vehicles, in seconds: its round trip and
/// [`CLIENT_VIEW_DELAY`].
pub fn view_delay(ctx: &Ctx<Battle>, avatar: EntityRef<Avatar>) -> f32 {
    ctx.round_trip(avatar).unwrap_or_default().as_secs_f32() + CLIENT_VIEW_DELAY
}

/// Draw a shell's hit on a vehicle to be debugged, above `at`, for as long as its
/// flight: how it went, see [`ShellImpact::trace`], what it did to the modules it met,
/// see `ModuleDamage::trace`, then its outcome, the damage the vehicle took, after its
/// spread, unless it was destroyed already, and its alpha before it.
fn debug_hit(at: Vec3, impact: &ShellImpact, module_trace: &[String], dealt: Option<i64>) {

    if !debug::draws(DebugChannel::Shells) {
        return;
    }

    let outcome = debug_outcome(impact);
    let damage = impact.damage;
    let result = match dealt {
        _ if damage <= 0.0 => format!("{outcome}: no damage"),
        Some(dealt) => format!("{outcome}: {dealt} damage ({damage:.0} alpha)"),
        None => format!("{outcome}: already destroyed ({damage:.0} alpha)"),
    };

    let text = format!("{}\n{result}", [&impact.trace, module_trace].concat().join("\n"));
    debug::lasting(DEBUG_SHOT_SECONDS, || {
        debug::text(DebugChannel::Shells, at + Vec3::Y * DEBUG_HIT_RISE, text, DEBUG_HIT_TEXT);
    });

}

/// What a shell did to a vehicle, to be debugged, see [`debug_hit`].
fn debug_outcome(impact: &ShellImpact) -> &'static str {
    match (impact.outcome, impact.exploded) {
        (ShellOutcome::Pierced, _) => "Pierced",
        (ShellOutcome::NotPierced, true) => "Not pierced, exploded",
        (ShellOutcome::NotPierced, false) => "Not pierced",
        (ShellOutcome::Ricochet, _) => "Ricocheted",
        (ShellOutcome::Screens, _) => "Through screens only",
        (ShellOutcome::Beside, _) => "Splashed",
    }
}

/// The allies alive of the `vehicle_index`th vehicle, as a bot drives round them, gives way to
/// them and doesn't fire through them, see [`BotAlly`]. None for a vehicle no bot drives.
fn allies_of(vehicles: &[EntityGuard<Vehicle>], world: &World, vehicle_index: usize) -> Vec<BotAlly> {
    let vehicle = &vehicles[vehicle_index];
    if !matches!(vehicle.driver, Driver::Bot(_)) {
        return Vec::new();
    }
    vehicles.iter()
        .enumerate()
        .filter(|&(other, ally)| other != vehicle_index && ally.alive() && ally.team == vehicle.team)
        .map(|(_, ally)| {
            let hull = &world.vehicle(ally.physics_id).hull;
            let [min, max] = hull.mobility_def.bounds;
            BotAlly {
                center: ally.hull_center(world),
                radius: (max - min).length() / 2.0,
                velocity: hull.velocity(),
            }
        })
        .collect()
}

/// The entity id of the battle's vehicle of this id in its world, if any, for its debug drawing.
fn debug_entity_id(vehicles: &[EntityGuard<Vehicle>], physics_id: VehicleId) -> Option<EntityId> {
    vehicles.iter()
        .find(|vehicle| vehicle.physics_id == physics_id)
        .map(|vehicle| vehicle.entity.entity_id())
}

/// The properties of a battle's space, as captured: three records the client expects,
/// the space id then fixed bytes, see [`SpaceProperty`].
///
/// [`SpaceProperty`]: wgtk::app::client::element::SpaceProperty
fn space_properties(space_id: u32) -> impl Iterator<Item = Vec<u8>> {
    SPACE_RECORDS.into_iter().map(move |record| [&space_id.to_le_bytes()[..], record].concat())
}
