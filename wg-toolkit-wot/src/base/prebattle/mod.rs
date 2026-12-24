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
//! Each prebattle is a global of its own, `prebattle:<id>`, on the least loaded base app
//! when it is created, see [`GlobalName`]: its first call creates it, and those of
//! its players' base apps follow, see [`schema::PrebattleCluster`]. When its base app drains, it
//! moves whole to another one. Its players are known by their account id, and what they
//! are told goes to their accounts wherever they are, see [`AccountCourier`]. It tells the
//! `training` global what its kind's list shows of it, see [`PrebattleListing`].
//!
//! Its members are players, or bots of ours that the battle gets as they are. Once its
//! creator sets both teams ready, its battle starts with the members assigned and
//! ready, see [`Prebattle::lineup`]. It stays while they fight: its players in the
//! battle are away from it, and come back to it with their new account, see
//! [`Prebattle::rejoin`].

mod chat;

use std::time::{SystemTime, UNIX_EPOCH};
use std::io::{self, Read, Write};
use std::collections::HashMap;

use tracing::{info, warn};
use bitflags::bitflags;

use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::entity::{Bytes, EntityId};
use wgtk::db::{AccountId, AccountRole};
use wgtk::{enum_codec, struct_codec};
use wgtk::net::codec::SimpleCodec;
use wgtk::res::fs::ResFilesystem;

use crate::base::messenger::{ChatAction, BROADCAST_UNIT_MESSAGE};
use crate::base::battle::{ArenaBonusType, ArenaGuiType, Team};
use crate::base::chat_command::{ChatCommand, ChatCommandLine};
use crate::res::account_command::{RES_FAILURE, RES_SUCCESS};
use crate::res::item_descr::VehicleDescr;
use crate::base::courier::AccountCourier;
use crate::base::garage::player::Player;
use crate::res::item_def::VehicleDef;
use crate::base::account_entity_id;
use crate::base::GlobalName;
use crate::res::schema;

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
        role: AccountRole::Default,
    },
];
/// How the `/bot` chat command is written, told to those writing it wrong.
const BOT_COMMAND_USAGE: &str = "Usage: /bot add <team> [<nation>:<name>]";

/// A prebattle.
#[derive(Debug, Clone)]
pub struct Prebattle {
    /// Its id, the client's prebattle id.
    pub id: EntityId,
    /// Its kind.
    pub prebattle_type: PrebattleType,
    /// What its creator chose for it.
    pub settings: PrebattleSettings,
    /// When it was created, in seconds since the Unix epoch.
    pub created: f64,
    /// Its creator's player.
    pub creator: Player,
    /// Those in it, its creator first.
    pub members: Vec<PrebattleMember>,
    /// Each team's state, team one's first.
    team_states: [PrebattleTeamState; 2],
    /// The number the next bot added is named after.
    next_bot: u32,
    /// Its chat.
    chat: PrebattleChat,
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
            /// The vehicle's inventory id.
            vehicle_id: i64,
            /// The vehicle's descriptor.
            vehicle_descr: Vec<u8>,
        },
        /// It is no longer ready, keeping its vehicle.
        NotReady,
        /// Put a member in a roster.
        Assign {
            /// The member's id.
            member: EntityId,
            /// Where to put it.
            roster: PrebattleRoster,
        },
        /// Swap the teams, each member going to the other team.
        SwapTeams,
        /// Kick out a member.
        Kick {
            /// The member's id.
            member: EntityId,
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
    /// the `training` global after every change.
    #[derive(Debug, Clone)]
    pub struct PrebattleListing {
        /// Its id.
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

/// What follows a call to a prebattle, see [`Prebattle::call`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleCallOutcome {
    /// Nothing more.
    Done,
    /// Its battle is to start, both teams ready.
    BattleDue,
    /// A battle it launched is ready for its fighters, or can't be hosted.
    BattlePlaced {
        /// The battle's id.
        battle: u32,
        /// Whether it is ready.
        placed: bool,
    },
    /// It is to close, its creator gone, see [`Prebattle::close`].
    Closing,
}

/// How a member's command on its prebattle went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleCommandOutcome {
    /// It was done.
    Done,
    /// It was done, kicking out the player of this account id.
    Kicked(AccountId),
    /// It was done, both teams now ready: its battle is to start.
    BattleDue,
    /// It was refused, for this reason.
    Refused(&'static str),
}

/// A member of a prebattle, a player or a bot.
#[derive(Debug, Clone)]
pub struct PrebattleMember {
    /// Its id in the prebattle: its account's, or one spared for a bot.
    pub id: EntityId,
    /// Who plays it.
    pub control: PrebattleMemberControl,
    /// Its player, a bot's being its own name and its id as account id.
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

enum_codec! {
    /// Who plays a prebattle's member.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PrebattleMemberControl {
        /// A player, on its account, wherever it is: the member's id is its account's
        /// entity id, see [`account_entity_id`].
        Player,
        /// A player away in the prebattle's battle, its account gone with its switch to it,
        /// until it comes back, see [`Prebattle::rejoin`].
        InBattle,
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
        /// Away in the prebattle's battle.
        const IN_BATTLE = 8;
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

impl Prebattle {

    /// The prebattle of this id in this state, moved from the draining base app that hosted it.
    pub fn from_state(id: EntityId, state: schema::PrebattleState) -> Self {
        Self {
            id,
            prebattle_type: state.prebattle_type,
            settings: state.settings,
            created: state.created,
            creator: state.creator,
            members: state.members.into_iter().map(PrebattleMember::from_state).collect(),
            team_states: state.team_states,
            next_bot: state.next_bot,
            chat: PrebattleChat::from_state(state.messages),
        }
    }

    /// Its state, to move it to another base app.
    pub fn state(&self) -> schema::PrebattleState {
        schema::PrebattleState {
            prebattle_type: self.prebattle_type,
            settings: self.settings.clone(),
            created: self.created,
            creator: self.creator.clone(),
            members: self.members.iter().map(PrebattleMember::state).collect(),
            team_states: self.team_states,
            next_bot: self.next_bot,
            messages: self.chat.state(),
        }
    }

    /// The prebattle of this id and kind that a player creates from its account, with the
    /// settings it chose: the player is in it, where its kind puts its creator, and told so.
    pub fn create(
        courier: &mut AccountCourier<'_>,
        id: EntityId,
        prebattle_type: PrebattleType,
        settings: PrebattleSettings,
        creator: Player,
    ) -> io::Result<Self> {

        let now = unix_now();
        let mut prebattle = Self {
            id,
            prebattle_type,
            settings,
            created: now,
            creator: creator.clone(),
            members: Vec::new(),
            team_states: [PrebattleTeamState::NotReady; 2],
            next_bot: 1,
            chat: PrebattleChat::default(),
        };

        prebattle.members.push(PrebattleMember {
            id: account_entity_id(creator.id),
            control: PrebattleMemberControl::Player,
            player: creator,
            roster: prebattle_type.creator_roster(),
            state: PrebattleAccountState::NOT_READY,
            roles: prebattle_type.creator_roles(),
            joined: now,
            vehicle_id: None,
            vehicle_descr: Vec::new(),
        });
        prebattle.show(courier, prebattle.creator.id)?;
        courier.tell(prebattle.creator.id, schema::AccountCluster::Joined { global: prebattle.global_name() });

        Ok(prebattle)

    }

    /// The name of its global.
    pub fn global_name(&self) -> GlobalName {
        GlobalName::Prebattle(self.id)
    }

    /// Show the prebattle to the account of one of its members, of this account id:
    /// joined, then its settings, members and teams' states, and its chat.
    fn show(&self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<()> {

        let settings = pickled(&self.settings_entry());
        let roster = pickled(&self.roster_entry());
        let team_states = pickled(&self.team_states_entry());

        courier.call([account_id], |account| account.onPrebattleJoined(self.id))?;
        courier.call([account_id], |account| account.updatePrebattle(PrebattleUpdate::Settings as u8, settings))?;
        courier.call([account_id], |account| account.updatePrebattle(PrebattleUpdate::Roster as u8, roster))?;
        courier.call([account_id], |account| account.updatePrebattle(PrebattleUpdate::TeamStates as u8, team_states))?;

        self.chat.init(courier, account_id, self.prebattle_type)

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

    /// What its kind's list shows of it.
    pub fn listing(&self) -> PrebattleListing {
        PrebattleListing {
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

    /// A call from the base app of one of its players, see [`schema::PrebattleCluster`], answered
    /// here. What follows it.
    pub fn call(
        &mut self,
        courier: &mut AccountCourier<'_>,
        fs: &ResFilesystem,
        call: schema::PrebattleCluster,
    ) -> io::Result<PrebattleCallOutcome> {
        match call {
            schema::PrebattleCluster::Create { .. } => {
                warn!(prebattle = %self.id, "Ignored the creation of a prebattle: it exists");
                Ok(PrebattleCallOutcome::Done)
            }
            schema::PrebattleCluster::BattlePlaced { battle, placed } => {
                Ok(PrebattleCallOutcome::BattlePlaced { battle, placed })
            }
            schema::PrebattleCluster::Join { player } => self.join_call(courier, player),
            schema::PrebattleCluster::Leave { account_id } => self.leave_call(courier, account_id),
            schema::PrebattleCluster::Command { account_id, request_id, command } => {
                self.command_call(courier, account_id, request_id, command)
            }
            schema::PrebattleCluster::Chat { account_id, request_id, text } => {
                self.chat(courier, fs, account_id, request_id, text)?;
                Ok(PrebattleCallOutcome::Done)
            }
            schema::PrebattleCluster::Back { account_id } => self.back_call(courier, account_id),
            schema::PrebattleCluster::Gone { account_id } => self.gone_call(courier, account_id),
        }
    }

    /// The player joins it, see [`Self::join`], its base app told so, or told why it can't.
    fn join_call(&mut self, courier: &mut AccountCourier<'_>, player: Player) -> io::Result<PrebattleCallOutcome> {

        let account_id = player.id;
        if self.member(account_id).is_some() {
            return Ok(PrebattleCallOutcome::Done);
        }

        match self.join(courier, player)? {
            Ok(()) => {
                courier.tell(account_id, schema::AccountCluster::Joined { global: self.global_name() });
                info!(%account_id, prebattle = %self.id, "Joined a prebattle");
            }
            Err(failure) => {
                info!(%account_id, prebattle = %self.id, "Refused a prebattle join: {failure:?}");
                courier.call([account_id], |account| account.onPrebattleJoinFailure(failure as u8))?;
            }
        }

        Ok(PrebattleCallOutcome::Done)

    }

    /// The player of this account id leaves it, see [`Self::leave`], its base app told so: it
    /// closes if it was its creator. A player not in it is told so too, only its base app
    /// believing it is: it was taken out while that one was lost, say.
    fn leave_call(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<PrebattleCallOutcome> {

        let creator_left = self.leave(courier, account_id)?;
        courier.tell(account_id, schema::AccountCluster::Left { global: self.global_name() });
        info!(%account_id, prebattle = %self.id, "Left a prebattle");

        Ok(if creator_left { PrebattleCallOutcome::Closing } else { PrebattleCallOutcome::Done })

    }

    /// A command of the player of this account id, as its request of this id, answered
    /// with whether it was done, see [`Self::command`].
    fn command_call(
        &mut self,
        courier: &mut AccountCourier<'_>,
        account_id: AccountId,
        request_id: i16,
        command: PrebattleCommand,
    ) -> io::Result<PrebattleCallOutcome> {

        let changes_team_states = matches!(
            command,
            PrebattleCommand::TeamReady { .. } |
            PrebattleCommand::TeamNotReady { .. }
        );
        let outcome = self.command(courier, account_id, command)?;

        let result = match outcome {
            PrebattleCommandOutcome::Done |
            PrebattleCommandOutcome::BattleDue => RES_SUCCESS,
            PrebattleCommandOutcome::Kicked(kicked) => {
                info!(%account_id, %kicked, prebattle = %self.id, "Kicked a member out of a prebattle");
                courier.tell(kicked, schema::AccountCluster::Left { global: self.global_name() });
                RES_SUCCESS
            }
            PrebattleCommandOutcome::Refused(why) => {
                info!(%account_id, prebattle = %self.id, "Refused a prebattle command: {why}");
                RES_FAILURE
            }
        };

        courier.call([account_id], |account| account.onCmdResponse(request_id, result, String::new()))?;

        // The teams' states once answered, see `Self::tell_team_states`.
        if changes_team_states && outcome == PrebattleCommandOutcome::Done {
            self.tell_team_states(courier)?;
        }

        let battle_due = outcome == PrebattleCommandOutcome::BattleDue;
        Ok(if battle_due { PrebattleCallOutcome::BattleDue } else { PrebattleCallOutcome::Done })

    }

    /// The player of this account id came back from its battle, on its account: back
    /// in it, if still in it, see [`Self::rejoin`], and else its base app told it left it.
    fn back_call(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<PrebattleCallOutcome> {

        if self.rejoin(courier, account_id)? {
            info!(%account_id, prebattle = %self.id, "Rejoined a prebattle after its battle");
        } else {
            courier.tell(account_id, schema::AccountCluster::Left { global: self.global_name() });
        }

        Ok(PrebattleCallOutcome::Done)

    }

    /// The client of the player of this account id is gone: it is taken out, from its
    /// account, see [`Self::remove`], or away in the battle, see [`Self::remove_away`],
    /// and it closes if it was its creator.
    fn gone_call(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<PrebattleCallOutcome> {

        let creator_left =
            if self.is_away(account_id) {
                self.remove_away(courier, account_id)?
            } else {
                self.remove(courier, account_id)?
            };
        info!(%account_id, prebattle = %self.id, "Took a gone player out of a prebattle");

        Ok(if creator_left { PrebattleCallOutcome::Closing } else { PrebattleCallOutcome::Done })

    }

    /// A player joins the prebattle from its account, where its kind puts those joining:
    /// the others are told, and the player shown the prebattle. Refused with why, the
    /// prebattle being closed to those not invited.
    pub fn join(&mut self, courier: &mut AccountCourier<'_>, player: Player) -> io::Result<Result<(), PrebattleJoinFailure>> {

        if !self.settings.opened {
            return Ok(Err(PrebattleJoinFailure::Privacy));
        }

        let member = PrebattleMember {
            id: account_entity_id(player.id),
            control: PrebattleMemberControl::Player,
            player,
            roster: self.prebattle_type.joiner_roster(),
            state: PrebattleAccountState::NOT_READY,
            roles: self.prebattle_type.joiner_roles(),
            joined: unix_now(),
            vehicle_id: None,
            vehicle_descr: Vec::new(),
        };
        let account_id = member.player.id;
        self.tell(courier, PrebattleUpdate::PlayerAdded, &member.roster_entry())?;
        self.members.push(member);
        self.show(courier, account_id)?;

        Ok(Ok(()))

    }

    /// A command of the member of this account id on the prebattle, see
    /// [`PrebattleCommand`]: every member is told what changed.
    pub fn command(
        &mut self,
        courier: &mut AccountCourier<'_>,
        account_id: AccountId,
        command: PrebattleCommand,
    ) -> io::Result<PrebattleCommandOutcome> {

        let Some(roles) = self.member(account_id).map(|member| member.roles) else {
            return Ok(PrebattleCommandOutcome::Refused("not in the prebattle"));
        };

        match command {
            PrebattleCommand::Ready { vehicle_id, vehicle_descr } => self.ready(courier, account_id, vehicle_id, vehicle_descr),
            PrebattleCommand::NotReady => self.not_ready(courier, account_id),
            PrebattleCommand::Assign { member, roster } => self.assign(courier, account_id, roles, member, roster),
            PrebattleCommand::SwapTeams => self.swap_teams(courier, roles),
            PrebattleCommand::Kick { member } => self.kick(courier, account_id, roles, member),
            PrebattleCommand::ChangeSetting { change } => self.change_setting(courier, roles, change),
            PrebattleCommand::TeamReady { team } => self.team_ready(roles, team),
            PrebattleCommand::TeamNotReady { team } => self.team_not_ready(roles, team),
        }

    }

    /// The member of this account id, if in the prebattle on its account.
    fn member(&self, account_id: AccountId) -> Option<&PrebattleMember> {
        self.members.iter().find(|member| member.account_id() == Some(account_id))
    }

    /// The account ids of the players in it, on their account or away in its battle.
    pub fn player_ids(&self) -> impl Iterator<Item = AccountId> {
        self.members.iter().filter_map(PrebattleMember::player_id)
    }

    /// Whether the player of this account id is in it, on its account or away in its battle.
    pub fn has_player(&self, account_id: AccountId) -> bool {
        self.members.iter().any(|member| member.player_id() == Some(account_id))
    }

    /// The member of this account id is ready to fight with this vehicle.
    fn ready(
        &mut self,
        courier: &mut AccountCourier<'_>,
        account_id: AccountId,
        vehicle_id: i64,
        vehicle_descr: Vec<u8>,
    ) -> io::Result<PrebattleCommandOutcome> {

        if let Some(member) = self.member_mut(account_id) {
            member.state = PrebattleAccountState::READY;
            member.vehicle_id = Some(vehicle_id);
            member.vehicle_descr = vehicle_descr;
        }

        self.tell_state(courier, account_id)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account id, if in the prebattle on its account.
    fn member_mut(&mut self, account_id: AccountId) -> Option<&mut PrebattleMember> {
        self.members.iter_mut().find(|member| member.account_id() == Some(account_id))
    }

    /// Tell every member the state of the member of this account id.
    fn tell_state(&self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<()> {
        let Some(member) = self.member(account_id) else { return Ok(()) };
        self.tell(courier, PrebattleUpdate::PlayerState, &member.state_entry())
    }

    /// Tell every member an update.
    fn tell(&self, courier: &mut AccountCourier<'_>, update: PrebattleUpdate, value: &PickleValue) -> io::Result<()> {
        let data = pickled(value);
        courier.call(self.account_ids(), |account| account.updatePrebattle(update as u8, data))
    }

    /// The account ids of its players on their accounts.
    fn account_ids(&self) -> impl Iterator<Item = AccountId> + '_ {
        self.members.iter().filter_map(PrebattleMember::account_id)
    }

    /// The member of this account id is no longer ready, keeping its vehicle.
    fn not_ready(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<PrebattleCommandOutcome> {

        if let Some(member) = self.member_mut(account_id) {
            member.state = PrebattleAccountState::NOT_READY;
        }

        self.tell_state(courier, account_id)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account id, with these roles, puts the member of this id in
    /// this roster: joining a team needs the right to assign to it, changing teams the
    /// right to move players between them.
    fn assign(
        &mut self,
        courier: &mut AccountCourier<'_>,
        actor_id: AccountId,
        roles: PrebattleRoles,
        member_id: EntityId,
        roster: PrebattleRoster,
    ) -> io::Result<PrebattleCommandOutcome> {

        let previous = self.members
            .iter()
            .find(|member| member.id == member_id)
            .map(|member| member.roster);
        let Some(previous) = previous else {
            return Ok(PrebattleCommandOutcome::Refused("no such member"));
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
            return Ok(PrebattleCommandOutcome::Refused("not allowed to assign there"));
        }

        let roster_size = self.members
            .iter()
            .filter(|member| member.roster == roster)
            .count();
        if previous != roster && roster_size >= self.prebattle_type.max_size(roster.assigned) {
            return Ok(PrebattleCommandOutcome::Refused("the roster is full"));
        }

        if let Some(member) = self.members.iter_mut().find(|member| member.id == member_id) {
            member.roster = roster;
        }

        let change = PickleValue::Tuple(vec![
            PickleValue::I64(member_id.0.into()),
            PickleValue::I64(previous.to_wire()),
            PickleValue::I64(roster.to_wire()),
            PickleValue::I64(account_entity_id(actor_id).0.into()),
        ]);
        self.tell(courier, PrebattleUpdate::PlayerRoster, &change)?;

        Ok(PrebattleCommandOutcome::Done)

    }

    /// A member with these roles swaps the teams, which needs the right to move players
    /// between them: every member goes to the other team, keeping whether assigned, and
    /// every member is told the whole roster.
    fn swap_teams(
        &mut self,
        courier: &mut AccountCourier<'_>,
        roles: PrebattleRoles,
    ) -> io::Result<PrebattleCommandOutcome> {

        if !roles.contains(PrebattleRoles::ASSIGNMENT_1_2) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to swap the teams"));
        }

        for member in &mut self.members {
            member.roster.team = member.roster.team.enemy();
        }

        self.tell(courier, PrebattleUpdate::Roster, &self.roster_entry())?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account id, with these roles, kicks out the member of this id,
    /// which needs the right to kick from its team: a player is told why, the others
    /// that it left.
    fn kick(
        &mut self,
        courier: &mut AccountCourier<'_>,
        actor_id: AccountId,
        roles: PrebattleRoles,
        member_id: EntityId,
    ) -> io::Result<PrebattleCommandOutcome> {

        let Some(member) = self.members.iter().find(|member| member.id == member_id) else {
            return Ok(PrebattleCommandOutcome::Refused("no such member"));
        };
        if member.account_id() == Some(actor_id) {
            return Ok(PrebattleCommandOutcome::Refused("kicking oneself"));
        }

        let needed = match member.roster.team {
            Team::One => PrebattleRoles::KICK_1,
            Team::Two => PrebattleRoles::KICK_2,
        };
        if !roles.contains(needed) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to kick from that team"));
        }

        let Some(kicked) = self.remove_member(courier, member_id)? else {
            return Ok(PrebattleCommandOutcome::Refused("no such member"));
        };
        match kicked.control {
            PrebattleMemberControl::Player => {
                let account_id = kicked.player.id;
                courier.call([account_id], |account| account.onKickedFromPrebattle(PrebattleKickReason::PlayerKick as u8))?;
                PrebattleChat::deinit(courier, [account_id])?;
                Ok(PrebattleCommandOutcome::Kicked(account_id))
            }
            PrebattleMemberControl::InBattle |
            PrebattleMemberControl::Bot => Ok(PrebattleCommandOutcome::Done),
        }

    }

    /// Take the member of this id out of the prebattle, if in it, the others being told
    /// it left.
    fn remove_member(
        &mut self,
        courier: &mut AccountCourier<'_>,
        member_id: EntityId,
    ) -> io::Result<Option<PrebattleMember>> {

        let Some(index) = self.members.iter().position(|member| member.id == member_id) else {
            return Ok(None);
        };
        let member = self.members.remove(index);

        let removed = PickleValue::Tuple(vec![
            PickleValue::I64(member_id.0.into()),
            PickleValue::I64(member.roster.to_wire()),
        ]);
        self.tell(courier, PrebattleUpdate::PlayerRemoved, &removed)?;

        Ok(Some(member))

    }

    /// Take the player of this account id out of the prebattle, if in it on its account,
    /// the others being told it left, see [`Self::remove_member`]. Whether it was its
    /// creator, the prebattle then to be closed, see [`Self::close`].
    pub fn remove(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<bool> {

        if self.member(account_id).is_none() {
            return Ok(false);
        }

        let removed = self.remove_member(courier, account_entity_id(account_id))?;
        Ok(removed.is_some_and(|member| member.player.id == self.creator.id))

    }

    /// A member with these roles changes one of the prebattle's settings, which needs
    /// the right to change it, see [`PrebattleSettingChange::needed_role`].
    fn change_setting(
        &mut self,
        courier: &mut AccountCourier<'_>,
        roles: PrebattleRoles,
        change: PrebattleSettingChange,
    ) -> io::Result<PrebattleCommandOutcome> {

        if !roles.contains(change.needed_role()) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to change that setting"));
        }

        let entry = change.entry();
        change.apply(&mut self.settings);

        self.tell(courier, PrebattleUpdate::Setting, &entry)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// A member with these roles sets a team ready, which needs the right to: all of its
    /// assigned members, and at least one, must be ready. Its battle is due once both
    /// teams are ready. The members are told once it is answered, see
    /// [`Self::tell_team_states`].
    fn team_ready(&mut self, roles: PrebattleRoles, team: Team) -> io::Result<PrebattleCommandOutcome> {

        let needed = match team {
            Team::One => PrebattleRoles::TEAM_READY_1,
            Team::Two => PrebattleRoles::TEAM_READY_2,
        };
        if !roles.contains(needed) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to set that team ready"));
        }

        let roster = PrebattleRoster { team, assigned: true };
        let assigned = self.members
            .iter()
            .filter(|member| member.roster == roster)
            .collect::<Vec<_>>();
        if assigned.is_empty() {
            return Ok(PrebattleCommandOutcome::Refused("nobody in that team"));
        }
        if assigned.iter().any(|member| member.state != PrebattleAccountState::READY) {
            return Ok(PrebattleCommandOutcome::Refused("not everyone in that team is ready"));
        }

        self.team_states[team.index()] = PrebattleTeamState::Ready;

        let all_ready = self.team_states.iter().all(|state| *state == PrebattleTeamState::Ready);
        Ok(if all_ready { PrebattleCommandOutcome::BattleDue } else { PrebattleCommandOutcome::Done })

    }

    /// A member with these roles sets a team no longer ready, which needs the right to
    /// set it ready. The members are told once it is answered, see
    /// [`Self::tell_team_states`].
    fn team_not_ready(&mut self, roles: PrebattleRoles, team: Team) -> io::Result<PrebattleCommandOutcome> {

        let needed = match team {
            Team::One => PrebattleRoles::TEAM_READY_1,
            Team::Two => PrebattleRoles::TEAM_READY_2,
        };
        if !roles.contains(needed) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to set that team not ready"));
        }

        self.team_states[team.index()] = PrebattleTeamState::NotReady;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// Tell every member its teams' states, once a change of them is answered: the
    /// client sets both teams ready one after the other, each once the previous is
    /// answered, and only while its own team isn't ready yet.
    pub fn tell_team_states(&self, courier: &mut AccountCourier<'_>) -> io::Result<()> {
        self.tell(courier, PrebattleUpdate::TeamStates, &self.team_states_entry())
    }

    /// A message of the member of this account id in the chat, as its request of this
    /// id, see [`chat`]: to every member, a line starting with `/` being a command for
    /// the server, see [`Self::chat_command`]. Vehicles named come from these
    /// resources.
    pub fn chat(
        &mut self,
        courier: &mut AccountCourier<'_>,
        fs: &ResFilesystem,
        account_id: AccountId,
        request_id: u16,
        text: String,
    ) -> io::Result<()> {

        let Some(sender) = self.member(account_id).map(|member| member.player.clone()) else {
            return Ok(());
        };

        match text.strip_prefix('/') {
            Some(line) => self.chat_command(courier, fs, account_id, request_id, line),
            None => {
                let account_ids = self.members.iter().filter_map(PrebattleMember::account_id);
                self.chat.broadcast(courier, &sender, request_id, text, account_ids)
            }
        }

    }

    /// A chat command of the member of this account id, the line after its `/`, as its
    /// request of this id: the member is told what it did, or what is wrong, in the
    /// chat.
    ///
    /// ```text
    ///   /help                  the commands its role allows, see `COMMANDS`
    ///   /bot add <team> [<nation>:<name>]
    ///                          a bot in that team, 1 or 2, ready in that vehicle, else
    ///                          in the member's own, see `bot_command`
    /// ```
    fn chat_command(
        &mut self,
        courier: &mut AccountCourier<'_>,
        fs: &ResFilesystem,
        account_id: AccountId,
        request_id: u16,
        line: &str,
    ) -> io::Result<()> {

        let Some(role) = self.member(account_id).map(|member| member.player.role) else { return Ok(()) };
        let reply = match ChatCommand::read(&COMMANDS, role, line) {
            Ok(ChatCommandLine::Help(list)) => Ok(list),
            Ok(ChatCommandLine::Command("bot", words)) => self.bot_command(courier, fs, account_id, words)?,
            Ok(ChatCommandLine::Command(name, _)) => Err(format!("/{name} does nothing yet")),
            Err(e) => Err(e),
        };

        let message = match reply {
            Ok(text) => ChatAction::unit_server_message(&text, false),
            Err(text) => ChatAction::unit_server_message(&text, true),
        };

        ChatAction::answer(request_id, BROADCAST_UNIT_MESSAGE).send_to_accounts(courier, [account_id])?;
        message.send_to_accounts(courier, [account_id])

    }

    /// The `/bot` command of the member of this account id, with the words after it, see
    /// [`Self::chat_command`]: a bot added to a team, which needs the right to assign
    /// players to it, ready in the vehicle named, else in the member's own. What it
    /// added, else what is wrong.
    fn bot_command<'a>(
        &mut self,
        courier: &mut AccountCourier<'_>,
        fs: &ResFilesystem,
        account_id: AccountId,
        mut words: impl Iterator<Item = &'a str>,
    ) -> io::Result<Result<String, String>> {

        if words.next() != Some("add") {
            return Ok(Err(BOT_COMMAND_USAGE.to_string()));
        }
        let Some(team) = words.next().and_then(|word| word.parse().ok()).and_then(Team::from_wire) else {
            return Ok(Err(BOT_COMMAND_USAGE.to_string()));
        };
        let Some(sender) = self.member(account_id) else {
            return Ok(Err("You are not in the room".to_string()));
        };

        let needed = match team {
            Team::One => PrebattleRoles::ASSIGNMENT_1,
            Team::Two => PrebattleRoles::ASSIGNMENT_2,
        };
        if !sender.roles.contains(needed) {
            return Ok(Err(format!("You may not add players to team {}", team as u8)));
        }

        let roster = PrebattleRoster { team, assigned: true };
        let roster_size = self.members
            .iter()
            .filter(|member| member.roster == roster)
            .count();
        if roster_size >= self.prebattle_type.max_size(true) {
            return Ok(Err(format!("Team {} is full", team as u8)));
        }

        let vehicle = match words.next() {
            Some(vehicle) => named_vehicle(fs, vehicle),
            None => descr_vehicle(fs, &sender.vehicle_descr),
        };
        let (vehicle_def, vehicle_descr) = match vehicle {
            Ok(vehicle) => vehicle,
            Err(e) => return Ok(Err(e)),
        };

        // A bot added on another base app may have the first ids given here.
        let mut id = courier.app().new_entity_id();
        while self.members.iter().any(|member| member.id == id) {
            id = courier.app().new_entity_id();
        }

        let name = format!("Bot {}", self.next_bot);
        self.next_bot += 1;
        let reply = format!("Added {name} to team {}: {}", team as u8, vehicle_def.name);

        let member = PrebattleMember {
            id,
            control: PrebattleMemberControl::Bot,
            player: Player {
                id: AccountId(id.0.into()),
                name,
                revision: 1,
                role: AccountRole::Default,
            },
            roster,
            state: PrebattleAccountState::READY,
            roles: self.prebattle_type.joiner_roles(),
            joined: unix_now(),
            vehicle_id: None,
            vehicle_descr,
        };
        self.tell(courier, PrebattleUpdate::PlayerAdded, &member.roster_entry())?;
        self.members.push(member);

        Ok(Ok(reply))

    }

    /// Take the player of this account id out of the prebattle, if in it on its account,
    /// telling it it left, the others too, see [`Self::remove_member`]. Whether it was
    /// its creator, the prebattle then to be closed, see [`Self::close`].
    pub fn leave(&mut self, courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<bool> {

        let creator_left = self.remove(courier, account_id)?;
        courier.call([account_id], |account| account.onPrebattleLeft())?;
        PrebattleChat::deinit(courier, [account_id])?;

        Ok(creator_left)

    }

    /// Close the prebattle, its creator gone: the players left in it on their accounts
    /// are kicked out, told why, and every player's base app is told it left it, those
    /// away in its battle too.
    pub fn close(self, courier: &mut AccountCourier<'_>) -> io::Result<()> {

        for player_id in self.members.iter().filter_map(PrebattleMember::player_id) {
            courier.tell(player_id, schema::AccountCluster::Left { global: self.global_name() });
        }

        courier.call(self.account_ids(), |account| account.onKickedFromPrebattle(PrebattleKickReason::CreatorLeft as u8))?;
        PrebattleChat::deinit(courier, self.account_ids())

    }

    /// Kick out the player of this account id, on its account, from a prebattle gone with
    /// its base app, as one closed: the client knows no better reason.
    pub fn kick_from_lost(courier: &mut AccountCourier<'_>, account_id: AccountId) -> io::Result<()> {
        courier.call([account_id], |account| account.onKickedFromPrebattle(PrebattleKickReason::CreatorLeft as u8))?;
        PrebattleChat::deinit(courier, [account_id])
    }

    /// Who fights its battle, its members assigned and ready: its players' account ids,
    /// each with its vehicle's inventory id, and the battle's lineup with their teams
    /// and its bots.
    pub fn lineup(&self) -> (Vec<(AccountId, i64)>, schema::PlacedLineup) {

        let mut players = Vec::new();
        let mut teams = HashMap::new();
        let mut bots = Vec::new();

        let fighters = self.members
            .iter()
            .filter(|member| member.roster.assigned && member.state == PrebattleAccountState::READY);
        for member in fighters {
            match member.control {
                PrebattleMemberControl::Player => {
                    if let Some(vehicle_id) = member.vehicle_id {
                        players.push((member.player.id, vehicle_id));
                        teams.insert(member.player.id, member.roster.team);
                    }
                }
                PrebattleMemberControl::InBattle => {}
                PrebattleMemberControl::Bot => {
                    bots.push(schema::PlacedBot {
                        team: member.roster.team,
                        name: member.player.name.clone(),
                        vehicle_descr: member.vehicle_descr.clone(),
                    });
                }
            }
        }

        (players, schema::PlacedLineup::Prebattle { teams, bots })

    }

    /// Tell every player in it a message of the server's, in its chat.
    pub fn tell_server_message(&self, courier: &mut AccountCourier<'_>, text: &str, error: bool) -> io::Result<()> {
        ChatAction::unit_server_message(text, error).send_to_accounts(courier, self.account_ids())
    }

    /// Its battle started with the players whose account ids fight in it, as `fights`
    /// tells, switched into it: they
    /// are away in it, their accounts gone, which the others are told, until they come
    /// back, see [`Self::rejoin`]. Both teams are not ready again.
    pub fn battle_started(&mut self, courier: &mut AccountCourier<'_>, fights: impl Fn(AccountId) -> bool) -> io::Result<()> {

        for member in &mut self.members {
            let fighting = member.account_id().is_some_and(&fights);
            if fighting {
                member.control = PrebattleMemberControl::InBattle;
                member.state = PrebattleAccountState::IN_BATTLE;
            }
        }
        self.team_states = [PrebattleTeamState::NotReady; 2];

        self.tell(courier, PrebattleUpdate::Roster, &self.roster_entry())?;
        self.tell(courier, PrebattleUpdate::TeamStates, &self.team_states_entry())

    }

    /// Its battle didn't start, both teams set ready: they are not ready again, which
    /// every member is told.
    pub fn battle_refused(&mut self, courier: &mut AccountCourier<'_>) -> io::Result<()> {
        self.team_states = [PrebattleTeamState::NotReady; 2];
        self.tell(courier, PrebattleUpdate::TeamStates, &self.team_states_entry())
    }

    /// Whether the player of this account id is away in its battle.
    pub fn is_away(&self, player_id: AccountId) -> bool {
        self.members
            .iter()
            .any(|member| member.player.id == player_id && matches!(member.control, PrebattleMemberControl::InBattle))
    }

    /// The player of this account id, away in its battle, comes back to its account: it
    /// is a player of it again, not ready, its vehicle kept, which every member is told,
    /// and it is shown the prebattle. Whether it was away.
    pub fn rejoin(&mut self, courier: &mut AccountCourier<'_>, player_id: AccountId) -> io::Result<bool> {

        let away = self.members
            .iter_mut()
            .find(|member| member.player.id == player_id && matches!(member.control, PrebattleMemberControl::InBattle));
        let Some(member) = away else { return Ok(false) };
        member.control = PrebattleMemberControl::Player;
        member.state = PrebattleAccountState::NOT_READY;

        self.tell(courier, PrebattleUpdate::Roster, &self.roster_entry())?;
        self.show(courier, player_id)?;
        Ok(true)

    }

    /// The player of this account id, away in its battle, quit: it is taken out of the
    /// prebattle, see [`Self::remove_member`]. Whether it was its creator, the prebattle
    /// then to be closed, see [`Self::close`].
    pub fn remove_away(&mut self, courier: &mut AccountCourier<'_>, player_id: AccountId) -> io::Result<bool> {

        let away = self.members
            .iter()
            .find(|member| member.player.id == player_id && matches!(member.control, PrebattleMemberControl::InBattle))
            .map(|member| member.id);
        let Some(member_id) = away else { return Ok(false) };

        let removed = self.remove_member(courier, member_id)?;
        Ok(removed.is_some_and(|member| member.player.id == self.creator.id))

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

    /// The member in this state, moved with its prebattle.
    fn from_state(state: schema::PrebattleMemberState) -> Self {
        Self {
            id: state.id,
            control: state.control,
            player: state.player,
            roster: state.roster,
            state: state.state,
            roles: state.roles,
            joined: state.joined,
            vehicle_id: state.vehicle_id,
            vehicle_descr: state.vehicle_descr,
        }
    }

    /// Its state, to move it with its prebattle.
    fn state(&self) -> schema::PrebattleMemberState {
        schema::PrebattleMemberState {
            id: self.id,
            control: self.control,
            player: self.player.clone(),
            roster: self.roster,
            state: self.state,
            roles: self.roles,
            joined: self.joined,
            vehicle_id: self.vehicle_id,
            vehicle_descr: self.vehicle_descr.clone(),
        }
    }

    /// Its player's account id, if a player on its account.
    pub fn account_id(&self) -> Option<AccountId> {
        match self.control {
            PrebattleMemberControl::Player => Some(self.player.id),
            PrebattleMemberControl::InBattle |
            PrebattleMemberControl::Bot => None,
        }
    }

    /// Its player's account id, if a player, on its account or away in the battle.
    pub fn player_id(&self) -> Option<AccountId> {
        match self.control {
            PrebattleMemberControl::Player |
            PrebattleMemberControl::InBattle => Some(self.player.id),
            PrebattleMemberControl::Bot => None,
        }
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

    let Some((nation, name)) = vehicle.split_once(':') else {
        return Err(format!("Expected <nation>:<name>, got {vehicle}"));
    };
    let vehicle_def = VehicleDef::load(fs, nation, name)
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

    use super::*;

    /// A member of a prebattle, of this id and name.
    fn member(id: AccountId, name: &str, control: PrebattleMemberControl, state: PrebattleAccountState) -> PrebattleMember {
        PrebattleMember {
            id: account_entity_id(id),
            control,
            player: Player::new(id, name, AccountRole::Default),
            roster: PrebattleRoster { team: Team::Two, assigned: true },
            state,
            roles: PrebattleRoles::TRAINING_CREATOR,
            joined: 1766533346.25,
            vehicle_id: Some(37),
            vehicle_descr: vec![1, 0, 255],
        }
    }

    /// A prebattle moved to another base app is the same there: its members, one away in
    /// the battle and a bot included, its teams' states and its chat.
    #[test]
    fn moved_prebattle() {

        let prebattle = Prebattle {
            id: EntityId(7),
            prebattle_type: PrebattleType::Training,
            settings: PrebattleSettings {
                arena_type_id: 23,
                round_length: 900,
                opened: true,
                comment: "Prokhorovka, à 21 h".to_string(),
                arena_voip: PrebattleArenaVoip::Separate,
            },
            created: 1766533326.5,
            creator: Player::new(AccountId(4), "Creator", AccountRole::Admin),
            members: vec![
                member(AccountId(4), "Creator", PrebattleMemberControl::InBattle, PrebattleAccountState::IN_BATTLE),
                member(AccountId(5), "Other", PrebattleMemberControl::Player, PrebattleAccountState::READY),
                member(AccountId(6), "Bot 1", PrebattleMemberControl::Bot, PrebattleAccountState::READY),
            ],
            team_states: [PrebattleTeamState::Ready, PrebattleTeamState::NotReady],
            next_bot: 2,
            chat: PrebattleChat::default(),
        };

        let mut data = Vec::new();
        prebattle.state().write(&mut data).unwrap();
        let moved = Prebattle::from_state(prebattle.id, schema::PrebattleState::read(&mut &data[..]).unwrap());
        let mut moved_data = Vec::new();
        moved.state().write(&mut moved_data).unwrap();
        assert_eq!(moved_data, data);
        assert_eq!(moved.id, EntityId(7));

        assert!(moved.is_away(AccountId(4)) && !moved.is_away(AccountId(5)));
        assert_eq!(moved.members[0].roles, PrebattleRoles::TRAINING_CREATOR);
        assert_eq!(moved.team_states, [PrebattleTeamState::Ready, PrebattleTeamState::NotReady]);

        let (players, schema::PlacedLineup::Prebattle { bots, .. }) = moved.lineup() else { panic!("no lineup") };
        assert_eq!(players, [(AccountId(5), 37)]);
        assert_eq!(bots[0].vehicle_descr, [1, 0, 255]);

    }

}
