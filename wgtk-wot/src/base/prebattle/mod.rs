//! Prebattles: the rooms players gather in from their garage before a battle, of a kind
//! the client knows by its `PREBATTLE_TYPE`. Only training rooms exist for now: rooms
//! a player creates, that others join and that its creator starts a battle from.
//!
//! The client models every kind the same way: the prebattle it is in is its account's
//! `prebattle`, given by id in `onPrebattleJoined`, then filled by `updatePrebattle(update
//! type, pickle)` calls: the prebattle's settings, its members (each with its roster:
//! team and whether assigned to it) and its teams' states, then changes to them. It
//! opens the prebattle's window once it has both settings and members. The commands on
//! a prebattle (`CMD_PRB_*`) are the same for every kind, what each member may do
//! coming with its roles. A kind's list is a resource stream, asked every few seconds
//! while shown. Each prebattle has its chat, see [`chat`], where its members also give
//! the server's commands, adding bots say.
//!
//! Each prebattle is an entity, see [`Prebattle`], that the training list creates on the least loaded
//! base app, and that finds it for those joining it, see the `training` module. Its players are known
//! by their account, which it calls, and their clients through it, wherever they are, and which it
//! watches. One whose account is gone, its client closed or lost, stays in it, shown offline, until it logs
//! in again, leaves, or is kicked: its creator may put it out of its team meanwhile. The prebattle closes as
//! its creator leaves it, or once nobody has been there for [`DESERTED_WAIT`]. It tells the training list what
//! it shows of it, see [`PrebattleListing`].
//!
//! Its members are players, or bots of ours that the battle gets as they are. Once its
//! creator sets both teams ready, its battle starts with the members assigned and
//! ready, see [`Prebattle::lineup`]. The prebattle ends there: the battle has what it is made again
//! from, once over, with the same players and bots, on any base app:
//!
//! ```text
//!   Account                       Prebattle                       Battle
//!   ctx.call(prebattle, JOIN) ->  join
//!   PREBATTLE_JOINED          <-
//!   COMMAND, CHAT, LEAVE      ->
//!                                 both teams ready:
//!                                 ctx.create_anywhere(…)      ->  from_data, the prebattle's data in it
//!   BATTLE_CREATED            <-
//!                                 (destroyed)
//!                                                                 … over:
//!                                 from_data                   <-  ctx.create_anywhere(…)
//!   PREBATTLE_BACK            <-  call_absent
//!   ctx.call(prebattle, JOIN) ->  join, where it was
//! ```
//!
//! Its players are absent from it until they join it again, called back as those offline are, and shown so if
//! they don't, see [`RETURN_WAIT`]. It is made again elsewhere the same way as its base app drains, its players
//! told at once, see [`Prebattle::replace_elsewhere`]: their clients, still showing it, know it by the same id.

mod chat;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::io::{self, Read, Write};

use bitflags::bitflags;
use tracing::info;
use rand::Rng;

use wgtk::app::entity::{ClusterMethod, EntityId, EntityRef, Method};
use wgtk::app::base::{Ctx, Entity, EntityData, Registration};
use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::db::{AccountId, AccountPermissions};
use wgtk::{enum_codec, struct_codec};
use wgtk::net::codec::SimpleCodec;
use wgtk::res::fs::ResFilesystem;
use wgtk::script::Bytes;

use crate::base::battle::lineup::{LineupBotData, LineupData, LineupPlayerData};
use crate::base::messenger::{ChatAction, BROADCAST_UNIT_MESSAGE};
use crate::base::battle::kind::{ArenaBonusType, ArenaGuiType};
use crate::base::chat_command::{ChatCommand, ChatCommandLine};
use crate::res::account_command::{RES_FAILURE, RES_SUCCESS};
use crate::base::battle::{Battle, BattleData, Team};
use crate::base::{popup_notification, BaseState};
use crate::base::garage::account::CrewedVehicle;
use crate::res::item_descr::VehicleDescr;
use crate::res::arena_def::ArenaGameplay;
use crate::base::garage::player::Player;
use crate::res::item_def::VehicleDef;
use crate::base::training::Training;
use crate::base::account::Account;
use crate::base::map::MapModes;

use chat::PrebattleChat;


/// How many players a training room's team fights with at most. Our choice: the random
/// battles' team size.
const TRAINING_ASSIGNED_MAX: usize = 15;
/// How many players wait unassigned in a training room's team at most. Our choice:
/// enough for two full teams.
const TRAINING_UNASSIGNED_MAX: usize = 2 * TRAINING_ASSIGNED_MAX;
/// The commands of a prebattle's chat, see [`Prebattle::chat_command`]. Those the member's
/// rights in the prebattle limit further say so themselves.
const COMMANDS: [ChatCommand; 1] = [
    ChatCommand {
        name: "bot",
        usage: "add <team> [<nation>:<name>]",
        help: "add a bot to team 1 or 2, ready in that vehicle, else in yours",
        permission: None,
    },
];
/// How long after a prebattle was made again its players still absent are shown offline, instead of as they
/// were. Our choice, enough for a client to be back in its garage from a battle.
const RETURN_WAIT: Duration = Duration::from_secs(60);
/// How long a prebattle stays with none of its players there, before it closes. The user's choice.
const DESERTED_WAIT: Duration = Duration::from_secs(5 * 60);
/// How often the players absent from a prebattle are called back. Our choice.
const ABSENT_CALL_PERIOD: Duration = Duration::from_secs(2);
/// How long after it could not be made on another base app a prebattle tries again, and after the
/// training list ended it is told to the new one: none may take them for now. Our choice.
const REPLACE_PERIOD: Duration = Duration::from_secs(2);
/// What a player of a prebattle is told, in a notification in its garage, when its battle starts
/// without it. Our choice.
const CLOSED_FOR_BATTLE_TEXT: &str = "The battle of your training room started without you: the room will be in the \
    list again once it is over.";
/// What a chat command answers to an account that left the prebattle meanwhile.
const NOT_IN_ROOM_TEXT: &str = "You are not in the room";
/// How the `/bot` chat command is written, told to those writing it wrong.
const BOT_COMMAND_USAGE: &str = "Usage: /bot add <team> [<nation>:<name>]";


/// A prebattle, see the module's documentation.
#[derive(Debug)]
pub struct Prebattle {
    /// The id that the clients know it by.
    id: EntityId,
    /// Its kind.
    prebattle_type: PrebattleType,
    /// What its creator chose for it.
    settings: PrebattleSettings,
    /// When it was created, in seconds since the Unix epoch.
    created: f64,
    /// Its creator.
    creator: Player,
    /// Those in it, its creator first, which joins it once it knows it.
    members: Vec<PrebattleMember>,
    /// Each team's state, team one's first.
    team_states: [PrebattleTeamState; 2],
    /// The number the next bot added is named after.
    next_bot: u32,
    /// Its chat.
    chat: PrebattleChat,
    /// When it was made, here, which [`RETURN_WAIT`] counts from.
    since: Instant,
    /// When one of its players was last there, which [`DESERTED_WAIT`] counts from.
    attended_at: Instant,
}

struct_codec! {
    /// What a prebattle is made from, new, see [`PrebattleData::new`], or made again.
    #[derive(Debug)]
    pub struct PrebattleData {
        /// The id that the clients know it by.
        pub id: EntityId,
        /// Its kind.
        pub prebattle_type: PrebattleType,
        /// What its creator chose for it.
        pub settings: PrebattleSettings,
        /// When it was created, in seconds since the Unix epoch.
        pub created: f64,
        /// Its creator.
        pub creator: Player,
        /// Those in it, its creator first.
        pub members: Vec<PrebattleMember>,
        /// Each team's state, team one's first.
        pub team_states: [PrebattleTeamState; 2],
        /// The number the next bot added is named after.
        pub next_bot: u32,
        /// Its chat.
        pub chat: PrebattleChat,
    }
}

enum_codec! {
    /// A kind of prebattle, numbered as the client's `PREBATTLE_TYPE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PrebattleType {
        /// A training room.
        Training = 2,
    }
}

struct_codec! {
    /// What a prebattle's creator chose for it.
    #[derive(Debug, Clone)]
    pub struct PrebattleSettings {
        /// Its map, an arena type id.
        pub arena_type_id: i32,
        /// How long its battles last, in seconds.
        pub round_length: i32,
        /// Whether anyone may join it, rather than only those invited.
        pub opened: bool,
        /// Its creator's comment, shown in its kind's list.
        pub comment: String,
        /// The voice channels of its battles.
        pub arena_voip: PrebattleArenaVoip,
    }
}

enum_codec! {
    /// The voice channels of a prebattle's battles, numbered as the client's training room
    /// shows them.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum PrebattleArenaVoip {
        /// One channel for both teams.
        #[default]
        Common = 0,
        /// A channel for each team.
        Separate = 1,
    }
}

enum_codec! {
    /// A change of one of a prebattle's settings, each by its `CMD_PRB_CH_*` command.
    #[derive(Debug, Clone)]
    pub enum PrebattleSettingChange {
        /// Its map.
        Arena {
            /// The arena type id.
            arena_type_id: i32,
        },
        /// How long its battles last.
        RoundLength {
            /// How long, in seconds.
            round_length: i32,
        },
        /// Whether anyone may join it.
        Opened {
            /// Whether anyone may.
            opened: bool,
        },
        /// Its creator's comment.
        Comment {
            /// The comment.
            comment: String,
        },
        /// The voice channels of its battles.
        ArenaVoip {
            /// The voice channels.
            arena_voip: PrebattleArenaVoip,
        },
    }
}

enum_codec! {
    /// A command of a member on its prebattle.
    #[derive(Debug, Clone)]
    pub enum PrebattleCommand {
        /// It is ready to fight with a vehicle.
        Ready {
            /// The vehicle, with its crew.
            vehicle: CrewedVehicle,
        },
        /// It is no longer ready, keeping its vehicle.
        NotReady,
        /// Put a member in a roster.
        Assign {
            /// The member's id.
            member_id: EntityId,
            /// Where to put it.
            roster: PrebattleRoster,
        },
        /// Swap the teams, each member going to the other team.
        SwapTeams,
        /// Kick out a member.
        Kick {
            /// The member's id.
            member_id: EntityId,
        },
        /// Change one of its settings.
        ChangeSetting {
            /// The change.
            change: PrebattleSettingChange,
        },
        /// Set a team ready to fight, its battle starting once both are.
        TeamReady {
            /// The team.
            team: Team,
        },
        /// Set a team no longer ready.
        TeamNotReady {
            /// The team.
            team: Team,
        },
    }
}

struct_codec! {
    /// What a prebattle's kind's list shows of it, see [`Prebattle::listing`], as it tells
    /// the training list after every change.
    #[derive(Debug, Clone)]
    pub struct PrebattleListing {
        /// The prebattle.
        pub prebattle: EntityRef<Prebattle>,
        /// The id that the clients know it by.
        pub id: EntityId,
        /// Its kind.
        pub prebattle_type: PrebattleType,
        /// Whether anyone may join it.
        pub opened: bool,
        /// How many members it has.
        pub members: u32,
        /// Its creator's name.
        pub creator_name: String,
        /// Its creator's account id.
        pub creator_id: AccountId,
        /// When it was created, in seconds since the Unix epoch.
        pub created: f64,
        /// Its creator's comment.
        pub comment: String,
        /// Its map, an arena type id.
        pub arena_type_id: i32,
        /// How long its battles last, in seconds.
        pub round_length: i32,
    }
}

/// How a member's command on its prebattle went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleCommandOutcome {
    /// It was done.
    Done,
    /// It was done, both teams now ready: its battle is to start.
    BattleDue,
    /// It was refused, for this reason.
    Refused(&'static str),
}

struct_codec! {
    /// A member of a prebattle, a player or a bot.
    #[derive(Debug, Clone)]
    pub struct PrebattleMember {
        /// Its id in the prebattle: its account's entity id, the same on every base app, or its number
        /// for a bot.
        id: EntityId,
        /// Who plays it.
        control: PrebattleMemberControl,
        /// Its player's account, none for a bot, or while absent.
        account: Option<EntityRef<Account>>,
        /// Its player, a bot's being its own name and its id as account id.
        player: Player,
        /// Where it is in the prebattle.
        roster: PrebattleRoster,
        /// Its state in the prebattle.
        state: PrebattleAccountState,
        /// What it may do in the prebattle.
        roles: PrebattleRoles,
        /// When it joined, in seconds since the Unix epoch.
        joined: f64,
        /// The vehicle it readied with last, if any, none for a bot.
        vehicle: Option<CrewedVehicle>,
        /// The descriptor of the vehicle it readied with last, or of a bot's, empty without one.
        vehicle_descr: Vec<u8>,
    }
}

enum_codec! {
    /// Who plays a prebattle's member.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PrebattleMemberControl {
        /// A player, in its garage.
        Player,
        /// A player that isn't there: its client is gone, or it isn't back in the prebattle since that one
        /// was made again, see [`Prebattle::call_absent`].
        Absent,
        /// A bot of ours, ready in its vehicle.
        Bot,
    }
}

struct_codec! {
    /// Where a member is in a prebattle: its team, and whether assigned to it or only
    /// waiting, unassigned, with the prebattle's other players.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PrebattleRoster {
        /// Its team.
        pub team: Team,
        /// Whether it is assigned to its team, set to fight in it.
        pub assigned: bool,
    }
}

/// What a client's prebattle is told by `updatePrebattle`, numbered as the client's
/// `PREBATTLE_UPDATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleUpdate {
    /// All its members.
    Roster = 1,
    /// A member joined.
    PlayerAdded = 2,
    /// A member left.
    PlayerRemoved = 3,
    /// A member's state and vehicle.
    PlayerState = 4,
    /// A member's roster.
    PlayerRoster = 5,
    /// Both teams' states.
    TeamStates = 6,
    /// All its settings.
    Settings = 7,
    /// One of its settings.
    Setting = 8,
}

enum_codec! {
    /// A prebattle team's state, numbered as the client's `PREBATTLE_TEAM_STATE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PrebattleTeamState {
        /// Not set ready.
        NotReady = 1,
        /// Set ready, waiting for its battle.
        Ready = 2,
    }
}

enum_codec! {
    /// Why a player could not join a prebattle, numbered as the client's `JOIN_FAILURE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PrebattleJoinFailure {
        /// No prebattle of that id.
        NotFound = 2,
        /// The prebattle could not be created, its settings refused: its map, say.
        CannotCreate = 9,
        /// The prebattle is closed, only for those invited.
        Privacy = 10,
    }
}

/// Why a member was kicked out of a prebattle, numbered as the client's `KICK_REASON`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleKickReason {
    /// Its creator left, closing it.
    CreatorLeft = 9,
    /// A member allowed to kick it out did.
    PlayerKick = 10,
}

bitflags! {

    /// A member's state in a prebattle, numbered as the client's
    /// `PREBATTLE_ACCOUNT_STATE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PrebattleAccountState: u8 {
        /// Not ready to fight.
        const NOT_READY = 1;
        /// Ready to fight, with its vehicle.
        const READY = 4;
        /// In the prebattle's battle, or not back from it yet.
        const IN_BATTLE = 8;
        /// Its client is gone, on top of one of the others.
        const OFFLINE = 16;
    }

    /// What a member may do in a prebattle, numbered as the client's `PREBATTLE_ROLE`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PrebattleRoles: u32 {
        /// Set team one ready, starting the battle once both are.
        const TEAM_READY_1 = 1;
        /// Set team two ready.
        const TEAM_READY_2 = 2;
        /// Assign players to team one.
        const ASSIGNMENT_1 = 4;
        /// Assign players to team two.
        const ASSIGNMENT_2 = 8;
        /// Move players between the teams.
        const ASSIGNMENT_1_2 = 16;
        /// See team one.
        const SEE_1 = 32;
        /// See team two.
        const SEE_2 = 64;
        /// Kick players of team one.
        const KICK_1 = 512;
        /// Kick players of team two.
        const KICK_2 = 1024;
        /// Change the map.
        const CHANGE_ARENA = 2048;
        /// Change the comment.
        const CHANGE_COMMENT = 4096;
        /// Open or close the prebattle.
        const OPEN_CLOSE = 8192;
        /// Invite players.
        const INVITE = 16384;
        /// Change the battle's voice channels.
        const CHANGE_ARENA_VOIP = 32768;
        /// A training room member's, `TRAINING_DEFAULT`.
        const TRAINING_DEFAULT = Self::SEE_1.bits() | Self::SEE_2.bits();
        /// A training room creator's, `TRAINING_CREATOR`.
        const TRAINING_CREATOR = Self::TRAINING_DEFAULT.bits()
            | Self::TEAM_READY_1.bits()
            | Self::TEAM_READY_2.bits()
            | Self::ASSIGNMENT_1.bits()
            | Self::ASSIGNMENT_2.bits()
            | Self::ASSIGNMENT_1_2.bits()
            | Self::KICK_1.bits()
            | Self::KICK_2.bits()
            | Self::CHANGE_ARENA.bits()
            | Self::CHANGE_COMMENT.bits()
            | Self::OPEN_CLOSE.bits()
            | Self::INVITE.bits()
            | Self::CHANGE_ARENA_VOIP.bits();
    }

}

/// As its flags, between base apps.
impl SimpleCodec for PrebattleAccountState {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        SimpleCodec::write(&self.bits(), write)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        SimpleCodec::read(read).map(Self::from_bits_truncate)
    }

}

/// As its flags, between base apps.
impl SimpleCodec for PrebattleRoles {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        SimpleCodec::write(&self.bits(), write)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        SimpleCodec::read(read).map(Self::from_bits_truncate)
    }

}

impl Entity for Prebattle {

    type State = BaseState;

    const NAME: &'static str = "Prebattle";

    fn register(entity: &mut Registration<Self>) {
        entity
            .from_data()
            .on_drain(Self::replace_elsewhere)
            .on_gone(Self::account_gone)
            .on_gone(Self::training_gone)
            .on(Self::JOIN, Self::join)
            .on(Self::LEAVE, Self::leave)
            .on(Self::COMMAND, Self::command)
            .on(Self::CHAT, Self::chat);
    }

}

impl EntityData for Prebattle {

    type Data = PrebattleData;

    type Loaded = PrebattleData;

    /// It needs nothing else.
    fn load(_state: &BaseState, data: PrebattleData) -> io::Result<PrebattleData> {
        Ok(data)
    }

    fn from_data(ctx: &mut Ctx<Self>, data: PrebattleData) -> io::Result<Self> {

        let prebattle = Self::new(data);
        if !prebattle.members.is_empty() {
            prebattle.update_listing(ctx);
        }

        ctx.after(Duration::ZERO, Self::call_absent);
        Ok(prebattle)

    }

}

impl Prebattle {

    /// This player joins it from its account, its client showing it already or not: it does if it was in
    /// it before it was made again elsewhere.
    pub const JOIN: ClusterMethod<Self, (EntityRef<Account>, Player, bool)> = Method::cluster("join");
    /// The player of this account leaves it. It is told so even if it isn't in it.
    pub const LEAVE: ClusterMethod<Self, (EntityRef<Account>,)> = Method::cluster("leave");
    /// The player of this account gives a command on it, answered as this request of its client.
    pub const COMMAND: ClusterMethod<Self, (EntityRef<Account>, i16, PrebattleCommand)> = Method::cluster("command");
    /// The player of this account writes this in its chat, as this request of its client.
    pub const CHAT: ClusterMethod<Self, (EntityRef<Account>, u16, String)> = Method::cluster("chat");

    /// The prebattle made from this, new or made again.
    fn new(data: PrebattleData) -> Self {
        Self {
            id: data.id,
            prebattle_type: data.prebattle_type,
            settings: data.settings,
            created: data.created,
            creator: data.creator,
            members: data.members,
            team_states: data.team_states,
            next_bot: data.next_bot,
            chat: data.chat,
            since: Instant::now(),
            attended_at: Instant::now(),
        }
    }

    /// What it is made again from, on another base app: its players are absent, and join it again.
    fn data(&self) -> PrebattleData {
        PrebattleData {
            id: self.id,
            prebattle_type: self.prebattle_type,
            settings: self.settings.clone(),
            created: self.created,
            creator: self.creator.clone(),
            members: self.members.iter().map(PrebattleMember::absent).collect(),
            team_states: self.team_states,
            next_bot: self.next_bot,
            chat: self.chat.clone(),
        }
    }

    /// What it is made again from once its battle is over: only its players in it, those of these
    /// accounts, those offline and its bots are, and no team is ready.
    fn data_after_battle(&self, fighters: &[EntityRef<Account>]) -> PrebattleData {

        let mut data = self.data();
        data.team_states = [PrebattleTeamState::NotReady; 2];
        data.members.retain_mut(|member| {
            let fights = fighters.iter().any(|account| account.entity_id() == member.id);
            if fights {
                member.state = PrebattleAccountState::IN_BATTLE;
            }
            fights || member.control == PrebattleMemberControl::Bot || member.state.contains(PrebattleAccountState::OFFLINE)
        });
        data

    }

    /// Tell the training list what it shows of it, see [`Self::listing`]: it watches that list, which is
    /// to know it as long as it is there.
    fn update_listing(&self, ctx: &mut Ctx<Self>) {
        let training = ctx.global::<Training>();
        let listing = self.listing(ctx.me());
        ctx.watch(training);
        ctx.call(training, Training::LISTED, (listing,));
    }

    /// What its kind's list shows of it, `me`.
    fn listing(&self, me: EntityRef<Self>) -> PrebattleListing {
        PrebattleListing {
            prebattle: me,
            id: self.id,
            prebattle_type: self.prebattle_type,
            opened: self.settings.opened,
            members: self.members.len() as u32,
            creator_name: self.creator.name.clone(),
            creator_id: self.creator.id,
            created: self.created,
            comment: self.settings.comment.clone(),
            arena_type_id: self.settings.arena_type_id,
            round_length: self.settings.round_length,
        }
    }

    /// The training list is gone, its base app draining or lost: the new one is told.
    fn training_gone(&mut self, ctx: &mut Ctx<Self>, _training: EntityRef<Training>) {
        ctx.after(REPLACE_PERIOD, |prebattle, ctx| prebattle.update_listing(ctx));
    }

    /// Call its players absent back, those logged in, every [`ABSENT_CALL_PERIOD`]: they join it if they
    /// are free in their garage. Those still absent [`RETURN_WAIT`] after it was made are shown offline. It closes
    /// once none of its players has been there for [`DESERTED_WAIT`].
    fn call_absent(&mut self, ctx: &mut Ctx<Self>) {

        if self.accounts().next().is_some() {
            self.attended_at = Instant::now();
        } else if self.attended_at.elapsed() >= DESERTED_WAIT {
            return self.close(ctx);
        }

        if self.since.elapsed() >= RETURN_WAIT {
            self.show_absent_offline(ctx);
        }

        let absent = self.members.iter().filter(|member| member.control == PrebattleMemberControl::Absent);
        for member in absent {
            if let Some(account) = ctx.account::<Account>(member.player.id) {
                ctx.call(account, Account::PREBATTLE_BACK, (ctx.me(),));
            }
        }

        ctx.after(ABSENT_CALL_PERIOD, Self::call_absent);

    }

    /// Its players absent are shown offline to the others, no longer ready, those that aren't yet.
    fn show_absent_offline(&mut self, ctx: &mut Ctx<Self>) {
        for member_index in 0..self.members.len() {
            let member = &mut self.members[member_index];
            if member.control == PrebattleMemberControl::Absent && !member.state.contains(PrebattleAccountState::OFFLINE) {
                member.go_offline();
                let entry = member.state_entry();
                info!(member_id = %member.id, prebattle = %ctx.me(), "Showed a player of a prebattle offline");
                self.tell_update(ctx, PrebattleUpdate::PlayerState, &entry);
            }
        }
    }

    /// Whether this member is its creator.
    fn is_creator(&self, member: &PrebattleMember) -> bool {
        member.control != PrebattleMemberControl::Bot && member.player.id == self.creator.id
    }

    /// Its base app drains: it is made again on another one, which its players join, and ends here. It
    /// goes on here while no other base app takes it.
    fn replace_elsewhere(&mut self, ctx: &mut Ctx<Self>) {

        let replacing = ctx.create_anywhere::<Self>(self.data());
        if replacing.is_none() {
            return ctx.after(REPLACE_PERIOD, Self::replace_elsewhere);
        }

        for account in self.accounts() {
            ctx.call(account, Account::PREBATTLE_REPLACED, (ctx.me(), replacing));
        }

        info!(prebattle = %ctx.me(), %replacing, "Replaced a prebattle on another base app");
        ctx.destroy(ctx.me());

    }

    // -- Its players --

    /// The account of one of its players is gone: that player stays in it, offline, and is called back, see
    /// [`Self::call_absent`].
    fn account_gone(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        if let Some(member) = self.member_mut(account) {
            member.account = None;
            member.control = PrebattleMemberControl::Absent;
            self.show_absent_offline(ctx);
        }
    }

    /// Its creator joins it where its kind puts it, another player where its kind puts those joining:
    /// the others are told, and the player shown the prebattle. One closed refuses those not invited. A
    /// player absent from it is back where it was.
    fn join(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, player: Player, shown: bool) {

        if self.member(account).is_some() {
            return;
        }

        let absent_index = self.members.iter()
            .position(|member| member.control == PrebattleMemberControl::Absent && member.player.id == player.id);
        if let Some(member_index) = absent_index {
            return self.return_absent_member(ctx, member_index, account, shown);
        }

        let creates = player.id == self.creator.id;
        if !creates && !self.settings.opened {
            info!(%account, prebattle = %ctx.me(), "Refused a prebattle join: it is closed");
            return ctx.call(account, Account::PREBATTLE_REFUSED, (ctx.me(), PrebattleJoinFailure::Privacy));
        }

        let member = PrebattleMember {
            id: account.entity_id(),
            control: PrebattleMemberControl::Player,
            account: Some(account),
            player,
            roster: if creates { self.prebattle_type.creator_roster() } else { self.prebattle_type.joiner_roster() },
            state: PrebattleAccountState::NOT_READY,
            roles: if creates { self.prebattle_type.creator_roles() } else { self.prebattle_type.joiner_roles() },
            joined: unix_now(),
            vehicle: None,
            vehicle_descr: Vec::new(),
        };

        self.tell_update(ctx, PrebattleUpdate::PlayerAdded, &member.roster_entry());
        self.members.push(member);

        self.tell_joined(ctx, account, false);
        info!(%account, prebattle = %ctx.me(), "Joined a prebattle");
        self.update_listing(ctx);

    }

    /// The member of this account, if in it.
    fn member(&self, account: EntityRef<Account>) -> Option<&PrebattleMember> {
        self.members.iter().find(|member| member.account == Some(account))
    }

    /// The absent member of this index is back, on this account: ready as it was, its vehicle kept, but
    /// not from a battle, nor once shown offline. The others are told.
    fn return_absent_member(&mut self, ctx: &mut Ctx<Self>, member_index: usize, account: EntityRef<Account>, shown: bool) {

        let member = &mut self.members[member_index];
        member.control = PrebattleMemberControl::Player;
        member.account = Some(account);
        if member.state != PrebattleAccountState::READY {
            member.state = PrebattleAccountState::NOT_READY;
        }

        self.tell_update(ctx, PrebattleUpdate::Roster, &self.roster_entry());
        self.tell_joined(ctx, account, shown);
        info!(%account, prebattle = %ctx.me(), "Joined a prebattle again");

    }

    /// This player joined it, which its account is told, and is shown it.
    fn tell_joined(&self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, shown: bool) {
        ctx.watch(account);
        self.show_to_player(ctx, account, shown);
        ctx.call(account, Account::PREBATTLE_JOINED, (ctx.me(), self.id));
    }

    /// Tell an update to its players.
    fn tell_update(&self, ctx: &mut Ctx<Self>, update: PrebattleUpdate, value: &PickleValue) {
        let data = pickled(value);
        for account in self.accounts() {
            ctx.call(account, Account::UPDATE_PREBATTLE, (update as u8, data.clone()));
        }
    }

    /// The accounts of its players.
    fn accounts(&self) -> impl Iterator<Item = EntityRef<Account>> {
        self.members.iter().filter_map(|member| member.account)
    }

    /// Show the prebattle to one of its players, of this account: joined, then its settings, members
    /// and teams' states, and its chat. One whose client shows it already is only told what may have changed.
    fn show_to_player(&self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, shown: bool) {

        if !shown {
            ctx.call(account, Account::ON_PREBATTLE_JOINED, (self.id,));
        }

        let updates = [
            (PrebattleUpdate::Settings, self.settings_entry()),
            (PrebattleUpdate::Roster, self.roster_entry()),
            (PrebattleUpdate::TeamStates, self.team_states_entry()),
        ];
        for (update, value) in updates {
            ctx.call(account, Account::UPDATE_PREBATTLE, (update as u8, pickled(&value)));
        }

        if !shown {
            self.chat.init(ctx, account, self.prebattle_type);
        }

    }

    /// Its settings, as the client's prebattle has them, those left out taking the
    /// client's defaults (`SETTING_DEFAULTS`), except its limits: none per team.
    fn settings_entry(&self) -> PickleValue {
        PickleValue::dict([
            ("type", PickleValue::I64(self.prebattle_type as i64)),
            ("bonusType", PickleValue::I64(self.prebattle_type.arena_bonus_type() as i64)),
            ("arenaGuiType", PickleValue::I64(self.prebattle_type.arena_gui_type() as i64)),
            ("arenaTypeID", PickleValue::from(self.settings.arena_type_id)),
            ("roundLength", PickleValue::from(self.settings.round_length)),
            ("isOpened", PickleValue::Bool(self.settings.opened)),
            ("comment", PickleValue::from(self.settings.comment.as_str())),
            ("arenaVoipChannels", PickleValue::I64(self.settings.arena_voip as i64)),
            ("creator", PickleValue::from(self.creator.name.as_str())),
            ("creatorDBID", PickleValue::I64(self.creator.id.0 as i64)),
            ("limits", self.limits_entry()),
            ("extraData", wgtk::pickle!({})),
        ])
    }

    /// Its `limits` setting, by team, 0 for every team: how many players its teams hold,
    /// assigned and unassigned. The client refuses to assign a player to a team at its
    /// limit, which defaults to none assigned.
    fn limits_entry(&self) -> PickleValue {
        let max_count = PickleValue::Tuple(vec![
            PickleValue::I64(self.prebattle_type.max_size(true) as i64),
            PickleValue::I64(self.prebattle_type.max_size(false) as i64),
        ]);
        PickleValue::Dict([
            (PickleValue::I64(0), PickleValue::dict([("maxCount", max_count)])),
        ].into())
    }

    /// Its members, as the client's `ClientPrebattle` reads its roster.
    fn roster_entry(&self) -> PickleValue {
        PickleValue::List(self.members.iter().map(PrebattleMember::roster_entry).collect())
    }

    /// Its teams' states, as the client's `ClientPrebattle` reads them: team one's, then
    /// team two's.
    fn team_states_entry(&self) -> PickleValue {
        PickleValue::Tuple(self.team_states.iter().map(|state| PickleValue::I64(*state as i64)).collect())
    }

    /// It tells the account of this player that it left, though not in it: only that account believes
    /// it is then. The prebattle closes if it was its creator.
    fn leave(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {

        let member_id = self.member(account).map(|member| member.id);
        let removed = member_id.and_then(|member_id| self.remove_member(ctx, member_id));

        ctx.unwatch(account);
        ctx.call(account, Account::ON_PREBATTLE_LEFT, ());
        PrebattleChat::deinit(ctx, [account]);
        ctx.call(account, Account::PREBATTLE_LEFT, (ctx.me(),));
        info!(%account, prebattle = %ctx.me(), "Left a prebattle");

        self.member_left(ctx, removed);

    }

    /// Take the member of this id out of the prebattle, if in it, the others being told
    /// it left.
    fn remove_member(&mut self, ctx: &mut Ctx<Self>, member_id: EntityId) -> Option<PrebattleMember> {

        let member_index = self.members.iter().position(|member| member.id == member_id)?;
        let member = self.members.remove(member_index);

        let removed = PickleValue::Tuple(vec![
            PickleValue::I64(member_id.0.into()),
            PickleValue::I64(member.roster.to_wire()),
        ]);
        self.tell_update(ctx, PrebattleUpdate::PlayerRemoved, &removed);

        Some(member)

    }

    /// This member, if any, is out of it: it closes if it was its creator.
    fn member_left(&self, ctx: &mut Ctx<Self>, removed: Option<PrebattleMember>) {
        if removed.is_some_and(|member| self.is_creator(&member)) {
            self.close(ctx);
        } else {
            self.update_listing(ctx);
        }
    }

    /// Its creator is gone: the players left in it are kicked out, told why.
    fn close(&self, ctx: &mut Ctx<Self>) {

        for account in self.accounts() {
            ctx.call(account, Account::ON_KICKED_FROM_PREBATTLE, (PrebattleKickReason::CreatorLeft as u8,));
            ctx.call(account, Account::PREBATTLE_LEFT, (ctx.me(),));
        }
        PrebattleChat::deinit(ctx, self.accounts());

        info!(prebattle = %ctx.me(), "Closed a prebattle");
        ctx.destroy(ctx.me());

    }

    /// Kick out the player of this account from a prebattle gone with its base app, as one closed: the
    /// client knows no better reason.
    pub fn kick_from_lost(ctx: &mut Ctx<impl Entity>, account: EntityRef<Account>) {
        ctx.call(account, Account::ON_KICKED_FROM_PREBATTLE, (PrebattleKickReason::CreatorLeft as u8,));
        PrebattleChat::deinit(ctx, [account]);
    }

    // -- Its commands --

    /// A member's command, answered with whether it was done, see [`Self::execute`].
    fn command(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, request_id: i16, command: PrebattleCommand) {

        let changes_team_states = matches!(
            command,
            PrebattleCommand::TeamReady { .. } |
            PrebattleCommand::TeamNotReady { .. }
        );
        let outcome = self.execute(ctx, account, command);

        let result = match outcome {
            PrebattleCommandOutcome::Done |
            PrebattleCommandOutcome::BattleDue => RES_SUCCESS,
            PrebattleCommandOutcome::Refused(why) => {
                info!(%account, prebattle = %ctx.me(), "Refused a prebattle command: {why}");
                RES_FAILURE
            }
        };

        ctx.call(account, Account::ON_CMD_RESPONSE, (request_id, result, String::new()));

        // Once answered: the client sets both teams ready one after the other, each once the previous
        // is answered, and only while its own team isn't ready yet.
        if changes_team_states && outcome == PrebattleCommandOutcome::Done {
            self.tell_team_states(ctx);
        }

        if outcome == PrebattleCommandOutcome::BattleDue {
            self.launch_battle(ctx);
        } else {
            self.update_listing(ctx);
        }

    }

    /// Do this command of the member of this account, see [`PrebattleCommand`]: every member is told
    /// what changed.
    fn execute(
        &mut self,
        ctx: &mut Ctx<Self>,
        account: EntityRef<Account>,
        command: PrebattleCommand,
    ) -> PrebattleCommandOutcome {

        let Some(roles) = self.member(account).map(|member| member.roles) else {
            return PrebattleCommandOutcome::Refused("not in the prebattle");
        };

        match command {
            PrebattleCommand::Ready { vehicle } => self.set_member_ready(ctx, account, vehicle),
            PrebattleCommand::NotReady => self.set_member_not_ready(ctx, account),
            PrebattleCommand::Assign { member_id, roster } => self.assign_member(ctx, account, roles, member_id, roster),
            PrebattleCommand::SwapTeams => self.swap_teams(ctx, roles),
            PrebattleCommand::Kick { member_id } => self.kick_member(ctx, account, roles, member_id),
            PrebattleCommand::ChangeSetting { change } => self.change_setting(ctx, roles, change),
            PrebattleCommand::TeamReady { team } => self.set_team_ready(roles, team),
            PrebattleCommand::TeamNotReady { team } => self.set_team_not_ready(roles, team),
        }

    }

    /// The member of this account is ready to fight with this vehicle.
    fn set_member_ready(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, vehicle: CrewedVehicle) -> PrebattleCommandOutcome {

        if let Some(member) = self.member_mut(account) {
            member.state = PrebattleAccountState::READY;
            member.vehicle_descr = vehicle.vehicle.descr.encode();
            member.vehicle = Some(vehicle);
        }

        self.tell_member_state(ctx, account);
        PrebattleCommandOutcome::Done

    }

    /// The member of this account, if in it.
    fn member_mut(&mut self, account: EntityRef<Account>) -> Option<&mut PrebattleMember> {
        self.members.iter_mut().find(|member| member.account == Some(account))
    }

    /// Tell every member the state of the one of this account.
    fn tell_member_state(&self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        if let Some(member) = self.member(account) {
            self.tell_update(ctx, PrebattleUpdate::PlayerState, &member.state_entry());
        }
    }

    /// The member of this account is no longer ready, keeping its vehicle.
    fn set_member_not_ready(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) -> PrebattleCommandOutcome {

        if let Some(member) = self.member_mut(account) {
            member.state = PrebattleAccountState::NOT_READY;
        }

        self.tell_member_state(ctx, account);
        PrebattleCommandOutcome::Done

    }

    /// The member of this account, with these roles, puts the member of this id in
    /// this roster: joining a team needs the right to assign to it, changing teams the
    /// right to move players between them.
    fn assign_member(
        &mut self,
        ctx: &mut Ctx<Self>,
        actor: EntityRef<Account>,
        roles: PrebattleRoles,
        member_id: EntityId,
        roster: PrebattleRoster,
    ) -> PrebattleCommandOutcome {

        let previous = self.members.iter()
            .find(|member| member.id == member_id)
            .map(|member| member.roster);

        let Some(previous) = previous else {
            return PrebattleCommandOutcome::Refused("no such member");
        };

        let needed = if previous.team != roster.team {
            PrebattleRoles::ASSIGNMENT_1_2
        } else {
            match roster.team {
                Team::One => PrebattleRoles::ASSIGNMENT_1,
                Team::Two => PrebattleRoles::ASSIGNMENT_2,
            }
        };

        if !roles.contains(needed) {
            return PrebattleCommandOutcome::Refused("not allowed to assign there");
        }

        if previous != roster && self.roster_size(roster) >= self.prebattle_type.max_size(roster.assigned) {
            return PrebattleCommandOutcome::Refused("the roster is full");
        }

        if let Some(member) = self.members.iter_mut().find(|member| member.id == member_id) {
            member.roster = roster;
        }

        let actor_id = self.member(actor).map_or(0, |member| member.id.0);
        let change = PickleValue::Tuple(vec![
            PickleValue::I64(member_id.0.into()),
            PickleValue::I64(previous.to_wire()),
            PickleValue::I64(roster.to_wire()),
            PickleValue::I64(actor_id.into()),
        ]);
        self.tell_update(ctx, PrebattleUpdate::PlayerRoster, &change);

        PrebattleCommandOutcome::Done

    }

    /// How many members are in this roster.
    fn roster_size(&self, roster: PrebattleRoster) -> usize {
        self.members.iter().filter(|member| member.roster == roster).count()
    }

    /// A member with these roles swaps the teams, which needs the right to move players
    /// between them: every member goes to the other team, keeping whether assigned, and
    /// every member is told the whole roster.
    fn swap_teams(&mut self, ctx: &mut Ctx<Self>, roles: PrebattleRoles) -> PrebattleCommandOutcome {

        if !roles.contains(PrebattleRoles::ASSIGNMENT_1_2) {
            return PrebattleCommandOutcome::Refused("not allowed to swap the teams");
        }

        for member in &mut self.members {
            member.roster.team = member.roster.team.enemy();
        }

        self.tell_update(ctx, PrebattleUpdate::Roster, &self.roster_entry());
        PrebattleCommandOutcome::Done

    }

    /// The member of this account, with these roles, kicks out the member of this id,
    /// which needs the right to kick from its team: a player is told why, the others
    /// that it left.
    fn kick_member(
        &mut self,
        ctx: &mut Ctx<Self>,
        actor: EntityRef<Account>,
        roles: PrebattleRoles,
        member_id: EntityId,
    ) -> PrebattleCommandOutcome {

        let Some(member) = self.members.iter().find(|member| member.id == member_id) else {
            return PrebattleCommandOutcome::Refused("no such member");
        };
        if member.account == Some(actor) {
            return PrebattleCommandOutcome::Refused("kicking oneself");
        }

        let needed = match member.roster.team {
            Team::One => PrebattleRoles::KICK_1,
            Team::Two => PrebattleRoles::KICK_2,
        };

        if !roles.contains(needed) {
            return PrebattleCommandOutcome::Refused("not allowed to kick from that team");
        }

        let Some(kicked) = self.remove_member(ctx, member_id) else {
            return PrebattleCommandOutcome::Refused("no such member");
        };

        if let Some(account) = kicked.account {
            ctx.unwatch(account);
            ctx.call(account, Account::ON_KICKED_FROM_PREBATTLE, (PrebattleKickReason::PlayerKick as u8,));
            PrebattleChat::deinit(ctx, [account]);
            ctx.call(account, Account::PREBATTLE_LEFT, (ctx.me(),));
            info!(%account, by = %actor, prebattle = %ctx.me(), "Kicked a player out of a prebattle");
        }

        PrebattleCommandOutcome::Done

    }

    /// A member with these roles changes one of the prebattle's settings, which needs
    /// the right to change it, see [`PrebattleSettingChange::needed_role`].
    fn change_setting(
        &mut self,
        ctx: &mut Ctx<Self>,
        roles: PrebattleRoles,
        change: PrebattleSettingChange,
    ) -> PrebattleCommandOutcome {

        if !roles.contains(change.needed_role()) {
            return PrebattleCommandOutcome::Refused("not allowed to change that setting");
        }

        let entry = change.entry();
        change.apply(&mut self.settings);

        self.tell_update(ctx, PrebattleUpdate::Setting, &entry);
        PrebattleCommandOutcome::Done

    }

    /// A member with these roles sets a team ready, which needs the right to: all of its
    /// assigned members, and at least one, must be ready. Its battle is due once both
    /// teams are ready.
    fn set_team_ready(&mut self, roles: PrebattleRoles, team: Team) -> PrebattleCommandOutcome {

        let needed = match team {
            Team::One => PrebattleRoles::TEAM_READY_1,
            Team::Two => PrebattleRoles::TEAM_READY_2,
        };

        if !roles.contains(needed) {
            return PrebattleCommandOutcome::Refused("not allowed to set that team ready");
        }

        let roster = PrebattleRoster { team, assigned: true };
        if self.roster_size(roster) == 0 {
            return PrebattleCommandOutcome::Refused("nobody in that team");
        }
        if self.members.iter().any(|member| member.roster == roster && member.state != PrebattleAccountState::READY) {
            return PrebattleCommandOutcome::Refused("not everyone in that team is ready");
        }

        self.team_states[team.index()] = PrebattleTeamState::Ready;

        let all_ready = self.team_states.iter().all(|state| *state == PrebattleTeamState::Ready);
        if all_ready { PrebattleCommandOutcome::BattleDue } else { PrebattleCommandOutcome::Done }

    }

    /// A member with these roles sets a team no longer ready, which needs the right to
    /// set it ready.
    fn set_team_not_ready(&mut self, roles: PrebattleRoles, team: Team) -> PrebattleCommandOutcome {

        let needed = match team {
            Team::One => PrebattleRoles::TEAM_READY_1,
            Team::Two => PrebattleRoles::TEAM_READY_2,
        };

        if !roles.contains(needed) {
            return PrebattleCommandOutcome::Refused("not allowed to set that team not ready");
        }

        self.team_states[team.index()] = PrebattleTeamState::NotReady;
        PrebattleCommandOutcome::Done

    }

    /// Tell every member its teams' states.
    fn tell_team_states(&self, ctx: &mut Ctx<Self>) {
        self.tell_update(ctx, PrebattleUpdate::TeamStates, &self.team_states_entry());
    }

    // -- Its battle --

    /// Launch its battle, on the least loaded base app, with its players ready and its bots, on its
    /// map, drawn at random if that map or its gameplay isn't played in training rooms, which its
    /// players are told. The prebattle ends, to be made again by the battle once over, unless no base app
    /// hosts the battle.
    fn launch_battle(&mut self, ctx: &mut Ctx<Self>) {

        let lineup = self.lineup();
        let fighters = lineup.players.iter().map(|player| player.account).collect::<Vec<_>>();
        if fighters.is_empty() {
            info!(prebattle = %ctx.me(), "Refused a prebattle's battle: no player ready");
            self.team_states = [PrebattleTeamState::NotReady; 2];
            return self.tell_team_states(ctx);
        }

        let maps = &ctx.state().maps;
        let played = maps.training_map(self.settings.arena_type_id);
        let map = played.unwrap_or_else(|| maps.draw_map(MapModes::TRAINING));
        if played.is_none() {
            let text = format!("The room's map or gameplay isn't played in training rooms here: the battle is on {}", maps.map_def(map).name);
            ChatAction::unit_server_message(&text, true).send_to_accounts(ctx, self.accounts());
        }

        let battle = ctx.create_anywhere::<Battle>(BattleData {
            arena_type_id: maps.map_def(map).type_id,
            gameplay: ArenaGameplay::Ctf,
            lineup,
            bonus_type: self.prebattle_type.arena_bonus_type(),
            gui_type: self.prebattle_type.arena_gui_type(),
            prebattle: Some(self.data_after_battle(&fighters)),
        });

        if battle.is_none() {
            let message = ChatAction::unit_server_message("No server could host the battle: try again in a moment.", true);
            message.send_to_accounts(ctx, self.accounts());
            self.team_states = [PrebattleTeamState::NotReady; 2];
            return self.tell_team_states(ctx);
        }

        info!(prebattle = %ctx.me(), %battle, fighters = fighters.len(), "Launched a battle on {}", maps.map_def(map).name);
        for &account in &fighters {
            ctx.call(account, Account::BATTLE_CREATED, (battle,));
        }

        let left_out = self.accounts()
            .filter(|account| !fighters.contains(account));
        for account in left_out {
            self.close_for_battle(ctx, account);
        }
        ctx.destroy(ctx.me());

    }

    /// Who fights its battle: its members assigned and ready, players and bots.
    fn lineup(&self) -> LineupData {

        let mut players = Vec::new();
        let mut bots = Vec::new();

        let fighters = self.members.iter()
            .filter(|member| member.roster.assigned && member.state == PrebattleAccountState::READY);
        for member in fighters {
            if let (Some(account), Some(vehicle)) = (member.account, &member.vehicle) {
                players.push(LineupPlayerData {
                    account,
                    player: member.player.clone(),
                    team: member.roster.team,
                    vehicle: vehicle.clone(),
                });
            } else if member.control == PrebattleMemberControl::Bot {
                bots.push(LineupBotData {
                    team: member.roster.team,
                    name: member.player.name.clone(),
                    vehicle_descr: member.vehicle_descr.clone(),
                });
            }
        }

        LineupData { players, bots }

    }

    /// Its battle started without the player of this account, which is out of it and told why.
    fn close_for_battle(&self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        ctx.call(account, Account::ON_PREBATTLE_LEFT, ());
        PrebattleChat::deinit(ctx, [account]);
        ctx.call(account, Account::RECEIVE_NOTIFICATION, (popup_notification("Battle started", CLOSED_FOR_BATTLE_TEXT),));
        ctx.call(account, Account::PREBATTLE_LEFT, (ctx.me(),));
    }

    // -- Its chat --

    /// A message of a member: to every member, a line starting with `/` being a command for
    /// the server, see [`Self::chat_command`].
    fn chat(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, request_id: u16, text: String) {

        let Some(sender) = self.member(account).map(|member| member.player.clone()) else { return };

        ChatAction::answer(request_id, BROADCAST_UNIT_MESSAGE).send_to_accounts(ctx, [account]);
        match text.strip_prefix('/') {
            Some(line) => self.chat_command(ctx, account, line),
            None => {
                let accounts = self.members.iter().filter_map(|member| member.account);
                self.chat.broadcast(ctx, &sender, text, accounts);
            }
        }

    }

    /// A chat command of the member of this account, the line after its `/`: the member is told what
    /// it did, or what is wrong, in the chat.
    ///
    /// ```text
    ///   /help                  the commands its permissions allow, see `COMMANDS`
    ///   /bot add <team> [<nation>:<name>]
    ///                          a bot in that team, 1 or 2, ready in that vehicle, else
    ///                          in the member's own, see `bot_command`
    /// ```
    fn chat_command(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, line: &str) {

        let Some(permissions) = self.member(account).map(|member| &member.player.permissions) else { return };
        let reply = ChatCommand::read(&COMMANDS, permissions, line).and_then(|command| match command {
            ChatCommandLine::Help(list) => Ok(Some(list)),
            ChatCommandLine::Command("bot", words) => self.bot_command(ctx, account, words).map(|()| None),
            ChatCommandLine::Command(name, _) => Err(format!("/{name} does nothing yet")),
        });

        if let Some(reply) = reply.transpose() {
            Self::answer_chat_command(ctx, account, reply);
        }

    }

    /// Tell the member of this account, in the chat, what its command did, or what is wrong with it.
    fn answer_chat_command(ctx: &mut Ctx<Self>, account: EntityRef<Account>, reply: Result<String, String>) {
        let is_error = reply.is_err();
        let text = reply.unwrap_or_else(|text| text);
        ChatAction::unit_server_message(&text, is_error).send_to_accounts(ctx, [account]);
    }

    /// The `/bot` command of the member of this account, with the words after it, see
    /// [`Self::chat_command`]: a bot is added to a team, ready in the vehicle named, else in the
    /// member's own. That vehicle is read apart, then the member is told how it went. What is wrong
    /// with the command is returned at once.
    fn bot_command<'a>(
        &mut self,
        ctx: &mut Ctx<Self>,
        account: EntityRef<Account>,
        mut words: impl Iterator<Item = &'a str>,
    ) -> Result<(), String> {

        if words.next() != Some("add") {
            return Err(BOT_COMMAND_USAGE.to_string());
        }
        let team = words.next()
            .and_then(|word| word.parse().ok())
            .and_then(Team::from_wire)
            .ok_or(BOT_COMMAND_USAGE)?;

        self.check_bot_team(account, team)?;
        let sender = self.member(account).ok_or(NOT_IN_ROOM_TEXT)?;
        let sender_descr = sender.vehicle_descr.clone();
        let vehicle_name = words.next().map(str::to_string);

        ctx.run_apart(
            move |state| match vehicle_name {
                Some(vehicle_name) => named_vehicle(&state.fs, &vehicle_name),
                None => descr_vehicle(&state.fs, &sender_descr),
            },
            move |prebattle, ctx, loaded| {
                let reply = loaded.and_then(|(vehicle_def, vehicle_descr)| {
                    prebattle.add_bot(ctx, account, team, &vehicle_def, vehicle_descr)
                });
                Self::answer_chat_command(ctx, account, reply);
            },
        );

        Ok(())

    }

    /// Check that the member of this account may add a bot to this team, which has room for it. What is
    /// wrong is returned if not.
    fn check_bot_team(&self, account: EntityRef<Account>, team: Team) -> Result<(), String> {

        let sender = self.member(account).ok_or(NOT_IN_ROOM_TEXT)?;
        let needed = match team {
            Team::One => PrebattleRoles::ASSIGNMENT_1,
            Team::Two => PrebattleRoles::ASSIGNMENT_2,
        };

        let roster = PrebattleRoster { team, assigned: true };
        if !sender.roles.contains(needed) {
            Err(format!("You may not add players to team {}", team as u8))
        } else if self.roster_size(roster) >= self.prebattle_type.max_size(true) {
            Err(format!("Team {} is full", team as u8))
        } else {
            Ok(())
        }

    }

    /// Add a bot to this team, ready in this vehicle, for the member of this account. The prebattle may
    /// have changed while the vehicle was read, so the team is checked again. What it added is returned,
    /// else what is wrong.
    fn add_bot(
        &mut self,
        ctx: &mut Ctx<Self>,
        account: EntityRef<Account>,
        team: Team,
        vehicle_def: &VehicleDef,
        vehicle_descr: Vec<u8>,
    ) -> Result<String, String> {

        self.check_bot_team(account, team)?;

        // Its number is its id too, far below the accounts' entity ids, which the players have.
        let id = EntityId(self.next_bot);
        let name = format!("Bot {}", self.next_bot);
        self.next_bot += 1;
        let reply = format!("Added {name} to team {}: {}", team as u8, vehicle_def.name);

        let member = PrebattleMember {
            id,
            control: PrebattleMemberControl::Bot,
            account: None,
            player: Player {
                id: AccountId(id.0.into()),
                name,
                revision: 1,
                permissions: AccountPermissions::default(),
            },
            roster: PrebattleRoster { team, assigned: true },
            state: PrebattleAccountState::READY,
            roles: self.prebattle_type.joiner_roles(),
            joined: unix_now(),
            vehicle: None,
            vehicle_descr,
        };
        self.tell_update(ctx, PrebattleUpdate::PlayerAdded, &member.roster_entry());
        self.members.push(member);
        self.update_listing(ctx);

        Ok(reply)

    }

}

impl PrebattleData {

    /// What this player creates a prebattle of this kind from, with the settings it chose: nobody is
    /// in it until it joins it. The clients know it by an id drawn at random.
    pub fn new(prebattle_type: PrebattleType, settings: PrebattleSettings, creator: Player) -> Self {
        Self {
            id: EntityId(rand::thread_rng().gen_range(1..i32::MAX as u32)),
            prebattle_type,
            settings,
            created: unix_now(),
            creator,
            members: Vec::new(),
            team_states: [PrebattleTeamState::NotReady; 2],
            next_bot: 1,
            chat: PrebattleChat::default(),
        }
    }

}

impl PrebattleType {

    /// The kind of this number, as the client sends it.
    pub fn from_wire(prebattle_type: i64) -> Option<Self> {
        match prebattle_type {
            2 => Some(Self::Training),
            _ => None,
        }
    }

    /// Where its creator is in a prebattle of this kind.
    fn creator_roster(self) -> PrebattleRoster {
        match self {
            Self::Training => PrebattleRoster { team: Team::One, assigned: true },
        }
    }

    /// What its creator may do in a prebattle of this kind.
    fn creator_roles(self) -> PrebattleRoles {
        match self {
            Self::Training => PrebattleRoles::TRAINING_CREATOR,
        }
    }

    /// Where a player joining a prebattle of this kind is: in a training room, with the
    /// others waiting, unassigned.
    fn joiner_roster(self) -> PrebattleRoster {
        match self {
            Self::Training => PrebattleRoster { team: Team::One, assigned: false },
        }
    }

    /// What a player joining a prebattle of this kind may do.
    fn joiner_roles(self) -> PrebattleRoles {
        match self {
            Self::Training => PrebattleRoles::TRAINING_DEFAULT,
        }
    }

    /// How many players a team of a prebattle of this kind holds at most, assigned or
    /// waiting unassigned.
    fn max_size(self, assigned: bool) -> usize {
        match self {
            Self::Training => if assigned { TRAINING_ASSIGNED_MAX } else { TRAINING_UNASSIGNED_MAX },
        }
    }

    /// The bonus type of the battles of a prebattle of this kind.
    pub fn arena_bonus_type(self) -> ArenaBonusType {
        match self {
            Self::Training => ArenaBonusType::Training,
        }
    }

    /// How the client shows the battles of a prebattle of this kind.
    pub fn arena_gui_type(self) -> ArenaGuiType {
        match self {
            Self::Training => ArenaGuiType::Training,
        }
    }

}

impl PrebattleArenaVoip {

    /// The voice channels of this number, as the client sends them.
    pub fn from_wire(arena_voip: i64) -> Option<Self> {
        match arena_voip {
            0 => Some(Self::Common),
            1 => Some(Self::Separate),
            _ => None,
        }
    }

}

impl PrebattleSettingChange {

    /// The role a member needs to make the change.
    fn needed_role(&self) -> PrebattleRoles {
        match self {
            Self::Arena { .. } |
            Self::RoundLength { .. } => PrebattleRoles::CHANGE_ARENA,
            Self::Opened { .. } => PrebattleRoles::OPEN_CLOSE,
            Self::Comment { .. } => PrebattleRoles::CHANGE_COMMENT,
            Self::ArenaVoip { .. } => PrebattleRoles::CHANGE_ARENA_VOIP,
        }
    }

    /// The changed setting, as the client's prebattle reads it: `(name, value)`.
    fn entry(&self) -> PickleValue {
        let (name, value) = match self {
            Self::Arena { arena_type_id } => ("arenaTypeID", PickleValue::from(*arena_type_id)),
            Self::RoundLength { round_length } => ("roundLength", PickleValue::from(*round_length)),
            Self::Opened { opened } => ("isOpened", PickleValue::Bool(*opened)),
            Self::Comment { comment } => ("comment", PickleValue::from(comment.as_str())),
            Self::ArenaVoip { arena_voip } => ("arenaVoipChannels", PickleValue::I64(*arena_voip as i64)),
        };

        PickleValue::Tuple(vec![PickleValue::from(name), value])
    }

    /// Make the change in these settings.
    fn apply(self, settings: &mut PrebattleSettings) {
        match self {
            Self::Arena { arena_type_id } => settings.arena_type_id = arena_type_id,
            Self::RoundLength { round_length } => settings.round_length = round_length,
            Self::Opened { opened } => settings.opened = opened,
            Self::Comment { comment } => settings.comment = comment,
            Self::ArenaVoip { arena_voip } => settings.arena_voip = arena_voip,
        }
    }

}

impl PrebattleListing {

    /// Its entry in its kind's list: `(created, id, info)`, the info by the client's
    /// `PREBATTLE_CACHE_KEY`.
    pub fn list_entry(&self) -> PickleValue {
        let info = PickleValue::Dict([
            (1, PickleValue::I64(self.prebattle_type as i64)),
            (2, PickleValue::Bool(self.opened)),
            (5, PickleValue::from(self.members)),
            (6, PickleValue::from(self.creator_name.as_str())),
            (7, PickleValue::F64(self.created)),
            (9, PickleValue::from(self.comment.as_str())),
            (11, PickleValue::from(self.arena_type_id)),
            (12, PickleValue::from(self.round_length)),
            (18, PickleValue::I64(self.creator_id.0 as i64)),
        ].into_iter().map(|(key, value)| (PickleValue::I64(key), value)).collect());
        PickleValue::Tuple(vec![
            PickleValue::F64(self.created),
            PickleValue::I64(self.id.0.into()),
            info,
        ])
    }

}

impl PrebattleMember {

    /// The same in the prebattle once made again: absent, unless it is a bot.
    fn absent(&self) -> Self {
        let control =
            if self.control == PrebattleMemberControl::Bot {
                PrebattleMemberControl::Bot
            } else {
                PrebattleMemberControl::Absent
            };

        Self { control, account: None, ..self.clone() }
    }

    /// Its client is gone: it is offline, and not ready.
    fn go_offline(&mut self) {
        self.state = PrebattleAccountState::NOT_READY | PrebattleAccountState::OFFLINE;
    }

    /// Its entry in the prebattle's roster, as the client's `ClientPrebattle` reads it:
    /// id, name, account id, badges, roster, state, joining time, vehicle, IGR type,
    /// clan id and abbreviation, group, vehicle enhancements and roles.
    fn roster_entry(&self) -> PickleValue {
        PickleValue::Tuple(vec![
            PickleValue::I64(self.id.0.into()),
            PickleValue::from(self.player.name.as_str()),
            PickleValue::I64(self.player.id.0 as i64),
            wgtk::pickle!(([], [])),
            PickleValue::I64(self.roster.to_wire()),
            PickleValue::I64(self.state.bits().into()),
            PickleValue::F64(self.joined),
            PickleValue::Bytes(self.vehicle_descr.clone()),
            PickleValue::I64(0),
            PickleValue::I64(0),
            PickleValue::from(""),
            PickleValue::I64(0),
            wgtk::pickle!({}),
            PickleValue::I64(self.roles.bits().into()),
        ])
    }

    /// Its state, as the client's `ClientPrebattle` reads a change of it: id, roster,
    /// state, vehicle, IGR type, badges, clan id and abbreviation, vehicle enhancements
    /// and roles.
    fn state_entry(&self) -> PickleValue {
        PickleValue::Tuple(vec![
            PickleValue::I64(self.id.0.into()),
            PickleValue::I64(self.roster.to_wire()),
            PickleValue::I64(self.state.bits().into()),
            PickleValue::Bytes(self.vehicle_descr.clone()),
            PickleValue::I64(0),
            wgtk::pickle!(([], [])),
            PickleValue::I64(0),
            PickleValue::from(""),
            wgtk::pickle!({}),
            PickleValue::I64(self.roles.bits().into()),
        ])
    }

}

impl PrebattleRoster {

    /// The roster of this number, as the client sends it, `decodeRoster`: the team, with
    /// 16 added when unassigned.
    pub fn from_wire(roster: i64) -> Option<Self> {
        let team = Team::from_wire(roster & 15)?;
        Some(Self { team, assigned: roster & 240 == 0 })
    }

    /// Its number as the client knows it, `encodeRoster`: the team, with 16 added when
    /// unassigned.
    pub fn to_wire(self) -> i64 {
        let unassigned = if self.assigned { 0 } else { 16 };
        self.team as i64 | unassigned
    }

}

/// The vehicle of this name, `<nation>:<name>`, and its descriptor, for a bot, else
/// what is wrong.
fn named_vehicle(fs: &ResFilesystem, vehicle: &str) -> Result<(VehicleDef, Vec<u8>), String> {

    let vehicle_def = VehicleDef::load_by_full_name(fs, vehicle)
        .map_err(|e| format!("No vehicle {vehicle}: {e}"))?;

    let vehicle_descr = vehicle_def.descr.encode();
    Ok((vehicle_def, vehicle_descr))

}

/// The vehicle of this descriptor, a member's ready one, for a bot, with the same
/// descriptor, else what is wrong.
fn descr_vehicle(fs: &ResFilesystem, vehicle_descr: &[u8]) -> Result<(VehicleDef, Vec<u8>), String> {

    if vehicle_descr.is_empty() {
        return Err("Get ready in a vehicle, or name one: /bot add <team> <nation>:<name>".to_string());
    }
    let decoded = VehicleDescr::decode(vehicle_descr)
        .map_err(|e| format!("Failed to read your vehicle: {e}"))?;
    let vehicle_def = VehicleDef::load_by_id(fs, decoded.nation, decoded.type_id)
        .map_err(|e| format!("Failed to read your vehicle: {e}"))?;

    Ok((vehicle_def, vehicle_descr.to_vec()))

}

/// A value pickled, as `updatePrebattle` carries it.
fn pickled(value: &PickleValue) -> Bytes {
    Bytes(pickle::to_bytes(value))
}

/// Now, in seconds since the Unix epoch.
fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}


#[cfg(test)]
mod tests {

    use wgtk::app::db::BaseId;

    use crate::base::garage::account::DeliveredVehicle;

    use super::*;

    /// The account of this id.
    fn account(id: u32) -> EntityRef<Account> {
        let entity = EntityId::of_account(AccountId(id.into())).unwrap();
        EntityRef::new(BaseId(1), entity)
    }

    /// A member of a prebattle, of this account id and name, in this state.
    fn member(id: u32, name: &str, control: PrebattleMemberControl, state: PrebattleAccountState) -> PrebattleMember {
        PrebattleMember {
            id: account(id).entity_id(),
            control,
            account: (control == PrebattleMemberControl::Player).then(|| account(id)),
            player: Player::new(AccountId(id.into()), name, AccountPermissions::default()),
            roster: PrebattleRoster { team: Team::Two, assigned: true },
            state,
            roles: PrebattleRoles::TRAINING_CREATOR,
            joined: 1766533346.25,
            vehicle: (control != PrebattleMemberControl::Bot).then(|| CrewedVehicle {
                vehicle_id: 1,
                vehicle: DeliveredVehicle::sample(id.into()).vehicle,
                crew_descrs: Vec::new(),
            }),
            vehicle_descr: vec![1, 0, 255],
        }
    }

    /// A prebattle of its creator and another player, both ready, a third one that isn't, and a bot.
    fn prebattle() -> Prebattle {

        let settings = PrebattleSettings {
            arena_type_id: 23,
            round_length: 900,
            opened: true,
            comment: "Prokhorovka, à 21 h".to_string(),
            arena_voip: PrebattleArenaVoip::Separate,
        };
        let creator = Player::new(AccountId(4), "Creator", AccountPermissions::default());

        let mut prebattle = Prebattle::new(PrebattleData::new(PrebattleType::Training, settings, creator));
        prebattle.members = vec![
            member(4, "Creator", PrebattleMemberControl::Player, PrebattleAccountState::READY),
            member(5, "Other", PrebattleMemberControl::Player, PrebattleAccountState::READY),
            member(6, "Third", PrebattleMemberControl::Player, PrebattleAccountState::NOT_READY),
            member(7, "Bot 1", PrebattleMemberControl::Bot, PrebattleAccountState::READY),
        ];
        prebattle.team_states = [PrebattleTeamState::Ready, PrebattleTeamState::NotReady];
        prebattle.next_bot = 2;
        prebattle

    }

    /// The prebattle made from this data, once sent to another base app.
    fn made_again(data: &PrebattleData) -> Prebattle {
        let mut written = Vec::new();
        data.write(&mut written).unwrap();
        Prebattle::new(PrebattleData::read(&mut &written[..]).unwrap())
    }

    /// The names of the members of a prebattle, each with its state, and whether absent.
    fn members(prebattle: &Prebattle) -> Vec<(&str, PrebattleAccountState, bool)> {
        prebattle.members.iter()
            .map(|member| (member.player.name.as_str(), member.state, member.control == PrebattleMemberControl::Absent))
            .collect()
    }

    /// A prebattle made again on another base app is the same there, its players absent until they join it.
    #[test]
    fn replaced_prebattle() {

        let prebattle = prebattle();
        let replacing = made_again(&prebattle.data());

        assert_eq!(replacing.id, prebattle.id);
        assert_eq!(replacing.settings.comment, prebattle.settings.comment);
        assert_eq!(replacing.team_states, prebattle.team_states);
        assert_eq!(replacing.next_bot, 2);
        assert_eq!(members(&replacing), [
            ("Creator", PrebattleAccountState::READY, true),
            ("Other", PrebattleAccountState::READY, true),
            ("Third", PrebattleAccountState::NOT_READY, true),
            ("Bot 1", PrebattleAccountState::READY, false),
        ]);
        assert!(replacing.member(account(4)).is_none() && replacing.accounts().next().is_none());
        assert!(replacing.is_creator(&replacing.members[0]) && !replacing.is_creator(&replacing.members[1]));

    }

    /// Those ready fight its battle, with its bots, and are in it once made again after it, no team ready.
    #[test]
    fn prebattle_after_battle() {

        let prebattle = prebattle();
        let lineup = prebattle.lineup();
        let fighters = lineup.players.iter().map(|player| player.account).collect::<Vec<_>>();
        assert_eq!(fighters, [account(4), account(5)]);
        assert_eq!(lineup.players[1].team, Team::Two);
        assert_eq!(lineup.players[1].vehicle.vehicle, DeliveredVehicle::sample(5).vehicle);
        assert_eq!(lineup.bots.len(), 1);
        assert_eq!(lineup.bots[0].vehicle_descr, [1, 0, 255]);

        let after = made_again(&prebattle.data_after_battle(&fighters));
        assert_eq!(after.id, prebattle.id);
        assert_eq!(after.team_states, [PrebattleTeamState::NotReady; 2]);
        assert_eq!(members(&after), [
            ("Creator", PrebattleAccountState::IN_BATTLE, true),
            ("Other", PrebattleAccountState::IN_BATTLE, true),
            ("Bot 1", PrebattleAccountState::READY, false),
        ]);

    }

    /// One offline doesn't fight its battle, nor lets its team be ready while assigned to it, and is still in it after
    /// that battle.
    #[test]
    fn offline_member() {

        let offline = PrebattleAccountState::NOT_READY | PrebattleAccountState::OFFLINE;
        let mut prebattle = prebattle();
        prebattle.members[2] = prebattle.members[1].absent();
        prebattle.members[2].go_offline();
        prebattle.members[1] = member(6, "Third", PrebattleMemberControl::Player, PrebattleAccountState::READY);

        let roles = PrebattleRoles::TRAINING_CREATOR;
        assert!(matches!(prebattle.set_team_ready(roles, Team::Two), PrebattleCommandOutcome::Refused(_)));
        prebattle.members[2].roster.assigned = false;
        assert!(!matches!(prebattle.set_team_ready(roles, Team::Two), PrebattleCommandOutcome::Refused(_)));

        let fighters = prebattle.lineup().players.iter().map(|player| player.account).collect::<Vec<_>>();
        assert_eq!(fighters, [account(4), account(6)]);
        let after = made_again(&prebattle.data_after_battle(&fighters));
        assert_eq!(members(&after), [
            ("Creator", PrebattleAccountState::IN_BATTLE, true),
            ("Third", PrebattleAccountState::IN_BATTLE, true),
            ("Other", offline, true),
            ("Bot 1", PrebattleAccountState::READY, false),
        ]);

    }

}
