//! The server's base app, we are trying to reproduce the official server
//! implementation: its clients, in their garage or in a battle, which it finds their
//! battle for. Its parts:
//!
//! ```text
//!   (here)        its clients, in their garage or in a battle
//!   garage        who a player is, their account and its vehicles, the shop
//!   map           the maps battles are on, in which modes, their spaces loaded as needed
//!   messenger     the chat protocol of battles and prebattles
//!   courier       how calls reach players' accounts, here or on other base apps
//!   global        the names of what lives once in the cluster, its globals
//!   random_queue  the players waiting for a random battle, a global
//!   training      the training prebattles' list, and their ids, a global
//!   prebattle     a prebattle, its players and chat, a global
//!   battle        its battles, each with its vehicles and bots
//!   physics       how vehicles move in a battle's world
//!   ballistics    what shells do: guns, flights, armour
//!   debug         what a battle draws in its clients' world to be debugged, as it computes
//! ```

mod garage;
mod map;
mod messenger;
mod courier;
mod chat_command;
mod global;
mod random_queue;
mod training;
mod prebattle;
mod battle;
pub mod physics;
mod ballistics;
mod debug;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::sync::atomic::{AtomicBool, Ordering};
use std::net::{SocketAddr, SocketAddrV4};
use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;
use std::io;

use tracing::{debug, error, info, instrument, warn};
use mio::{Events, Interest, Poll, Token, Waker};
use rsa::rand_core::{OsRng, RngCore};
use signal_hook::consts::SIGTERM;
use blowfish::cipher::KeyInit;
use blowfish::Blowfish;
use glam::Vec2;

use wgtk::app::entity::{AnyComponent, AnyEntity, ComponentKey, EntityId, EntityKey, Pickle};
use wgtk::db::{AccountId, BaseStatus, RENEW_PERIOD};
use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::dispatch::MethodCall;
use wgtk::net::socket::PacketSocket;
use wgtk::net::codec::SimpleCodec;
use wgtk::res::fs::ResFilesystem;
use wgtk::util::load::LoadMeter;
use wgtk::app::base::ClientKey;
use wgtk::script::Script;
use wgtk::app::base;
use wgtk::pxml;

use crate::res::account_command::{
    command_name, token_type, CMD_ADD_INT_USER_SETTINGS, CMD_BUY_VEHICLE, CMD_DEL_INT_USER_SETTINGS, CMD_DEQUEUE_FROM_BATTLE_QUEUE,
    CMD_ENQUEUE_IN_BATTLE_QUEUE, CMD_EQUIP, CMD_LOG_CLIENT_XMPP_EVENTS, CMD_SELL_MULTIPLE_ITEMS,
    CMD_PRB_ASSIGN, CMD_PRB_CH_ARENA, CMD_PRB_CH_ARENAVOIP, CMD_PRB_CH_COMMENT, CMD_PRB_CH_ROUND, CMD_PRB_JOIN, CMD_PRB_KICK,
    CMD_PRB_LEAVE, CMD_PRB_NOT_READY, CMD_PRB_OPEN, CMD_PRB_READY, CMD_PRB_SWAP_TEAM, CMD_PRB_TEAM_NOT_READY, CMD_PRB_TEAM_READY,
    CMD_REQ_PREBATTLES, CMD_REQ_QUEUE_INFO, CMD_REQ_SERVER_STATS, CMD_RESET_SESSION_STAT, CMD_SET_ACTIVE_VEH_SEASON, CMD_SYNC_DATA,
    CMD_SYNC_DOSSIERS, CMD_SYNC_SHOP, REQUEST_ID_NO_RESPONSE, RES_CACHE, RES_FAILURE, RES_STREAM, RES_SUCCESS,
};
use crate::res::item_def::{
    self, AimingDef, BattleFuryDef, MagazineDef, MobilityDef, RechargeableNitroDef, RocketAccelerationDef,
    SecondaryGunDef, ShotDef, SiegeDef, SightPointerDef, TargetDesignatorDef, VehicleClass, VehicleDef,
    VisionDef,
};
use crate::{app_addr, bind_app, init_tracing, load_script, AppBaseArgs, BaseArgs, CliResult};
use crate::database::{AccountEnd, DatabaseAnswer, DatabaseWorker, WotDatabase};
use crate::res::item_descr::{IntCompactDescr, TankmanDescr};
use crate::res::collision::VehicleCollision;
use crate::res::arena_def::ArenaGameplay;
use crate::res::item_price::ItemPrices;
use crate::res::schema;

use prebattle::{Prebattle, PrebattleArenaVoip, PrebattleCallOutcome, PrebattleJoinFailure, PrebattleSettingChange};
use battle::{Arrival, Battle, BattleOptions, BattleSetup, Gathering, Lineup};
use random_queue::{RandomQueue, RandomQueueOptions, RANDOM_QUEUE_TYPE};
use messenger::{BattleChannel, ChatAction, BROADCAST_UNIT_MESSAGE};
use garage::contact::{self, REQUEST_USERS_ROSTER_COMMAND};
use training::{Training, TrainingRequests};
use garage::shop::{Shop, VehiclePurchase};
use map::{MapId, MapModes, MapRegistry};
use courier::AccountCourier;
use ballistics::gun::Gun;
use debug::DebugChannels;
use garage::account;

pub use prebattle::{
    PrebattleAccountState, PrebattleCommand, PrebattleListing, PrebattleMemberControl, PrebattleRoles, PrebattleRoster,
    PrebattleSettings, PrebattleTeamState, PrebattleType,
};
pub use garage::account::{DeliveredVehicle, Garage, GarageVehicle, Money};
pub use garage::setting::{ClientSettingChanges, ClientSettings};
pub use battle::{ArenaBonusType, ArenaGuiType, Team};
pub use garage::player::Player;
pub use debug::DebugChannel;
pub use global::GlobalName;


/// The version of what base apps tell each other: those of a cluster all have the same, a
/// base app of another one refusing to start. To increase with each change of it.
const CLUSTER_VERSION: u32 = 1;

/// The token of its app's sockets on its poll. All it waits on is looked at each time it
/// wakes, whichever woke it.
const APP_TOKEN: Token = Token(0);
/// The token of the waker of its poll, for the thread using the database.
const WAKER_TOKEN: Token = Token(1);
/// How many events its poll gives at most each time, the others left for the next. Our
/// choice.
const POLL_EVENTS: usize = 64;

/// How often the clients that never logged in are looked for. Our choice.
const FORGET_PERIOD: Duration = Duration::from_secs(1);
/// How long a client handed over may take to log in here before it is forgotten. Our
/// choice: longer than a client keeps trying.
const LOGIN_WAIT: Duration = Duration::from_secs(60);
/// The tier of the battle.
const BATTLE_LEVEL: i64 = 10;
/// How many players a player may report each day.
const DENUNCIATIONS: i16 = 10;
/// The avatar's `customizationDisplayType`, as captured.
const CUSTOMIZATION_DISPLAY_TYPE: u8 = 2;
/// The avatar's `ownVehicleHullAimingPitchPacked` for a level hull, see
/// `Hull::hull_aiming_pitch`: 0 on 16 bits over ±π/2, as `packHullAimingPitch` packs it.
const HULL_AIMING_PITCH_LEVEL: u16 = 32768;
/// The account's sessions count, enough not to be a new player, until accounts are
/// stored.
const ACCOUNT_SESSIONS: u64 = 1000;
/// The version of the vehicle dossiers, any: the client drops its cached ones when
/// it differs from theirs.
const DOSSIERS_VERSION: i32 = 1;
/// Why a client is kicked once its player logs in again from another: what it shows,
/// and `ACCOUNT_KICK_REASONS.UNKNOWN`, the reason shown as is.
const KICKED_LOGGED_IN_AGAIN: &str = "Logged in again from another client";
/// Why a client is kicked from the garage of a base app draining for [`GARAGE_DRAIN_WAIT`],
/// what it shows. Our choice.
const KICKED_DRAINING: &str = "This server was replaced: log in again to play on the new one";
/// Why a client is kicked once no other base app takes it from a draining one, what it
/// shows. Our choice.
const KICKED_UNPLACED: &str = "This server is draining and no other one could take you: \
    log in again in a moment";
/// Why a client is kicked when its account fails to be created, what it shows. Our choice.
const KICKED_FAILED_ACCOUNT: &str = "The server failed to open your garage: this is an error of the server, \
    log in again in a moment";
/// The reason a client is kicked for, as `onKickedFromServer` gives it:
/// `ACCOUNT_KICK_REASONS.UNKNOWN`, which has the client show the text it comes with.
const KICK_REASON_UNKNOWN: u8 = 0;
/// The `UpdateFrequencyNotification`'s field of unknown meaning, as captured.
const UPDATE_FREQUENCY_UNKNOWN: u16 = 1;

/// How often battles tick, 10 Hz as captured: the client times what it hears by the
/// tick it comes with.
pub const TICK: Duration = Duration::from_millis(100);
/// The first entity id of the accounts, each account's being it plus its account id, the
/// same on every base app: the app gives its other entities lower ones, see
/// [`base::App::reserve_entity_ids`]. Our choice.
///
/// ```text
/// 1                    0x4000_0000                     0x7F00_0000        0xFFFF_FFFF
/// ├──────────────────────────┼───────────────────────────────┼──────────────────┤
/// │ the app's own entities   │ accounts                      │ the client's own │
/// │ given by new_entity_id   │ 0x4000_0000 + account id      │ entities         │
/// │ avatars, vehicles, bots… │ the same on every base app    │ (never ours)     │
/// │ different on each app    │                               │                  │
/// └──────────────────────────┴───────────────────────────────┴──────────────────┘
///                            ▲                               ▲
///                            FIRST_ACCOUNT_ENTITY_ID         the client's first own id
/// ```
const FIRST_ACCOUNT_ENTITY_ID: u32 = 0x4000_0000;

/// `INVALID_EFFECT_INDEX`: no prefab effects for a shot, the client then only playing
/// its legacy shot effects.
const NO_PREFAB_EFFECTS: u8 = 255;

/// How long the last step `explodeProjectile` gives is, in seconds. The captured
/// server's are up to its 0.1 s ticks; the client projects the ground effects, the
/// crater with them, along that step, so it must reach the client's ground.
const EXPLOSION_STEP: f32 = 0.05;

/// The `ground` effect material, its index in `EFFECT_MATERIALS`: effect materials in the
/// order `system/data/material_kinds.xml` first names them.
const GROUND_EFFECT_MATERIAL: u8 = 0;

/// The consumables of the captured battle (repair kit, first aid kit, fire
/// extinguisher), by integer descriptor, which every vehicle gets until accounts have
/// their own.
const CONSUMABLES: [i64; 3] = [1531, 1019, 507];


/// How often a draining base app tries to move its globals to other ones, those none took
/// yet, see [`BaseServer::move_globals`]. Our choice: one replacing it may still be
/// starting.
const MOVE_PERIOD: Duration = Duration::from_secs(2);

/// How long a draining base app still waits for clients once it said so: a login app may have
/// chosen it just before. Our choice, longer than a client takes to come.
const LAST_LOGINS_WAIT: Duration = Duration::from_secs(10);

/// How long the players of a draining base app may stay in their garage, before they are
/// kicked, see [`BaseServer::kick_garage`]. Our choice, about as long as a battle.
const GARAGE_DRAIN_WAIT: Duration = Duration::from_secs(15 * 60);

/// How long a player entering the random queue waits for its answer before it is refused:
/// no base app may be there to host the queue. Our choice, well above the time the queue
/// takes to move.
const ENQUEUE_WAIT: Duration = Duration::from_secs(10);

/// What a player whose training room was on a server that stopped is told, in a
/// notification in their garage. Our choice.
const PREBATTLE_LOST_TEXT: &str = "The server hosting your training room stopped: create \
    another one, or join one from the list.";

/// What a player picking a training room's map that isn't played in training rooms is
/// told, in a notification in their garage, the map or its mode refused. Our choice.
const UNPLAYED_MAP_TEXT: &str = "This map or this game mode isn't played in training rooms \
    on this server: pick another map, in standard battle.";

/// The commands changing a player's garage, from `CMD_EQUIP` to `CMD_SELL_MULTIPLE_ITEMS`:
/// its vehicles, its crews, what it buys and sells. Those refused are told in its
/// notification center too, see [`BaseServer::refuse_command`].
const GARAGE_COMMANDS: RangeInclusive<i16> = CMD_EQUIP..=CMD_SELL_MULTIPLE_ITEMS;
/// What a player sent back to its garage is told when its battle failed to start. Our
/// choice.
const FAILED_BATTLE_TEXT: &str = "The server failed to start your battle: this is an error of the \
    server, you can try again.";
/// What a player sent back to its garage is told when its vehicle failed to load for its
/// battle. Our choice.
const FAILED_VEHICLE_TEXT: &str = "The server failed to load your vehicle for the battle: this is an \
    error of the server, try with another vehicle.";
/// What a player sent back to its garage is told when it entered its battle too late. Our
/// choice.
const MISSED_BATTLE_TEXT: &str = "Your battle started without you: your game took too long to enter it.";
/// What a prebattle's players are told when its battle can't start, no base app hosting
/// it. Our choice.
const UNPLACED_BATTLE_TEXT: &str = "No server could host the battle: get ready again to \
    try once more.";


/// Run a base app with these arguments, from the game in this directory, until it stops, drained.
pub fn run(args: AppBaseArgs, game_dir: &Path) -> CliResult<()> {

    let socket = bind_app(args.bind)?;
    let peer_socket = bind_app(args.peer_bind)?;
    let port = app_addr(&socket)?.port().to_string();
    init_tracing(&format!("base-{port}-trace.jsonl"), Some(&port))?;

    let database = WotDatabase::open(&args.database)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.database.display()))?;

    let script = load_script(game_dir)?;
    BaseServer::new(socket, peer_socket, script, game_dir, &args.base, database)?.run();

    Ok(())

}


/// A base app's server: its clients, in their garage, their prebattles or their battles, see the
/// module's documentation.
#[derive(Debug)]
pub struct BaseServer {
    /// What its loop waits on.
    poll: Poll,
    /// What woke it last, which it doesn't look at.
    poll_events: Events,
    /// The app talking with the clients, holding their entities.
    app: base::App,
    /// How busy it is, as the database is told.
    load_meter: LoadMeter,
    /// Set on SIGTERM, which has it drain, see [`Self::drain`].
    drain_requested: Arc<AtomicBool>,
    /// Since when it drains, if it does.
    draining_since: Option<Instant>,
    /// When it next moves its globals, once it drains.
    next_move: Instant,
    /// The client version required, the client's own.
    required_version: String,
    /// The game's resources, whose vehicle definitions complete what the account says,
    /// and give the vehicles named in chats.
    fs: ResFilesystem,
    /// The shop, what the clients may buy and its prices, the same for every player.
    shop: Shop,
    /// What reads its players in the database, and writes what they change.
    database_worker: DatabaseWorker,
    /// The maps battles are on, a random battle's drawn among those played in random
    /// battles, see [`Self::tick_random_queue`].
    maps: MapRegistry,
    /// Clients from the login app that logged in, answered once their player is read, by their
    /// login key.
    logging_in: HashMap<u32, LoggingInClient>,
    /// Clients that another base app moves here, by the login key they will log in with.
    login_clients: HashMap<u32, LoginClient>,
    /// When it next forgets the clients that never logged in, see
    /// [`Self::forget_absent_clients`].
    next_forget: Instant,
    /// When it next looks for the players gone from the globals it hosts, see
    /// [`Self::forget_lost_players`].
    next_lost_players: Instant,
    /// Each logged in client's player.
    players: HashMap<ClientKey, Player>,
    /// Each logged in client's settings.
    settings: HashMap<ClientKey, ClientSettings>,
    /// Each logged in client's garage.
    garages: HashMap<ClientKey, Garage>,
    /// Each client's account, outside of battles.
    accounts: HashMap<ClientKey, EntityKey<schema::Account>>,
    /// What the players not on their account yet are told once there, by account id: why
    /// they are back from a battle, say.
    notices: HashMap<AccountId, String>,
    /// The globals each of its players is in, on its account or away in a battle, by
    /// account id, as they tell it, see [`schema::AccountCluster::Joined`].
    globals_joined: HashMap<AccountId, Vec<GlobalName>>,
    /// Since when each player entering the random queue waits for its answer, by account id.
    enqueuing: HashMap<AccountId, Instant>,
    /// What it keeps of its players' requests to the training global: the calls made
    /// once out of their prebattle, see [`Self::leave_then_call_training`], and the
    /// lists sent, see [`Self::list_prebattles`].
    training_requests: TrainingRequests,
    /// The random queue global, if it hosts it, see [`GlobalName`].
    random_queue: Option<RandomQueue>,
    /// When that queue starts battles, and how big.
    random_queue_options: RandomQueueOptions,
    /// The training global, if it hosts it.
    training: Option<Training>,
    /// The prebattles' globals it hosts, by id.
    prebattles: HashMap<EntityId, Prebattle>,
    /// How battles start, and what they draw to be debugged.
    battle_options: BattleOptions,
    /// What launched each battle whose base app hasn't answered yet, by battle id, see
    /// [`Self::battle_placed`].
    launched_battles: HashMap<u32, BattleStarter>,
    /// The battles' globals it hosts waiting for their fighters, by id, see
    /// [`Self::host_battle`].
    gatherings: HashMap<u32, Gathering>,
    /// The battles made from their gatherings, see [`Self::make_battles`], by id.
    battles: HashMap<u32, Battle>,
    /// Clients connected for a battle, which get a `schema::Avatar` rather than a
    /// `schema::Account`.
    battle_clients: HashMap<ClientKey, BattleClient>,
}

/// What starts a battle.
#[derive(Debug)]
enum BattleStarter {
    /// The random queue here, which knows its fighters, see
    /// [`RandomQueue::take_fighters`].
    RandomQueue,
    /// A prebattle here.
    Prebattle {
        /// The prebattle's id.
        id: EntityId,
        /// The inventory id of the vehicle each of its fighters fights in, by its account
        /// id.
        fighters: HashMap<AccountId, i64>,
    },
}

/// A client connected for a battle.
#[derive(Debug)]
struct BattleClient {
    /// Its battle's id.
    battle: u32,
    /// Its vehicle's configuration.
    loadout: VehicleLoadout,
    /// Its avatar, once created.
    avatar: Option<EntityKey<schema::Avatar>>,
}

/// A client that the login app handed over, logged in, but whose player isn't read yet.
#[derive(Debug)]
struct LoggingInClient {
    /// Where it logged in from.
    addr: SocketAddr,
    /// The key its channel is encrypted with.
    blowfish_key: Arc<[u8]>,
    /// Its player.
    player: Player,
    /// Whether its settings and garage are being read: no other base app uses its account then.
    loading: bool,
}

/// A client whose player is all here, to be accepted: moved by another base app, see
/// [`base::Event::ClientHosted`], or read as it logged in, see [`LoggingInClient`].
#[derive(Debug)]
struct LoginClient {
    /// Where it is, whose IP its login must come from.
    addr: SocketAddr,
    /// The key its channel is encrypted with.
    blowfish_key: Arc<[u8]>,
    /// Its player.
    player: Player,
    /// Its settings.
    settings: ClientSettings,
    /// Its garage.
    garage: Garage,
    /// The globals it is in, as the base app moving it knew them.
    globals_joined: Vec<GlobalName>,
    /// The battle it fights here, if moved for one.
    fighter: Option<schema::BattleFighter>,
    /// What it is told once on its account, if anything.
    notice: Option<String>,
    /// When it was handed over, see [`LOGIN_WAIT`].
    handed_at: Instant,
}

/// A command of the client's account, one of its `doCmd…` requests.
#[derive(Debug, Clone, Copy)]
struct AccountCommand {
    /// The id of the request, which its answer has, [`REQUEST_ID_NO_RESPONSE`] for none.
    request_id: i16,
    /// What it asks for, one of the `CMD_*` codes.
    code: i16,
}

/// Why a client could not join a battle queue, numbered as the client's `JOIN_FAILURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueJoinFailure {
    /// The queue takes nobody: no base app hosts it, or it doesn't exist.
    QueueFailure = 18,
}

impl AccountCommand {

    /// The command this request is, if one.
    fn of_request(request: &schema::AccountBase) -> Option<Self> {
        match *request {
            schema::AccountBase::DoCmdNoArgs { request_id, cmd } |
            schema::AccountBase::DoCmdStr { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt2 { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt3 { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt4 { request_id, cmd, .. } |
            schema::AccountBase::DoCmdIntStr { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt2Str { request_id, cmd, .. } |
            schema::AccountBase::DoCmdInt3Str { request_id, cmd, .. } |
            schema::AccountBase::DoCmdIntArr { request_id, cmd, .. } |
            schema::AccountBase::DoCmdStrArr { request_id, cmd, .. } |
            schema::AccountBase::DoCmdIntStrArr { request_id, cmd, .. } |
            schema::AccountBase::DoCmdIntArrStrArr { request_id, cmd, .. } => Some(Self { request_id, code: cmd }),
            _ => None,
        }
    }

}

impl BattleStarter {

    /// The name of the global launching it.
    fn global(&self) -> GlobalName {
        match self {
            Self::RandomQueue => GlobalName::RandomQueue,
            Self::Prebattle { id, .. } => GlobalName::Prebattle(*id),
        }
    }

}

impl BaseServer {

    /// The base app, on this socket, the other base apps calling it on the second one. It
    /// joins them by this database, where it finds the clients that the login apps hand over, and
    /// writes what they change.
    pub fn new(
        socket: PacketSocket,
        peer_socket: PacketSocket,
        script: Script,
        game_dir: &Path,
        args: &BaseArgs,
        database: WotDatabase,
    ) -> CliResult<Self> {

        let drain_requested = Arc::new(AtomicBool::new(false));
        signal_hook::flag::register(SIGTERM, Arc::clone(&drain_requested))
            .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

        // The battles' maps, their spaces loaded as battles need them.
        let fs = ResFilesystem::new(game_dir.join("res"))
            .map_err(|e| format!("Failed to open resource filesystem: {e}"))?;
        let maps = MapRegistry::load(&fs, &args.map)?;

        let random_queue_options = RandomQueueOptions {
            wait: Duration::from_secs(args.random_queue_wait),
            min_players: args.random_queue_min_players as usize,
            max_players: 2 * args.random_queue_team_size as usize,
        };
        
        if random_queue_options.min_players > random_queue_options.max_players {
            return Err(format!(
                "Expected at most {} players for a random battle to start, its two teams full, got {}",
                random_queue_options.max_players, random_queue_options.min_players,
            ).into());
        }

        info!(
            wait = ?random_queue_options.wait,
            min_players = random_queue_options.min_players,
            max_players = random_queue_options.max_players,
            "Set up the random queue",
        );

        let battle_options = BattleOptions {
            debug_draw: DebugChannels::of(&args.debug_draw),
            enemy_distance: args.enemy_distance,
            spawn: args.spawn.map(|(x, z, yaw)| (Vec2::new(x, z), yaw.to_radians())),
            start_loaded: args.start_loaded,
        };

        info!(
            debug_draw = ?args.debug_draw,
            enemy_distance = ?args.enemy_distance,
            spawn = ?args.spawn,
            start_loaded = args.start_loaded,
            "Set up the battles",
        );
        
        let required_version = required_version(&fs)
            .map_err(|e| format!("Failed to read the required client version: {e}"))?;

        let start = Instant::now();
        let prices = ItemPrices::load(&fs)
            .map_err(|e| format!("Failed to read the item prices: {e}"))?;
        
        info!("Read the prices of {} items, {} not in the shop, in {:.1?}", prices.prices.len(), prices.not_in_shop_descrs.len(), start.elapsed());
        
        let shop = Shop::new(&prices).map_err(|e| format!("Failed to encode the shop: {e}"))?;

        // Once all is loaded: the others may have it host something from then on.
        let cluster_database = Box::new(database.sqlite_database().clone());
        let mut app = base::App::start(
            socket,
            peer_socket,
            script,
            cluster_database,
            CLUSTER_VERSION,
            args.publish_addr.clone().into_boxed_slice(),
        ).map_err(|e| format!("Failed to create the base app: {e}"))?;

        for addr in app.publish_addrs() {
            info!("Set up an address told to clients: {addr}");
        }

        let poll = Poll::new()
            .and_then(|poll| {
                poll.registry().register(&mut app, APP_TOKEN, Interest::READABLE)?;
                Ok(poll)
            })
            .map_err(|e| format!("Failed to wait on the base app: {e}"))?;
        schema::register(&mut app)
            .map_err(|e| format!("Failed to bind the entity schemas: {e}"))?;
        app.reserve_entity_ids(EntityId(FIRST_ACCOUNT_ENTITY_ID));

        let database_worker = Waker::new(poll.registry(), WAKER_TOKEN)
            .and_then(|waker| DatabaseWorker::start(database, waker))
            .map_err(|e| format!("Failed to start the thread using the database: {e}"))?;

        Ok(Self {
            poll,
            poll_events: Events::with_capacity(POLL_EVENTS),
            app,
            load_meter: LoadMeter::new(),
            drain_requested,
            draining_since: None,
            next_move: Instant::now(),
            required_version,
            fs,
            shop,
            database_worker,
            maps,
            logging_in: HashMap::new(),
            login_clients: HashMap::new(),
            next_forget: Instant::now(),
            next_lost_players: Instant::now(),
            players: HashMap::new(),
            settings: HashMap::new(),
            garages: HashMap::new(),
            accounts: HashMap::new(),
            notices: HashMap::new(),
            globals_joined: HashMap::new(),
            enqueuing: HashMap::new(),
            training_requests: TrainingRequests::new(),
            random_queue: None,
            random_queue_options,
            training: None,
            prebattles: HashMap::new(),
            battle_options,
            launched_battles: HashMap::new(),
            gatherings: HashMap::new(),
            battles: HashMap::new(),
            battle_clients: HashMap::new(),
        })

    }

    #[instrument(name = "base", skip_all)]
    pub fn run(mut self) {

        info!("Running on: {}", self.app.addr().unwrap());

        let mut next_tick = Instant::now() + TICK;
        let mut work_start = Instant::now();

        loop {

            // Every tick due, late ones included, so that no tick number is skipped: those
            // due while they run come at once, the wait for packets ending at once.
            let now = Instant::now();
            let mut ticks_time = Duration::ZERO;
            while next_tick <= now {
                next_tick += TICK;
                ticks_time += TICK;
                self.tick_random_queue();
                self.refuse_unanswered_enqueues();
                self.tick_battles();
                self.tick_prebattle_lists();
            }

            self.database_answers();
            self.tell_status();

            if self.next_forget <= now {
                self.next_forget = now + FORGET_PERIOD;
                self.forget_absent_clients();
            }

            if self.next_lost_players <= now {
                self.next_lost_players = now + RENEW_PERIOD;
                self.forget_lost_players();
            }

            if self.drain_requested.load(Ordering::Relaxed) && !self.draining() {
                self.drain();
            }

            if self.draining_for(GARAGE_DRAIN_WAIT) {
                self.kick_garage();
            }

            if self.draining() && self.next_move <= now {
                self.next_move = now + MOVE_PERIOD;
                self.move_globals();
            }

            if self.drained() {
                // All is written before the app leaves the database, which tells the others that its
                // accounts are free.
                drop(self.database_worker);
                info!("Stopped once drained");
                return;
            }

            // The time it has to work is that of its ticks: the load tells if they are late.
            let work_end = Instant::now();
            self.load_meter.update(work_end - work_start, ticks_time);
            work_start = work_end;

            // Wait for packets or for the database until the next tick is due, no longer.
            let Some(event) = self.app.work() else {

                let timeout = next_tick.saturating_duration_since(Instant::now());
                match self.poll.poll(&mut self.poll_events, Some(timeout)) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                        error!("Stopped: failed to wait for packets: {e}");
                        return;
                    }
                    _ => {}
                }

                work_start = Instant::now();
                continue;

            };

            match event {
                base::Event::IoError(error) => {
                    if let Some(addr) = error.addr {
                        warn!(%addr, "Failed to talk with a client: {}", error.error);
                    } else {
                        warn!("Failed to use the socket: {}", error.error);
                    }
                }
                base::Event::Login(login) => {
                    self.log_in(login.addr, login.login_key, login.attempt_num);
                }
                base::Event::EnableEntities(event) => {
                    info!(client = %event.client, "Enabled entities");
                    if self.battle_clients.contains_key(&event.client) {
                        if let Err(e) = self.enter_battle(event.client) {
                            warn!(client = %event.client, "Failed to create the avatar: {e}");
                            self.send_back(event.client, FAILED_BATTLE_TEXT);
                        }
                    } else if let Err(e) = self.enter_account(event.client) {
                        warn!(client = %event.client, "Failed to create the account: {e}");
                        self.kick_client(event.client, KICKED_FAILED_ACCOUNT);
                    }
                }
                base::Event::BaseMethod(event) => {
                    let MethodCall::Known { name, args, .. } = &event.call else {
                        warn!(client = %event.client, entity = %event.entity, "Received an unknown base method call: {:?}", event.call);
                        continue;
                    };
                    info!(client = %event.client, entity = %event.entity, "Received a base method call: {name} {args:?}");
                    match self.app.decode::<schema::AvatarBase>(event.entity, &event.call) {
                        Some((_, schema::AvatarBase::SetClientReady {})) => {
                            if let Err(e) = self.client_ready(event.client) {
                                warn!(client = %event.client, "Failed to tell the arena's period: {e}");
                            }
                        }
                        Some((_, schema::AvatarBase::LeaveArena {})) => {
                            self.leave_battle(event.client);
                        }
                        Some((_, schema::AvatarBase::MessengerOnActionByClientChat2 { action_id, request_id, args })) => {
                            if let Err(e) = self.battle_chat(event.client, action_id, request_id, args) {
                                warn!(client = %event.client, action_id, "Failed to answer a chat action: {e}");
                            }
                        }
                        Some((avatar, schema::AvatarBase::DoCmdIntArr { request_id, cmd, args })) => {
                            if let Err(e) = self.avatar_command(event.client, avatar, request_id, cmd, &args) {
                                warn!(client = %event.client, "Failed to answer a command from a battle: {e}");
                            }
                        }
                        None => {
                            match self.app.decode::<schema::AccountBase>(event.entity, &event.call) {
                                Some((account, request)) => {
                                    self.answer_account_request(event.client, account, request, name);
                                }
                                None => {
                                    warn!(client = %event.client, "Left a request unanswered: {name}");
                                }
                            }
                        }
                    }
                }
                base::Event::CellMethod(event) => {
                    self.cell_method(event.client, event.entity, &event.call);
                }
                base::Event::Entered(event) => {
                    self.entity_entered(event.client, event.entity);
                }
                base::Event::ComponentMethod(event) => {
                    self.component_method(event.client, event.component, &event.call);
                }
                base::Event::NrlToCell(event) => {
                    info!(client = %event.client, "Ignored an NRL message to the cell: {:?}", event.stream);
                }
                base::Event::AvatarUpdate(event) => {
                    debug!(client = %event.client, vehicle_id = ?event.vehicle_id, "Received an avatar update: {:?}, direction {:?}", event.position, event.direction);
                }
                base::Event::Disconnected(event) => {
                    let name = self.players.get(&event.client).map(|player| player.name.clone());
                    info!(client = %event.client, reason = ?event.reason, ?name, "Disconnected a client");
                    self.forget(event.client);
                }
                base::Event::GlobalHosted(event) => {
                    self.global_hosted(&event.name, event.state.as_deref());
                }
                base::Event::GlobalCall(event) => {
                    self.cluster_global_call(&event.name, &event.data);
                }
                base::Event::GlobalMoved(event) => {
                    info!(name = event.name, base = %event.base, "Moved a global to another base app");
                    if let Some(name) = GlobalName::from_name(&event.name) {
                        self.forget_global(name);
                    }
                }
                base::Event::GlobalLost(event) => {
                    if let Some(name) = GlobalName::from_name(&event.name) {
                        self.global_lost(name);
                    }
                }
                base::Event::AccountCall(event) => {
                    self.account_call(event.account_id, &event.data);
                }
                base::Event::AccountHosted(event) => {
                    self.account_hosted(event.account_id);
                }
                base::Event::AccountReplaced(event) => {
                    self.logged_in_again(event.account_id);
                    self.database_worker.finish(event.account_id, AccountEnd::Released);
                }
                base::Event::ClientHosted(event) => {
                    self.client_hosted(event);
                }
                base::Event::ClientMoved(event) => {
                    self.client_moved(event.client, event.base_addr);
                }
                base::Event::BaseLost(event) => {
                    info!(base = %event.base, "Lost another base app");
                }
                base::Event::LeaseLost => {
                    self.lease_lost();
                }
            }

        }

    }

    // -- The cluster --

    /// A call to the account of this account id, from another base app or from itself, see
    /// [`schema::AccountCluster`]. A player said in a global but gone
    /// from here meanwhile is said gone to it. One out of its prebattle makes the call to
    /// the training global it left it for, see [`Self::leave_then_call_training`].
    fn account_call(&mut self, account_id: AccountId, mut data: &[u8]) {

        let call = match schema::AccountCluster::read(&mut data) {
            Ok(call) => call,
            Err(e) => {
                warn!(%account_id, "Failed to read a call to an account: {e}");
                return;
            }
        };

        match call {
            schema::AccountCluster::Call { call } => {
                let mut courier = AccountCourier::new(&mut self.app);
                if let Err(e) = courier.deliver(account_id, &call) {
                    warn!(%account_id, "Failed to make a call of another base app: {e}");
                }
            }
            schema::AccountCluster::Stream { request_id, data } => {
                let Some(client) = self.account_client(account_id) else {
                    debug!(%account_id, "Ignored a stream to an account not here");
                    return;
                };
                let Some(&account) = self.accounts.get(&client) else { return };
                if let Err(e) = self.stream(client, account, request_id, &data) {
                    warn!(%client, "Failed to stream to an account: {e}");
                }
            }
            schema::AccountCluster::Joined { global: name } => {
                if name == GlobalName::RandomQueue {
                    self.enqueuing.remove(&account_id);
                }
                if self.players.values().any(|player| player.id == account_id) {
                    let joined = self.globals_joined.entry(account_id).or_default();
                    if !joined.contains(&name) {
                        joined.push(name);
                    }
                    self.follow_joined(name);
                } else {
                    self.global_gone(name, account_id);
                }
            }
            schema::AccountCluster::Left { global: name } => {
                self.left_global(account_id, name);
            }
            schema::AccountCluster::Fight { battle, vehicle_id } => {
                self.fight(account_id, battle, vehicle_id);
            }
        }

    }

    /// The player of this account id is no longer in the global of this name, its client maybe
    /// still on its way here: out of its prebattle, it makes the call it left it for, if any.
    fn left_global(&mut self, account_id: AccountId, name: GlobalName) {

        for login_client in self.login_clients.values_mut() {
            if login_client.player.id == account_id {
                login_client.globals_joined.retain(|joined_name| *joined_name != name);
            }
        }

        if let Some(joined) = self.globals_joined.get_mut(&account_id) {
            joined.retain(|joined_name| *joined_name != name);
            if joined.is_empty() {
                self.globals_joined.remove(&account_id);
            }
        }
        self.unfollow_global(name);

        if matches!(name, GlobalName::Prebattle(_)) {
            if let Some(call) = self.training_requests.take_after_leave(account_id) {
                self.call_training(call);
            }
        }

    }

    /// Take the players without any client left in the cluster, gone with their base app, out of
    /// the queue and the prebattles hosted here.
    fn forget_lost_players(&mut self) {

        let queued = self.random_queue.iter().flat_map(RandomQueue::player_ids);
        let account_ids = self.prebattles.values()
            .flat_map(Prebattle::player_ids)
            .chain(queued)
            .collect::<Vec<_>>();
        if account_ids.is_empty() {
            return;
        }

        let bases = match self.app.database().client_bases_of(&account_ids) {
            Ok(bases) => bases,
            Err(e) => {
                warn!("Failed to look for the players gone: {e}");
                return;
            }
        };

        for account_id in account_ids {
            if !bases.contains_key(&account_id) {
                info!(%account_id, "Took out a player gone with its base app");
                self.client_lost(account_id);
            }
        }

    }

    /// The client of the player of this account id is gone with its base app: it is taken
    /// out of the queue and of the prebattle it is in here, if any, no one else telling them.
    fn client_lost(&mut self, account_id: AccountId) {

        if self.random_queue.as_ref().is_some_and(|queue| queue.has_player(account_id)) {
            self.call_random_queue(schema::RandomQueueCluster::Gone { account_id });
        }

        let prebattle = self.prebattles.iter()
            .find(|(_, prebattle)| prebattle.has_player(account_id))
            .map(|(&id, _)| id);

        if let Some(id) = prebattle {
            self.call_prebattle(id, schema::PrebattleCluster::Gone { account_id });
        }

    }

    /// The global of this name is gone with its base app, maybe this one if it could no longer
    /// tell the database it is alive, or is over. The training list starts again empty on
    /// another base app, so it is told of the prebattles here.
    fn global_lost(&mut self, name: GlobalName) {

        debug!(%name, "Lost a global");
        self.forget_global(name);

        match name {
            GlobalName::RandomQueue => {
                self.random_queue_lost();
            }
            GlobalName::Training => {
                let ids = self.prebattles.keys().copied().collect::<Vec<_>>();
                for id in ids {
                    self.list_prebattle(id);
                }
            }
            GlobalName::Prebattle(id) => {
                self.prebattle_lost(id);
                self.unlist_prebattle(id);
            }
            GlobalName::Battle(id) => {
                if self.launched_battles.contains_key(&id) {
                    self.battle_placed(id, false);
                }
            }
        }

    }

    /// The global of this name is no longer hosted here, the battles it launched no longer
    /// awaited.
    fn forget_global(&mut self, name: GlobalName) {

        self.launched_battles.retain(|_, starter| starter.global() != name);

        match name {
            GlobalName::RandomQueue => {
                self.random_queue = None;
            }
            GlobalName::Training => {
                self.training = None;
            }
            GlobalName::Prebattle(id) => {
                self.prebattles.remove(&id);
            }
            GlobalName::Battle(_) => {}
        }

    }

    /// This base app now hosts the global of this name: moved here from this state, else
    /// started. A prebattle or a battle started is created by its first call, see
    /// [`Self::prebattle_call`] and [`Self::battle_call`].
    fn global_hosted(&mut self, name: &str, state: Option<&[u8]>) {
        match (GlobalName::from_name(name), state) {
            (Some(GlobalName::RandomQueue), state) => self.host_random_queue(state),
            (Some(GlobalName::Training), state) => self.host_training(state),
            (Some(GlobalName::Prebattle(id)), Some(state)) => self.host_prebattle(id, state),
            (Some(GlobalName::Prebattle(_)), None) |
            (Some(GlobalName::Battle(_)), None) => {}
            (Some(GlobalName::Battle(_)), Some(_)) |
            (None, _) => warn!(name, "Ignored a global to host: unknown"),
        }
    }

    /// Host the random queue from this state, else empty.
    fn host_random_queue(&mut self, state: Option<&[u8]>) {

        let queue = match state.map(|mut state| schema::RandomQueueState::read(&mut state)).transpose() {
            Ok(state) => state.map(RandomQueue::from_state).unwrap_or_default(),
            Err(e) => {
                warn!("Failed to read the random queue moved here, hosted empty: {e}");
                RandomQueue::default()
            }
        };

        info!(queued = queue.len(), "Hosted the random queue global");
        self.random_queue = Some(queue);

    }

    /// Host the training global from this state, else empty: told of the loss of the
    /// prebattles listed, those lost meanwhile are no longer listed.
    fn host_training(&mut self, state: Option<&[u8]>) {

        let training = match state.map(|mut state| schema::TrainingState::read(&mut state)).transpose() {
            Ok(state) => state.map(Training::from_state).unwrap_or_default(),
            Err(e) => {
                warn!("Failed to read the training global moved here, hosted empty: {e}");
                Training::default()
            }
        };

        let ids = training.ids();
        info!(prebattles = ids.len(), "Hosted the training global");
        self.training = Some(training);

        for id in ids {
            self.follow_listed(id);
        }

    }

    /// Host the prebattle of this id, moved here from this state: it goes on, its players told
    /// nothing. It is over if its state can't be read.
    fn host_prebattle(&mut self, id: EntityId, mut state: &[u8]) {
        match schema::PrebattleState::read(&mut state) {
            Ok(state) => {
                info!(prebattle = %id, "Hosted a prebattle moved here");
                self.prebattles.insert(id, Prebattle::from_state(id, state));
                self.list_prebattle(id);
            }
            Err(e) => {
                warn!(prebattle = %id, "Failed to read a prebattle moved here: {e}");
                self.end_global(GlobalName::Prebattle(id));
            }
        }
    }

    /// A call to a global hosted here, read for its kind.
    fn cluster_global_call(&mut self, name: &str, mut data: &[u8]) {

        let read = match GlobalName::from_name(name) {
            Some(GlobalName::RandomQueue) => {
                schema::RandomQueueCluster::read(&mut data).map(|call| self.random_queue_call(call))
            }
            Some(GlobalName::Training) => {
                schema::TrainingCluster::read(&mut data).map(|call| self.training_call(call))
            }
            Some(GlobalName::Prebattle(id)) => {
                schema::PrebattleCluster::read(&mut data).map(|call| self.prebattle_call(id, call))
            }
            Some(GlobalName::Battle(id)) => {
                schema::BattleCluster::read(&mut data).map(|call| self.battle_call(id, call))
            }
            None => Err(invalid_data("Unknown global")),
        };

        if let Err(e) = read {
            warn!(name, "Failed to read a call to a global: {e}");
        }

    }

    /// The global of this name, hosted here, is over.
    fn end_global(&mut self, name: GlobalName) {
        if let Err(e) = self.app.remove_global(&name.to_string()) {
            warn!(%name, "Failed to end a global: {e}");
        }
    }

    /// Be told if the global of this name is lost, a player here having joined it, see
    /// [`Self::global_lost`]: it already may be.
    fn follow_joined(&mut self, name: GlobalName) {
        match self.app.follow_global(&name.to_string()) {
            Ok(true) => {}
            Ok(false) => self.global_lost(name),
            Err(e) => warn!(%name, "Failed to follow a global: {e}"),
        }
    }

    /// No longer be told if the global of this name is lost, unless it still matters here: a
    /// player here is in it, or the training list has it.
    fn unfollow_global(&mut self, name: GlobalName) {
        let listed = self.training.as_ref()
            .is_some_and(|training| matches!(name, GlobalName::Prebattle(id) if training.is_listed(id)));
        if !listed && self.players_in(name).is_empty() {
            self.app.unfollow_global(&name.to_string());
        }
    }

    /// The random queue is gone with its base app: its players here are out of it, their
    /// clients showing it, and may enter it again.
    fn random_queue_lost(&mut self) {
        for account_id in self.players_in(GlobalName::RandomQueue) {
            info!(%account_id, "Took a player out of the lost random queue");
            self.left_global(account_id, GlobalName::RandomQueue);
            self.kick_from_random_queue(account_id);
        }
    }

    /// The account ids of the players here in the global of this name, or away from it in a
    /// battle.
    fn players_in(&self, name: GlobalName) -> Vec<AccountId> {
        self.globals_joined.iter()
            .filter(|(_, joined)| joined.contains(&name))
            .map(|(&account_id, _)| account_id)
            .collect()
    }

    /// Show the player of this account id, if on its account here, that it is no longer in
    /// the queue.
    fn kick_from_random_queue(&mut self, account_id: AccountId) {

        let account = self.account_client(account_id).and_then(|client| self.accounts.get(&client).copied());
        let Some(account) = account else { return };

        let kicked = self.app.entity(account)
            .and_then(|mut account| account.onKickedFromQueue(RANDOM_QUEUE_TYPE));
        if let Err(e) = kicked {
            warn!(%account_id, "Failed to kick a player from the random queue: {e}");
        }

    }

    /// The prebattle of this id is gone, with its base app say: its players here are out of it,
    /// told why.
    fn prebattle_lost(&mut self, id: EntityId) {

        let name = GlobalName::Prebattle(id);
        for login_client in self.login_clients.values_mut() {
            login_client.globals_joined.retain(|joined_name| *joined_name != name);
        }

        for account_id in self.players_in(name) {
            info!(%account_id, prebattle = %id, "Took a player out of a lost prebattle");
            if let Err(e) = self.tell_prebattle_lost(account_id) {
                warn!(%account_id, "Failed to tell a player its prebattle is lost: {e}");
            }
            self.left_global(account_id, name);
        }

    }

    /// The other base apps took this one for dead, its lease in the database having ended: they
    /// took its players out of the queue and of the prebattles they host, so the players here are
    /// out of them. Its battles go on, their fighters being here.
    fn lease_lost(&mut self) {

        warn!("Took every player out of the queue and the prebattles: the others took this base app for dead");

        let joined = self.globals_joined.values()
            .chain(self.login_clients.values().map(|login_client| &login_client.globals_joined))
            .flatten()
            .copied()
            .collect::<HashSet<_>>();
        for name in joined {

            for account_id in self.players_in(name) {
                self.global_gone(name, account_id);
            }

            match name {
                GlobalName::RandomQueue => self.random_queue_lost(),
                GlobalName::Prebattle(id) => self.prebattle_lost(id),
                GlobalName::Training |
                GlobalName::Battle(_) => {}
            }

        }

    }

    /// Kick the player of this account id out of its prebattle, gone, on its client, if on
    /// its account, and tell it why, see [`PREBATTLE_LOST_TEXT`].
    fn tell_prebattle_lost(&mut self, account_id: AccountId) -> io::Result<()> {

        let Some(client) = self.account_client(account_id) else { return Ok(()) };
        let Some(&account) = self.accounts.get(&client) else { return Ok(()) };

        let mut courier = AccountCourier::new(&mut self.app);
        Prebattle::kick_from_lost(&mut courier, account_id)?;

        let notification = popup_notification("Training room lost", PREBATTLE_LOST_TEXT);
        self.app.entity(account)?.receiveNotification(notification)

    }

    /// Tell the database its status, see [`base::App::tell_status`].
    fn tell_status(&mut self) {

        let load = self.load_meter.load();
        let players = self.players.len() as u32;

        self.app.tell_status(BaseStatus {
            load,
            players,
            draining: self.draining(),
        });

    }

    // -- Draining --

    /// Take no more clients, keeping those it has: the login apps no longer choose it. Those in
    /// their garage go on as before, their battles on other base apps, but those still there after
    /// [`GARAGE_DRAIN_WAIT`] are kicked, see [`Self::kick_garage`]. Those leaving their battle are
    /// moved to other base apps, see [`Self::move_client`], as are its globals, see
    /// [`Self::move_globals`]. It stops once they all left, see [`Self::drained`].
    fn drain(&mut self) {

        self.draining_since = Some(Instant::now());
        info!(players = self.players.len(), "Started draining, on SIGTERM");
        self.tell_draining();

    }

    /// Whether it drains, see [`Self::drain`].
    fn draining(&self) -> bool {
        self.draining_since.is_some()
    }

    /// Whether it has been draining for so long.
    fn draining_for(&self, duration: Duration) -> bool {
        self.draining_since.is_some_and(|since| since.elapsed() >= duration)
    }

    /// Tell its players it drains, and how long they may stay: those in their garage with a
    /// notification, those in a battle in its chat, see [`Battle::tell_server_message`],
    /// or on their team's channel while it is made.
    fn tell_draining(&mut self) {

        let text = format!(
            "This server is being replaced. You can keep playing: your next battle will move you \
            to the new one. If you are still in your garage in {} minutes, you will have to log in again.",
            GARAGE_DRAIN_WAIT.as_secs() / 60,
        );
        let notification = popup_notification("Server being replaced", &text);

        for (client, &account) in &self.accounts {
            let res = self.app.entity(account)
                .and_then(|mut entity| entity.receiveNotification(notification.clone()));

            if let Err(e) = res {
                warn!(%client, "Failed to tell a client the server drains: {e}");
            }
        }

        for (client, battle_client) in &self.battle_clients {

            let res =
                if let Some(battle) = self.battles.get(&battle_client.battle) {
                    battle.tell_server_message(&mut self.app, *client, &text)
                } else if let Some(avatar) = battle_client.avatar {
                    ChatAction::battle_server_message(BattleChannel::Team, &text, false)
                        .send_to_avatar(&mut self.app, avatar)
                } else {
                    continue;
                };

            if let Err(e) = res {
                warn!(%client, "Failed to tell a client the server drains: {e}");
            }

        }

    }

    /// Kick the clients in their garage, but those moving for their battle, see
    /// [`KICKED_DRAINING`]: the client hangs when switched to another base app from its
    /// garage, resetting its entities, and logs off when switched without.
    fn kick_garage(&mut self) {

        let clients = self.accounts.keys()
            .copied()
            .filter(|&client| !self.app.is_moving_client(client))
            .collect::<Vec<_>>();

        for client in clients {
            self.kick_client(client, KICKED_DRAINING);
            info!(%client, "Kicked a client: draining");
        }

    }

    /// Move the random queue, the training global and the prebattles to other base apps,
    /// draining, their players staying where they are, see [`Self::move_global`]: those waiting
    /// for a battle of theirs to be placed, or for a prebattle to be created, are left for later.
    fn move_globals(&mut self) {

        if let Some(queue) = self.random_queue.as_ref().filter(|_| !self.is_launching(GlobalName::RandomQueue)) {
            let (state, empty) = (queue.state(), queue.is_empty());
            self.move_global(GlobalName::RandomQueue, &state, empty);
        }

        if let Some(training) = self.training.as_ref().filter(|training| !training.is_creating()) {
            let (state, empty) = (training.state(), training.is_empty());
            self.move_global(GlobalName::Training, &state, empty);
        }

        let ids = self.prebattles.keys().copied().collect::<Vec<_>>();
        for id in ids {
            let launching = self.is_launching(GlobalName::Prebattle(id));
            if let Some(state) = self.prebattles.get(&id).filter(|_| !launching).map(Prebattle::state) {
                self.move_global(GlobalName::Prebattle(id), &state, false);
            }
        }

    }

    /// Whether the global of this name, hosted here, waits for the base app of a battle it
    /// launched to answer.
    fn is_launching(&self, name: GlobalName) -> bool {
        self.launched_battles.values().any(|starter| starter.global() == name)
    }

    /// Ask another base app to host the global of this name, from this state, unless already
    /// asked. With no other to ask, it stays, to be moved again later, or is dropped if empty.
    fn move_global(&mut self, name: GlobalName, state: &impl SimpleCodec, empty: bool) {

        let global_name = name.to_string();
        if self.app.is_moving_global(&global_name) {
            return;
        }

        match self.app.move_global(&global_name, state) {
            Ok(true) => {}
            Ok(false) if empty => {
                self.forget_global(name);
                self.end_global(name);
                info!(%name, "Dropped an empty global: no other base app to host it");
            }
            Ok(false) => debug!(%name, "Kept a global: no other base app to host it"),
            Err(e) => warn!(%name, "Failed to move a global: {e}"),
        }

    }

    /// Whether it drains and has no client left, nor any logging in or switching to it, those it switched to
    /// another base app have their switch, and it no longer hosts any global, see
    /// [`Self::move_globals`], the other base apps having all it told them.
    fn drained(&self) -> bool {
        self.draining_for(LAST_LOGINS_WAIT)
            && self.players.is_empty()
            && self.logging_in.is_empty()
            && self.login_clients.is_empty()
            && self.gatherings.is_empty()
            && self.random_queue.is_none()
            && self.training.is_none()
            && self.prebattles.is_empty()
            && !self.app.switches_unacknowledged()
            && !self.app.calls_unacknowledged()
    }

    /// Move a client, handing it over, see [`Self::client_moved`]: a fighter to the base app
    /// of its battle, one leaving its battle to the least loaded base app, this one maybe.
    fn move_client(&mut self, client: ClientKey, fighter: Option<schema::BattleFighter>) {

        // Asked again each tick by a battle that is done, see `tick_battles`.
        if self.app.is_moving_client(client) {
            return;
        }

        let Some(player) = self.players.get(&client) else { return };
        let Some(garage) = self.garages.get(&client) else { return };

        let state = schema::ClientState {
            player: player.clone(),
            settings: self.settings.get(&client).cloned().unwrap_or_default(),
            garage: garage.clone(),
            globals_joined: self.globals_joined.get(&player.id).cloned().unwrap_or_default(),
            fighter,
            notice: self.notices.get(&player.id).cloned(),
        };
        let battle = fighter.map(|fighter| GlobalName::Battle(fighter.battle).to_string());

        match self.app.move_client(client, player.id, battle.as_deref(), &state) {
            Ok(true) => {}
            Ok(false) => self.client_moved(client, None),
            Err(e) => {
                warn!(%client, "Failed to move a client: {e}");
                self.client_moved(client, None);
            }
        }

    }

    /// A client is awaited by the base app at this address, or by none: handed over and
    /// switched to it, see [`Self::switch_handed_over`], its account first told its
    /// arena is created if it goes to fight, as the captured server did. Taken by none,
    /// a fighter stays, back from the battle for its globals, or out of the queue it came
    /// from, and one leaving its battle is kicked.
    fn client_moved(&mut self, client: ClientKey, base_app: Option<SocketAddrV4>) {

        let Some(player_id) = self.players.get(&client).map(|player| player.id) else { return };
        let account = self.accounts.get(&client).copied();

        if let Some(base_app) = base_app {

            if let Some(account) = account {
                if let Err(e) = self.app.entity(account).and_then(|mut account| account.onArenaCreated()) {
                    warn!(%client, "Failed to tell a client its arena is created: {e}");
                }
            }

            self.switch_handed_over(client, base_app);

        } else if account.is_some() {
            info!(%client, "Refused a client's battle: no base app hosts it");
            if self.globals_joined.contains_key(&player_id) {
                self.back_to_globals(player_id);
            } else {
                self.kick_from_random_queue(player_id);
            }
        } else {
            self.kick_client(client, KICKED_UNPLACED);
            info!(%client, "Kicked a client: no other base app took it");
        }

    }

    /// Switch a client to the base app at this address, which took it over, resetting
    /// its entities, the client logging off when switched without: forgotten, without
    /// telling its globals, its new base app keeping them.
    fn switch_handed_over(&mut self, client: ClientKey, base_app: SocketAddrV4) {

        if let Some(player) = self.players.remove(&client) {
            self.client_gone(player.id);
            self.globals_joined.remove(&player.id);
            self.notices.remove(&player.id);
            self.training_requests.take_after_leave(player.id);
        }
        self.forget(client);

        match self.app.switch_base_app(client, base_app, true) {
            Ok(()) => info!(%client, %base_app, "Switched a client to the base app taking it"),
            Err(e) => warn!(%client, "Failed to switch a client to the base app taking it: {e}"),
        }

    }

    // -- Its clients --

    /// A client logs in with this key, another base app having moved it here, or the login app
    /// having handed it over: its player is then read first, see [`Self::start_login`].
    fn log_in(&mut self, addr: SocketAddr, login_key: u32, attempt: u8) {

        if self.logging_in.contains_key(&login_key) {
            debug!(%addr, attempt, "Ignored a login: its client is already logging in");
            return;
        }

        let Some(client) = self.login_clients.remove(&login_key) else {
            self.start_login(addr, login_key, attempt);
            return;
        };

        // Its IP only: it may come from another port.
        if client.addr.ip() != addr.ip() {
            warn!(%addr, attempt, "Refused a login: invalid address");
            self.login_clients.insert(login_key, client);
            return;
        }

        // A client moved for its battle, see `fight`, gets its avatar once it
        // enables its entities, others their account.
        if let Some(fighter) = client.fighter {
            info!(%addr, attempt, name = %client.player.name, battle = fighter.battle, "Logged in for the battle");
            self.accept_fighter(addr, client, fighter);
        } else {
            info!(%addr, attempt, name = %client.player.name, "Logged in");
            self.kick(client.player.id);
            self.accept_login(addr, client);
        }

    }

    /// Start the login of a client that the login app handed over with this key, if it did: its
    /// player's other clients go first, those here now, and one on another base app before
    /// [`Self::account_hosted`].
    fn start_login(&mut self, addr: SocketAddr, login_key: u32, attempt: u8) {

        let login = match self.app.database().login_take(login_key, addr.ip()) {
            Ok(Some(login)) => login,
            Ok(None) => {
                warn!(%addr, attempt, "Refused a login: invalid key");
                return;
            }
            Err(e) => {
                warn!(%addr, attempt, "Failed to look for a client logging in: {e}");
                return;
            }
        };

        let player = match Player::read(&mut &login.data[..]) {
            Ok(player) if is_blowfish_key(&login.blowfish_key) => player,
            Ok(_) => {
                warn!(%addr, "Refused a login: invalid blowfish key");
                return;
            }
            Err(e) => {
                warn!(%addr, "Refused a login: failed to read its player: {e}");
                return;
            }
        };

        // Before the others go, for the account to stay here meanwhile.
        let account_id = player.id;
        if let Err(e) = self.app.host_account(account_id) {
            warn!(%addr, %account_id, "Refused a login: failed to tell the database it is here: {e}");
            return;
        }
        self.logged_in_again(account_id);

        info!(%addr, attempt, %account_id, name = player.name, "Started a login");
        self.logging_in.insert(login_key, LoggingInClient {
            addr,
            blowfish_key: Arc::from(login.blowfish_key),
            player,
            loading: false,
        });

    }

    /// No other base app uses this account any longer: read what is to be of its player logging in.
    fn account_hosted(&mut self, account_id: AccountId) {
        for (&login_key, client) in &mut self.logging_in {
            if client.player.id == account_id && !client.loading {
                client.loading = true;
                self.database_worker.load(login_key, account_id);
            }
        }
    }

    /// Handle what the database answered: accept the clients whose player is read, and leave the
    /// accounts whose last changes are written.
    fn database_answers(&mut self) {
        while let Some(answer) = self.database_worker.answer() {
            match answer {
                DatabaseAnswer::Loaded { login_key, loaded } => {
                    // None if its player logged in again meanwhile.
                    if let Some(client) = self.logging_in.remove(&login_key) {
                        self.end_login(client, loaded);
                    }
                }
                DatabaseAnswer::Finished { account_id, end: AccountEnd::Left } => {
                    self.app.leave_account(account_id);
                }
                DatabaseAnswer::Finished { account_id, end: AccountEnd::Released } => {
                    self.app.release_account(account_id);
                }
            }
        }
    }

    /// Accept a client that logged in, its player's settings and garage read, if they could be.
    fn end_login(&mut self, client: LoggingInClient, loaded: rusqlite::Result<(ClientSettings, Garage)>) {

        let (settings, garage) = match loaded {
            Ok(loaded) => loaded,
            Err(e) => {
                warn!(addr = %client.addr, account_id = %client.player.id, "Refused a login: failed to read its player: {e}");
                self.client_gone(client.player.id);
                return;
            }
        };

        info!(addr = %client.addr, name = %client.player.name, "Logged in");
        self.accept_login(client.addr, LoginClient {
            addr: client.addr,
            blowfish_key: client.blowfish_key,
            player: client.player,
            settings,
            garage,
            globals_joined: Vec::new(),
            fighter: None,
            notice: None,
            handed_at: Instant::now(),
        });

    }

    /// A client is moved here by another base app, or by this one, see [`Self::move_client`],
    /// its account called here already: it is awaited.
    fn client_hosted(&mut self, event: base::ClientHostedEvent) {
        if let Some(login_client) = login_client(event.addr.into(), event.blowfish_key, &event.state) {
            self.login_clients.insert(event.login_key, login_client);
        } else {
            self.app.leave_account(event.account_id);
        }
    }

    /// Accept the login of a client handed over: it gets the update
    /// frequency, plays as its player, and is in the globals it was.
    fn accept_login(&mut self, addr: SocketAddr, login_client: LoginClient) -> Option<ClientKey> {

        let client = match self.app.answer_login_success(addr, Arc::clone(&login_client.blowfish_key)) {
            Ok(Some(client)) => client,
            Ok(None) => {
                warn!(%addr, "Failed to accept a login: its client no longer waits for it");
                self.forget_login_client(login_client);
                return None;
            }
            Err(e) => {
                warn!(%addr, "Failed to accept a login: {e}");
                self.forget_login_client(login_client);
                return None;
            }
        };

        self.send_update_frequency(client);
        let joined = login_client.globals_joined;
        if !joined.is_empty() {
            self.globals_joined.insert(login_client.player.id, joined.clone());
        }
        if let Some(notice) = login_client.notice {
            self.notices.insert(login_client.player.id, notice);
        }
        self.settings.insert(client, login_client.settings);
        self.garages.insert(client, login_client.garage);
        self.players.insert(client, login_client.player);
        for name in joined {
            self.follow_joined(name);
        }
        Some(client)

    }

    /// Accept the login of a client moved here to fight this battle, in its vehicle,
    /// see [`Self::accept_login`]: it gets its avatar once it enables its entities.
    fn accept_fighter(&mut self, addr: SocketAddr, login_client: LoginClient, fighter: schema::BattleFighter) {

        let loadout = match self.vehicle_loadout(&login_client.garage, fighter.vehicle_id) {
            Ok(loadout) => loadout,
            Err(e) => {
                warn!(%addr, vehicle_id = fighter.vehicle_id, "Failed to read the vehicle: {e}");
                let notice = Some(FAILED_VEHICLE_TEXT.to_string());
                self.accept_login(addr, LoginClient { notice, ..login_client });
                return;
            }
        };

        if let Some(client) = self.accept_login(addr, login_client) {
            self.battle_clients.insert(client, BattleClient {
                battle: fighter.battle,
                loadout,
                avatar: None,
            });
        }

    }

    /// Tell a client just logged in the update frequency, right after the login reply, as
    /// the captured server did.
    fn send_update_frequency(&mut self, client: ClientKey) {
        let frequency = (1.0 / TICK.as_secs_f32()) as u8;
        if let Err(e) = self.app.update_frequency(client, frequency, UPDATE_FREQUENCY_UNKNOWN) {
            warn!(%client, "Failed to send the update frequency: {e}");
        }
    }

    /// Forget the clients handed over that never logged in: their account is no longer here, and the
    /// globals they were in that they are gone.
    fn forget_absent_clients(&mut self) {

        let absent = self.login_clients
            .extract_if(|_, login_client| login_client.handed_at.elapsed() >= LOGIN_WAIT)
            .map(|(_, login_client)| login_client)
            .collect::<Vec<_>>();

        for login_client in absent {
            info!(addr = %login_client.addr, name = %login_client.player.name, "Forgot a client: it never logged in");
            self.forget_login_client(login_client);
        }

    }

    /// Forget a client handed over that isn't to log in anymore, already out of those
    /// awaited: it is no longer here, nor in its globals.
    fn forget_login_client(&mut self, login_client: LoginClient) {
        self.client_gone(login_client.player.id);
        for name in login_client.globals_joined {
            self.global_gone(name, login_client.player.id);
        }
    }

    /// A client of this account is no longer here: the account is left once all it changed is
    /// written, for the next base app to read it.
    fn client_gone(&mut self, account_id: AccountId) {
        self.database_worker.finish(account_id, AccountEnd::Left);
    }

    /// The player of this account id logs in again from another client, on any base app of
    /// the cluster: the client it has here is kicked, or refused if it hasn't logged in to
    /// this base app yet.
    fn logged_in_again(&mut self, account_id: AccountId) {

        let replaced = self.login_clients
            .extract_if(|_, login_client| login_client.player.id == account_id)
            .map(|(_, login_client)| login_client)
            .collect::<Vec<_>>();
        for login_client in replaced {
            info!(addr = %login_client.addr, %account_id, "Forgot a client: its player logged in again");
            self.forget_login_client(login_client);
        }

        let logging_in = self.logging_in
            .extract_if(|_, client| client.player.id == account_id)
            .map(|(_, client)| client.addr)
            .collect::<Vec<_>>();
        for addr in logging_in {
            info!(%addr, %account_id, "Refused a login: its player logged in again");
            self.client_gone(account_id);
        }

        self.kick(account_id);

    }

    /// Kick the clients of the player of this account id, logging in again from another:
    /// told why, then forgotten.
    fn kick(&mut self, account_id: AccountId) {
        let kicked = self.players.iter()
            .filter(|(_, player)| player.id == account_id)
            .map(|(&client, _)| client)
            .collect::<Vec<_>>();
        for client in kicked {
            self.kick_client(client, KICKED_LOGGED_IN_AGAIN);
            info!(%client, %account_id, "Kicked a client: its player logged in again");
        }
    }

    /// Kick a client: told why, disconnected, then forgotten.
    fn kick_client(&mut self, client: ClientKey, reason: &str) {

        if let Err(e) = self.tell_kicked(client, reason) {
            warn!(%client, "Failed to tell a client it is kicked: {e}");
        }

        if let Err(e) = self.app.disconnect(client) {
            warn!(%client, "Failed to disconnect a client: {e}");
        }

        self.forget(client);

    }

    /// Tell a client it is kicked, and why, through its account or its avatar.
    fn tell_kicked(&mut self, client: ClientKey, reason: &str) -> io::Result<()> {
        let reason = reason.to_string();
        if let Some(&account) = self.accounts.get(&client) {
            self.app.entity(account)?.onKickedFromServer(reason, KICK_REASON_UNKNOWN, 0)?;
        } else if let Some(avatar) = self.battle_clients.get(&client).and_then(|battle| battle.avatar) {
            self.app.entity(avatar)?.onKickedFromServer(reason, KICK_REASON_UNKNOWN, 0)?;
        }
        Ok(())
    }

    /// Forget a client gone: its player, its account or its battle, and its globals, told that it
    /// is gone. One switched to another base app is no longer its player's then: its globals are
    /// told nothing.
    fn forget(&mut self, client: ClientKey) {

        if let Some(player) = self.players.remove(&client) {

            self.client_gone(player.id);
            self.training_requests.take_after_leave(player.id);
            self.enqueuing.remove(&player.id);
            self.notices.remove(&player.id);
            for name in self.globals_joined.remove(&player.id).unwrap_or_default() {
                self.global_gone(name, player.id);
                self.unfollow_global(name);
            }

        }

        self.settings.remove(&client);
        self.garages.remove(&client);
        self.accounts.remove(&client);
        self.quit_battle(client);
        self.battle_clients.remove(&client);
        self.training_requests.forget_lists(client);

    }

    /// The client of the player of this account id, on its account here.
    fn account_client(&self, account_id: AccountId) -> Option<ClientKey> {
        self.accounts.keys()
            .copied()
            .find(|client| self.players.get(client).is_some_and(|player| player.id == account_id))
    }

    // -- Accounts --

    /// Bring a client that enabled entities to its account, as the captured server did:
    /// the `schema::Account` entity, then `showGUI`.
    fn enter_account(&mut self, client: ClientKey) -> io::Result<()> {

        let Some(player) = self.players.get(&client) else { return Ok(()) };

        let id = player.id;
        let entity_id = account_entity_id(id);
        let data = self.account_data(player);
        let account = self.app.create_base_player_with_id::<schema::Account, _>(client, entity_id, data)?;
        self.accounts.insert(client, account);
        info!(%client, %account, "Created the account");

        self.app.entity(account)?.showGUI(show_gui_ctx(id))?;
        if let Some(notice) = self.notices.remove(&id) {
            self.app.entity(account)?.receiveNotification(popup_notification("Back in your garage", &notice))?;
        }
        self.back_to_globals(id);

        Ok(())

    }

    /// The first values of the properties of this player's account, as the client is
    /// given them.
    fn account_data(&self, player: &Player) -> schema::AccountData {
        schema::AccountData {
            name: player.name.clone(),
            incarnationID: ACCOUNT_SESSIONS,
            requiredVersion_2420: self.required_version.clone(),
            initialServerSettings: server_settings(),
        }
    }

    /// Answer a request of the client's account, see [`Self::account_request`]. One that
    /// fails is answered so, with why: the client waits for the answer of its commands,
    /// some of them holding its garage until then.
    fn answer_account_request(&mut self, client: ClientKey, account: EntityKey<schema::Account>, request: schema::AccountBase, name: &str) {

        let command = AccountCommand::of_request(&request);
        let Err(e) = self.account_request(client, account, request, name) else { return };
        warn!(%client, "Failed to answer {name}: {e}");

        let Some(command) = command else { return };
        if let Err(e) = self.refuse_command(account, command, &format!("The server failed to do this: {e}")) {
            warn!(%client, "Failed to refuse {name}: {e}");
        }

    }

    /// Answer a command of the client's account as failed, with why. A player asking for a
    /// change of its garage is told in its notification center too, as the client keeps
    /// some of these failures to itself.
    fn refuse_command(&mut self, account: EntityKey<schema::Account>, command: AccountCommand, why: &str) -> io::Result<()> {

        let mut account = self.app.entity(account)?;
        if command.request_id != REQUEST_ID_NO_RESPONSE {
            account.onCmdResponse(command.request_id, RES_FAILURE, why.to_string())?;
        }
        if GARAGE_COMMANDS.contains(&command.code) {
            account.receiveNotification(popup_notification("Not done", why))?;
        }

        Ok(())

    }

    /// A request of the client's account, its commands we don't know being refused, see
    /// [`Self::refuse_command`].
    fn account_request(&mut self, client: ClientKey, account: EntityKey<schema::Account>, request: schema::AccountBase, name: &str) -> io::Result<()> {
        match request {
            schema::AccountBase::DoCmdInt3 { cmd: CMD_REQ_SERVER_STATS, .. } => {
                let online = self.players.len() as u32;
                self.app.entity(account)?.receiveServerStats(schema::ServerStats { clusterCCU: online, regionCCU: online })?;
            }
            // `[revision, len, crc32]` of the client's cached shop.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_SYNC_SHOP, arg1: len, arg2: crc32, .. } => {
                if self.shop.is_cached(len, crc32) {
                    self.app.entity(account)?.onCmdResponse(request_id, RES_CACHE, String::new())?;
                } else {
                    let data = self.shop.data.clone();
                    self.stream(client, account, request_id, &data)?;
                }
            }
            // `[revision, crc32 of the cached data, 0]`: nothing new from the account's own
            // revision, the updates being sent as they happen, else a full sync, from
            // revision 0 or from one of another base app, a client switched from it, which
            // then asks again from the account's revision.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_SYNC_DATA, arg0: revision, .. } => {

                let current = self.players.get(&client)
                    .ok_or_else(|| invalid_data("Syncing the account of no player"))?
                    .revision;

                if revision == current {
                    let ext = pickle_dict([("prevRev", PickleValue::from(revision)), ("rev", PickleValue::from(current))]);
                    self.app.entity(account)?.onCmdResponseExt(request_id, RES_SUCCESS, String::new(), Pickle(ext))?;
                } else {
                    let settings = self.settings.get(&client).cloned().unwrap_or_default();
                    let garage = self.garage(client)?;
                    let data = account::compress(&garage.data(current, &settings, &self.shop))?;
                    self.stream(client, account, request_id, &data)?;
                }
                
            }
            // `[cache version, latest change time in cache, 0]`, answered with the
            // `(cache version, [(vehicle type, change time, dossier)])` changed since,
            // and there are no vehicle dossiers yet.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_SYNC_DOSSIERS, .. } => {
                let data = account::compress(&wgtk::pickle!((DOSSIERS_VERSION, [])))?;
                self.stream(client, account, request_id, &data)?;
            }
            schema::AccountBase::DoCmdIntArr {
                request_id,
                cmd: cmd @ (CMD_ADD_INT_USER_SETTINGS | CMD_DEL_INT_USER_SETTINGS),
                args,
            } => {
                let changes = ClientSettingChanges::of_command(cmd, &args)
                    .ok_or_else(|| invalid_data("Changing the settings with another command"))?;
                let diff = changes.to_value();
                self.change_settings(client, changes)?;
                self.update(client, account, [("intUserSettings", diff)])?;
                self.app.entity(account)?.onCmdResponse(request_id, RES_SUCCESS, String::new())?;
            }
            schema::AccountBase::DoCmdIntArr { request_id, cmd: CMD_BUY_VEHICLE, args } => {
                let command = AccountCommand { request_id, code: CMD_BUY_VEHICLE };
                self.buy_vehicle(client, account, command, &args)?;
            }
            schema::AccountBase::DoCmdInt3 { cmd: CMD_REQ_QUEUE_INFO, arg0: queue_type, .. }
                if queue_type == i64::from(RANDOM_QUEUE_TYPE) =>
            {
                let account_id = self.players.get(&client)
                    .ok_or_else(|| invalid_data("Asking the queue for no player"))?
                    .id;
                self.call_random_queue(schema::RandomQueueCluster::Info { account_id });
            }
            // `[queue type, vehicle inventory id, ...]`.
            schema::AccountBase::DoCmdIntArr { cmd: CMD_ENQUEUE_IN_BATTLE_QUEUE, args: queue_args, .. } => {
                let (Some(&queue_type), Some(&vehicle_id)) = (queue_args.first(), queue_args.get(1)) else {
                    return Err(invalid_data("Missing the queue type or the vehicle"));
                };
                if queue_type != i32::from(RANDOM_QUEUE_TYPE) {
                    let failure = QueueJoinFailure::QueueFailure;
                    self.app.entity(account)?.onEnqueueFailure(queue_type as u8, failure as u8, String::new())?;
                    info!(%client, queue_type, "Refused to enqueue a client: no such queue");
                } else {
                    self.enqueue_random(client, account, vehicle_id.into())?;
                }
            }
            schema::AccountBase::DoCmdInt { cmd: CMD_DEQUEUE_FROM_BATTLE_QUEUE, arg: queue_type, .. }
                if queue_type == i64::from(RANDOM_QUEUE_TYPE) =>
            {
                let account_id = self.players.get(&client)
                    .ok_or_else(|| invalid_data("Dequeuing no player"))?
                    .id;
                self.call_random_queue(schema::RandomQueueCluster::Dequeue { account_id });
            }
            // Only logged by the real server, but answered when asked.
            schema::AccountBase::DoCmdIntArrStrArr { request_id, cmd: CMD_LOG_CLIENT_XMPP_EVENTS, .. } => {
                if request_id != REQUEST_ID_NO_RESPONSE {
                    self.app.entity(account)?.onCmdResponse(request_id, RES_SUCCESS, String::new())?;
                }
            }
            schema::AccountBase::RequestToken { request_id, token_type } => {
                let id = self.players.get(&client)
                    .ok_or_else(|| invalid_data("Asking a token for no player"))?
                    .id;
                self.app.entity(account)?.onTokenReceived(request_id, token_type, token_data(token_type, id))?;
            }
            // The old chat's request for the player's contacts, which the client
            // awaits to show a prebattle's chat, see `garage::contact`.
            schema::AccountBase::ChatCommandFromClient { request_id, action: REQUEST_USERS_ROSTER_COMMAND, .. } => {
                contact::answer_users_roster(&mut self.app, account, request_id)?;
            }
            schema::AccountBase::ChatCommandFromClient { action, .. } => {
                debug!(%client, "Ignored a chat action: {action}");
            }
            schema::AccountBase::MessengerOnActionByClientChat2 { action_id, request_id, args } => {
                self.prebattle_chat(client, action_id, request_id, args);
            }
            // `[prebattle type, sort key, idle only, first, last]`.
            schema::AccountBase::DoCmdIntArr { request_id, cmd: CMD_REQ_PREBATTLES, args, .. } => {
                self.list_prebattles(client, request_id, &args);
            }
            // Refused on a map not played in training rooms, see `Self::training_map`.
            schema::AccountBase::AccountPrebattleCreateTraining { arena_type_id, round_length, opened, comment } => {
                if self.training_map(arena_type_id).is_some() {
                    let settings = PrebattleSettings {
                        arena_type_id,
                        round_length,
                        opened,
                        comment,
                        arena_voip: PrebattleArenaVoip::default(),
                    };
                    self.create_prebattle(client, settings)?;
                } else {
                    self.refuse_training_map(client, account, arena_type_id)?;
                    self.app.entity(account)?.onPrebattleJoinFailure(PrebattleJoinFailure::CannotCreate as u8)?;
                }
            }
            // `[prebattle id, cluster id, 0]`, never answered: the client is shown the
            // prebattle, or told why not.
            schema::AccountBase::DoCmdInt3 { cmd: CMD_PRB_JOIN, arg0: prebattle_id, .. } => {
                self.join_prebattle(client, EntityId(prebattle_id as u32))?;
            }
            // `[vehicle inventory id]`, the vehicle the client readies with in its room,
            // refused if it has none of that id, the observer's included: the client
            // then shows its error, and turns its spectator switch back off.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_READY, arg0: vehicle_id, .. } => {
                let vehicle_descr = self.garage(client)?.vehicle(vehicle_id).map(|vehicle| vehicle.descr.encode());
                if let Some(vehicle_descr) = vehicle_descr {
                    let command = PrebattleCommand::Ready { vehicle_id, vehicle_descr };
                    self.prebattle_command(client, account, request_id, command)?;
                } else {
                    info!(%client, vehicle_id, "Refused readying in a prebattle: no such vehicle");
                    self.app.entity(account)?.onCmdResponse(request_id, RES_FAILURE, String::new())?;
                }
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_NOT_READY, .. } => {
                self.prebattle_command(client, account, request_id, PrebattleCommand::NotReady)?;
            }
            // `[member's account id, roster, group]`.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_ASSIGN, arg0: member, arg1: roster, .. } => {
                let roster = PrebattleRoster::from_wire(roster)
                    .ok_or_else(|| invalid_data("Assigning to no such roster"))?;
                let command = PrebattleCommand::Assign { member: EntityId(member as u32), roster };
                self.prebattle_command(client, account, request_id, command)?;
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_SWAP_TEAM, .. } => {
                self.prebattle_command(client, account, request_id, PrebattleCommand::SwapTeams)?;
            }
            // `[team, forced, 0]`.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_TEAM_READY, arg0: team, .. } => {
                let team = Team::from_wire(team).ok_or_else(|| invalid_data("Setting no such team ready"))?;
                self.prebattle_command(client, account, request_id, PrebattleCommand::TeamReady { team })?;
            }
            // `[team, 0, 0]`.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_TEAM_NOT_READY, arg0: team, .. } => {
                let team = Team::from_wire(team).ok_or_else(|| invalid_data("Setting no such team not ready"))?;
                self.prebattle_command(client, account, request_id, PrebattleCommand::TeamNotReady { team })?;
            }
            // `[member's account id]`.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_KICK, arg0: member, .. } => {
                let command = PrebattleCommand::Kick { member: EntityId(member as u32) };
                self.prebattle_command(client, account, request_id, command)?;
            }
            // `[arena type id]`, refused on a map not played in training rooms, see
            // `Self::training_map`.
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_CH_ARENA, arg0: arena_type_id, .. } => {
                let arena_type_id = arena_type_id as i32;
                if self.training_map(arena_type_id).is_some() {
                    let change = PrebattleSettingChange::Arena { arena_type_id };
                    self.prebattle_command(client, account, request_id, PrebattleCommand::ChangeSetting { change })?;
                } else {
                    self.refuse_training_map(client, account, arena_type_id)?;
                    self.app.entity(account)?.onCmdResponse(request_id, RES_FAILURE, String::new())?;
                }
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_CH_ROUND, arg0: round_length, .. } => {
                let change = PrebattleSettingChange::RoundLength { round_length: round_length as i32 };
                self.prebattle_command(client, account, request_id, PrebattleCommand::ChangeSetting { change })?;
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_OPEN, arg0: opened, .. } => {
                let change = PrebattleSettingChange::Opened { opened: opened != 0 };
                self.prebattle_command(client, account, request_id, PrebattleCommand::ChangeSetting { change })?;
            }
            schema::AccountBase::DoCmdStr { request_id, cmd: CMD_PRB_CH_COMMENT, arg: comment } => {
                let change = PrebattleSettingChange::Comment { comment };
                self.prebattle_command(client, account, request_id, PrebattleCommand::ChangeSetting { change })?;
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_CH_ARENAVOIP, arg0: arena_voip, .. } => {
                let arena_voip = PrebattleArenaVoip::from_wire(arena_voip)
                    .ok_or_else(|| invalid_data("Choosing no such voice channels"))?;
                let change = PrebattleSettingChange::ArenaVoip { arena_voip };
                self.prebattle_command(client, account, request_id, PrebattleCommand::ChangeSetting { change })?;
            }
            schema::AccountBase::DoCmdInt3 { request_id, cmd: CMD_PRB_LEAVE, .. } => {
                self.app.entity(account)?.onCmdResponse(request_id, RES_SUCCESS, String::new())?;
                self.leave_prebattle(client);
            }
            // Accepted without effect, as nothing depends on them yet.
            schema::AccountBase::DoCmdInt2 { request_id, cmd: CMD_SET_ACTIVE_VEH_SEASON, .. }
            | schema::AccountBase::DoCmdStr { request_id, cmd: CMD_RESET_SESSION_STAT, .. } => {
                self.app.entity(account)?.onCmdResponse(request_id, RES_SUCCESS, String::new())?;
            }
            request => {
                if let Some(command) = AccountCommand::of_request(&request) {
                    let command_name = command_name(command.code).unwrap_or("unknown command");
                    info!(%client, code = command.code, "Refused a command: not supported, {command_name}");
                    self.refuse_command(account, command, &format!("This server can't do this yet ({command_name})"))?;
                } else {
                    warn!(%client, "Left a request unanswered: {name}");
                }
            }
        }
        Ok(())
    }

    /// Answer an account command with a stream of its data, zlib-compressed.
    fn stream(&mut self, client: ClientKey, account: EntityKey<schema::Account>, request_id: i16, data: &[u8]) -> io::Result<()> {
        self.app.entity(account)?.onCmdResponse(request_id, RES_STREAM, String::new())?;
        self.app.push_resource(client, request_id as u16, account::resource_description(data), data)
    }

    /// Update the client's account data with the given sections, to its next revision.
    fn update(&mut self, client: ClientKey, account: EntityKey<schema::Account>, diff: impl IntoIterator<Item = (&'static str, PickleValue)>) -> io::Result<()> {
        let player = self.players.get_mut(&client)
            .ok_or_else(|| invalid_data("Updating the account of no player"))?;
        let prev_rev = player.revision;
        player.revision += 1;
        let revs = [("prevRev", PickleValue::from(prev_rev)), ("rev", PickleValue::from(player.revision))];
        self.app.entity(account)?.update(Pickle(pickle_dict(diff.into_iter().chain(revs))))
    }

    /// The garage of the client.
    fn garage(&self, client: ClientKey) -> io::Result<&Garage> {
        self.garages.get(&client).ok_or_else(|| invalid_data("Reading the garage of no player"))
    }

    /// The client buys a vehicle, see [`VehiclePurchase::from_args`], kept in the database.
    /// Its crew, fully trained, and its shells always come with it, though it only pays for
    /// those it asked: it can't get them on their own yet.
    fn buy_vehicle(&mut self, client: ClientKey, account: EntityKey<schema::Account>, command: AccountCommand, args: &[i32]) -> io::Result<()> {

        let purchase = VehiclePurchase::from_args(args)
            .ok_or_else(|| invalid_data("Buying no vehicle"))?;

        let account_id = self.players.get(&client)
            .ok_or_else(|| invalid_data("Buying a vehicle for no player"))?
            .id;
        if let Some(refusal) = self.purchase_refusal(client, &purchase)? {
            info!(%client, vehicle = purchase.vehicle_descr.to_int(), "Refused to sell a vehicle: {refusal}");
            return self.refuse_command(account, command, refusal);
        }

        let vehicle_def = VehicleDef::load_by_id(&self.fs, purchase.vehicle_descr.nation, purchase.vehicle_descr.id)?;
        let price = self.shop.vehicle_price(&purchase, &vehicle_def)
            .ok_or_else(|| invalid_data("this vehicle has no price in credits or gold"))?;

        let garage = self.garages.get_mut(&client)
            .ok_or_else(|| invalid_data("Buying a vehicle for no garage"))?;
        if !garage.money.covers(price) {
            info!(%client, ?price, "Refused to sell a vehicle: not enough money, {}", vehicle_def.name);
            return self.refuse_command(account, command, "You don't have enough money for this vehicle");
        }

        let delivered = DeliveredVehicle::new(&self.fs, &vehicle_def, garage.next_tankman_id())?;
        let vehicle_id = garage.buy(delivered.clone(), price);
        let diff = garage.bought_value(vehicle_id);

        self.database_worker.buy_vehicle(account_id, vehicle_id, delivered, price);
        info!(%client, %account_id, vehicle_id, ?price, "Sold a vehicle: {}", vehicle_def.name);

        self.update(client, account, diff)?;
        if command.request_id != REQUEST_ID_NO_RESPONSE {
            self.app.entity(account)?.onCmdResponse(command.request_id, RES_SUCCESS, String::new())?;
        }

        Ok(())

    }

    /// Why the client can't buy this vehicle, its price aside, if it can't.
    fn purchase_refusal(&self, client: ClientKey, purchase: &VehiclePurchase) -> io::Result<Option<&'static str>> {

        // Handed over already, its garage there wouldn't have the vehicle.
        let leaving = self.app.is_moving_client(client);

        let garage = self.garage(client)?;
        Ok(if leaving {
            Some("Your battle is starting")
        } else if purchase.rented {
            Some("Vehicles can't be rented on this server")
        } else if self.shop.vehicle_class(purchase.vehicle_descr).is_none() {
            Some("This vehicle isn't sold")
        } else if garage.has_vehicle(purchase.vehicle_descr) {
            Some("You already have this vehicle")
        } else if garage.is_full() {
            Some("Your garage is full")
        } else {
            None
        })

    }

    /// Make these changes to the client's settings, kept in the database. The client isn't
    /// told.
    fn change_settings(&mut self, client: ClientKey, changes: ClientSettingChanges) -> io::Result<()> {

        let account_id = self.players.get(&client)
            .ok_or_else(|| invalid_data("Changing the settings of no player"))?
            .id;

        self.settings.entry(client).or_default().change(&changes)?;
        self.database_worker.change_settings(account_id, changes);
        Ok(())

    }

    /// Answer a command the client gives from its battle: only the changes of its settings,
    /// others are refused.
    fn avatar_command(&mut self, client: ClientKey, avatar: EntityKey<schema::Avatar>, request_id: i16, code: i16, args: &[i32]) -> io::Result<()> {

        let refusal = match ClientSettingChanges::of_command(code, args) {
            Some(changes) => {
                let diff = changes.to_value();
                match self.change_settings(client, changes) {
                    Ok(()) => {
                        self.app.entity(avatar)?.update(Pickle(pickle_dict([("intUserSettings", diff)])))?;
                        None
                    }
                    Err(e) => Some(format!("The server failed to do this: {e}")),
                }
            }
            None => Some("This server can't do this yet from a battle".to_string()),
        };

        if let Some(refusal) = &refusal {
            info!(%client, code, "Refused a command from a battle: {refusal}");
        }

        if request_id != REQUEST_ID_NO_RESPONSE {
            let result = if refusal.is_none() { RES_SUCCESS } else { RES_FAILURE };
            self.app.entity(avatar)?.onCmdResponse(request_id, result, refusal.unwrap_or_default())?;
        }

        Ok(())

    }

    // -- The random queue --

    /// Launch the next battle due for the players in the random queue, if hosting it, placed
    /// on the least loaded base app, see [`RandomQueue::is_battle_due`]: one a tick, those
    /// left waiting getting theirs the next ones.
    fn tick_random_queue(&mut self) {

        // Draining, it moves instead, its players launched from there.
        if self.draining() {
            return;
        }

        let Some(queue) = &mut self.random_queue else { return };
        if !queue.is_battle_due(&self.random_queue_options) {
            return;
        }

        let id = OsRng.next_u32();
        let fighters = queue.launch(id, &self.random_queue_options) as u32;
        let map = self.maps.draw(MapModes::RANDOM);
        let placement = schema::BattlePlacement {
            arena_type_id: self.maps.def(map).type_id,
            gameplay: ArenaGameplay::Ctf,
            lineup: schema::PlacedLineup::Queue,
            bonus_type: ArenaBonusType::Regular,
            gui_type: ArenaGuiType::Random,
            fighters,
        };

        info!(battle = id, fighters, "Launched a battle on {}", self.maps.def(map).name);
        self.place_battle(id, placement, BattleStarter::RandomQueue);

    }

    /// Have the client's player enter the random queue, to fight in its vehicle of this
    /// inventory id: the queue answers it, see [`Self::random_queue_call`].
    fn enqueue_random(&mut self, client: ClientKey, account: EntityKey<schema::Account>, vehicle_id: i64) -> io::Result<()> {

        let account_id = self.players.get(&client)
            .ok_or_else(|| invalid_data("Enqueuing no player"))?
            .id;
        let vehicle_class = self.garage(client)?
            .vehicle(vehicle_id)
            .and_then(|vehicle| self.shop.vehicle_class(vehicle.descr.int_descr()));

        let Some(vehicle_class) = vehicle_class else {
            info!(%client, vehicle_id, "Refused to enqueue a client: no such vehicle");
            let failure = QueueJoinFailure::QueueFailure as u8;
            return self.app.entity(account)?.onEnqueueFailure(RANDOM_QUEUE_TYPE, failure, "No such vehicle".to_string());
        };

        self.enqueuing.insert(account_id, Instant::now());
        self.call_random_queue(schema::RandomQueueCluster::Enqueue { account_id, vehicle_id, vehicle_class });
        Ok(())

    }

    /// Refuse the players whose entry in the random queue wasn't answered for
    /// [`ENQUEUE_WAIT`]: the queue is told they are gone, so that a late entry is undone.
    fn refuse_unanswered_enqueues(&mut self) {

        let unanswered = self.enqueuing
            .extract_if(|_, since| since.elapsed() >= ENQUEUE_WAIT)
            .map(|(account_id, _)| account_id)
            .collect::<Vec<_>>();

        for account_id in unanswered {

            info!(%account_id, "Refused to enqueue a player: the random queue didn't answer");
            self.call_random_queue(schema::RandomQueueCluster::Gone { account_id });

            let failure = QueueJoinFailure::QueueFailure as u8;
            let mut courier = AccountCourier::new(&mut self.app);
            if let Err(e) = courier.call([account_id], |account| account.onEnqueueFailure(RANDOM_QUEUE_TYPE, failure, String::new())) {
                warn!(%account_id, "Failed to refuse to enqueue a player: {e}");
            }

        }

    }

    /// Call the random queue global, wherever it is.
    fn call_random_queue(&mut self, call: schema::RandomQueueCluster) {
        if let Err(e) = self.app.call_global(&GlobalName::RandomQueue.to_string(), &call) {
            warn!(?call, "Failed to call the random queue: {e}");
        }
    }

    /// A call to the random queue global, if it hosts it, see [`RandomQueue`]: the player
    /// is answered, and its base app told it entered or left it, see
    /// [`schema::AccountCluster::Joined`].
    fn random_queue_call(&mut self, call: schema::RandomQueueCluster) {

        let Some(queue) = &mut self.random_queue else {
            debug!("Ignored a call to the random queue global: not hosted here");
            return;
        };

        let mut courier = AccountCourier::new(&mut self.app);
        let answered = match call {
            schema::RandomQueueCluster::Enqueue { account_id, vehicle_id, vehicle_class } => {
                queue.enqueue(account_id, vehicle_id, vehicle_class);
                info!(%account_id, vehicle_id, queued = queue.len(), "Enqueued a player");
                courier.tell(account_id, schema::AccountCluster::Joined { global: GlobalName::RandomQueue });
                courier.call([account_id], |account| account.onEnqueued(RANDOM_QUEUE_TYPE))
            }
            schema::RandomQueueCluster::Dequeue { account_id } => {
                queue.dequeue(account_id);
                info!(%account_id, queued = queue.len(), "Dequeued a player");
                courier.tell(account_id, schema::AccountCluster::Left { global: GlobalName::RandomQueue });
                courier.call([account_id], |account| account.onDequeued(RANDOM_QUEUE_TYPE))
            }
            schema::RandomQueueCluster::Info { account_id } => {
                courier.call([account_id], |account| account.receiveQueueInfo(queue.info()))
            }
            schema::RandomQueueCluster::Gone { account_id } => {
                queue.dequeue(account_id);
                info!(%account_id, queued = queue.len(), "Dequeued a player gone");
                Ok(())
            }
            schema::RandomQueueCluster::BattlePlaced { battle, placed } => {
                self.battle_placed(battle, placed);
                Ok(())
            }
        };

        if let Err(e) = answered {
            warn!("Failed to answer a call to the random queue: {e}");
        }

    }

    // -- Battles --

    /// End a tick: make the battles due, tick every battle, see [`Battle::tick`], send
    /// the clients of those done back to their garage, see [`Self::leave_battle`], which
    /// ends them, then give the clients what changed.
    fn tick_battles(&mut self) {

        self.make_battles();
        for battle in self.battles.values_mut() {
            battle.tick(&mut self.app);
        }

        let done = self.battles.values()
            .filter(|battle| battle.is_done())
            .flat_map(Battle::clients)
            .collect::<Vec<_>>();
        for client in done {
            self.leave_battle(client);
        }

        self.app.end_tick();

    }

    /// Make the battles due, see [`Gathering::due`], with the maps' spaces loaded since
    /// last time: each in a space of its own with the map, see [`Battle::new`].
    fn make_battles(&mut self) {

        self.maps.join_loaded_spaces();

        let due: Vec<u32> = self.gatherings.iter()
            .filter(|(_, gathering)| gathering.due(self.maps.is_space_loading(gathering.map, gathering.gameplay)))
            .map(|(&id, _)| id)
            .collect();

        for id in due {
            
            let Some(gathering) = self.gatherings.remove(&id) else { continue };
            if gathering.arrivals.is_empty() {
                warn!(battle = id, expected = gathering.expected, "Dropped a battle: none of its clients entered it");
                self.end_global(GlobalName::Battle(id));
                continue;
            }
            
            let clients = gathering.arrivals.iter()
                .map(|arrival| arrival.client)
                .collect::<Vec<_>>();

            let made = self.make_battle(
                id,
                gathering.map,
                gathering.gameplay,
                gathering.arrivals,
                gathering.lineup,
                gathering.bonus_type,
            );
            if let Err(e) = made {
                warn!(battle = id, "Failed to make a battle: {e}");
                self.end_global(GlobalName::Battle(id));
                for client in clients {
                    self.send_back(client, FAILED_BATTLE_TEXT);
                }
            }

        }

    }

    /// Make a battle for these clients, in a space of its own with its map of
    /// [`Self::maps`], its space of this gameplay loaded, with this lineup, of this bonus
    /// type.
    fn make_battle(
        &mut self,
        id: u32,
        map: MapId,
        gameplay: ArenaGameplay,
        arrivals: Vec<Arrival>,
        lineup: Lineup,
        bonus_type: ArenaBonusType,
    ) -> io::Result<()> {

        let map_space = self.maps.space(map, gameplay)
            .ok_or_else(|| invalid_data("its map's space failed to load"))?;
        let map_def = self.maps.def(map);

        // No `SetCellAppExtAddress`, which the captured server sends: given one, the
        // client opens a direct connection to the cell app and waits for a cell login we
        // can't answer yet, holding back its cell traffic. Without one, everything
        // comes through this base app. No arena updates either, which the client
        // defaults to, see the capture.
        let space = self.app.create_space();
        for data in space_properties(space.id()) {
            self.app.set_space_property(space, data)?;
        }
        
        let SocketAddr::V4(entry_id) = self.app.addr()? else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "base app not on IPv4"));
        };

        self.app.add_space_geometry_mapping(space, entry_id, &map_def.geometry)?;

        let setup = BattleSetup {
            map: self.maps.map(map),
            space: map_space,
            options: self.battle_options.clone(),
            lineup,
            bonus_type,
        };

        let clients = arrivals.len();
        let battle = Battle::new(&mut self.app, setup, space, id, arrivals)?;
        self.battles.insert(id, battle);
        info!(battle = id, clients, %space, "Made a battle: {}", map_def.geometry);
        Ok(())

    }

    /// Leave the client's battle, as the captured server does: switch it to a base app
    /// again, the least loaded one, where it logs in back to its account, see
    /// [`Self::move_client`].
    fn leave_battle(&mut self, client: ClientKey) {
        self.move_client(client, None);
    }

    /// Send a client back to its account, its battle not to be, told why once there.
    fn send_back(&mut self, client: ClientKey, why: &str) {
        if let Some(player) = self.players.get(&client) {
            self.notices.insert(player.id, why.to_string());
        }
        self.leave_battle(client);
    }

    /// Bring a client that reconnected for its battle to its avatar.
    fn enter_battle(&mut self, client: ClientKey) -> io::Result<()> {

        let Some(player) = self.players.get(&client).cloned() else { return Ok(()) };

        // Its battle's map and kind, those of a random battle on a drawn map if it was
        // made already, which sends it back to its account, see [`Self::gather`].
        let gathering = self.battle_clients.get(&client)
            .and_then(|battle_client| self.gatherings.get(&battle_client.battle));
        let map = gathering.map_or_else(|| self.maps.draw(MapModes::RANDOM), |gathering| gathering.map);
        let bonus_type = gathering.map_or(ArenaBonusType::Regular, |gathering| gathering.bonus_type);
        let gui_type = gathering.map_or(ArenaGuiType::Random, |gathering| gathering.gui_type);
        let data = avatar_data(player.name.clone(), self.maps.def(map).type_id, bonus_type, gui_type);
        let avatar = self.app.create_base_player::<schema::Avatar, _>(client, data)?;
        if let Some(battle) = self.battle_clients.get_mut(&client) {
            battle.avatar = Some(avatar);
        }
        info!(%client, %avatar, "Created the avatar");

        // Then its cell side, once its battle is made, see [`Self::gather`].
        self.gather(client, avatar, player)

    }

    /// A client switched into a battle entered it, with its avatar: the battle gathers it,
    /// and is made once due, see [`Self::make_battles`]. One coming after its battle was
    /// made is sent back to its account.
    fn gather(&mut self, client: ClientKey, avatar: EntityKey<schema::Avatar>, player: Player) -> io::Result<()> {

        let Some(battle_client) = self.battle_clients.get(&client) else { return Ok(()) };
        let id = battle_client.battle;
        let loadout = battle_client.loadout.clone();
        let Some(gathering) = self.gatherings.get_mut(&id) else {
            warn!(%client, battle = id, "Sent a client back: its battle was made without it");
            self.send_back(client, MISSED_BATTLE_TEXT);
            return Ok(());
        };
        gathering.arrivals.push(Arrival {
            client,
            avatar,
            player,
            loadout,
        });
        info!(%client, battle = id, entered = gathering.arrivals.len(), expected = gathering.expected, "Gathered a client for its battle");
        self.make_battles();
        Ok(())

    }

    /// A client of a battle is ready, see [`Battle::ready`].
    fn client_ready(&mut self, client: ClientKey) -> io::Result<()> {
        let Some(battle) = self.battle_clients.get(&client).and_then(|c| self.battles.get_mut(&c.battle)) else { return Ok(()) };
        battle.ready(&mut self.app, client)
    }

    /// A chat action of the client in its battle, see `Battle::chat`.
    fn battle_chat(&mut self, client: ClientKey, action_id: i16, request_id: u16, args: schema::ChatArgs) -> io::Result<()> {
        let Some(battle) = self.battle_clients.get(&client).and_then(|c| self.battles.get_mut(&c.battle)) else { return Ok(()) };
        battle.chat(&mut self.app, client, action_id, request_id, args)
    }

    /// The client called a cell method.
    fn cell_method(&mut self, client: ClientKey, entity: EntityKey<AnyEntity>, call: &MethodCall) {
        let Some(battle) = self.battle_clients.get(&client).and_then(|c| self.battles.get_mut(&c.battle)) else {
            debug!(%client, %entity, "Ignored a cell method call out of a battle: {call:?}");
            return;
        };
        if let Some((_, call)) = self.app.decode::<schema::AvatarCell>(entity, call) {
            battle.avatar_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode::<schema::VehicleCell>(entity, call) {
            battle.vehicle_call(&mut self.app, client, call);
        } else {
            debug!(%client, %entity, "Ignored a cell method call: {call:?}");
        }
    }

    /// An entity of its battle was created on the client.
    fn entity_entered(&mut self, client: ClientKey, entity: EntityKey<AnyEntity>) {
        let Some(battle) = self.battle_clients.get(&client).and_then(|c| self.battles.get_mut(&c.battle)) else { return };
        if let Err(e) = battle.entity_entered(&mut self.app, client, entity) {
            warn!(%client, "Failed to drive the vehicle: {e}");
        }
    }

    /// The client called a cell method of one of its vehicle's components.
    fn component_method(&mut self, client: ClientKey, component: ComponentKey<AnyComponent>, call: &MethodCall) {
        let Some(battle) = self.battle_clients.get(&client).and_then(|c| self.battles.get_mut(&c.battle)) else {
            debug!(%client, ?component, "Ignored a component's cell method call out of a battle: {call:?}");
            return;
        };
        if let Some((_, call)) = self.app.decode_component::<schema::AutoShootGunControllerCell>(component, call) {
            battle.auto_shoot_call(client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::RocketAccelerationControllerCell>(component, call) {
            battle.rocket_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::StagedJetBoostersControllerCell>(component, call) {
            battle.staged_rocket_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::RechargeableNitroControllerCell>(component, call) {
            battle.nitro_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::PillboxSiegeComponentCell>(component, call) {
            battle.pillbox_siege_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::SightPointerComponentCell>(component, call) {
            battle.scanner_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::TargetDesignatorControllerCell>(component, call) {
            battle.designator_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::ChargeShotComponentCell>(component, call) {
            battle.charge_shot_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::AutoreloaderSurgeControllerCell>(component, call) {
            battle.auto_reload_surge_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::PropellantGunControllerCell>(component, call) {
            battle.propellant_gun_call(client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::AuxiliaryRocketLauncherComponentCell>(component, call) {
            battle.rocket_launcher_call(&mut self.app, client, call);
        } else if let Some((_, call)) = self.app.decode_component::<schema::SupportWeaponComponentCell>(component, call) {
            battle.support_weapon_call(&mut self.app, client, call);
        } else {
            debug!(%client, ?component, "Ignored a component's cell method call: {call:?}");
        }
    }

    /// The base app of the battle of this id, launched here, answered: each fighter's is
    /// told to switch it there, see [`schema::AccountCluster::Fight`], its prebattle that they are
    /// away in it. Placed nowhere, the queue's fighters wait for another one, a prebattle's
    /// teams are not ready.
    fn battle_placed(&mut self, battle: u32, placed: bool) {

        let Some(starter) = self.launched_battles.remove(&battle) else {
            debug!(battle, placed, "Ignored the answer of a battle: not launched here");
            return;
        };

        self.unfollow_global(GlobalName::Battle(battle));
        if !placed {
            info!(battle, "Refused a battle: no base app hosts it");
        }

        match starter {
            BattleStarter::RandomQueue => {

                let Some(queue) = &mut self.random_queue else { return };
                if placed {
                    let fighters = queue.take_fighters(battle);
                    self.send_fighters(battle, fighters);
                } else {
                    queue.battle_refused(battle);
                }

            }
            BattleStarter::Prebattle { id, fighters } => {

                if placed {
                    self.send_fighters(battle, fighters.iter().map(|(&account_id, &vehicle_id)| (account_id, vehicle_id)));
                }

                let Some(prebattle) = self.prebattles.get_mut(&id) else { return };
                let mut courier = AccountCourier::new(&mut self.app);
                let told =
                    if placed {
                        prebattle.battle_started(&mut courier, |account_id| fighters.contains_key(&account_id))
                    } else {
                        prebattle.tell_server_message(&mut courier, UNPLACED_BATTLE_TEXT, true)
                            .and_then(|()| prebattle.battle_refused(&mut courier))
                    };

                if let Err(e) = told {
                    warn!(battle, placed, "Failed to tell a prebattle of its battle: {e}");
                }

            }
        }

    }

    /// Have the base apps of these players switch them to the battle of this id, placed,
    /// each given as its account id and the inventory id of its vehicle.
    fn send_fighters(&mut self, battle: u32, fighters: impl IntoIterator<Item = (AccountId, i64)>) {

        let mut courier = AccountCourier::new(&mut self.app);
        let mut sent = 0;
        for (account_id, vehicle_id) in fighters {
            courier.tell(account_id, schema::AccountCluster::Fight { battle, vehicle_id });
            sent += 1;
        }

        info!(battle, fighters = sent, "Placed a battle");

    }

    /// The player of this account id fights the battle of this id in its vehicle of this
    /// inventory id, if on its account here: moved to the battle's base app, see
    /// [`Self::move_client`]. It is out of the queue, if it comes from it.
    fn fight(&mut self, account_id: AccountId, battle: u32, vehicle_id: i64) {
        self.left_global(account_id, GlobalName::RandomQueue);
        if let Some(client) = self.account_client(account_id) {
            self.move_client(client, Some(schema::BattleFighter { battle, vehicle_id }));
        } else {
            debug!(%account_id, battle, "Ignored a fight: its player isn't on its account here");
        }
    }

    /// The configuration of the vehicle of the given inventory id: its descriptor, crew
    /// and setups from the account, the rest from the game's definitions.
    fn vehicle_loadout(&self, garage: &Garage, vehicle_id: i64) -> io::Result<VehicleLoadout> {
        let vehicle = garage.vehicle(vehicle_id).ok_or_else(|| invalid_data("no such vehicle"))?;
        let def = VehicleDef::load_by_id(&self.fs, vehicle.descr.nation, vehicle.descr.type_id)?;
        info!(vehicle_id, "Read the battle vehicle: {}, {} health", def.name, def.max_health);
        let ammo = def.default_ammo().into_iter().map(|(cd, count)| (cd.to_int(), count)).collect();
        Ok(VehicleLoadout {
            descr: vehicle.descr.encode(),
            class: def.class,
            max_health: def.max_health,
            crew: garage.crew_descrs(vehicle).map(TankmanDescr::encode).collect(),
            setups: vehicle.setups(),
            setup_indexes: wgtk::pickle!({}),
            mobility_def: def.mobility_def,
            ammo,
            shot_defs: def.shot_defs,
            aiming_def: def.aiming_def,
            magazine_def: def.magazine_def,
            type_descr: vehicle.descr.int_descr(),
            gun_prefab: def.gun_prefab,
            vision_def: def.vision_def,
            collision: def.collision,
            siege_def: def.siege_def,
            rocket_acceleration_def: def.rocket_acceleration_def,
            rechargeable_nitro_def: def.rechargeable_nitro_def,
            battle_fury_def: def.battle_fury_def,
            secondary_gun_def: def.secondary_gun_def,
            sight_pointer_def: def.sight_pointer_def,
            target_designator_def: def.target_designator_def,
        })
    }

    /// Take a client out of its battle, or of the one gathering it, see [`Battle::leave`]:
    /// a battle left without clients is gone, with its space, its map's space unloaded
    /// unless kept, see [`MapRegistry::unload_unused_spaces`].
    fn quit_battle(&mut self, client: ClientKey) {

        let Some(id) = self.battle_clients.get(&client).map(|c| c.battle) else { return };
        if let Some(gathering) = self.gatherings.get_mut(&id) {
            let before = gathering.arrivals.len();
            gathering.arrivals.retain(|arrival| arrival.client != client);
            gathering.expected -= before - gathering.arrivals.len();
        }

        let Some(battle) = self.battles.get_mut(&id) else { return };
        battle.leave(client);
        if battle.is_empty() {

            let space = battle.space();
            self.battles.remove(&id);
            self.app.destroy_space(space);
            self.end_global(GlobalName::Battle(id));
            info!(battle = id, "Ended a battle: its last client left");

            self.maps.unload_unused_spaces(|map, gameplay| {
                self.gatherings.values()
                    .any(|gathering| gathering.map == map && gathering.gameplay == gameplay)
            });

        }

    }

    // -- Globals --

    /// Ask the training global the prebattle lists delayed of each client, now due,
    /// see [`TrainingRequests`] and [`Self::list_prebattles`].
    fn tick_prebattle_lists(&mut self) {

        for client in self.training_requests.due_clients() {

            let requests = self.training_requests.take_due_lists(client);
            self.training_requests.listed(client);

            for request in requests {
                self.ask_prebattle_list(client, request.request_id(), request.args().to_vec());
            }

        }

    }

    /// The list of the prebattles of the kind the client asks, `[prebattle type, sort key,
    /// idle only, first, last]`, which every list requester of the client gets: later if
    /// it was just sent one, see [`TrainingRequests`].
    fn list_prebattles(&mut self, client: ClientKey, request_id: i16, args: &[i32]) {

        if self.training_requests.just_listed(client) {
            self.training_requests.delay_list(client, request_id, args);
            debug!(%client, request_id, "Delayed a prebattle list request: just listed");
            return;
        }

        self.training_requests.listed(client);
        self.ask_prebattle_list(client, request_id, args.to_vec());

    }

    /// Ask the training global the list of the prebattles for the client, see
    /// [`Training::list`], which comes back as a stream for its account, see
    /// [`Self::account_call`].
    fn ask_prebattle_list(&mut self, client: ClientKey, request_id: i16, args: Vec<i32>) {
        let Some(player) = self.players.get(&client) else { return };
        self.call_training(schema::TrainingCluster::List { account_id: player.id, request_id, args });
    }

    /// Call the training global, wherever it is.
    fn call_training(&mut self, call: schema::TrainingCluster) {
        if let Err(e) = self.app.call_global(&GlobalName::Training.to_string(), &call) {
            warn!(?call, "Failed to call the training global: {e}");
        }
    }

    /// Call the prebattle of this id, wherever it is. Its players here are out of it if it is
    /// no longer anywhere.
    fn call_prebattle(&mut self, id: EntityId, call: schema::PrebattleCluster) {
        match self.app.call_hosted_global(&GlobalName::Prebattle(id).to_string(), &call) {
            Ok(true) => {}
            Ok(false) => self.prebattle_lost(id),
            Err(e) => warn!(prebattle = %id, ?call, "Failed to call a prebattle: {e}"),
        }
    }

    /// A chat action of the client in its prebattle: a message goes to the prebattle's
    /// global, see [`Prebattle::chat`], and other actions are ignored.
    fn prebattle_chat(&mut self, client: ClientKey, action_id: i16, request_id: u16, args: schema::ChatArgs) {

        let Some(player) = self.players.get(&client) else { return };
        let prebattle = self.prebattle_of(player.id);
        let Some(prebattle) = prebattle.filter(|_| action_id == BROADCAST_UNIT_MESSAGE) else {
            debug!(%client, "Ignored a chat action out of a prebattle: {action_id}");
            return;
        };

        let text = String::from_utf8_lossy(&args.strArg1.0).into_owned();
        self.call_prebattle(prebattle, schema::PrebattleCluster::Chat { account_id: player.id, request_id, text });

    }

    /// The prebattle the player of this account id is in, as its global told it.
    fn prebattle_of(&self, account_id: AccountId) -> Option<EntityId> {
        self.globals_joined.get(&account_id)?
            .iter()
            .find_map(|name| match name {
                GlobalName::Prebattle(id) => Some(*id),
                GlobalName::RandomQueue |
                GlobalName::Training |
                GlobalName::Battle(_) => None,
            })
    }

    /// A training prebattle the client creates with the settings it chose, see
    /// [`Training::create`].
    fn create_prebattle(&mut self, client: ClientKey, settings: PrebattleSettings) -> io::Result<()> {

        let player = self.players.get(&client)
            .ok_or_else(|| invalid_data("Creating a prebattle for no player"))?
            .clone();
        let account_id = player.id;
        self.leave_then_call_training(account_id, schema::TrainingCluster::Create { player, settings });

        Ok(())

    }

    /// Make this call to the training global for the player of this account id, once it
    /// left its prebattle, if in one: the prebattle's global then tells the player it
    /// left before another tells it it joined, see [`Self::account_call`].
    fn leave_then_call_training(&mut self, account_id: AccountId, call: schema::TrainingCluster) {
        match self.prebattle_of(account_id) {
            Some(prebattle) => {
                self.training_requests.add_after_leave(account_id, call);
                self.call_prebattle(prebattle, schema::PrebattleCluster::Leave { account_id });
            }
            None => {
                self.call_training(call);
            }
        }
    }

    /// The client joins the prebattle of this id, unless already in it, through the
    /// training global, see [`Training::is_listed`].
    fn join_prebattle(&mut self, client: ClientKey, id: EntityId) -> io::Result<()> {

        let player = self.players.get(&client)
            .ok_or_else(|| invalid_data("Joining a prebattle for no player"))?
            .clone();
        let account_id = player.id;
        if self.prebattle_of(account_id) == Some(id) {
            return Ok(());
        }

        self.leave_then_call_training(account_id, schema::TrainingCluster::Join { player, prebattle: id });
        Ok(())

    }

    /// Take the client out of its prebattle, if in one, see [`Prebattle::leave`].
    fn leave_prebattle(&mut self, client: ClientKey) {
        let Some(player) = self.players.get(&client) else { return };
        if let Some(prebattle) = self.prebattle_of(player.id) {
            self.call_prebattle(prebattle, schema::PrebattleCluster::Leave { account_id: player.id });
        }
    }

    /// A command of the client on its prebattle, as its request of this id, see
    /// [`Prebattle::command`], which its global answers: refused here if it is in none.
    fn prebattle_command(
        &mut self,
        client: ClientKey,
        account: EntityKey<schema::Account>,
        request_id: i16,
        command: PrebattleCommand,
    ) -> io::Result<()> {

        let account_id = self.players.get(&client)
            .ok_or_else(|| invalid_data("Commanding a prebattle for no player"))?
            .id;
        let Some(prebattle) = self.prebattle_of(account_id) else {
            info!(%client, "Refused a prebattle command: not in a prebattle");
            return self.app.entity(account)?.onCmdResponse(request_id, RES_FAILURE, String::new());
        };

        self.call_prebattle(prebattle, schema::PrebattleCluster::Command { account_id, request_id, command });

        Ok(())

    }

    /// The map of a training room's arena type id, if played in training rooms: of a map
    /// in their pool, in standard battle, the only gameplay its battles have.
    fn training_map(&self, arena_type_id: i32) -> Option<MapId> {
        self.maps.played(arena_type_id, MapModes::TRAINING)
            .filter(|_| ArenaGameplay::of_arena_type(arena_type_id) == Some(ArenaGameplay::Ctf))
    }

    /// Refuse a training room's map to the client, not played in training rooms, see
    /// [`Self::training_map`], telling it why in a notification, see
    /// [`UNPLAYED_MAP_TEXT`].
    fn refuse_training_map(&mut self, client: ClientKey, account: EntityKey<schema::Account>, arena_type_id: i32) -> io::Result<()> {
        info!(%client, arena_type_id, "Refused a training room's map: not played in training rooms");
        let notification = popup_notification("Map not available", UNPLAYED_MAP_TEXT);
        self.app.entity(account)?.receiveNotification(notification)
    }

    /// The player of this account id came back from a battle, on its account: the
    /// globals it is in are told, see [`Self::global_back`].
    fn back_to_globals(&mut self, account_id: AccountId) {
        let joined = self.globals_joined.get(&account_id).cloned().unwrap_or_default();
        for name in joined {
            self.global_back(name, account_id);
        }
    }

    /// Tell the global of this name that the player of this account id came back from
    /// a battle, on its account, for the kinds that care.
    fn global_back(&mut self, name: GlobalName, account_id: AccountId) {
        match name {
            GlobalName::RandomQueue |
            GlobalName::Training |
            GlobalName::Battle(_) => {}
            GlobalName::Prebattle(id) => {
                self.call_prebattle(id, schema::PrebattleCluster::Back { account_id });
            }
        }
    }

    /// Tell the global of this name that the client of the player of this account id is
    /// gone, for the kinds that care.
    fn global_gone(&mut self, name: GlobalName, account_id: AccountId) {
        match name {
            GlobalName::Training |
            GlobalName::Battle(_) => {}
            GlobalName::RandomQueue => {
                self.call_random_queue(schema::RandomQueueCluster::Gone { account_id });
            }
            GlobalName::Prebattle(id) => {
                self.call_prebattle(id, schema::PrebattleCluster::Gone { account_id });
            }
        }
    }

    /// A call to the battle of this id: its creation, see [`Self::host_battle`], what launched it
    /// told whether it is hosted here. It is over if it isn't.
    fn battle_call(&mut self, id: u32, call: schema::BattleCluster) {
        match call {
            schema::BattleCluster::Create { starter, placement } => {

                let placed = self.host_battle(id, &placement);
                if !placed {
                    self.end_global(GlobalName::Battle(id));
                }

                match starter {
                    GlobalName::RandomQueue => {
                        self.tell_starter(id, starter, &schema::RandomQueueCluster::BattlePlaced { battle: id, placed });
                    }
                    GlobalName::Prebattle(_) => {
                        self.tell_starter(id, starter, &schema::PrebattleCluster::BattlePlaced { battle: id, placed });
                    }
                    GlobalName::Training |
                    GlobalName::Battle(_) => warn!(battle = id, %starter, "Ignored what launched a battle: it can't"),
                }

            }
        }
    }

    /// Host the battle of this id, from its placement: it gathers its fighters as their base
    /// apps switch them here, see [`Self::fight`]. Whether it hosts it.
    fn host_battle(&mut self, id: u32, placement: &schema::BattlePlacement) -> bool {

        let Some(map) = self.maps.of_type(placement.arena_type_id) else {
            debug!(battle = id, arena_type_id = placement.arena_type_id, "Refused to host a battle: its map isn't here");
            return false;
        };
        let lineup = match Lineup::of_placed(&placement.lineup, &self.fs) {
            Ok(lineup) => lineup,
            Err(e) => {
                warn!(battle = id, "Failed to read a battle's lineup: {e}");
                return false;
            }
        };

        let gathering = Gathering::new(
            placement.fighters as usize,
            map,
            placement.gameplay,
            lineup,
            placement.bonus_type,
            placement.gui_type,
        );
        self.gatherings.insert(id, gathering);
        self.maps.load_space(map, placement.gameplay);
        info!(battle = id, fighters = placement.fighters, "Hosted a battle on {}", self.maps.def(map).name);
        true

    }

    /// Tell the global that launched the battle of this id whether it is hosted here. If that
    /// one is gone, no fighter comes, and the battle is dropped, see [`Self::make_battles`].
    fn tell_starter(&mut self, battle: u32, starter: GlobalName, call: &impl SimpleCodec) {
        match self.app.call_hosted_global(&starter.to_string(), call) {
            Ok(true) => {}
            Ok(false) => info!(battle, %starter, "Told nothing of a battle: what launched it is gone"),
            Err(e) => warn!(battle, %starter, "Failed to tell what launched a battle: {e}"),
        }
    }

    /// Tell the training global what its list shows of the prebattle of this id, see
    /// [`Prebattle::listing`].
    fn list_prebattle(&mut self, id: EntityId) {
        let Some(prebattle) = self.prebattles.get(&id) else { return };
        let listing = prebattle.listing();
        self.call_training(schema::TrainingCluster::Listed { listing });
    }

    /// A call to the training global, if it hosts it, see [`Training`]: a prebattle is created
    /// by the first call to its global, on the least loaded base app, and a join forwarded to
    /// its prebattle, if listed.
    fn training_call(&mut self, call: schema::TrainingCluster) {

        let Some(training) = &mut self.training else {
            debug!("Ignored a call to the training global: not hosted here");
            return;
        };

        match call {
            schema::TrainingCluster::Create { player, settings } => {
                let id = training.create(player.id);
                let call = schema::PrebattleCluster::Create {
                    prebattle_type: PrebattleType::Training,
                    settings,
                    creator: player,
                };
                if let Err(e) = self.app.call_global(&GlobalName::Prebattle(id).to_string(), &call) {
                    warn!(prebattle = %id, "Failed to have a prebattle created: {e}");
                    self.unlist_prebattle(id);
                }
            }
            schema::TrainingCluster::Join { player, prebattle } => {

                let account_id = player.id;
                let listed = training.is_listed(prebattle);
                let name = GlobalName::Prebattle(prebattle).to_string();
                let joining =
                    if listed {
                        self.app.call_hosted_global(&name, &schema::PrebattleCluster::Join { player })
                    } else {
                        Ok(false)
                    };

                match joining {
                    Ok(true) => {}
                    Ok(false) => {
                        info!(%account_id, %prebattle, "Refused a prebattle join: not listed, or closed");
                        self.tell_join_failure(account_id, PrebattleJoinFailure::NotFound);
                    }
                    Err(e) => {
                        warn!(%account_id, %prebattle, "Failed to have a player join a prebattle: {e}");
                        self.tell_join_failure(account_id, PrebattleJoinFailure::NotFound);
                    }
                }

            }
            schema::TrainingCluster::List { account_id, request_id, args } => {
                match training.list(&args) {
                    Ok(data) => {
                        let mut courier = AccountCourier::new(&mut self.app);
                        courier.tell(account_id, schema::AccountCluster::Stream { request_id, data });
                    }
                    Err(e) => {
                        warn!(%account_id, "Failed to list the prebattles: {e}");
                    }
                }
            }
            schema::TrainingCluster::Listed { listing } => {
                let id = listing.id;
                let known = training.is_listed(id);
                training.listed(listing);
                if !known {
                    self.follow_listed(id);
                }
            }
            schema::TrainingCluster::Closed { prebattle } => {
                self.unlist_prebattle(prebattle);
            }
        }

    }

    /// Be told if the prebattle of this id is lost, listed by the training global here: it
    /// already may be, and is then no longer listed.
    fn follow_listed(&mut self, id: EntityId) {
        match self.app.follow_global(&GlobalName::Prebattle(id).to_string()) {
            Ok(true) => {}
            Ok(false) => self.unlist_prebattle(id),
            Err(e) => warn!(prebattle = %id, "Failed to follow a prebattle listed: {e}"),
        }
    }

    /// The prebattle of this id closed, is lost, or couldn't be created, which its creator is
    /// told: the training global no longer lists it, if hosted here.
    fn unlist_prebattle(&mut self, id: EntityId) {

        let Some(training) = &mut self.training else { return };

        if let Some(creator_id) = training.closed(id) {
            info!(%creator_id, prebattle = %id, "Refused a prebattle creation: no base app hosts it");
            self.tell_join_failure(creator_id, PrebattleJoinFailure::CannotCreate);
        }
        self.unfollow_global(GlobalName::Prebattle(id));

    }

    /// Tell the player of this account id why it is in no prebattle.
    fn tell_join_failure(&mut self, account_id: AccountId, failure: PrebattleJoinFailure) {
        let mut courier = AccountCourier::new(&mut self.app);
        if let Err(e) = courier.call([account_id], |account| account.onPrebattleJoinFailure(failure as u8)) {
            warn!(%account_id, "Failed to tell a player why it is in no prebattle: {e}");
        }
    }

    /// A call to the prebattle of this id, if it hosts it, see [`Prebattle::call`]: the
    /// training global is told what changed, its battle due starts here, see
    /// [`Self::start_prebattle_battle`], and it closes once its creator is gone, see
    /// [`Self::close_prebattle`].
    fn prebattle_call(&mut self, id: EntityId, call: schema::PrebattleCluster) {

        let Some(prebattle) = self.prebattles.get_mut(&id) else {
            if let schema::PrebattleCluster::Create { prebattle_type, settings, creator } = call {
                self.create_hosted_prebattle(id, prebattle_type, settings, creator);
            } else {
                debug!(prebattle = %id, "Ignored a call to a prebattle: not created");
            }
            return;
        };

        let mut courier = AccountCourier::new(&mut self.app);
        match prebattle.call(&mut courier, &self.fs, call) {
            Ok(PrebattleCallOutcome::Done) => {
                self.list_prebattle(id);
            }
            Ok(PrebattleCallOutcome::BattleDue) => {
                self.start_prebattle_battle(id);
                self.list_prebattle(id);
            }
            Ok(PrebattleCallOutcome::BattlePlaced { battle, placed }) => {
                self.battle_placed(battle, placed);
                self.list_prebattle(id);
            }
            Ok(PrebattleCallOutcome::Closing) => {
                self.close_prebattle(id);
            }
            Err(e) => {
                warn!(prebattle = %id, "Failed to handle a call to a prebattle: {e}");
            }
        }

    }

    /// Create the prebattle of this id, hosted here, see [`Prebattle::create`]. It is over if it
    /// can't be, the training global then telling its creator.
    fn create_hosted_prebattle(&mut self, id: EntityId, prebattle_type: PrebattleType, settings: PrebattleSettings, creator: Player) {

        let creator_id = creator.id;
        let mut courier = AccountCourier::new(&mut self.app);
        match Prebattle::create(&mut courier, id, prebattle_type, settings, creator) {
            Ok(prebattle) => {
                self.prebattles.insert(id, prebattle);
                self.list_prebattle(id);
                info!(prebattle = %id, creator = %creator_id, "Created a prebattle");
            }
            Err(e) => {
                warn!(prebattle = %id, "Failed to create a prebattle: {e}");
                self.end_global(GlobalName::Prebattle(id));
                self.call_training(schema::TrainingCluster::Closed { prebattle: id });
            }
        }

    }

    /// Launch the battle of the prebattle of this id, placed on the least loaded base app,
    /// see [`Self::place_battle`], with its players ready and its bots, on its map,
    /// drawn at random if that map or its gameplay isn't played in training rooms, which
    /// its players are told. The prebattle stays, its players in the battle away from it,
    /// see [`Prebattle::battle_started`].
    fn start_prebattle_battle(&mut self, id: EntityId) {

        let Some(prebattle) = self.prebattles.get(&id) else { return };
        let prebattle_type = prebattle.prebattle_type;
        let arena_type_id = prebattle.settings.arena_type_id;
        let (players, lineup) = prebattle.lineup();

        if players.is_empty() {
            info!(prebattle = %id, "Refused a prebattle's battle: no player ready");
            if let Some(prebattle) = self.prebattles.get_mut(&id) {
                let mut courier = AccountCourier::new(&mut self.app);
                if let Err(e) = prebattle.battle_refused(&mut courier) {
                    warn!(prebattle = %id, "Failed to tell a prebattle its battle was refused: {e}");
                }
            }
            return;
        }

        let played = self.training_map(arena_type_id);
        let map = played.unwrap_or_else(|| self.maps.draw(MapModes::TRAINING));
        if played.is_none() {
            let text = format!("The room's map or gameplay isn't played in training rooms here: the battle is on {}", self.maps.def(map).name);
            let mut courier = AccountCourier::new(&mut self.app);
            if let Some(prebattle) = self.prebattles.get(&id) {
                if let Err(e) = prebattle.tell_server_message(&mut courier, &text, true) {
                    warn!(prebattle = %id, "Failed to tell a prebattle its map: {e}");
                }
            }
        }

        let battle = OsRng.next_u32();
        let placement = schema::BattlePlacement {
            arena_type_id: self.maps.def(map).type_id,
            gameplay: ArenaGameplay::Ctf,
            lineup,
            bonus_type: prebattle_type.arena_bonus_type(),
            gui_type: prebattle_type.arena_gui_type(),
            fighters: players.len() as u32,
        };

        info!(prebattle = %id, battle, fighters = players.len(), "Launched a battle on {}", self.maps.def(map).name);
        self.place_battle(battle, placement, BattleStarter::Prebattle {
            id,
            fighters: players.into_iter().collect(),
        });

    }

    /// Create the battle of this id on the least loaded base app, see [`Self::battle_call`].
    /// What follows comes with its answer, or its loss, see [`Self::battle_placed`].
    fn place_battle(&mut self, id: u32, placement: schema::BattlePlacement, starter: BattleStarter) {

        let call = schema::BattleCluster::Create {
            starter: starter.global(),
            placement,
        };
        self.launched_battles.insert(id, starter);

        if let Err(e) = self.app.call_global(&GlobalName::Battle(id).to_string(), &call) {
            warn!(battle = id, "Failed to have a battle created: {e}");
            self.battle_placed(id, false);
        }

    }

    /// Close the prebattle of this id, its creator gone, see [`Prebattle::close`]: it is
    /// no longer hosted here, nor listed.
    fn close_prebattle(&mut self, id: EntityId) {

        let Some(prebattle) = self.prebattles.remove(&id) else { return };
        self.forget_global(GlobalName::Prebattle(id));

        let mut courier = AccountCourier::new(&mut self.app);
        if let Err(e) = prebattle.close(&mut courier) {
            warn!(prebattle = %id, "Failed to close a prebattle: {e}");
        }

        self.end_global(GlobalName::Prebattle(id));
        self.call_training(schema::TrainingCluster::Closed { prebattle: id });
        info!(prebattle = %id, "Closed a prebattle");

    }
}

/// A setting of a vehicle its client changes, numbered as it knows it,
/// `VEHICLE_SETTING`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VehicleSettingCode {
    /// The shell loaded.
    CurrentShells = 0,
    /// The shell loaded after it.
    NextShells = 1,
    /// Whether the hull turns with the turret in sniper mode, `AUTOROTATION_ENABLED`.
    Autorotation = 2,
    /// Its siege mode on or off, `SIEGE_MODE_ENABLED`.
    SiegeMode = 3,
    /// Reloading a magazine that is not full.
    ReloadPartialClip = 17,
    /// Emptying a full magazine, for the mechanics that do.
    ResetFullClip = 18,
}

impl VehicleSettingCode {

    /// The setting of this `VEHICLE_SETTING` code, if one.
    fn from_wire(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::CurrentShells),
            1 => Some(Self::NextShells),
            2 => Some(Self::Autorotation),
            3 => Some(Self::SiegeMode),
            17 => Some(Self::ReloadPartialClip),
            18 => Some(Self::ResetFullClip),
            _ => None,
        }
    }

}

/// The configuration of the vehicle a client went to battle with: what the battle tells
/// about it, and what the server simulates it with.
#[derive(Debug, Clone)]
pub struct VehicleLoadout {
    /// Its compact descriptor: its type and modules, which the clients show it by.
    descr: Vec<u8>,
    /// Its class, which its team's spawn slots start it by.
    class: VehicleClass,
    /// Its health in full.
    max_health: u32,
    /// Its crew's compact descriptors, in crew order.
    crew: Vec<Vec<u8>>,
    /// Its loadouts, see `account::GarageVehicle::setups`.
    setups: pickle::Value,
    /// The loadouts selected, of each kind.
    setup_indexes: pickle::Value,
    /// How it moves: its speeds, engine power, weight, rolling friction and bounds.
    mobility_def: MobilityDef,
    /// How its turret and gun aim: their speeds, limits, dispersion and reload.
    aiming_def: AimingDef,
    /// How its gun's shells come beyond one per reload: its magazine and bursts.
    magazine_def: MagazineDef,
    /// Its type's integer compact descriptor.
    type_descr: IntCompactDescr,
    /// Its gun's CGF prefab, if it has one.
    gun_prefab: Option<String>,
    /// How far it sees and how hard it is to see.
    vision_def: VisionDef,
    /// Its shells, by integer descriptor, and how many of each.
    ammo: Vec<(i64, u32)>,
    /// How its gun fires each of its shells, in the order of `ammo`.
    shot_defs: Vec<ShotDef>,
    /// Its parts' collision models and armour, which shells hit.
    collision: Arc<VehicleCollision>,
    /// Its siege mode, if it has one.
    siege_def: Option<SiegeDef>,
    /// Its rocket boosters, if it has some.
    rocket_acceleration_def: Option<RocketAccelerationDef>,
    /// Its liquid fuel boosters, if it has some.
    rechargeable_nitro_def: Option<RechargeableNitroDef>,
    /// Its semi-automatic loading, if it has one.
    battle_fury_def: Option<BattleFuryDef>,
    /// Its gun's secondary gun, if it has one.
    secondary_gun_def: Option<SecondaryGunDef>,
    /// Its infrared scanner, if it has one.
    sight_pointer_def: Option<SightPointerDef>,
    /// Its laser target designator, if it has one.
    target_designator_def: Option<TargetDesignatorDef>,
}

/// The client version the server requires, which the client checks against the
/// default of the same property in its own `AccountVersion.def`, so it is the game's.
fn required_version(fs: &ResFilesystem) -> io::Result<String> {
    let def = item_def::read_xml(fs, "scripts/entity_defs/interfaces/AccountVersion.def")?;
    def.get_child_value_at(&["Properties", "requiredVersion_2420", "Default"])
        .and_then(pxml::Value::as_string)
        .map(str::to_string)
        .ok_or_else(|| invalid_data("No requiredVersion_2420 in AccountVersion.def, the game is another version"))
}

/// An error of invalid data, saying this.
pub fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// The entity id of the account of this id, see [`FIRST_ACCOUNT_ENTITY_ID`].
fn account_entity_id(account_id: AccountId) -> EntityId {
    EntityId(FIRST_ACCOUNT_ENTITY_ID.wrapping_add(account_id.0 as u32))
}

/// Whether these bytes can be a blowfish key.
fn is_blowfish_key(key: &[u8]) -> bool {
    <Blowfish as KeyInit>::new_from_slice(key).is_ok()
}

/// The client at this address handed over in this state, a [`schema::ClientState`], if it can be read
/// and its blowfish key is one.
fn login_client(addr: SocketAddr, blowfish_key: Arc<[u8]>, mut state: &[u8]) -> Option<LoginClient> {

    if !is_blowfish_key(&blowfish_key) {
        warn!(%addr, "Refused a client with an invalid blowfish key: {blowfish_key:?}");
        return None;
    }

    let state = match schema::ClientState::read(&mut state) {
        Ok(state) => state,
        Err(e) => {
            warn!(%addr, "Refused a client handed over: {e}");
            return None;
        }
    };

    Some(LoginClient {
        addr,
        blowfish_key,
        player: state.player,
        settings: state.settings,
        garage: state.garage,
        globals_joined: state.globals_joined,
        fighter: state.fighter,
        notice: state.notice,
        handed_at: Instant::now(),
    })

}

/// The properties of a battle's space, as captured: three records the client expects,
/// the space id then fixed bytes, see [`SpaceProperty`].
///
/// [`SpaceProperty`]: wgtk::app::client::element::SpaceProperty
fn space_properties(space_id: u32) -> impl Iterator<Item = Vec<u8>> {
    const RECORDS: [&[u8]; 3] = [
        &[0, 0, 0, 0, 0, 1, 0, 0, 0],
        &[2, 0, 0, 0, 0, 0],
        &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ];
    RECORDS.into_iter().map(move |record| [&space_id.to_le_bytes()[..], record].concat())
}

/// The base data of a random battle's avatar, for the given player and map: no limits,
/// boosters nor modifiers, and no kill cam, whose data the server sends.
fn avatar_data(
    name: String,
    arena_type_id: i32,
    bonus_type: ArenaBonusType,
    gui_type: ArenaGuiType,
) -> schema::AvatarData {
    let extra_data = PickleValue::Dict([
        (PickleValue::Bytes(b"battleLevel".to_vec()), PickleValue::I64(BATTLE_LEVEL)),
        (PickleValue::Bytes(b"bonusCapsOverrides".to_vec()), PickleValue::Dict(Default::default())),
        (PickleValue::Bytes(b"postmortemSettings".to_vec()), postmortem_settings()),
    ].into_iter().collect());
    schema::AvatarData {
        name,
        sessionID: String::new(),
        arenaUniqueID: OsRng.next_u64(),
        arenaTypeID: arena_type_id,
        arenaBonusType: bonus_type as u8,
        arenaGuiType: gui_type as u8,
        arenaExtraData: Pickle(extra_data),
        weatherPresetID: 0,
        denunciationsLeft: DENUNCIATIONS,
        clientCtx: String::new(),
        tkillIsSuspected: false,
        playLimits: schema::PlayLimits {
            curfew: -1,
            weeklyPlayLimit: -1,
            dailyPlayLimit: -1,
            sessionLimit: -1,
        },
        battleChatRestriction: schema::BattleChatRestriction {
            isBattleChatDisabled: false,
            restrictionReasonID: -1,
        },
        goodiesSnapshot: Vec::new(),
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

/// The server's settings: only what the client reads without a default, every other
/// feature taking the client's own. Game days start at 4:00 UTC and weeks on Mondays,
/// as the captured server's, there is no web content and no ranked battles.
///
/// The configs that the client deserializes into models must be there, with their
/// required fields, else reading them raises: they are the captured server's, without
/// their optional fields and with empty lists. Story mode, fort rush, the Grinch event
/// and the newbie hints (accounts have no battles yet) are disabled, and the dates are
/// the captured ones.
fn server_settings() -> Pickle {
    Pickle(wgtk::pickle!({
        "file_server": {},
        "ranked_config": {"isEnabled": false},
        "regional_settings": {
            "starting_day_of_a_new_week": 0,
            "starting_time_of_a_new_day": (4 * 3600),
            "starting_time_of_a_new_game_day": (4 * 3600),
        },
        "armor_flashlight_config": {"enabled": true},
        "armor_inspector_config": {"enabled": true},
        "commendations_config": {"isCommendationsEnabled": true, "isLiveTagsEnabled": true},
        "fort_rush_battles_config": {
            "isEnabled": false,
            "technicalPause": false,
            "isInfoPageEnabled": false,
            "startDatetime": "2024-06-06T02:00:00+00:00",
            "endDatetime": "2028-07-03T22:00:00+00:00",
            "eligibleVehicleTiers": "10",
            "baseProgressionToken": "frevent:progression_token",
            "completedProgressionToken": "frevent:progression_completed_token",
            "progressionQuestPrefix": "frevent:progression:",
            "maxRewardsAmountPerStage": 3,
            "progression": {"stage": []},
            "battleEconomy": {
                "creditsByPlace": {
                    "win": "25000 20000 15000 10000 10000 10000 5000",
                    "draw": "20000 15000 10000 5000 5000 5000 1000",
                    "loss": "20000 15000 10000 5000 5000 5000 1000",
                },
                "progressionPointsByPlace": {"win": "6 6 6 4 4 4 2", "draw": "4 4 4 2 2 2 0", "loss": "4 4 4 2 2 2 0"},
            },
            "dailyMissionsConfig": {
                "dailyGroupsCount": 5,
                "dailyMissionQuestPrefix": "fort_rush_daily_mission:",
                "dailyMissionTokenPostfix": "{group}:{num}",
                "dailyMissionTokenPrefix": "fort_rush_daily_token:",
                "dailyMissionTokenTtl": 24,
                "dailyQuestMaxDays": 12,
                "hardDailyMissionQuestPrefix": "fort_rush_hard_daily_mission:",
                "tokenLimit": 1,
            },
        },
        "grinch_config": {"isEnabled": false},
        "grinch_progression_config": {"isEnabled": false},
        "halloween_anomalies_config": {"anomalies": {"anomaly": []}, "recipes": {"recipe": []}},
        "halloween_bestiary_config": {"enemies": {"enemy": []}},
        "halloween_gsw_config": {"cards": {"card": []}},
        "halloween_loot_config": {"loot": []},
        "ho_config": {"general_config": {"atmosphereLevelLimits": []}},
        "newbie_battle_hints_config": {"enabled": false},
        "newbie_prebattle_hints_config": {"enabled": false, "hintDisplayCount": 2},
        "oit_availability_config": {},
        "player_satisfaction_config": {"enabled": true, "enabledInterfaces": {}},
        "prebattle_hints_config": {"enabled": true, "battleTimerThreshold": 5},
        "prefab_effects_availability_config": {},
        "story_mode_battle_mgr_quotums": {"quotums": []},
        "story_mode_missions": {"missions": [], "onboarding": {}},
        "story_mode_settings": {
            "enabled": false,
            "waitTimeQueue": 20,
            "hideGameLoadingTimeout": 20,
            "modeSelectorCardColumn": 3,
            "modeSelectorCardPriority": 50,
            "entryPoint": {"eventStartAt": "2024-06-06T02:00:00+00:00", "eventEndAt": "2024-07-03T22:00:00+00:00"},
            "newbieBannerEnabled": false,
            "newbieAdvertisingEnabled": false,
            "parallaxEnabled": true,
            "eventName": "story_mode_vday",
        },
        "umgConfig": {"enableAllDaily": 1, "enableAllWeekly": 1, "enableDailyWeeklyUI": 1, "enablePM3Banner": 1, "slides": []},
        "umgEvents": {"weights": []},
        "umgMissions": {"weights": []},
        "veh_playlists_config": {"isVehPlaylistsEnabled": true},
        "isTrainingBattleEnabled": true,
        "weekly_quests_config": {"enabled": true, "rerollTimeout": 14400},
    }))
}

/// The `showGUI` context of a player's account, of this id: the server's time and the
/// session's start, now, and no play time limits nor UI statistics.
fn show_gui_ctx(account_id: AccountId) -> Pickle {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Pickle(pickle_dict([
        ("aogasStartedAt", PickleValue::F64(now.as_secs_f64())),
        ("collectUiStats", PickleValue::Bool(false)),
        ("databaseID", PickleValue::I64(account_id.0 as i64)),
        ("isAogasEnabled", PickleValue::Bool(false)),
        ("logUXEvents", PickleValue::Bool(false)),
        ("serverUTC", PickleValue::F64(now.as_secs_f64())),
        ("sessionStartedAt", PickleValue::I64(now.as_secs() as i64)),
    ]))
}

/// A pickled dict of the given entries, keyed by their names as bytes, as the game's
/// Python 2 strings.
fn pickle_dict(entries: impl IntoIterator<Item = (&'static str, PickleValue)>) -> PickleValue {
    PickleValue::Dict(entries.into_iter().map(|(key, value)| (PickleValue::Bytes(key.as_bytes().to_vec()), value)).collect())
}

/// A notification center's notification telling a player this, with this topic: a
/// pop-up, kept in the center, as the client's WGNC 2.0 parser (`gui.wgnc.xml`) reads
/// it, both escaped. Its id is the time it is made at, in milliseconds.
fn popup_notification(topic: &str, body: &str) -> String {

    let topic = messenger::escape(topic);
    let body = messenger::escape(body);
    let notification_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |since| since.as_millis() as i64);

    format!(
        "<notification><ver>2.0</ver><notification_id>{notification_id}</notification_id>\
        <gui><popup><topic>{topic}</topic><body>{body}</body>\
        <priority>high</priority></popup></gui></notification>"
    )

}

/// A token of the given type for the player of this account id, to log into a web
/// service: there are none, so it is empty, of the type the client expects, an int for
/// the chat's.
fn token_data(token_type: u8, account_id: AccountId) -> Pickle {
    let token = match token_type {
        token_type::XMPPCS => PickleValue::I64(0),
        _ => PickleValue::Bytes(Vec::new()),
    };
    Pickle(pickle_dict([
        ("databaseID", PickleValue::I64(account_id.0 as i64)),
        ("token", token),
    ]))
}

/// The cell data of a random battle's avatar, in the given team on the given vehicle:
/// not observing nor observed, its vehicle at rest until it moves.
fn avatar_cell_data(team: Team, vehicle_id: EntityId) -> schema::AvatarCellData {
    schema::AvatarCellData {
        team: team as u8,
        playerVehicleID: vehicle_id,
        isGunLocked: false,
        ownVehicleGear: 0,
        ownVehicleAuxPhysicsData: 0,
        ownVehicleHullAimingPitchPacked: HULL_AIMING_PITCH_LEVEL,
        ammoViews: schema::AmmoViews::default(),
        customizationDisplayType: CUSTOMIZATION_DISPLAY_TYPE,
        isObserverBothTeams: false,
        isObserverFPV: false,
        numOfObservers: 0,
        observableTeamID: 0,
        remoteCamera: schema::RemoteCamera::default(),
        shouldSendKillcamSimulationData: false,
    }
}

/// The `targetingInfo` of a vehicle aiming as this: its turret's yaw and gun's pitch, in
/// radians, their speeds and the dispersion factors, its gun's dispersion this many times
/// its own, without the crew's and equipment's bonuses. A client given a slower turret
/// takes its angles.
fn targeting_info(aiming_def: &AimingDef, dispersion_factor: f32, yaw: f32, pitch: f32) -> schema::TargetingInfo {
    schema::TargetingInfo {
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

/// The `vehicleSettings` of a vehicle with this gun: its shell loaded, then the next one.
fn vehicle_settings(entity_id: EntityId, gun: &Gun) -> Vec<schema::VehicleSetting> {
    let (loaded, next) = gun.shells();
    [(VehicleSettingCode::CurrentShells, loaded), (VehicleSettingCode::NextShells, next)].into_iter()
        .map(|(code, shell)| schema::VehicleSetting {
            code: code as u8,
            value: shell.map_or(0, |def| def.compact_descr.to_int() as i32),
            vehicleID: entity_id,
        })
        .collect()
}

/// The `vehicleHealthInfo` of a vehicle with this health.
fn vehicle_health_info(entity_id: EntityId, health: i64) -> schema::VehicleHealthInfo {
    schema::VehicleHealthInfo {
        deathReasonExtID: -1,
        deathReasonID: -1,
        health: health as i16,
        id: entity_id,
        isCrewActive: true,
        isRespawnActive: false,
    }
}

/// The `vehicleAmmoList` of a vehicle with these shells, by integer descriptor, count
/// and count in the magazine, and the standard consumables.
fn ammo_list(shells: impl Iterator<Item = (i64, u32, u32)>) -> Vec<schema::VehicleAmmo> {
    shells
        .map(|(cd, count, in_magazine)| vehicle_ammo(cd, count as u16, in_magazine as u16, 0, 0))
        .chain(CONSUMABLES.iter().map(|&cd| vehicle_ammo(cd, u16::MAX, 3, 3, 60)))
        .collect()
}

/// An entry of `vehicleAmmoList`, of a shell or a consumable by integer descriptor.
fn vehicle_ammo(compact_descr: i64, quantity: u16, in_clip: u16, stage: u16, total_time: i16) -> schema::VehicleAmmo {
    schema::VehicleAmmo {
        compactDescr: compact_descr as i32,
        endTime: 0.0,
        index: 0,
        previousStage: stage,
        quantity,
        quantityInClip: in_clip,
        totalTime: total_time,
    }
}

/// The `vehicleGunReloadTime` of a gun reloading in `base_time` seconds, done at game
/// time `end_time` with `time_left` seconds to go.
fn gun_reload_time(base_time: f32, end_time: f32, time_left: f32) -> schema::GunReloadTime {
    schema::GunReloadTime {
        baseTime: base_time,
        clipTime: 0.0,
        endTime: end_time,
        timeLeft: time_left,
    }
}
