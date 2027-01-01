//! The server's base app, we are trying to reproduce the official server
//! implementation: its clients, in their garage or in a battle. All of it is in its entities, each
//! defined in the module of its name, which the app of [`wgtk::app::base`] makes and calls:
//!
//! ```text
//!   Account           a player in its garage
//!   RandomQueue       the players waiting for a random battle, the only one of the cluster
//!   Training          the training prebattles' list, the only one of the cluster
//!   Prebattle         a prebattle, its players and chat
//!   Battle            a battle, with its clients, their vehicles and the bots
//!   ├ Avatar             a player in it
//!   ├ Vehicle         a vehicle of it
//!   ├ Arena           what one of its clients knows of all its vehicles
//!   ├ TeamInfo        what a team is told of its designators
//!   ├ AreaDestructibles  what broke in a chunk of its map
//!   └ DebugDrawEntity    what it draws to be debugged in a channel
//! ```
//!
//! Each calls the others by their [`EntityRef`], on whichever base app they are. The modules:
//!
//! ```text
//!   (here)        its start, and what is read then, which its entities share: maps, shop, options, database
//!   account       a player
//!   garage        who a player is, their account and its vehicles, the shop, their contacts and their chat
//!                 with the server
//!   map           the maps battles are on, in which modes, their spaces loaded as needed
//!   messenger     the chat protocol of battles and prebattles
//!   random_queue  the random queue
//!   training      the training prebattles' list
//!   prebattle     the prebattles
//!   battle        the battles, each with its vehicles and bots, how they move, their guns and what their
//!                 shells do
//!   debug         what a battle draws in its clients' world to be debugged, as it computes
//! ```
//!
//! [`EntityRef`]: wgtk::app::entity::EntityRef

mod account;
mod garage;
mod map;
mod messenger;
mod chat_command;
mod random_queue;
mod training;
mod prebattle;
pub mod battle;
mod debug;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::sync::atomic::AtomicBool;
use std::path::Path;
use std::sync::Arc;
use std::io;

use signal_hook::consts::SIGTERM;
use tracing::{info, info_span};
use glam::Vec2;

use wgtk::program::{self, ProgramResult};
use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::BindError;
use wgtk::res::fs::ResFilesystem;
use wgtk::app::base::App;
use wgtk::pxml;

use crate::res::item_price::ItemPrices;
use crate::db::{self, WotDatabase};
use crate::res::item_def;
use crate::BaseArgs;

use random_queue::{RandomQueue, RandomQueueOptions};
use debug::{DebugChannels, DebugDrawEntity};
use battle::area::AreaDestructibles;
use battle::{Battle, BattleOptions};
use map::{MapModes, MapRegistry};
use battle::team_info::TeamInfo;
use battle::vehicle::Vehicle;
use battle::avatar::Avatar;
use battle::arena::Arena;
use prebattle::Prebattle;
use garage::shop::Shop;
use training::Training;
use account::Account;

pub use garage::account::{
    ConsumableSupply, DeliveredVehicle, DeviceRefit, Garage, GarageVehicle, GarageVehicleId, Money, VehicleConsumable, VehicleRefill,
};
pub use garage::contact::{Contact, ContactKind, ContactPresence, ContactRefusal, CONTACTS_MAX};
pub use garage::setting::{ClientSettingChanges, ClientSettings};
pub use wgtk::app::base::TICK;
pub use debug::DebugChannel;


/// The version of what base apps tell each other: those of a cluster all have the same, a
/// base app of another one refusing to start. To increase with each change of it.
const CLUSTER_VERSION: u32 = 5;


/// Run a base app with these arguments, from the game in this directory, until it stops, drained.
pub fn run(args: BaseArgs, game_dir: &Path) -> ProgramResult<()> {

    let socket = program::bind_app(args.bind)?;
    let peer_socket = program::bind_app(args.peer_bind)?;
    let port = program::app_addr(&socket)?.port().to_string();
    program::init_tracing(&format!("base-{port}-trace.jsonl"), Some(&port))?;

    let database = db::open(&args.db)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.db.display()))?;

    let script = program::load_script(game_dir)?;
    let state = BaseState::load(game_dir, &args, database.clone())?;
    let publish_addrs = args.publish_addr.clone().into_boxed_slice();

    let mut app = App::start(socket, peer_socket, script, database, CLUSTER_VERSION, publish_addrs, state)
        .map_err(|e| format!("Failed to start the base app: {e}"))?;
    register(&mut app)
        .map_err(|e| format!("Failed to register the entities: {e}"))?;

    for addr in app.publish_addrs() {
        info!("Set up an address told to clients: {addr}");
    }

    // Set on SIGTERM, which has it drain.
    let drain = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGTERM, Arc::clone(&drain))
        .map_err(|e| format!("Failed to handle SIGTERM: {e}"))?;

    let _span = info_span!("base").entered();
    app.run(&drain)
        .map_err(|e| format!("Failed to run the base app: {e}"))?;

    Ok(())

}

/// Have the app know all the entities.
fn register(app: &mut App<BaseState>) -> Result<(), BindError> {
    app.register::<Account>()?;
    app.register::<RandomQueue>()?;
    app.register::<Training>()?;
    app.register::<Prebattle>()?;
    app.register::<Battle>()?;
    app.register::<Avatar>()?;
    app.register::<Vehicle>()?;
    app.register::<Arena>()?;
    app.register::<TeamInfo>()?;
    app.register::<AreaDestructibles>()?;
    app.register::<DebugDrawEntity>()?;
    Ok(())
}

/// What all the entities of a base app share, read as it starts: the game's resources, how the
/// server is launched, and its database. None of it changes, but the maps' spaces and what the
/// database has.
#[derive(Debug)]
pub struct BaseState {
    /// The game's resources, whose vehicle definitions complete what the accounts say, and give
    /// the vehicles named in chats.
    fs: ResFilesystem,
    /// The client version required, the client's own.
    required_version: String,
    /// The shop, what the clients may buy and its prices, the same for every player.
    shop: Shop,
    /// The maps battles are on.
    maps: MapRegistry,
    /// How the random queue starts battles.
    random_queue_options: RandomQueueOptions,
    /// How battles start, and what they draw to be debugged.
    battle_options: BattleOptions,
    /// How many characters the new password of a player has at least.
    password_len_min: usize,
    /// Whom the players are told to ask about what is kept of them, if it was given.
    privacy_contact: Option<String>,
    /// What the players have.
    database: Arc<dyn WotDatabase>,
}

impl BaseState {

    /// Read them from the game in this directory, a server being launched with these arguments.
    pub fn load(game_dir: &Path, args: &BaseArgs, database: Arc<dyn WotDatabase>) -> ProgramResult<Self> {

        let fs = ResFilesystem::new(game_dir.join("res"))
            .map_err(|e| format!("Failed to open resource filesystem: {e}"))?;
        let maps = MapRegistry::load(&fs, &args.map)?;

        let random_queue_options = RandomQueueOptions {
            wait: Duration::from_secs(args.random_queue_wait),
            min_players: args.random_queue_min_players as usize,
            max_players: 2 * args.random_queue_team_size as usize,
            map_defs: maps.map_defs(MapModes::RANDOM).cloned().collect(),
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

        info!(
            "Read the prices of {} items, {} not in the shop, in {:.1?}",
            prices.prices.len(),
            prices.not_in_shop_descrs.len(),
            start.elapsed(),
        );

        let shop = Shop::new(&prices).map_err(|e| format!("Failed to encode the shop: {e}"))?;

        Ok(Self {
            fs,
            required_version,
            shop,
            maps,
            random_queue_options,
            battle_options,
            password_len_min: args.password_len_min,
            privacy_contact: args.privacy_contact.clone(),
            database,
        })

    }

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
