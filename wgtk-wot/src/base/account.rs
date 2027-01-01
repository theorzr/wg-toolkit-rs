//! A player of the server, see [`Account`].

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::io;

use tracing::{debug, info, warn};

use wgtk::app::entity::{BaseMethod, ClientMethod, ClusterMethod, EntityId, EntityRef, Method, Property};
use wgtk::app::base::{AccountEntity, Ctx, Entity, EntityData, Registration};
use wgtk::app::db::{AccountId, AccountRecord};
use wgtk::pickle::Value as PickleValue;
use wgtk::script::{Bytes, Pickle};
use wgtk::script_dict;

use crate::res::account_command::{
    command_name, CMD_ADD_INT_USER_SETTINGS, CMD_BUY_VEHICLE, CMD_DEL_INT_USER_SETTINGS, CMD_DEQUEUE_FROM_BATTLE_QUEUE,
    CMD_ENQUEUE_IN_BATTLE_QUEUE, CMD_EQUIP, CMD_EQUIP_OPTDEV, CMD_EQUIP_OPT_DEVS_SEQUENCE,
    CMD_LOG_CLIENT_XMPP_EVENTS, CMD_SELL_MULTIPLE_ITEMS,
    CMD_PRB_ASSIGN, CMD_PRB_CH_ARENA, CMD_PRB_CH_ARENAVOIP, CMD_PRB_CH_COMMENT, CMD_PRB_CH_ROUND, CMD_PRB_JOIN, CMD_PRB_KICK,
    CMD_PRB_LEAVE, CMD_PRB_NOT_READY, CMD_PRB_OPEN, CMD_PRB_READY, CMD_PRB_SWAP_TEAM, CMD_PRB_TEAM_NOT_READY, CMD_PRB_TEAM_READY,
    CMD_REQ_PREBATTLES, CMD_REQ_QUEUE_INFO, CMD_REQ_SERVER_STATS, CMD_RESET_SESSION_STAT, CMD_SET_ACTIVE_VEH_SEASON, CMD_SET_AND_FILL_LAYOUTS,
    CMD_SET_CUSTOM_ROLE_SLOT,
    CMD_SYNC_DATA, CMD_SYNC_DOSSIERS, CMD_SYNC_SHOP, REQUEST_ID_NO_RESPONSE, RES_CACHE, RES_FAILURE, RES_STREAM, RES_SUCCESS,
    TOKEN_TYPE_XMPPCS,
};
use crate::res::item_def::{VehicleClass, VehicleDef};
use crate::res::item_descr::IntCompactDescr;
use crate::res::consumable::ConsumableDef;
use crate::res::device::DeviceDef;

use super::prebattle::{
    Prebattle, PrebattleArenaVoip, PrebattleCommand, PrebattleJoinFailure, PrebattleRoster, PrebattleSettingChange, PrebattleSettings,
};
use super::garage::account::{self, CrewedVehicle, DeliveredVehicle, Garage, Money, Passports, VehicleRefill};
use super::garage::server_chat::{self, AccountRequest, ServerChatRequest, SERVER_CHANNEL_ID};
use super::garage::chat::{ChatActionData, GarageChatCommand, GarageChatResponse, NO_REQUEST_ID};
use super::garage::contact::{Contact, ContactKind, ContactPresence, ContactRefusal};
use super::random_queue::{queue_info, RandomQueue, RANDOM_QUEUE_TYPE};
use super::{invalid_data, pickle_dict, popup_notification, BaseState};
use super::garage::setting::{ClientSettingChanges, ClientSettings};
use super::messenger::{ChatAction, ChatArgs, BROADCAST_UNIT_MESSAGE, FIND_USERS_BY_NAME};
use super::garage::shop::{DeviceRequest, Shop, VehicleLayoutRequest, VehiclePurchase};
use super::battle::avatar::Avatar;
use super::battle::{Battle, Team};
use super::garage::player::Player;
use super::training::Training;


/// The account's sessions count, enough not to be a new player, until accounts are
/// stored.
const ACCOUNT_SESSIONS: u64 = 1000;
/// The version of the vehicle dossiers, any: the client drops its cached ones when
/// it differs from theirs.
const DOSSIERS_VERSION: i32 = 1;

/// Why a client is kicked once its player logs in again from another: what it shows,
/// and `ACCOUNT_KICK_REASONS.UNKNOWN`, the reason shown as is.
pub const KICKED_LOGGED_IN_AGAIN: &str = "Logged in again from another client";
/// Why a client is kicked from the garage of a base app draining for [`GARAGE_DRAIN_WAIT`],
/// what it shows. Our choice.
const KICKED_DRAINING: &str = "This server was replaced: log in again to play on the new one";
/// The reason a client is kicked for, as `onKickedFromServer` gives it:
/// `ACCOUNT_KICK_REASONS.UNKNOWN`, which has the client show the text it comes with.
pub const KICK_REASON_UNKNOWN: u8 = 0;

/// How long the players of a draining base app may stay in their garage, before they are
/// kicked, see [`Account::kick_from_garage`]. Our choice, about as long as a battle.
const GARAGE_DRAIN_WAIT: Duration = Duration::from_secs(15 * 60);
/// How often a player of a draining base app is looked at once [`GARAGE_DRAIN_WAIT`] is over, to be
/// kicked if it is in its garage. Our choice.
const GARAGE_KICK_PERIOD: Duration = Duration::from_secs(5);
/// How long a player entering the random queue waits for its answer before it is refused, or out of it
/// if it was in the former one: no base app may be there to host the queue. Our choice.
const ENQUEUE_WAIT: Duration = Duration::from_secs(30);
/// How long after the random queue ended the players in it enter the new one. Our choice: it is tried again
/// as often while no base app hosts one.
const ENQUEUE_AGAIN_PERIOD: Duration = Duration::from_secs(1);
/// The least time between two prebattle lists sent to a client, a request sooner being
/// answered once it is over. Our choice: each of the client's list requesters (its
/// prebattle mode's, each mode selector's) asks again 5 s after any list it gets, so
/// answering every request at once would multiply them each round. A requester asking
/// gets a list, or waits for one forever.
const PREBATTLE_LIST_INTERVAL: Duration = Duration::from_secs(1);
/// How often a player in its garage is told of its friends that came online, left, or went to a battle or back, and of
/// those that ask or accept to be one. Our choice.
const FRIENDS_CHECK_PERIOD: Duration = Duration::from_secs(15);
/// How many players a search finds at most, the client's `FIND_USERS_BY_NAME_MAX_RESULT_SIZE`.
const FOUND_PLAYERS_MAX: usize = 50;

/// What a player whose training room was on a server that stopped is told, in a
/// notification in their garage. Our choice.
const PREBATTLE_LOST_TEXT: &str = "The server hosting your training room stopped: create \
    another one, or join one from the list.";
/// What a player picking a training room's map that isn't played in training rooms is
/// told, in a notification in their garage, the map or its mode refused. Our choice.
const UNPLAYED_MAP_TEXT: &str = "This map or this game mode isn't played in training rooms \
    on this server: pick another map, in standard battle.";
/// What a player is told, in a notification in its garage, when the battle it was to join is lost, or
/// was hosted by no server. Our choice.
const UNPLACED_BATTLE_TEXT: &str = "No server could host your battle: try again in a moment.";
/// Why a vehicle can neither be changed nor fight, in a battle that its player left. Our choice.
const VEHICLE_IN_BATTLE_REFUSAL: &str = "This vehicle is still in battle";
/// The commands changing a player's garage, from `CMD_EQUIP` to `CMD_SELL_MULTIPLE_ITEMS`:
/// its vehicles, its crews, what it buys and sells, [`CMD_EQUIP_OPT_DEVS_SEQUENCE`] and [`CMD_SET_CUSTOM_ROLE_SLOT`] aside.
/// Those refused are told in its notification center too, see [`Account::refuse_command`].
const GARAGE_COMMANDS: RangeInclusive<i16> = CMD_EQUIP..=CMD_SELL_MULTIPLE_ITEMS;


/// A player in its garage, from when it logs in until its client goes to a battle, or is gone. During a
/// battle, the client plays an [`Avatar`] instead, and there is no account until it comes back:
///
/// ```text
///   Account                                        Battle
///   load           its settings and garage read
///   client_ready   its client is in its garage
///   battle_created                             <-  whoever launched it, with its vehicle
///   avatar_ready   its client goes to its avatar, made by the battle
///   destroyed
///                                              …  its client logs in again
///
///   load           another one, read again, on the least loaded base app
///   battle_over                                <-  what the player is told of its battle, if anything
///   client_ready   its client is in its garage
///   client_lost    destroyed
/// ```
///
/// A client gone from its battle without leaving it goes back to its avatar as it logs in again: there is
/// no account then either, but the client is given a virtual one, as it makes from it what its interface
/// needs in battle as well, the server's settings above all. It never sees its garage, which `showGUI` opens.
///
/// Those it plays with, the random queue, its prebattle and its battle, watch it, and it watches them:
/// its client is shown what they tell it, and that they are lost.
///
/// It stays on its base app, even one draining: the client hangs when switched to another one from its
/// garage, resetting its entities, and logs off when switched without. It is by launching a battle, or by
/// logging in again, that a player leaves a base app draining.
#[derive(Debug)]
pub struct Account {
    /// Its player.
    player: Player,
    /// Its settings.
    settings: ClientSettings,
    /// Its garage.
    garage: Garage,
    /// What it is told once in its garage: why it is back from a battle, say.
    notice: Option<String>,
    /// Whether its client got to its garage since it was made.
    entered_garage: bool,
    /// The random queue, if it is in it, or entering it.
    queue_entry: Option<QueueEntry>,
    /// The prebattle it is in, or joining.
    prebattle: Option<EntityRef<Prebattle>>,
    /// The id of the prebattle that its client shows, once in it.
    shown_prebattle_id: Option<EntityId>,
    /// What it asks the training list once out of its prebattle, which it leaves first.
    after_leave: Option<AfterLeave>,
    /// The battle it fights in, or joins.
    battle: Option<EntityRef<Battle>>,
    /// When it was last sent the prebattles' list.
    prebattles_listed_at: Option<Instant>,
    /// The requests of the prebattles' list made too soon after the last, one per request id,
    /// answered once [`PREBATTLE_LIST_INTERVAL`] is over.
    prebattle_lists_due: Vec<PrebattleListRequest>,
    /// Its friends as its client shows them, none until it has its contacts.
    friends: Option<BTreeMap<AccountId, Contact>>,
    /// Whether its contacts changed since they were last read to be checked, see [`Self::check_friends`].
    contacts_changed: bool,
    /// The players asking to be its friends, by their accounts, whom it was told of.
    told_friend_requests: BTreeSet<AccountId>,
    /// Whether a command that it wrote to the server is still being done.
    awaits_server_chat: bool,
}

/// What became of a player's answer to one that may have asked to be its friend.
#[derive(Debug)]
enum FriendAnswer {
    /// It is accepted, or can't be one more.
    Accepted(Result<Contact, ContactRefusal>),
    /// It is refused, its account and its name given.
    Refused(AccountId, String),
    /// Nobody of this name asked.
    NotAsked(String),
}

/// What an account is made from, read in the database as its player logs in.
#[derive(Debug)]
pub struct LoadedAccount {
    /// Its player.
    player: Player,
    /// Its settings.
    settings: ClientSettings,
    /// Its garage.
    garage: Garage,
}

/// An account in the random queue, or entering it. The queue may end meanwhile, its base app draining or
/// lost: the account then enters the new one, its client still showing it in the queue.
#[derive(Debug)]
struct QueueEntry {
    /// The queue that it entered last.
    queue: EntityRef<RandomQueue>,
    /// The vehicle it is to fight in.
    vehicle: CrewedVehicle,
    /// The class of that vehicle.
    vehicle_class: VehicleClass,
    /// Since when it waits for a queue to let it in, none once in it.
    asked_at: Option<Instant>,
    /// Whether its client shows it in the queue.
    shown: bool,
    /// Whether it asked to leave it.
    leaving: bool,
}

/// What a player asks the training list once out of its prebattle.
#[derive(Debug)]
enum AfterLeave {
    /// Create a prebattle with these settings.
    Create(PrebattleSettings),
    /// Join the prebattle of this id.
    Join(EntityId),
}

/// A request of the prebattles' list answered later.
#[derive(Debug)]
struct PrebattleListRequest {
    /// Its request id, which its answer goes to.
    request_id: i16,
    /// What it asks, `[prebattle type, sort key, idle only, first, last]`.
    args: Vec<i32>,
}

/// Why a client could not join a battle queue, numbered as the client's `JOIN_FAILURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueueJoinFailure {
    /// The queue takes nobody: no base app hosts it, or it doesn't exist.
    QueueFailure = 18,
}

script_dict! {
    /// How many players are online, on the player's cluster and the whole region.
    #[derive(Debug, Clone)]
    pub struct ServerStats {
        /// How many are on the player's cluster.
        pub clusterCCU: u32,
        /// How many are in its whole region.
        pub regionCCU: u32,
    }
}

impl Entity for Account {

    type State = BaseState;

    const NAME: &'static str = "Account";

    fn register(entity: &mut Registration<Self>) {

        entity
            .from_login()
            .on_client_ready(Self::client_ready)
            .on_client_kept(Self::client_kept)
            .on_client_lost(Self::client_lost)
            .on_replaced(Self::replaced)
            .on_drain(Self::draining)
            .on_gone(Self::queue_gone)
            .on_gone(Self::prebattle_gone)
            .on_gone(Self::battle_gone);

        entity
            .property(Self::NAME)
            .property(Self::INCARNATION_ID)
            .property(Self::REQUIRED_VERSION_2420)
            .property(Self::INITIAL_SERVER_SETTINGS)
            .method(Self::SHOW_GUI)
            .method(Self::ON_ARENA_CREATED)
            .method(Self::ON_CMD_RESPONSE)
            .method(Self::ON_CMD_RESPONSE_EXT)
            .method(Self::UPDATE)
            .method(Self::RECEIVE_SERVER_STATS)
            .method(Self::RECEIVE_QUEUE_INFO)
            .method(Self::ON_ENQUEUED)
            .method(Self::ON_ENQUEUE_FAILURE)
            .method(Self::RECEIVE_NOTIFICATION)
            .method(Self::ON_DEQUEUED)
            .method(Self::ON_KICKED_FROM_QUEUE)
            .method(Self::ON_TOKEN_RECEIVED)
            .method(Self::ON_KICKED_FROM_SERVER)
            .method(Self::ON_PREBATTLE_JOINED)
            .method(Self::ON_PREBATTLE_JOIN_FAILURE)
            .method(Self::ON_PREBATTLE_LEFT)
            .method(Self::ON_KICKED_FROM_PREBATTLE)
            .method(Self::UPDATE_PREBATTLE)
            .method(Self::ON_CHAT_ACTION)
            .method(Self::MESSENGER_ON_ACTION_BY_SERVER_CHAT2);

        entity
            .on(Self::DO_CMD_NO_ARGS, Self::command_no_args)
            .on(Self::DO_CMD_STR, Self::command_str)
            .on(Self::DO_CMD_INT, Self::command_int)
            .on(Self::DO_CMD_INT2, Self::command_int2)
            .on(Self::DO_CMD_INT3, Self::command_int3)
            .on(Self::DO_CMD_INT4, Self::command_int4)
            .on(Self::DO_CMD_INT_STR, Self::command_int_str)
            .on(Self::DO_CMD_INT2_STR, Self::command_int2_str)
            .on(Self::DO_CMD_INT3_STR, Self::command_int3_str)
            .on(Self::DO_CMD_INT_ARR, Self::command_int_arr)
            .on(Self::DO_CMD_STR_ARR, Self::command_str_arr)
            .on(Self::DO_CMD_INT_STR_ARR, Self::command_int_str_arr)
            .on(Self::DO_CMD_INT_ARR_STR_ARR, Self::command_int_arr_str_arr)
            .on(Self::REQUEST_TOKEN, Self::request_token)
            .on(Self::ACCOUNT_PREBATTLE_CREATE_TRAINING, Self::create_training)
            .on(Self::CHAT_COMMAND_FROM_CLIENT, Self::chat_command)
            .on(Self::MESSENGER_ON_ACTION_BY_CLIENT_CHAT2, Self::chat_action);

        entity
            .on(Self::STREAM, Self::answer_stream)
            .on(Self::QUEUE_JOINED, Self::queue_joined)
            .on(Self::QUEUE_LEFT, Self::queue_left)
            .on(Self::QUEUE_INFO, Self::tell_queue_info)
            .on(Self::PREBATTLE_CREATED, Self::prebattle_created)
            .on(Self::PREBATTLE_JOINED, Self::prebattle_joined)
            .on(Self::PREBATTLE_REFUSED, Self::prebattle_refused)
            .on(Self::PREBATTLE_LEFT, Self::prebattle_left)
            .on(Self::PREBATTLE_REPLACED, Self::prebattle_replaced)
            .on(Self::PREBATTLE_BACK, Self::prebattle_back)
            .on(Self::BATTLE_CREATED, Self::battle_created)
            .on(Self::AVATAR_READY, Self::avatar_ready)
            .on(Self::BATTLE_OVER, Self::battle_over)
            .on(Self::VEHICLE_LEFT_IN_BATTLE, Self::vehicle_left_in_battle)
            .on(Self::MONEY_GIVEN, Self::money_given);

    }

}

impl EntityData for Account {

    type Data = AccountRecord;

    type Loaded = LoadedAccount;

    fn load(state: &BaseState, account: AccountRecord) -> io::Result<LoadedAccount> {
        Ok(LoadedAccount {
            player: Player::new(account.id, &account.name, account.permissions.clone()),
            settings: state.database.settings(account.id)?,
            garage: state.database.garage(account.id)?,
        })
    }

    fn from_data(_ctx: &mut Ctx<Self>, loaded: LoadedAccount) -> io::Result<Self> {
        Ok(Self {
            player: loaded.player,
            settings: loaded.settings,
            garage: loaded.garage,
            notice: None,
            entered_garage: false,
            queue_entry: None,
            prebattle: None,
            shown_prebattle_id: None,
            after_leave: None,
            battle: None,
            prebattles_listed_at: None,
            prebattle_lists_due: Vec::new(),
            friends: None,
            contacts_changed: false,
            told_friend_requests: BTreeSet::new(),
            awaits_server_chat: false,
        })
    }

}

impl AccountEntity for Account {
    fn set_account_properties(ctx: &mut Ctx<Self>, account: &AccountRecord) {
        let me = ctx.me();
        ctx.set(me, Self::NAME, account.name.clone());
        ctx.set(me, Self::INCARNATION_ID, ACCOUNT_SESSIONS);
        ctx.set(me, Self::REQUIRED_VERSION_2420, ctx.state().required_version.clone());
        ctx.set(me, Self::INITIAL_SERVER_SETTINGS, server_settings());
    }
}

impl Account {

    /// Its player's name.
    pub const NAME: Property<Self, String> = Property::new("name");
    /// How many sessions the player had, the client telling new players by it.
    pub const INCARNATION_ID: Property<Self, u64> = Property::new("incarnationID");
    /// The client version the server requires, refusing others.
    pub const REQUIRED_VERSION_2420: Property<Self, String> = Property::new("requiredVersion_2420");
    /// A dict of the server's settings, of every feature the client reads at login.
    pub const INITIAL_SERVER_SETTINGS: Property<Self, Pickle> = Property::new("initialServerSettings");

    /// Enter its garage, with the context its client starts from.
    pub const SHOW_GUI: ClientMethod<Self, (Pickle,)> = Method::client("showGUI");
    /// Its battle is created: its client waits for its avatar.
    pub const ON_ARENA_CREATED: ClientMethod<Self, ()> = Method::client("onArenaCreated");
    /// How a command went, by its request id: a result id, and its error text.
    /// Its arguments: `request_id`, `result_id`, `error`.
    pub const ON_CMD_RESPONSE: ClientMethod<Self, (i16, i16, String)> = Method::client("onCmdResponse");
    /// How a command went, as `onCmdResponse`, with what it answers.
    /// Its arguments: `request_id`, `result_id`, `error`, `ext`.
    pub const ON_CMD_RESPONSE_EXT: ClientMethod<Self, (i16, i16, String, Pickle)> = Method::client("onCmdResponseExt");
    /// What changed of its account's data, as its client keeps it.
    pub const UPDATE: ClientMethod<Self, (Pickle,)> = Method::client("update");
    /// How many players are online.
    pub const RECEIVE_SERVER_STATS: ClientMethod<Self, (ServerStats,)> = Method::client("receiveServerStats");
    /// Who waits in the queues.
    pub const RECEIVE_QUEUE_INFO: ClientMethod<Self, (Pickle,)> = Method::client("receiveQueueInfo");
    /// It is in the queue of this type.
    pub const ON_ENQUEUED: ClientMethod<Self, (u8,)> = Method::client("onEnqueued");
    /// It could not join the queue of this type, why as `JOIN_FAILURE`, and an
    /// error text.
    /// Its arguments: `queue_type`, `error_code`, `error`.
    pub const ON_ENQUEUE_FAILURE: ClientMethod<Self, (u8, u8, String)> = Method::client("onEnqueueFailure");
    /// A notification of the notification center (WGNC), as its XML document.
    pub const RECEIVE_NOTIFICATION: ClientMethod<Self, (String,)> = Method::client("receiveNotification");
    /// It left the queue of this type, as it asked.
    pub const ON_DEQUEUED: ClientMethod<Self, (u8,)> = Method::client("onDequeued");
    /// It is no longer in the queue of this type, which its player is told.
    pub const ON_KICKED_FROM_QUEUE: ClientMethod<Self, (u8,)> = Method::client("onKickedFromQueue");
    /// The token of a type it requested.
    /// Its arguments: `request_id`, `token_type`, `data`.
    pub const ON_TOKEN_RECEIVED: ClientMethod<Self, (u16, u8, Pickle)> = Method::client("onTokenReceived");
    /// It is kicked, why, as this kind of kick, and until when, 0 for it to come back at once.
    /// Its arguments: `reason`, `kick_reason_type`, `expiry_time`.
    pub const ON_KICKED_FROM_SERVER: ClientMethod<Self, (String, u8, u32)> = Method::client("onKickedFromServer");
    /// It is in this prebattle.
    pub const ON_PREBATTLE_JOINED: ClientMethod<Self, (EntityId,)> = Method::client("onPrebattleJoined");
    /// It could not join a prebattle, why as `JOIN_FAILURE`.
    pub const ON_PREBATTLE_JOIN_FAILURE: ClientMethod<Self, (u8,)> = Method::client("onPrebattleJoinFailure");
    /// It left its prebattle, as it asked.
    pub const ON_PREBATTLE_LEFT: ClientMethod<Self, ()> = Method::client("onPrebattleLeft");
    /// It is no longer in its prebattle, why as `KICK_REASON`.
    pub const ON_KICKED_FROM_PREBATTLE: ClientMethod<Self, (u8,)> = Method::client("onKickedFromPrebattle");
    /// Something changed in its prebattle, a `PREBATTLE_UPDATE` and its data.
    pub const UPDATE_PREBATTLE: ClientMethod<Self, (u8, Bytes)> = Method::client("updatePrebattle");
    /// An action of the old chat (`chat_shared`), answering one of its
    /// requests.
    pub const ON_CHAT_ACTION: ClientMethod<Self, (ChatActionData,)> = Method::client("onChatAction");
    /// A chat action of the server, `MESSENGER_ACTION_IDS`, for the client's
    /// request of this id, 0 for none, see the prebattle's `chat` module.
    /// Its arguments: `action_id`, `request_id`, `args`.
    pub const MESSENGER_ON_ACTION_BY_SERVER_CHAT2: ClientMethod<Self, (i16, u16, ChatArgs)> = Method::client("messenger_onActionByServer_chat2");
    /// A command of its client, by its request id and its code, as the others below.
    pub const DO_CMD_NO_ARGS: BaseMethod<Self, (i16, i16)> = Method::base("doCmdNoArgs");
    /// A command with a string.
    /// Its arguments: `request_id`, `cmd`, `arg`.
    pub const DO_CMD_STR: BaseMethod<Self, (i16, i16, String)> = Method::base("doCmdStr");
    /// A command with an integer.
    /// Its arguments: `request_id`, `cmd`, `arg`.
    pub const DO_CMD_INT: BaseMethod<Self, (i16, i16, i64)> = Method::base("doCmdInt");
    /// A command with two integers.
    /// Its arguments: `request_id`, `cmd`, `arg0`, `arg1`.
    pub const DO_CMD_INT2: BaseMethod<Self, (i16, i16, i64, i64)> = Method::base("doCmdInt2");
    /// A command with three integers.
    /// Its arguments: `request_id`, `cmd`, `arg0`, `arg1`, `arg2`.
    pub const DO_CMD_INT3: BaseMethod<Self, (i16, i16, i64, i64, i64)> = Method::base("doCmdInt3");
    /// A command with four integers.
    /// Its arguments: `request_id`, `cmd`, `arg0`, `arg1`, `arg2`, `arg3`.
    pub const DO_CMD_INT4: BaseMethod<Self, (i16, i16, i64, i64, i64, i64)> = Method::base("doCmdInt4");
    /// A command with an integer and a string.
    /// Its arguments: `request_id`, `cmd`, `int`, `string`.
    pub const DO_CMD_INT_STR: BaseMethod<Self, (i16, i16, i64, String)> = Method::base("doCmdIntStr");
    /// A command with two integers and a string.
    /// Its arguments: `request_id`, `cmd`, `int0`, `int1`, `string`.
    pub const DO_CMD_INT2_STR: BaseMethod<Self, (i16, i16, i64, i64, String)> = Method::base("doCmdInt2Str");
    /// A command with three integers and a string.
    /// Its arguments: `request_id`, `cmd`, `int0`, `int1`, `int2`, `string`.
    pub const DO_CMD_INT3_STR: BaseMethod<Self, (i16, i16, i64, i64, i64, String)> = Method::base("doCmdInt3Str");
    /// A command with some integers.
    /// Its arguments: `request_id`, `cmd`, `args`.
    pub const DO_CMD_INT_ARR: BaseMethod<Self, (i16, i16, Vec<i32>)> = Method::base("doCmdIntArr");
    /// A command with some strings.
    /// Its arguments: `request_id`, `cmd`, `args`.
    pub const DO_CMD_STR_ARR: BaseMethod<Self, (i16, i16, Vec<String>)> = Method::base("doCmdStrArr");
    /// A command with an integer and some strings.
    /// Its arguments: `request_id`, `cmd`, `int`, `strings`.
    pub const DO_CMD_INT_STR_ARR: BaseMethod<Self, (i16, i16, i64, Vec<String>)> = Method::base("doCmdIntStrArr");
    /// A command with some integers and some strings.
    /// Its arguments: `request_id`, `cmd`, `ints`, `strings`.
    pub const DO_CMD_INT_ARR_STR_ARR: BaseMethod<Self, (i16, i16, Vec<i64>, Vec<String>)> = Method::base("doCmdIntArrStrArr");
    /// Its client requests a token of this type, answered with `onTokenReceived`.
    pub const REQUEST_TOKEN: BaseMethod<Self, (u16, u8)> = Method::base("requestToken");
    /// Create a training room, on this map, of rounds this long, in seconds, open to all or not, with
    /// this comment.
    /// Its arguments: `arena_type_id`, `round_length`, `opened`, `comment`.
    pub const ACCOUNT_PREBATTLE_CREATE_TRAINING: BaseMethod<Self, (i32, i32, bool, String)> = Method::base("accountPrebattle_createTraining");
    /// A command of the old chat (`chat_shared`), answered with `onChatAction`.
    /// Its arguments: `request_id`, `action`, `channel`, `int_arg`, `short_arg`, `str_arg`,
    /// `str_arg2`.
    pub const CHAT_COMMAND_FROM_CLIENT: BaseMethod<Self, (i64, u8, EntityId, i64, i16, String, String)> = Method::base("chatCommandFromClient");
    /// A chat action of the client, `MESSENGER_ACTION_IDS`, as its request of
    /// this id, see the prebattle's `chat` module.
    /// Its arguments: `action_id`, `request_id`, `args`.
    pub const MESSENGER_ON_ACTION_BY_CLIENT_CHAT2: BaseMethod<Self, (i16, u16, ChatArgs)> = Method::base("messenger_onActionByClient_chat2");

    /// The data that it asked with this request, compressed, streamed to its client.
    pub const STREAM: ClusterMethod<Self, (i16, Vec<u8>)> = Method::cluster("stream");

    /// It is in the random queue, as it asked.
    pub const QUEUE_JOINED: ClusterMethod<Self, ()> = Method::cluster("queue_joined");
    /// It is out of the random queue, as it asked.
    pub const QUEUE_LEFT: ClusterMethod<Self, ()> = Method::cluster("queue_left");
    /// How many vehicles of each class are in the random queue, by [`VehicleClass`], as it asked.
    pub const QUEUE_INFO: ClusterMethod<Self, ([u32; 5],)> = Method::cluster("queue_info");

    /// The prebattle that it asked for, created for it or found: it joins it.
    pub const PREBATTLE_CREATED: ClusterMethod<Self, (EntityRef<Prebattle>,)> = Method::cluster("prebattle_created");
    /// It is in this prebattle, which its client shows by this id.
    pub const PREBATTLE_JOINED: ClusterMethod<Self, (EntityRef<Prebattle>, EntityId)> = Method::cluster("prebattle_joined");
    /// This prebattle doesn't let it in.
    pub const PREBATTLE_REFUSED: ClusterMethod<Self, (EntityRef<Prebattle>, PrebattleJoinFailure)> = Method::cluster("prebattle_refused");
    /// It is out of this prebattle, its client being told why.
    pub const PREBATTLE_LEFT: ClusterMethod<Self, (EntityRef<Prebattle>,)> = Method::cluster("prebattle_left");
    /// The prebattle that it is in, the first one, ends as its base app drains, made again as the second:
    /// it joins it.
    pub const PREBATTLE_REPLACED: ClusterMethod<Self, (EntityRef<Prebattle>, EntityRef<Prebattle>)> = Method::cluster("prebattle_replaced");
    /// The prebattle that it is absent from still has its place, made again after its battle, or its player
    /// having been offline: it joins it, if free in its garage.
    pub const PREBATTLE_BACK: ClusterMethod<Self, (EntityRef<Prebattle>,)> = Method::cluster("prebattle_back");

    /// A battle that it fights in, launched with the vehicle it gave.
    pub const BATTLE_CREATED: ClusterMethod<Self, (EntityRef<Battle>,)> = Method::cluster("battle_created");
    /// Its avatar in this battle, which its client goes to.
    pub const AVATAR_READY: ClusterMethod<Self, (EntityRef<Battle>, EntityRef<Avatar>)> = Method::cluster("avatar_ready");
    /// Its battle is over for it, which its player is told, with this if anything: called as the account is
    /// made again for a client back from its battle, or if that client never left its garage.
    pub const BATTLE_OVER: ClusterMethod<Self, (Option<String>,)> = Method::cluster("battle_over");
    /// It is out of this battle, which it never got to, but its vehicle of this inventory id stays there until its end.
    pub const VEHICLE_LEFT_IN_BATTLE: ClusterMethod<Self, (EntityRef<Battle>, i64)> = Method::cluster("vehicle_left_in_battle");
    /// Another player gave it money, or took some, in the database: it reads it again there.
    pub const MONEY_GIVEN: ClusterMethod<Self, ()> = Method::cluster("money_given");

    // -- Its client --

    /// Its client is in its garage, logged in or back from a battle, as the captured server brings it
    /// there: its account, then `showGUI`.
    fn client_ready(&mut self, ctx: &mut Ctx<Self>) {

        self.entered_garage = true;
        info!(account_id = %self.player.id, "Brought a client to its garage");
        ctx.call(ctx.me(), Self::SHOW_GUI, (show_gui_ctx(self.player.id),));

        // Told at once of those over since its garage was read.
        for &battle in self.garage.battles.values() {
            ctx.watch(battle);
        }

        if let Some(notice) = self.notice.take() {
            self.notify(ctx, "Back in your garage", &notice);
        }

    }

    /// Tell its client this in its notification center, with this topic.
    fn notify(&self, ctx: &mut Ctx<Self>, topic: &str, body: &str) {
        ctx.call(ctx.me(), Self::RECEIVE_NOTIFICATION, (popup_notification(topic, body),));
    }

    /// Its avatar didn't take its client, which stays in its garage.
    fn client_kept(&mut self, ctx: &mut Ctx<Self>) {
        self.refuse_battle(ctx, UNPLACED_BATTLE_TEXT);
    }

    /// Its battle takes place without it, still in its garage: it is told why, and is out of the
    /// prebattle or the queue it came from.
    fn refuse_battle(&mut self, ctx: &mut Ctx<Self>, why: &str) {

        info!(account_id = %self.player.id, "Kept a client out of its battle: {why}");
        self.forget_battle(ctx);
        self.notify(ctx, "Battle not joined", why);

        if self.shown_prebattle_id.take().is_some() {
            Prebattle::kick_from_lost(ctx, ctx.me());
        } else {
            ctx.call(ctx.me(), Self::ON_KICKED_FROM_QUEUE, (RANDOM_QUEUE_TYPE,));
        }

    }

    /// Its battle is over for it, which goes on without it.
    fn forget_battle(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(battle) = self.battle.take() {
            ctx.unwatch(battle);
            ctx.call(battle, Battle::LEAVE, (ctx.me(),));
        }
    }

    /// Its client is gone: those it plays with, watching it, are told that it is too.
    fn client_lost(&mut self, ctx: &mut Ctx<Self>) {
        info!(account_id = %self.player.id, "Destroyed an account: its client is gone");
        ctx.destroy(ctx.me());
    }

    /// Its player logged in again from another client: this one is told so.
    fn replaced(&mut self, ctx: &mut Ctx<Self>) {
        ctx.call(ctx.me(), Self::ON_KICKED_FROM_SERVER, (KICKED_LOGGED_IN_AGAIN.to_string(), KICK_REASON_UNKNOWN, 0));
    }

    /// Its base app drains: its client may stay for [`GARAGE_DRAIN_WAIT`] in its garage, which it is told,
    /// once there if it isn't yet.
    fn draining(&mut self, ctx: &mut Ctx<Self>) {
        ctx.after(GARAGE_DRAIN_WAIT, Self::kick_from_garage);
        if self.entered_garage {
            self.notify(ctx, "Server being replaced", &draining_text());
        } else if self.notice.is_none() {
            self.notice = Some(draining_text());
        }
    }

    /// Kick its client if it is in its garage, and not about to go to a battle, and look again later
    /// if not, see [`KICKED_DRAINING`].
    fn kick_from_garage(&mut self, ctx: &mut Ctx<Self>) {
        if ctx.has_client(ctx.me()) && self.battle.is_none() {
            info!(account_id = %self.player.id, "Kicked a client: draining");
            ctx.call(ctx.me(), Self::ON_KICKED_FROM_SERVER, (KICKED_DRAINING.to_string(), KICK_REASON_UNKNOWN, 0));
            ctx.disconnect(ctx.me());
        } else {
            ctx.after(GARAGE_KICK_PERIOD, Self::kick_from_garage);
        }
    }

    // -- The commands of its client --

    fn command_no_args(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    /// Answer a command that this server doesn't know.
    fn refuse_unknown(&self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16) {

        let command_name = command_name(cmd)
            .map(str::to_string)
            .unwrap_or_else(|| format!("command {cmd}"));

        info!(account_id = %self.player.id, code = cmd, "Refused a command: not supported, {command_name}");
        self.refuse_command(ctx, request_id, cmd, &format!("This server can't do this yet ({command_name})"));

    }

    /// Answer a command as failed, with why. A player asking for a change of its garage is told in
    /// its notification center too, as the client keeps some of these failures to itself.
    fn refuse_command(&self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, why: &str) {
        if request_id != REQUEST_ID_NO_RESPONSE {
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_FAILURE, why.to_string()));
        }
        if GARAGE_COMMANDS.contains(&cmd) || matches!(cmd, CMD_EQUIP_OPT_DEVS_SEQUENCE | CMD_SET_CUSTOM_ROLE_SLOT) {
            self.notify(ctx, "Not done", why);
        }
    }

    fn command_str(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, arg: String) {
        match cmd {
            CMD_PRB_CH_COMMENT => self.change_prebattle(ctx, request_id, PrebattleSettingChange::Comment { comment: arg }),
            // Without effect, as nothing depends on it yet.
            CMD_RESET_SESSION_STAT => self.accept_command(ctx, request_id),
            _ => self.refuse_unknown(ctx, request_id, cmd),
        }
    }

    /// Answer a command as done, if it waits for its answer.
    fn accept_command(&self, ctx: &mut Ctx<Self>, request_id: i16) {
        if request_id != REQUEST_ID_NO_RESPONSE {
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_SUCCESS, String::new()));
        }
    }

    fn command_int(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, arg: i64) {
        match cmd {
            CMD_DEQUEUE_FROM_BATTLE_QUEUE if arg == i64::from(RANDOM_QUEUE_TYPE) => self.leave_queue(ctx),
            _ => self.refuse_unknown(ctx, request_id, cmd),
        }
    }

    fn command_int2(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _arg0: i64, _arg1: i64) {
        match cmd {
            // Without effect, as nothing depends on it yet.
            CMD_SET_ACTIVE_VEH_SEASON => self.accept_command(ctx, request_id),
            _ => self.refuse_unknown(ctx, request_id, cmd),
        }
    }

    fn command_int3(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, arg0: i64, arg1: i64, arg2: i64) {
        match cmd {
            CMD_REQ_SERVER_STATS => self.tell_server_stats(ctx),
            // `[revision, len, crc32]` of the client's cached shop.
            CMD_SYNC_SHOP => self.sync_shop(ctx, request_id, arg1, arg2),
            // `[revision, crc32 of the cached data, 0]`.
            CMD_SYNC_DATA => {
                let synced = self.sync_data(ctx, request_id, arg0);
                self.end_command(ctx, request_id, cmd, synced);
            }
            // `[cache version, latest change time in cache, 0]`.
            CMD_SYNC_DOSSIERS => {
                let synced = self.sync_dossiers(ctx, request_id);
                self.end_command(ctx, request_id, cmd, synced);
            }
            // `[shop's revision, vehicle's inventory id, slot]`.
            CMD_SET_CUSTOM_ROLE_SLOT => {
                self.change_slot(ctx, request_id, arg1, arg2);
            }
            CMD_REQ_QUEUE_INFO if arg0 == i64::from(RANDOM_QUEUE_TYPE) => {
                ctx.call(ctx.global::<RandomQueue>(), RandomQueue::INFO, (ctx.me(),));
            }
            // `[prebattle id, cluster id, 0]`, never answered: the client is shown the
            // prebattle, or told why not.
            CMD_PRB_JOIN => self.join_prebattle(ctx, EntityId(arg0 as u32)),
            // `[vehicle inventory id]`.
            CMD_PRB_READY => self.ready_in_prebattle(ctx, request_id, arg0),
            CMD_PRB_NOT_READY => self.command_prebattle(ctx, request_id, PrebattleCommand::NotReady),
            // `[member's account id, roster, group]`.
            CMD_PRB_ASSIGN => match PrebattleRoster::from_wire(arg1) {
                Some(roster) => {
                    let command = PrebattleCommand::Assign { member_id: EntityId(arg0 as u32), roster };
                    self.command_prebattle(ctx, request_id, command);
                }
                None => self.refuse_command(ctx, request_id, cmd, "No such roster"),
            }
            CMD_PRB_SWAP_TEAM => self.command_prebattle(ctx, request_id, PrebattleCommand::SwapTeams),
            // `[team, forced, 0]`.
            CMD_PRB_TEAM_READY => match Team::from_wire(arg0) {
                Some(team) => self.command_prebattle(ctx, request_id, PrebattleCommand::TeamReady { team }),
                None => self.refuse_command(ctx, request_id, cmd, "No such team"),
            }
            // `[team, 0, 0]`.
            CMD_PRB_TEAM_NOT_READY => match Team::from_wire(arg0) {
                Some(team) => self.command_prebattle(ctx, request_id, PrebattleCommand::TeamNotReady { team }),
                None => self.refuse_command(ctx, request_id, cmd, "No such team"),
            }
            // `[member's account id]`.
            CMD_PRB_KICK => {
                let command = PrebattleCommand::Kick { member_id: EntityId(arg0 as u32) };
                self.command_prebattle(ctx, request_id, command);
            }
            // `[arena type id]`.
            CMD_PRB_CH_ARENA => self.change_prebattle_map(ctx, request_id, arg0 as i32),
            CMD_PRB_CH_ROUND => {
                self.change_prebattle(ctx, request_id, PrebattleSettingChange::RoundLength { round_length: arg0 as i32 });
            }
            CMD_PRB_OPEN => self.change_prebattle(ctx, request_id, PrebattleSettingChange::Opened { opened: arg0 != 0 }),
            CMD_PRB_CH_ARENAVOIP => match PrebattleArenaVoip::from_wire(arg0) {
                Some(arena_voip) => self.change_prebattle(ctx, request_id, PrebattleSettingChange::ArenaVoip { arena_voip }),
                None => self.refuse_command(ctx, request_id, cmd, "No such voice channels"),
            }
            CMD_PRB_LEAVE => {
                self.accept_command(ctx, request_id);
                self.leave_prebattle(ctx);
            }
            _ => self.refuse_unknown(ctx, request_id, cmd),
        }
    }

    /// How many players are online, here only.
    fn tell_server_stats(&self, ctx: &mut Ctx<Self>) {
        let online = ctx.client_count() as u32;
        ctx.call(ctx.me(), Self::RECEIVE_SERVER_STATS, (ServerStats { clusterCCU: online, regionCCU: online },));
    }

    /// The shop, unless its client has it cached, of this length and CRC32.
    fn sync_shop(&mut self, ctx: &mut Ctx<Self>, request_id: i16, len: i64, crc32: i64) {
        let shop = &ctx.state().shop;
        if shop.is_cached(len, crc32) {
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_CACHE, String::new()));
        } else {
            self.stream(ctx, request_id, &shop.data);
        }
    }

    /// Answer a command with a stream of its data, compressed.
    fn stream(&self, ctx: &mut Ctx<Self>, request_id: i16, data: &[u8]) {
        ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_STREAM, String::new()));
        ctx.push_resource(ctx.me(), request_id as u16, account::resource_description(data), data);
    }

    /// Its account's data: nothing new from its own revision, the updates being sent as they happen,
    /// else a full sync, from revision 0 or from another one, its client then asking again from its
    /// own revision.
    fn sync_data(&mut self, ctx: &mut Ctx<Self>, request_id: i16, revision: i64) -> io::Result<()> {

        let current = self.player.revision;
        if revision == current {
            let ext = pickle_dict([("prevRev", PickleValue::from(revision)), ("rev", PickleValue::from(current))]);
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE_EXT, (request_id, RES_SUCCESS, String::new(), Pickle(ext)));
        } else {
            let data = account::compress(&self.garage.data(current, &self.settings, &ctx.state().shop))?;
            self.stream(ctx, request_id, &data);
        }

        Ok(())

    }

    /// End a command of its client. One that failed is answered so, with why: the client waits for
    /// the answer of its commands, some of them holding its garage until then.
    fn end_command(&self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, done: io::Result<()>) {
        if let Err(e) = done {
            warn!(account_id = %self.player.id, code = cmd, "Failed to answer a command: {e}");
            self.refuse_command(ctx, request_id, cmd, &format!("The server failed to do this: {e}"));
        }
    }

    /// The `(cache version, [(vehicle type, change time, dossier)])` changed since its client's: there
    /// are no vehicle dossiers yet.
    fn sync_dossiers(&self, ctx: &mut Ctx<Self>, request_id: i16) -> io::Result<()> {
        let data = account::compress(&wgtk::pickle!((DOSSIERS_VERSION, [])))?;
        self.stream(ctx, request_id, &data);
        Ok(())
    }

    fn command_int4(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _arg0: i64, _arg1: i64, _arg2: i64, _arg3: i64) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int_str(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _int: i64, _string: String) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int2_str(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _int0: i64, _int1: i64, _string: String) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int3_str(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i16,
        cmd: i16,
        _int0: i64,
        _int1: i64,
        _int2: i64,
        _string: String,
    ) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int_arr(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, args: Vec<i32>) {

        let done = match cmd {
            CMD_ADD_INT_USER_SETTINGS |
            CMD_DEL_INT_USER_SETTINGS => self.change_settings_command(ctx, request_id, cmd, &args),
            CMD_BUY_VEHICLE => self.buy_vehicle(ctx, request_id, &args),
            CMD_SET_AND_FILL_LAYOUTS => self.fill_vehicle(ctx, request_id, &args),
            CMD_EQUIP_OPTDEV => self.change_devices(ctx, request_id, cmd, DeviceRequest::from_slot_args(&args)),
            CMD_EQUIP_OPT_DEVS_SEQUENCE => self.change_devices(ctx, request_id, cmd, DeviceRequest::from_sequence_args(&args)),
            CMD_ENQUEUE_IN_BATTLE_QUEUE => self.enqueue(ctx, &args),
            CMD_REQ_PREBATTLES => return self.list_prebattles(ctx, request_id, args),
            _ => return self.refuse_unknown(ctx, request_id, cmd),
        };

        self.end_command(ctx, request_id, cmd, done);

    }

    /// Its client changes its settings.
    fn change_settings_command(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, args: &[i32]) -> io::Result<()> {

        let changes = ClientSettingChanges::of_command(cmd, args)
            .ok_or_else(|| invalid_data("Changing the settings with another command"))?;

        let diff = changes.to_value();
        self.settings.change(&changes)?;

        let account_id = self.player.id;
        ctx.run_apart(
            move |state| state.database.settings_change(account_id, &changes),
            |account, _, changed| account.log_saved("settings", changed),
        );

        self.update_client(ctx, [("intUserSettings", diff)]);
        self.accept_command(ctx, request_id);
        Ok(())

    }

    /// What was changed of it, this, was saved in the database, or not.
    fn log_saved(&self, what: &str, saved: io::Result<()>) {
        if let Err(e) = saved {
            warn!(account_id = %self.player.id, "Failed to save a player's {what}: {e}");
        }
    }

    /// Update its client's account data with these sections, to its next revision.
    fn update_client(&mut self, ctx: &mut Ctx<Self>, diff: impl IntoIterator<Item = (&'static str, PickleValue)>) {
        let prev_rev = self.player.revision;
        self.player.revision += 1;
        let revs = [("prevRev", PickleValue::from(prev_rev)), ("rev", PickleValue::from(self.player.revision))];
        ctx.call(ctx.me(), Self::UPDATE, (Pickle(pickle_dict(diff.into_iter().chain(revs))),));
    }

    /// It buys a vehicle, see [`VehiclePurchase::from_args`]. The definition of the vehicle is read apart, then the purchase
    /// is made by [`Self::deliver_vehicle`].
    fn buy_vehicle(&mut self, ctx: &mut Ctx<Self>, request_id: i16, args: &[i32]) -> io::Result<()> {

        let purchase = VehiclePurchase::from_args(args)
            .ok_or_else(|| invalid_data("Buying no vehicle"))?;

        if let Some(refusal) = self.purchase_refusal(ctx.state(), &purchase) {
            self.refuse_purchase(ctx, request_id, &purchase, refusal);
            return Ok(());
        }

        let vehicle_descr = purchase.vehicle_descr;
        ctx.run_apart(
            move |state| {
                let vehicle_def = VehicleDef::load_by_id(&state.fs, vehicle_descr.nation, vehicle_descr.id)?;
                let passports = Passports::load(&state.fs, vehicle_descr.nation)?;
                let consumable_defs = ConsumableDef::load_all(&state.fs)?;
                Ok((vehicle_def, consumable_defs, passports))
            },
            move |account, ctx, loaded: io::Result<_>| {
                let delivered = loaded.and_then(|(vehicle_def, consumable_defs, passports)| {
                    account.deliver_vehicle(ctx, request_id, &purchase, &vehicle_def, &consumable_defs, &passports)
                });
                account.end_command(ctx, request_id, CMD_BUY_VEHICLE, delivered);
            },
        );

        Ok(())

    }

    /// Add to its garage a vehicle it buys, now that its definition is read, and save it in the database. The garage may have
    /// changed meanwhile, with another purchase, so everything is checked again.
    ///
    /// The crew, fully trained, and the shells always come with the vehicle, though the player only pays for those it asked:
    /// it can't get them on their own yet.
    fn deliver_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i16,
        purchase: &VehiclePurchase,
        vehicle_def: &VehicleDef,
        consumable_defs: &[ConsumableDef],
        passports: &Passports,
    ) -> io::Result<()> {

        let state = ctx.state();
        let price = state.shop.vehicle_price(purchase, vehicle_def)
            .ok_or_else(|| invalid_data("this vehicle has no price in credits, gold or bonds"))?;

        let refusal = self.purchase_refusal(state, purchase)
            .or_else(|| (!self.garage.money.covers(price)).then_some("You don't have enough money for this vehicle"));
        if let Some(refusal) = refusal {
            self.refuse_purchase(ctx, request_id, purchase, refusal);
            return Ok(());
        }

        let vehicle_id = self.add_vehicle(ctx, vehicle_def, consumable_defs, passports, price);
        info!(account_id = %self.player.id, vehicle_id, ?price, "Sold a vehicle: {}", vehicle_def.name);

        self.accept_command(ctx, request_id);
        Ok(())

    }

    /// Add this vehicle to its garage with its crew, for this price that it has the money for, saved in the database and shown
    /// by its client. Its inventory id.
    fn add_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicle_def: &VehicleDef,
        consumable_defs: &[ConsumableDef],
        passports: &Passports,
        price: Money,
    ) -> i64 {

        let account_id = self.player.id;
        let delivered = DeliveredVehicle::new(vehicle_def, consumable_defs, passports, self.garage.next_tankman_id());
        let vehicle_id = self.garage.buy(delivered.clone(), price);
        let diff = self.garage.bought_value(vehicle_id, &ctx.state().shop);

        ctx.run_apart(
            move |state| state.database.garage_buy_vehicle(account_id, vehicle_id, &delivered, price),
            |account, _, bought| account.log_saved("new vehicle", bought),
        );

        self.update_client(ctx, diff);
        vehicle_id

    }

    /// Answer a purchase that is refused, with why.
    fn refuse_purchase(&self, ctx: &mut Ctx<Self>, request_id: i16, purchase: &VehiclePurchase, refusal: &str) {
        info!(account_id = %self.player.id, vehicle = purchase.vehicle_descr.to_int(), "Refused to sell a vehicle: {refusal}");
        self.refuse_command(ctx, request_id, CMD_BUY_VEHICLE, refusal);
    }

    /// Why it can't buy this vehicle, its price aside, if it can't.
    fn purchase_refusal(&self, state: &BaseState, purchase: &VehiclePurchase) -> Option<&'static str> {
        if purchase.rented {
            Some("Vehicles can't be rented on this server")
        } else if state.shop.vehicle_class(purchase.vehicle_descr).is_none() {
            Some("This vehicle isn't sold")
        } else if self.garage.has_vehicle(purchase.vehicle_descr) {
            Some("You already have this vehicle")
        } else if self.garage.is_full() {
            Some("Your garage is full")
        } else {
            None
        }
    }

    /// It puts shells and consumables in one of its vehicles, see [`VehicleLayoutRequest::from_args`]. The definitions of the
    /// vehicle and of the consumables are read apart, then it is done by [`Self::refill_vehicle`].
    fn fill_vehicle(&mut self, ctx: &mut Ctx<Self>, request_id: i16, args: &[i32]) -> io::Result<()> {

        let request = VehicleLayoutRequest::from_args(args)
            .ok_or_else(|| invalid_data("Filling a vehicle with nothing known"))?;

        let Some(vehicle) = self.garage.vehicle(request.vehicle_id) else {
            self.refuse_refill(ctx, request_id, request.vehicle_id, "You don't have this vehicle");
            return Ok(());
        };

        if request.shells.is_none() && request.consumables.is_none() {
            self.accept_command(ctx, request_id);
            return Ok(());
        }

        let vehicle_descr = vehicle.descr.int_descr();
        ctx.run_apart(
            move |state| {
                let vehicle_def = VehicleDef::load_by_id(&state.fs, vehicle_descr.nation, vehicle_descr.id)?;
                let consumable_defs = ConsumableDef::load_all(&state.fs)?;
                Ok((vehicle_def, consumable_defs))
            },
            move |account, ctx, loaded: io::Result<_>| {
                let refilled = loaded.and_then(|(vehicle_def, consumable_defs)| {
                    account.refill_vehicle(ctx, request_id, request, &vehicle_def, &consumable_defs)
                });
                account.end_command(ctx, request_id, CMD_SET_AND_FILL_LAYOUTS, refilled);
            },
        );

        Ok(())

    }

    /// Put these shells and consumables in its vehicle, now that its definition is read, buying those it doesn't have, and save
    /// it in the database: all of it, or nothing if something is refused.
    fn refill_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i16,
        request: VehicleLayoutRequest,
        vehicle_def: &VehicleDef,
        consumable_defs: &[ConsumableDef],
    ) -> io::Result<()> {

        let vehicle_id = request.vehicle_id;
        let refusal = self.garage.battles.contains_key(&vehicle_id)
            .then_some(VEHICLE_IN_BATTLE_REFUSAL)
            .or_else(|| vehicle_def.ammo_refusal(request.shells.as_ref()?))
            .or_else(|| vehicle_def.consumables_refusal(request.consumables.as_ref()?, consumable_defs));
        if let Some(refusal) = refusal {
            self.refuse_refill(ctx, request_id, vehicle_id, refusal);
            return Ok(());
        }

        if self.garage.vehicle(vehicle_id).is_none() {
            return Err(invalid_data("this vehicle is gone"));
        }

        let refill = VehicleRefill {
            vehicle_id,
            shells: request.shells.and_then(|shells| self.garage.shell_refill(vehicle_id, shells)),
            consumables: request.consumables
                .and_then(|descrs| self.garage.consumable_refill(vehicle_id, descrs, consumable_defs)),
        };

        let shop = &ctx.state().shop;
        let mut price = Money::default();
        let mut bought_shells = Vec::new();
        for &(shell_descr, count) in refill.shells.iter().flat_map(|shells| &shells.bought_shells) {
            bought_shells.push(Self::bought_value(shop, shell_descr, count, &mut price)?);
        }
        let mut bought_consumables = Vec::new();
        for &descr in refill.consumables.iter().flat_map(|consumables| &consumables.bought_descrs) {
            bought_consumables.push(Self::bought_value(shop, descr, 1, &mut price)?);
        }

        if !self.garage.money.covers(price) {
            self.refuse_refill(ctx, request_id, vehicle_id, "You don't have enough money for this");
            return Ok(());
        }

        let account_id = self.player.id;
        self.garage.refill(&refill, price);
        let diff = self.garage.refilled_value(&refill);
        info!(
            %account_id,
            vehicle_id,
            ?price,
            shells = refill.shells.is_some(),
            consumables = refill.consumables.is_some(),
            "Refilled a vehicle: {}", vehicle_def.name,
        );

        ctx.run_apart(
            move |state| state.database.garage_refill(account_id, &refill, price),
            |account, _, refilled| account.log_saved("vehicle's shells and consumables", refilled),
        );

        self.update_client(ctx, diff);
        if request_id != REQUEST_ID_NO_RESPONSE {
            let ext = Pickle(pickle_dict([
                ("shells", PickleValue::List(bought_shells)),
                ("eqs", PickleValue::List(bought_consumables)),
            ]));
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE_EXT, (request_id, RES_SUCCESS, String::new(), ext));
        }
        Ok(())

    }

    /// So many of this item bought in this shop, as its client is told it, what they cost added to this price.
    fn bought_value(shop: &Shop, descr: IntCompactDescr, count: u32, price: &mut Money) -> io::Result<PickleValue> {

        let item_price = shop.item_price(descr)
            .ok_or_else(|| invalid_data("this item has no price in credits, gold or bonds"))?
            * i64::from(count);

        *price += item_price;
        Ok(wgtk::pickle!(((descr.to_int()), ((item_price.credits), (item_price.gold), (item_price.bonds)), (count))))

    }

    /// Answer that a vehicle isn't filled, with why.
    fn refuse_refill(&self, ctx: &mut Ctx<Self>, request_id: i16, vehicle_id: i64, refusal: &str) {
        info!(account_id = %self.player.id, vehicle_id, "Refused to fill a vehicle: {refusal}");
        self.refuse_command(ctx, request_id, CMD_SET_AND_FILL_LAYOUTS, refusal);
    }

    /// It changes the optional devices of one of its vehicles, as this command asks, none if its arguments are invalid. The
    /// definitions of the vehicle and of the devices are read apart, then it is done by [`Self::refit_vehicle`].
    fn change_devices(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, request: Option<DeviceRequest>) -> io::Result<()> {

        let request = request.ok_or_else(|| invalid_data("Changing the optional devices with nothing known"))?;
        let Some(vehicle) = self.garage.vehicle(request.vehicle_id) else {
            self.refuse_refit(ctx, request_id, cmd, request.vehicle_id, "You don't have this vehicle");
            return Ok(());
        };

        let vehicle_descr = vehicle.descr.int_descr();
        ctx.run_apart(
            move |state| {
                let vehicle_def = VehicleDef::load_by_id(&state.fs, vehicle_descr.nation, vehicle_descr.id)?;
                let device_defs = DeviceDef::load_all(&state.fs)?;
                Ok((vehicle_def, device_defs))
            },
            move |account, ctx, loaded: io::Result<_>| {
                let refitted = loaded.and_then(|(vehicle_def, device_defs)| {
                    account.refit_vehicle(ctx, request_id, cmd, request, &vehicle_def, &device_defs)
                });
                account.end_command(ctx, request_id, cmd, refitted);
            },
        );

        Ok(())

    }

    /// Change the optional devices of its vehicle, now that its definition is read, buying those it doesn't have, and save it in
    /// the database: all of it, or nothing if something is refused.
    fn refit_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i16,
        cmd: i16,
        request: DeviceRequest,
        vehicle_def: &VehicleDef,
        device_defs: &[DeviceDef],
    ) -> io::Result<()> {

        let vehicle_id = request.vehicle_id;
        let vehicle = self.garage.vehicle(vehicle_id)
            .ok_or_else(|| invalid_data("this vehicle is gone"))?;

        if self.garage.battles.contains_key(&vehicle_id) {
            self.refuse_refit(ctx, request_id, cmd, vehicle_id, VEHICLE_IN_BATTLE_REFUSAL);
            return Ok(());
        }

        let mounted_descrs = vehicle.descr.device_int_descrs(vehicle_def.device_slot_defs.len());
        let planned = request.change.plan(&mounted_descrs, device_defs)
            .and_then(|plan| match vehicle_def.devices_refusal(&plan.device_descrs, device_defs) {
                Some(refusal) => Err(refusal),
                None => Ok(plan),
            });

        let plan = match planned {
            Ok(plan) => {
                plan
            }
            Err(refusal) => {
                self.refuse_refit(ctx, request_id, cmd, vehicle_id, refusal);
                return Ok(());
            }
        };

        let refit = self.garage.device_refit(vehicle_id, &plan.device_descrs, plan.destroyed)
            .ok_or_else(|| invalid_data("this vehicle is gone"))?;
        let unsold = device_defs.iter()
            .any(|def| !def.sold && refit.bought_descrs.contains(&def.compact_descr));
        if unsold {
            self.refuse_refit(ctx, request_id, cmd, vehicle_id, "This equipment isn't sold");
            return Ok(());
        }

        let mut price = plan.removal_price;
        for &device_descr in &refit.bought_descrs {
            price += ctx.state().shop.item_price(device_descr)
                .ok_or_else(|| invalid_data("this equipment has no price in credits, gold or bonds"))?;
        }
        if !self.garage.money.covers(price) {
            self.refuse_refit(ctx, request_id, cmd, vehicle_id, "You don't have enough money for this");
            return Ok(());
        }

        let account_id = self.player.id;
        self.garage.refit(&refit, price);
        let diff = self.garage.refitted_value(&refit, &ctx.state().shop);
        info!(
            %account_id,
            vehicle_id,
            ?price,
            devices = ?refit.vehicle_descr.optional_devices,
            "Changed the optional devices of a vehicle: {}", vehicle_def.name,
        );

        ctx.run_apart(
            move |state| state.database.garage_refit(account_id, &refit, price),
            |account, _, refitted| account.log_saved("vehicle's optional devices", refitted),
        );

        self.update_client(ctx, diff);
        self.accept_command(ctx, request_id);
        Ok(())

    }

    /// Answer that the optional devices of a vehicle don't change, with why.
    fn refuse_refit(&self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, vehicle_id: i64, refusal: &str) {
        info!(account_id = %self.player.id, vehicle_id, "Refused to change the optional devices of a vehicle: {refusal}");
        self.refuse_command(ctx, request_id, cmd, refusal);
    }

    /// It chooses this slot for optional devices for its vehicle of this inventory id. The definition of the vehicle is read
    /// apart, then it is done by [`Self::choose_slot`].
    fn change_slot(&mut self, ctx: &mut Ctx<Self>, request_id: i16, vehicle_id: i64, slot_id: i64) {

        let Some(vehicle) = self.garage.vehicle(vehicle_id) else {
            self.refuse_slot(ctx, request_id, vehicle_id, "You don't have this vehicle");
            return;
        };

        let vehicle_descr = vehicle.descr.int_descr();
        ctx.run_apart(
            move |state| VehicleDef::load_by_id(&state.fs, vehicle_descr.nation, vehicle_descr.id),
            move |account, ctx, loaded: io::Result<_>| {
                let chosen = loaded.map(|vehicle_def| account.choose_slot(ctx, request_id, vehicle_id, slot_id, &vehicle_def));
                account.end_command(ctx, request_id, CMD_SET_CUSTOM_ROLE_SLOT, chosen);
            },
        );

    }

    /// Choose this slot for its vehicle, now that its definition is read, and save it in the database: the first choice is free,
    /// another one is paid for.
    fn choose_slot(&mut self, ctx: &mut Ctx<Self>, request_id: i16, vehicle_id: i64, slot_id: i64, vehicle_def: &VehicleDef) {

        let Some(vehicle) = self.garage.vehicle(vehicle_id) else {
            self.refuse_slot(ctx, request_id, vehicle_id, "You don't have this vehicle");
            return;
        };
        let Some(option_def) = vehicle_def.slot_option_defs.iter().find(|def| i64::from(def.id) == slot_id) else {
            self.refuse_slot(ctx, request_id, vehicle_id, "This vehicle can't have this category");
            return;
        };
        if self.garage.battles.contains_key(&vehicle_id) {
            self.refuse_slot(ctx, request_id, vehicle_id, VEHICLE_IN_BATTLE_REFUSAL);
            return;
        }

        let price = match vehicle.chosen_slot_id {
            Some(chosen_slot_id) if chosen_slot_id != option_def.id => Shop::slot_change_price(vehicle_def.level),
            _ => Money::NONE,
        };
        if !self.garage.money.covers(price) {
            self.refuse_slot(ctx, request_id, vehicle_id, "You don't have enough money for this");
            return;
        }

        let account_id = self.player.id;
        let slot_id = option_def.id;
        self.garage.choose_slot(vehicle_id, slot_id, price);
        let diff = self.garage.chosen_slot_value(vehicle_id);
        info!(%account_id, vehicle_id, slot_id, ?price, "Chose a slot of a vehicle: {}", vehicle_def.name);

        ctx.run_apart(
            move |state| state.database.garage_choose_slot(account_id, vehicle_id, slot_id, price),
            |account, _, chosen| account.log_saved("vehicle's slot", chosen),
        );

        self.update_client(ctx, diff);
        self.accept_command(ctx, request_id);

    }

    /// Answer that no slot of a vehicle is chosen, with why.
    fn refuse_slot(&self, ctx: &mut Ctx<Self>, request_id: i16, vehicle_id: i64, refusal: &str) {
        info!(account_id = %self.player.id, vehicle_id, "Refused to choose a slot of a vehicle: {refusal}");
        self.refuse_command(ctx, request_id, CMD_SET_CUSTOM_ROLE_SLOT, refusal);
    }

    /// Enter this queue, to fight in its vehicle of this inventory id, `[queue type, vehicle
    /// inventory id, ...]`: the random queue answers it, see [`Self::QUEUE_JOINED`].
    fn enqueue(&mut self, ctx: &mut Ctx<Self>, args: &[i32]) -> io::Result<()> {

        let (Some(&queue_type), Some(&vehicle_id)) = (args.first(), args.get(1)) else {
            return Err(invalid_data("Missing the queue type or the vehicle"));
        };

        let account_id = self.player.id;
        if queue_type != i32::from(RANDOM_QUEUE_TYPE) {
            info!(%account_id, queue_type, "Refused to enqueue a player: no such queue");
            self.refuse_enqueue(ctx, queue_type as u8, "");
            return Ok(());
        }

        let vehicle_id = i64::from(vehicle_id);
        let (vehicle, vehicle_class) = match self.battle_vehicle(ctx.state(), vehicle_id) {
            Ok(battle_vehicle) => battle_vehicle,
            Err(refusal) => {
                info!(%account_id, vehicle_id, "Refused to enqueue a player: {refusal}");
                self.refuse_enqueue(ctx, RANDOM_QUEUE_TYPE, refusal);
                return Ok(());
            }
        };

        self.forget_queue(ctx);
        self.queue_entry = Some(QueueEntry {
            queue: ctx.global(),
            vehicle,
            vehicle_class,
            asked_at: Some(Instant::now()),
            shown: false,
            leaving: false,
        });
        self.enter_queue(ctx);

        ctx.after(ENQUEUE_WAIT, Self::refuse_unanswered_enqueue);
        Ok(())

    }

    /// Tell its client that it can't enter this queue, with this error text.
    fn refuse_enqueue(&self, ctx: &mut Ctx<Self>, queue_type: u8, error: &str) {
        ctx.call(ctx.me(), Self::ON_ENQUEUE_FAILURE, (queue_type, QueueJoinFailure::QueueFailure as u8, error.to_string()));
    }

    /// Its vehicle of this inventory id with its crew, and its class, to fight in, or why it can't.
    fn battle_vehicle(&self, state: &BaseState, vehicle_id: i64) -> Result<(CrewedVehicle, VehicleClass), &'static str> {

        let crewed = self.garage.crewed_vehicle(vehicle_id).ok_or("No such vehicle")?;
        let vehicle_descr = crewed.vehicle.descr.int_descr();
        let vehicle_class = state.shop.vehicle_class(vehicle_descr).ok_or("No such vehicle")?;

        if state.shop.is_vehicle_locked(vehicle_descr) {
            Err("This vehicle can't be played on this server yet")
        } else if self.garage.battles.contains_key(&vehicle_id) {
            Err(VEHICLE_IN_BATTLE_REFUSAL)
        } else {
            Ok((crewed, vehicle_class))
        }

    }

    /// The list of the prebattles of the kind asked, `[prebattle type, sort key,
    /// idle only, first, last]`, which every list requester of its client gets: later if
    /// it was just sent one.
    fn list_prebattles(&mut self, ctx: &mut Ctx<Self>, request_id: i16, args: Vec<i32>) {

        let listed_for = self.prebattles_listed_at.map(|at| at.elapsed());
        let Some(wait) = listed_for.and_then(|elapsed| PREBATTLE_LIST_INTERVAL.checked_sub(elapsed)) else {
            self.prebattles_listed_at = Some(Instant::now());
            return ctx.call(ctx.global::<Training>(), Training::LIST, (ctx.me(), request_id, args));
        };

        if self.prebattle_lists_due.is_empty() {
            ctx.after(wait, Self::list_due_prebattles);
        }
        self.prebattle_lists_due.retain(|request| request.request_id != request_id);
        self.prebattle_lists_due.push(PrebattleListRequest { request_id, args });

    }

    /// Ask the lists of the prebattles delayed.
    fn list_due_prebattles(&mut self, ctx: &mut Ctx<Self>) {
        self.prebattles_listed_at = Some(Instant::now());
        for request in std::mem::take(&mut self.prebattle_lists_due) {
            ctx.call(ctx.global::<Training>(), Training::LIST, (ctx.me(), request.request_id, request.args));
        }
    }

    fn command_str_arr(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _args: Vec<String>) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int_str_arr(&mut self, ctx: &mut Ctx<Self>, request_id: i16, cmd: i16, _int: i64, _strings: Vec<String>) {
        self.refuse_unknown(ctx, request_id, cmd);
    }

    fn command_int_arr_str_arr(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i16,
        cmd: i16,
        _ints: Vec<i64>,
        _strings: Vec<String>,
    ) {
        match cmd {
            // Only logged by the real server, but answered when asked.
            CMD_LOG_CLIENT_XMPP_EVENTS => self.accept_command(ctx, request_id),
            _ => self.refuse_unknown(ctx, request_id, cmd),
        }
    }

    fn request_token(&mut self, ctx: &mut Ctx<Self>, request_id: u16, token_type: u8) {
        ctx.call(ctx.me(), Self::ON_TOKEN_RECEIVED, (request_id, token_type, token_data(token_type, self.player.id)));
    }

    /// A command of the old chat, see `garage::chat`: its contacts, and what it writes to the server.
    fn chat_command(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i64,
        action: u8,
        channel: EntityId,
        int_arg: i64,
        _short_arg: i16,
        str_arg: String,
        _str_arg2: String,
    ) {

        let contact_id = AccountId(int_arg as u64);
        match GarageChatCommand::from_wire(action) {
            Some(GarageChatCommand::RequestUsersRoster) => {
                self.load_contacts(ctx, request_id);
            }
            Some(GarageChatCommand::AddFriend) => {
                self.add_contact(ctx, request_id, contact_id, ContactKind::Friend);
            }
            Some(GarageChatCommand::AddIgnored) => {
                self.add_contact(ctx, request_id, contact_id, ContactKind::Ignored);
            }
            Some(GarageChatCommand::RemoveFriend) => {
                self.remove_contact(ctx, request_id, contact_id, ContactKind::Friend);
            }
            Some(GarageChatCommand::RemoveIgnored) => {
                self.remove_contact(ctx, request_id, contact_id, ContactKind::Ignored);
            }
            Some(GarageChatCommand::Broadcast) if channel == SERVER_CHANNEL_ID => {
                self.server_chat(ctx, &str_arg);
            }
            _ => {
                debug!(account_id = %self.player.id, "Ignored a chat command: {action}");
            }
        }

    }

    /// Send its contacts to its client, as it asks, read again in the database.
    fn load_contacts(&mut self, ctx: &mut Ctx<Self>, request_id: i64) {
        let account_id = self.player.id;
        ctx.run_apart(
            move |state| state.database.contacts(account_id),
            move |account, ctx, contacts| account.tell_contacts(ctx, request_id, contacts),
        );
    }

    /// Its client gets its contacts, then where each of its friends is, as it may show what they were before its
    /// battle. The first time, it gets its chat with the server too, now that it shows messages.
    fn tell_contacts(&mut self, ctx: &mut Ctx<Self>, request_id: i64, contacts: io::Result<Vec<Contact>>) {

        let contacts = contacts.unwrap_or_else(|e| {
            warn!(account_id = %self.player.id, "Failed to read a player's contacts: {e}");
            Vec::new()
        });

        ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::roster(request_id, &contacts),));
        self.told_friend_requests.clear();

        let mut friends = BTreeMap::new();
        for friend in contacts.into_iter().filter(|contact| contact.kind == ContactKind::Friend) {
            ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::friend_status(friend.id, friend.presence),));
            friends.insert(friend.id, friend);
        }

        if self.friends.replace(friends).is_none() {
            self.send_chat_actions(ctx, server_chat::open_channel());
            self.check_friends(ctx);
        }

    }

    /// Look at where its friends are, and who asks to be one, again and again.
    fn check_friends(&mut self, ctx: &mut Ctx<Self>) {

        let account_id = self.player.id;
        self.contacts_changed = false;

        ctx.run_apart(
            move |state| Ok((state.database.contacts(account_id)?, state.database.friend_requests(account_id)?)),
            |account, ctx, checked: io::Result<_>| {
                match checked {
                    Ok((contacts, friend_requests)) => account.friends_checked(ctx, contacts, friend_requests),
                    Err(e) => warn!(account_id = %account.player.id, "Failed to read a player's friends: {e}"),
                }
                ctx.after(FRIENDS_CHECK_PERIOD, Self::check_friends);
            },
        );

    }

    /// These are its contacts, and the players asking to be its friends, by name. They are ignored if it changed its contacts
    /// since they were read: the next ones will do.
    fn friends_checked(&mut self, ctx: &mut Ctx<Self>, contacts: Vec<Contact>, friend_requests: Vec<(AccountId, String)>) {

        if self.contacts_changed {
            return;
        }

        self.tell_friends(ctx, contacts);
        for (asking_id, name) in &friend_requests {
            if self.told_friend_requests.insert(*asking_id) {
                ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::friend_request(*asking_id, name),));
                self.answer_server_chat(ctx, &format!("{name} wants to be your friend: /accept {name} or /refuse {name}"));
            }
        }

        let withdrawn_ids = self.told_friend_requests.iter()
            .copied()
            .filter(|asking_id| friend_requests.iter().all(|(other_id, _)| other_id != asking_id))
            .collect::<Vec<_>>();

        for asking_id in withdrawn_ids {
            self.end_friend_request(ctx, asking_id);
        }

    }

    /// This player no longer asks to be its friend, if it was told so: its client is told that it is over.
    fn end_friend_request(&mut self, ctx: &mut Ctx<Self>, asking_id: AccountId) {
        if self.told_friend_requests.remove(&asking_id) {
            let over = Contact::friend_status(asking_id, ContactPresence::Offline);
            ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (over,));
        }
    }

    /// These are its contacts: its client is told of the friends that it shows elsewhere, or that are gone with their
    /// account, and its player of those that accepted.
    fn tell_friends(&mut self, ctx: &mut Ctx<Self>, contacts: Vec<Contact>) {

        let mut shown_friends = self.friends.take().unwrap_or_default();
        let mut friends = BTreeMap::new();

        for friend in contacts {
            // One that isn't shown yet is being added.
            let Some(shown_friend) = shown_friends.remove(&friend.id) else { continue };
            if shown_friend.presence != friend.presence {
                ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::friend_status(friend.id, friend.presence),));
                if shown_friend.presence == ContactPresence::Awaited {
                    self.answer_server_chat(ctx, &format!("{} is now your friend", friend.name));
                }
            }
            friends.insert(friend.id, friend);
        }

        for &friend_id in shown_friends.keys() {
            let removed = Contact::removed(NO_REQUEST_ID, friend_id, ContactKind::Friend);
            ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (removed,));
        }

        self.friends = Some(friends);

    }

    /// It wants this player as a contact of this kind, saved in the database first.
    fn add_contact(&mut self, ctx: &mut Ctx<Self>, request_id: i64, contact_id: AccountId, kind: ContactKind) {
        let account_id = self.player.id;
        ctx.run_apart(
            move |state| state.database.contact_add(account_id, contact_id, kind),
            move |account, ctx, added| account.contact_added(ctx, request_id, kind, added),
        );
    }

    /// This contact of this kind was added to its own, or refused: its client is told so, and where a friend is.
    fn contact_added(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i64,
        kind: ContactKind,
        added: io::Result<Result<Contact, ContactRefusal>>,
    ) {

        let account_id = self.player.id;
        let contact = match added {
            Ok(Ok(contact)) => {
                contact
            }
            Ok(Err(refusal)) => {
                info!(%account_id, "Refused a contact: {refusal:?}");
                let refusal = ChatActionData::refusal(request_id, kind.add_action(), refusal.response());
                return ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (refusal,));
            }
            Err(e) => {
                warn!(%account_id, "Failed to save a player's contact: {e}");
                let refusal = ChatActionData::refusal(request_id, kind.add_action(), GarageChatResponse::InternalError);
                return ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (refusal,));
            }
        };

        info!(%account_id, contact_id = %contact.id, ?kind, "Added a contact");
        ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (contact.added(request_id),));
        self.contacts_changed = true;

        match kind {
            ContactKind::Friend => {
                self.told_friend_requests.remove(&contact.id);
                ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::friend_status(contact.id, contact.presence),));
                let told = match contact.presence {
                    ContactPresence::Awaited => format!("{} is asked to be your friend", contact.name),
                    _ => format!("{} is now your friend", contact.name),
                };
                self.answer_server_chat(ctx, &told);
                if let Some(friends) = &mut self.friends {
                    friends.insert(contact.id, contact);
                }
            }
            ContactKind::Ignored => {
                self.end_friend_request(ctx, contact.id);
                if let Some(friends) = &mut self.friends {
                    friends.remove(&contact.id);
                }
            }
        }

    }

    /// It no longer wants this player as a contact of this kind, saved in the database first.
    fn remove_contact(&mut self, ctx: &mut Ctx<Self>, request_id: i64, contact_id: AccountId, kind: ContactKind) {
        let account_id = self.player.id;
        ctx.run_apart(
            move |state| state.database.contact_remove(account_id, contact_id, kind),
            move |account, ctx, removed| account.contact_removed(ctx, request_id, contact_id, kind, removed),
        );
    }

    /// This contact of this kind was removed from its own, or not: its client is told so.
    fn contact_removed(
        &mut self,
        ctx: &mut Ctx<Self>,
        request_id: i64,
        contact_id: AccountId,
        kind: ContactKind,
        removed: io::Result<()>,
    ) {

        let account_id = self.player.id;
        if let Err(e) = removed {
            warn!(%account_id, "Failed to remove a player's contact: {e}");
            let refusal = ChatActionData::refusal(request_id, kind.remove_action(), GarageChatResponse::InternalError);
            return ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (refusal,));
        }

        info!(%account_id, %contact_id, ?kind, "Removed a contact");
        ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (Contact::removed(request_id, contact_id, kind),));
        self.contacts_changed = true;
        if kind == ContactKind::Friend {
            self.end_friend_request(ctx, contact_id);
            if let Some(friends) = &mut self.friends {
                friends.remove(&contact_id);
            }
        }

    }

    /// Send these actions of the old chat to its client, in order.
    fn send_chat_actions(&self, ctx: &mut Ctx<Self>, actions: impl IntoIterator<Item = ChatActionData>) {
        for action in actions {
            ctx.call(ctx.me(), Self::ON_CHAT_ACTION, (action,));
        }
    }

    /// It writes this line in its chat with the server, see `garage::server_chat`. The line may have a password in it: it is
    /// never logged, nor is what is wrong with it.
    fn server_chat(&mut self, ctx: &mut Ctx<Self>, line: &str) {

        self.send_chat_actions(ctx, [server_chat::echo(&self.player, line)]);
        if self.awaits_server_chat {
            return self.answer_server_chat(ctx, "Your last command isn't done yet: try again in a moment");
        }

        match ServerChatRequest::read(line, &self.player.permissions) {
            Ok(ServerChatRequest::Help(list)) => {
                self.answer_server_chat(ctx, &list);
            }
            Ok(ServerChatRequest::Privacy) => {
                let notice = server_chat::privacy_notice(ctx.state().privacy_contact.as_deref());
                self.answer_server_chat(ctx, &notice);
            }
            Ok(ServerChatRequest::AnswerFriend { name, accepts }) => {
                self.answer_friend(ctx, name, accepts);
            }
            Ok(ServerChatRequest::Account(request)) => {
                self.run_account_request(ctx, request);
            }
            Ok(ServerChatRequest::Give { name, given }) => {
                self.give_money(ctx, name, given);
            }
            Ok(ServerChatRequest::Vehicle(vehicle_name)) => {
                self.give_vehicle(ctx, vehicle_name);
            }
            Err(why) => {
                self.answer_server_chat(ctx, &why);
            }
        }

    }

    /// The server answers this in its chat.
    fn answer_server_chat(&self, ctx: &mut Ctx<Self>, text: &str) {
        self.send_chat_actions(ctx, [server_chat::answer(&self.player, text)]);
    }

    /// It accepts or refuses the player of this name, whatever its case, that asked to be its friend: one at a time.
    fn answer_friend(&mut self, ctx: &mut Ctx<Self>, name: String, accepts: bool) {

        let account_id = self.player.id;
        self.awaits_server_chat = true;

        ctx.run_apart(
            move |state| {

                let asking = state.database.friend_requests(account_id)?.into_iter()
                    .find(|(_, asking_name)| asking_name.eq_ignore_ascii_case(&name));

                let Some((asking_id, asking_name)) = asking else {
                    return Ok(FriendAnswer::NotAsked(name));
                };

                if accepts {
                    state.database.contact_add(account_id, asking_id, ContactKind::Friend).map(FriendAnswer::Accepted)
                } else {
                    state.database.contact_remove(account_id, asking_id, ContactKind::Friend)?;
                    Ok(FriendAnswer::Refused(asking_id, asking_name))
                }

            },
            |account, ctx, answer| account.friend_answered(ctx, answer),
        );

    }

    /// What it answered a player that asked to be its friend is done, or not: it is told so.
    fn friend_answered(&mut self, ctx: &mut Ctx<Self>, answer: io::Result<FriendAnswer>) {

        self.awaits_server_chat = false;
        match answer {
            Ok(FriendAnswer::Accepted(added)) => {
                self.contact_added(ctx, NO_REQUEST_ID, ContactKind::Friend, Ok(added));
            }
            Ok(FriendAnswer::Refused(asking_id, name)) => {
                info!(account_id = %self.player.id, "Refused a friend");
                self.contacts_changed = true;
                self.end_friend_request(ctx, asking_id);
                self.answer_server_chat(ctx, &format!("You refused {name}, who isn't told"));
            }
            Ok(FriendAnswer::NotAsked(name)) => {
                self.answer_server_chat(ctx, &format!("{name} isn't asking to be your friend"));
            }
            Err(e) => {
                warn!(account_id = %self.player.id, "Failed to answer a friend: {e}");
                self.answer_server_chat(ctx, "The server failed to do it: try again later");
            }
        }

    }

    /// It asks this about its account itself, done apart as its password is slow to check: one at a time.
    fn run_account_request(&mut self, ctx: &mut Ctx<Self>, request: AccountRequest) {

        let account_id = self.player.id;
        self.awaits_server_chat = true;

        ctx.run_apart(
            move |state| request.run(&*state.database, account_id, state.password_len_min),
            |account, ctx, answer| {
                account.awaits_server_chat = false;
                let answer = answer.unwrap_or_else(|e| {
                    warn!(account_id = %account.player.id, "Failed to change an account: {e}");
                    "The server failed to do it: try again later".to_string()
                });
                account.answer_server_chat(ctx, &answer);
            },
        );

    }

    /// It gives this much money, taken if negative, to the player of this name, whatever its case, wherever it is: one at a
    /// time. That is done in the database, which the account of that player, if it is in its garage, reads its money from
    /// again, see [`Self::MONEY_GIVEN`].
    fn give_money(&mut self, ctx: &mut Ctx<Self>, name: String, given: Money) {

        self.awaits_server_chat = true;
        ctx.run_apart(
            move |state| {
                let Some(receiver) = state.database.account_record(&name)? else {
                    return Ok(Err(name));
                };
                let money = state.database.garage_give_money(receiver.id, given)?;
                Ok(Ok((receiver.id, receiver.name, money)))
            },
            move |account, ctx, given_to: io::Result<_>| {
                account.awaits_server_chat = false;
                match given_to {
                    Ok(Ok((receiver_id, receiver_name, money))) => {
                        info!(account_id = %account.player.id, %receiver_id, ?given, "Gave money to a player");
                        account.answer_server_chat(ctx, &format!("{receiver_name} now has {money}"));
                        account.tell_money_given(ctx, receiver_id);
                    }
                    Ok(Err(name)) => {
                        account.answer_server_chat(ctx, &format!("There is no player named {name}"));
                    }
                    Err(e) => {
                        warn!(account_id = %account.player.id, "Failed to give money to a player: {e}");
                        account.answer_server_chat(ctx, "The server failed to do it: try again later");
                    }
                }
            },
        );

    }

    /// Tell this account that the database has other money for it, if it is in its garage.
    fn tell_money_given(&mut self, ctx: &mut Ctx<Self>, receiver_id: AccountId) {
        if receiver_id == self.player.id {
            self.read_money(ctx, false);
        } else if let Some(receiver) = ctx.account::<Self>(receiver_id) {
            ctx.call(receiver, Self::MONEY_GIVEN, ());
        }
    }

    /// See [`Self::MONEY_GIVEN`].
    fn money_given(&mut self, ctx: &mut Ctx<Self>) {
        self.read_money(ctx, true);
    }

    /// Read its money again from the database, and show it to its client, with a notification or not. What it paid before is
    /// saved by then, as the jobs of an account are done in order: if it paid something else meanwhile, it is read once more.
    fn read_money(&mut self, ctx: &mut Ctx<Self>, notifies: bool) {

        let account_id = self.player.id;
        let money_before = self.garage.money;

        ctx.run_apart(
            move |state| state.database.garage_money(account_id),
            move |account, ctx, money| match money {
                Ok(_) if account.garage.money != money_before => {
                    account.read_money(ctx, notifies);
                }
                Ok(money) => {
                    account.garage.money = money;
                    account.update_client(ctx, account.garage.money_value());
                    if notifies {
                        account.notify(ctx, "Your money changed", &format!("You now have {money}."));
                    }
                }
                Err(e) => {
                    warn!(%account_id, "Failed to read a player's money: {e}");
                }
            },
        );

    }

    /// It is given the vehicle of this name, `<nation>:<name>`, its definition being read apart: one at a time.
    fn give_vehicle(&mut self, ctx: &mut Ctx<Self>, vehicle_name: String) {

        self.awaits_server_chat = true;
        ctx.run_apart(
            move |state| {
                let vehicle_def = VehicleDef::load_by_full_name(&state.fs, &vehicle_name)?;
                let passports = Passports::load(&state.fs, vehicle_def.descr.nation)?;
                let consumable_defs = ConsumableDef::load_all(&state.fs)?;
                Ok((vehicle_def, consumable_defs, passports))
            },
            |account, ctx, loaded: io::Result<_>| {
                account.awaits_server_chat = false;
                let answer = match loaded {
                    Ok((vehicle_def, consumable_defs, passports)) => {
                        account.receive_vehicle(ctx, &vehicle_def, &consumable_defs, &passports)
                    }
                    Err(e) => {
                        format!("There is no such vehicle: {e}")
                    }
                };
                account.answer_server_chat(ctx, &answer);
            },
        );

    }

    /// Add this vehicle that it is given to its garage, now that its definition is read: what it is told of it.
    fn receive_vehicle(
        &mut self,
        ctx: &mut Ctx<Self>,
        vehicle_def: &VehicleDef,
        consumable_defs: &[ConsumableDef],
        passports: &Passports,
    ) -> String {

        if self.garage.has_vehicle(vehicle_def.descr.int_descr()) {
            return "You already have this vehicle".to_string();
        } else if self.garage.is_full() {
            return "Your garage is full".to_string();
        }

        let vehicle_id = self.add_vehicle(ctx, vehicle_def, consumable_defs, passports, Money::default());
        info!(account_id = %self.player.id, vehicle_id, "Gave a vehicle to a player: {}", vehicle_def.name);
        format!("{} is in your garage", vehicle_def.name)

    }

    /// A message goes to its prebattle, and the search of a player is answered, other actions being ignored.
    fn chat_action(&mut self, ctx: &mut Ctx<Self>, action_id: i16, request_id: u16, args: ChatArgs) {
        match (action_id, self.prebattle) {
            (FIND_USERS_BY_NAME, _) => {
                self.find_players(ctx, request_id, &args);
            }
            (BROADCAST_UNIT_MESSAGE, Some(prebattle)) => {
                let text = String::from_utf8_lossy(&args.strArg1.0).into_owned();
                ctx.call(prebattle, Prebattle::CHAT, (ctx.me(), request_id, text));
            }
            _ => {
                debug!(account_id = %self.player.id, "Ignored a chat action: {action_id}");
            }
        }
    }

    /// It searches players by how their name starts. Its client may want those online only, by the action's long integer: it
    /// gets them all, as who is online is only for their friends to know.
    fn find_players(&mut self, ctx: &mut Ctx<Self>, request_id: u16, args: &ChatArgs) {

        let name_start = String::from_utf8_lossy(&args.strArg1.0).into_owned();

        ctx.run_apart(
            move |state| state.database.players_named(&name_start, FOUND_PLAYERS_MAX),
            move |account, ctx, found| {
                let answer = match found {
                    Ok(players) => {
                        ChatAction::found_players(request_id, &players)
                    }
                    Err(e) => {
                        warn!(account_id = %account.player.id, "Failed to search players: {e}");
                        ChatAction::busy(request_id)
                    }
                };
                answer.send_to_accounts(ctx, [ctx.me()]);
            },
        );

    }

    // -- Its answers from others --

    /// The data it asked, unless its client went to its battle meanwhile.
    fn answer_stream(&mut self, ctx: &mut Ctx<Self>, request_id: i16, data: Vec<u8>) {
        if ctx.has_client(ctx.me()) {
            self.stream(ctx, request_id, &data);
        } else {
            debug!(account_id = %self.player.id, "Ignored a stream: its player isn't in its garage");
        }
    }

    // -- The random queue --

    /// Enter the random queue of its entry, watched from then on: maybe none, which is as one gone.
    fn enter_queue(&self, ctx: &mut Ctx<Self>) {
        if let Some(entry) = &self.queue_entry {
            ctx.watch(entry.queue);
            let args = (ctx.me(), self.player.clone(), entry.vehicle.clone(), entry.vehicle_class);
            ctx.call(entry.queue, RandomQueue::ENTER, args);
        }
    }

    /// Enter the random queue that there is now, the former having ended. One that asked to leave it since is out
    /// of it.
    fn enter_queue_again(&mut self, ctx: &mut Ctx<Self>) {
        let waiting = self.queue_entry.as_mut().filter(|entry| entry.asked_at.is_some());
        if let Some(entry) = waiting {
            if entry.leaving {
                self.leave_ended_queue(ctx);
            } else {
                entry.queue = ctx.global();
                self.enter_queue(ctx);
            }
        }
    }

    /// Its client asks to leave the queue, which answers it if it is there.
    fn leave_queue(&mut self, ctx: &mut Ctx<Self>) {
        match &mut self.queue_entry {
            Some(entry) => {
                entry.leaving = true;
                ctx.call(entry.queue, RandomQueue::LEAVE, (ctx.me(),));
            }
            None => ctx.call(ctx.me(), Self::ON_DEQUEUED, (RANDOM_QUEUE_TYPE,)),
        }
    }

    /// It is out of the queue, as it asked.
    fn leave_ended_queue(&mut self, ctx: &mut Ctx<Self>) {
        self.forget_queue(ctx);
        ctx.call(ctx.me(), Self::ON_DEQUEUED, (RANDOM_QUEUE_TYPE,));
    }

    /// It is no longer in the random queue, nor entering it.
    fn forget_queue(&mut self, ctx: &mut Ctx<Self>) {
        if let Some(entry) = self.queue_entry.take() {
            ctx.unwatch(entry.queue);
        }
    }

    fn queue_joined(&mut self, ctx: &mut Ctx<Self>) {
        let Some(entry) = &mut self.queue_entry else { return };
        entry.asked_at = None;
        if !std::mem::replace(&mut entry.shown, true) {
            ctx.call(ctx.me(), Self::ON_ENQUEUED, (RANDOM_QUEUE_TYPE,));
        }
    }

    /// Entering it again since it asked to leave it, it waits for its answer.
    fn queue_left(&mut self, ctx: &mut Ctx<Self>) {
        if self.queue_entry.as_ref().is_some_and(|entry| entry.leaving) {
            self.leave_ended_queue(ctx);
        }
    }

    /// The random queue ended, its base app draining or lost: it enters the new one a little later.
    fn queue_gone(&mut self, ctx: &mut Ctx<Self>, queue: EntityRef<RandomQueue>) {

        let Some(entry) = self.queue_entry.as_mut().filter(|entry| entry.queue == queue) else { return };
        if entry.asked_at.is_none() {
            entry.asked_at = Some(Instant::now());
            ctx.after(ENQUEUE_WAIT, Self::refuse_unanswered_enqueue);
        }

        ctx.after(ENQUEUE_AGAIN_PERIOD, Self::enter_queue_again);

    }

    /// Refused if no random queue answered it for [`ENQUEUE_WAIT`], or out of it if its client shows it
    /// there: it leaves the queue, so that a late entry is undone.
    fn refuse_unanswered_enqueue(&mut self, ctx: &mut Ctx<Self>) {

        let unanswered = self.queue_entry.as_ref()
            .filter(|entry| entry.asked_at.is_some_and(|at| at.elapsed() >= ENQUEUE_WAIT));
        let Some(entry) = unanswered else { return };

        info!(account_id = %self.player.id, "Refused to enqueue a player: the random queue didn't answer");
        ctx.call(entry.queue, RandomQueue::LEAVE, (ctx.me(),));
        if entry.shown {
            ctx.call(ctx.me(), Self::ON_KICKED_FROM_QUEUE, (RANDOM_QUEUE_TYPE,));
        } else {
            self.refuse_enqueue(ctx, RANDOM_QUEUE_TYPE, "");
        }
        self.forget_queue(ctx);

    }

    fn tell_queue_info(&mut self, ctx: &mut Ctx<Self>, class_counts: [u32; 5]) {
        ctx.call(ctx.me(), Self::RECEIVE_QUEUE_INFO, (queue_info(class_counts),));
    }

    // -- Its prebattle --

    /// Refused on a map not played in training rooms.
    fn create_training(&mut self, ctx: &mut Ctx<Self>, arena_type_id: i32, round_length: i32, opened: bool, comment: String) {

        if ctx.state().maps.training_map(arena_type_id).is_none() {
            self.refuse_training_map(ctx, arena_type_id);
            return ctx.call(ctx.me(), Self::ON_PREBATTLE_JOIN_FAILURE, (PrebattleJoinFailure::CannotCreate as u8,));
        }

        self.leave_then_ask_training(ctx, AfterLeave::Create(PrebattleSettings {
            arena_type_id,
            round_length,
            opened,
            comment,
            arena_voip: PrebattleArenaVoip::default(),
        }));

    }

    /// Tell its client that this map isn't played in training rooms, see [`UNPLAYED_MAP_TEXT`].
    fn refuse_training_map(&self, ctx: &mut Ctx<Self>, arena_type_id: i32) {
        info!(account_id = %self.player.id, arena_type_id, "Refused a training room's map: not played in training rooms");
        self.notify(ctx, "Map not available", UNPLAYED_MAP_TEXT);
    }

    /// Ask this to the training list once it left its prebattle, if in one: the prebattle
    /// then tells it it left before another tells it it joined, see [`Self::forget_prebattle`].
    fn leave_then_ask_training(&mut self, ctx: &mut Ctx<Self>, request: AfterLeave) {
        if self.prebattle.is_some() {
            self.after_leave = Some(request);
            self.leave_prebattle(ctx);
        } else {
            self.ask_training(ctx, request);
        }
    }

    /// Leave its prebattle, if in one, which answers with [`Self::PREBATTLE_LEFT`].
    fn leave_prebattle(&self, ctx: &mut Ctx<Self>) {
        if let Some(prebattle) = self.prebattle {
            ctx.call(prebattle, Prebattle::LEAVE, (ctx.me(),));
        }
    }

    /// Ask this to the training list.
    fn ask_training(&self, ctx: &mut Ctx<Self>, request: AfterLeave) {
        match request {
            AfterLeave::Create(settings) =>
                ctx.call(ctx.global::<Training>(), Training::CREATE_PREBATTLE, (ctx.me(), self.player.clone(), settings)),
            AfterLeave::Join(prebattle) => 
                ctx.call(ctx.global::<Training>(), Training::FIND_PREBATTLE, (ctx.me(), prebattle)),
        }
    }

    /// Join the prebattle of this id, unless already in it, through the training list.
    fn join_prebattle(&mut self, ctx: &mut Ctx<Self>, prebattle_id: EntityId) {
        if self.shown_prebattle_id != Some(prebattle_id) {
            self.leave_then_ask_training(ctx, AfterLeave::Join(prebattle_id));
        }
    }

    /// It joins it, out of another one that it asked for before, if any.
    fn prebattle_created(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {

        if self.prebattle != Some(prebattle) {
            self.leave_prebattle(ctx);
            self.forget_prebattle(ctx);
        }

        self.enter_prebattle(ctx, prebattle);

    }

    /// Join this prebattle, in no other: its client may show it already.
    fn enter_prebattle(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {
        self.prebattle = Some(prebattle);
        ctx.watch(prebattle);
        ctx.call(prebattle, Prebattle::JOIN, (ctx.me(), self.player.clone(), self.shown_prebattle_id.is_some()));
    }

    /// It is out of its prebattle: it asks the training list what it left it for, if anything.
    fn forget_prebattle(&mut self, ctx: &mut Ctx<Self>) {

        self.shown_prebattle_id = None;
        if let Some(prebattle) = self.prebattle.take() {
            ctx.unwatch(prebattle);
        }

        if let Some(request) = self.after_leave.take() {
            self.ask_training(ctx, request);
        }

    }

    fn prebattle_joined(&mut self, _ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>, prebattle_id: EntityId) {
        if self.prebattle == Some(prebattle) {
            self.shown_prebattle_id = Some(prebattle_id);
        }
    }

    fn prebattle_refused(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>, failure: PrebattleJoinFailure) {
        if self.prebattle == Some(prebattle) {
            self.forget_prebattle(ctx);
            ctx.call(ctx.me(), Self::ON_PREBATTLE_JOIN_FAILURE, (failure as u8,));
        }
    }

    fn prebattle_left(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {
        if self.prebattle == Some(prebattle) {
            self.forget_prebattle(ctx);
        }
    }

    /// It asks the one made again to leave it, if it was leaving the former: that one may not have known.
    fn prebattle_replaced(&mut self, ctx: &mut Ctx<Self>, replaced: EntityRef<Prebattle>, replacing: EntityRef<Prebattle>) {
        if self.prebattle == Some(replaced) {
            ctx.unwatch(replaced);
            self.enter_prebattle(ctx, replacing);
            if self.after_leave.is_some() {
                self.leave_prebattle(ctx);
            }
        }
    }

    /// Called again until it joined it: it may be on its way to its garage, or have joined it already.
    fn prebattle_back(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {
        let free = self.entered_garage
            && self.battle.is_none()
            && self.queue_entry.is_none()
            && self.prebattle.is_none();
        if free {
            self.enter_prebattle(ctx, prebattle);
        }
    }

    /// Its prebattle is gone without telling it, lost with its base app: its client is told so.
    fn prebattle_gone(&mut self, ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {

        if self.prebattle != Some(prebattle) {
            return;
        }

        info!(account_id = %self.player.id, %prebattle, "Took a player out of a lost prebattle");
        if self.shown_prebattle_id.is_some() {
            Prebattle::kick_from_lost(ctx, ctx.me());
            self.notify(ctx, "Training room lost", PREBATTLE_LOST_TEXT);
        } else {
            ctx.call(ctx.me(), Self::ON_PREBATTLE_JOIN_FAILURE, (PrebattleJoinFailure::CannotCreate as u8,));
        }

        self.forget_prebattle(ctx);

    }

    /// Give this command on its prebattle, which answers it: refused here if it is in none.
    fn command_prebattle(&self, ctx: &mut Ctx<Self>, request_id: i16, command: PrebattleCommand) {
        match self.prebattle {
            Some(prebattle) => ctx.call(prebattle, Prebattle::COMMAND, (ctx.me(), request_id, command)),
            None => {
                info!(account_id = %self.player.id, "Refused a prebattle command: not in a prebattle");
                ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_FAILURE, String::new()));
            }
        }
    }

    /// Be ready in its prebattle with its vehicle of this inventory id, refused if it can't fight in
    /// it, or has none of that id, the observer's included: the client then shows its error, and turns
    /// its spectator switch back off.
    fn ready_in_prebattle(&self, ctx: &mut Ctx<Self>, request_id: i16, vehicle_id: i64) {
        match self.battle_vehicle(ctx.state(), vehicle_id) {
            Ok((vehicle, _)) => {
                self.command_prebattle(ctx, request_id, PrebattleCommand::Ready { vehicle });
            }
            Err(refusal) => {
                info!(account_id = %self.player.id, vehicle_id, "Refused readying in a prebattle: {refusal}");
                ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_FAILURE, String::new()));
            }
        }
    }

    /// Change a setting of its prebattle.
    fn change_prebattle(&self, ctx: &mut Ctx<Self>, request_id: i16, change: PrebattleSettingChange) {
        self.command_prebattle(ctx, request_id, PrebattleCommand::ChangeSetting { change });
    }

    /// Change its prebattle's map to the one of this arena type id, refused if not played in training
    /// rooms.
    fn change_prebattle_map(&self, ctx: &mut Ctx<Self>, request_id: i16, arena_type_id: i32) {
        if ctx.state().maps.training_map(arena_type_id).is_some() {
            self.change_prebattle(ctx, request_id, PrebattleSettingChange::Arena { arena_type_id });
        } else {
            self.refuse_training_map(ctx, arena_type_id);
            ctx.call(ctx.me(), Self::ON_CMD_RESPONSE, (request_id, RES_FAILURE, String::new()));
        }
    }

    // -- Its battle --

    /// It is out of the queue or the prebattle that it comes from, waiting for its avatar. Its client shows it
    /// in that prebattle until it goes.
    fn battle_created(&mut self, ctx: &mut Ctx<Self>, battle: EntityRef<Battle>) {

        // Its avatar may come first, from another base app.
        if self.battle == Some(battle) {
            return;
        }

        let expected = self.queue_entry.is_some() || self.prebattle.is_some();
        self.forget_queue(ctx);
        self.after_leave = None;
        if let Some(prebattle) = self.prebattle.take() {
            ctx.unwatch(prebattle);
        }

        if !expected || self.battle.is_some() {
            debug!(account_id = %self.player.id, %battle, "Refused a battle: its player isn't waiting for one");
            ctx.call(battle, Battle::LEAVE, (ctx.me(),));
            return;
        }

        self.battle = Some(battle);
        ctx.watch(battle);

    }

    /// Its client goes to it, first told that its arena is created, as the captured server did.
    fn avatar_ready(&mut self, ctx: &mut Ctx<Self>, battle: EntityRef<Battle>, avatar: EntityRef<Avatar>) {
        self.battle_created(ctx, battle);
        if self.battle == Some(battle) && ctx.has_client(ctx.me()) {
            ctx.call(ctx.me(), Self::ON_ARENA_CREATED, ());
            ctx.move_client(ctx.me(), avatar);
        }
    }

    /// Told once in its garage, as it is made again, or at once if its client never left it. One whose client was on its
    /// way to its avatar, gone since, has lost it.
    fn battle_over(&mut self, ctx: &mut Ctx<Self>, notice: Option<String>) {
        if self.battle.is_none() && !self.entered_garage {
            self.notice = notice.or(self.notice.take());
        } else if self.battle.is_none() {
            debug!(account_id = %self.player.id, "Ignored the end of a battle: its player isn't in one");
        } else if ctx.has_client(ctx.me()) {
            self.refuse_battle(ctx, notice.as_deref().unwrap_or(UNPLACED_BATTLE_TEXT));
        } else {
            self.client_lost(ctx);
        }
    }

    fn vehicle_left_in_battle(&mut self, ctx: &mut Ctx<Self>, battle: EntityRef<Battle>, vehicle_id: i64) {
        self.garage.battles.insert(vehicle_id, battle);
        ctx.watch(battle);
        let diff = self.garage.vehicle_lock_change(vehicle_id, &ctx.state().shop);
        self.update_client(ctx, [diff]);
    }

    /// A battle is gone. That of a vehicle that its player left there is over, or lost with its base app, see
    /// [`Self::end_vehicle_battle`]. Its own is lost, or was never made, or its client left it since, logging in again: it is
    /// gone too, unless its client is still in its garage.
    fn battle_gone(&mut self, ctx: &mut Ctx<Self>, battle: EntityRef<Battle>) {

        if let Some(vehicle_id) = self.garage.vehicle_in_battle(battle) {
            self.end_vehicle_battle(ctx, battle, vehicle_id);
        }

        if self.battle != Some(battle) {
            return;
        }

        if ctx.has_client(ctx.me()) {
            self.refuse_battle(ctx, UNPLACED_BATTLE_TEXT);
        } else {
            self.client_lost(ctx);
        }

    }

    /// Read its garage again from the database, this battle of this vehicle being over and settled there, or lost, and show it
    /// to its client. What it changed before is saved by then, as the jobs of an account are done in order: if it changed
    /// something else meanwhile, it is read once more.
    fn end_vehicle_battle(&mut self, ctx: &mut Ctx<Self>, battle: EntityRef<Battle>, vehicle_id: i64) {

        let account_id = self.player.id;
        let garage_before = self.garage.clone();

        ctx.run_apart(
            move |state| {
                // Only a battle that was lost didn't do it.
                state.database.garage_battle_over(battle)?;
                state.database.garage(account_id)
            },
            move |account, ctx, garage: io::Result<_>| match garage {
                Ok(_) if account.garage != garage_before => {
                    account.end_vehicle_battle(ctx, battle, vehicle_id);
                }
                Ok(garage) => {
                    let diff = account.garage.settle(garage, vehicle_id, &ctx.state().shop);
                    account.update_client(ctx, diff);
                }
                Err(e) => {
                    warn!(%account_id, "Failed to read a player's garage after a battle: {e}");
                }
            },
        );

    }

}

/// What the players in their garage on a draining base app are told, and how long they may stay.
fn draining_text() -> String {
    format!(
        "This server is being replaced. To go to the new one, either reconnect, or launch a game: you \
        will be there after it. If you are still in your garage in {} minutes, you will be disconnected.",
        GARAGE_DRAIN_WAIT.as_secs() / 60,
    )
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
        "vehicle_post_progression_config": {
            "isPostProgressionEnabled": true,
            "enabledFeatures": (PickleValue::Set(BTreeSet::from([PickleValue::from("roleSlot")]))),
            "forbiddenVehicles": (PickleValue::Set(BTreeSet::new())),
            "enabledRentedVehicles": (PickleValue::Set(BTreeSet::new())),
        },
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

/// A token of the given type for the player of this account id, to log into a web
/// service: there are none, so it is empty, of the type the client expects, an int for
/// the chat's.
fn token_data(token_type: u8, account_id: AccountId) -> Pickle {
    let token = match token_type {
        TOKEN_TYPE_XMPPCS => PickleValue::I64(0),
        _ => PickleValue::Bytes(Vec::new()),
    };

    Pickle(pickle_dict([
        ("databaseID", PickleValue::I64(account_id.0 as i64)),
        ("token", token),
    ]))
}
