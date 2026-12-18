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
//! while shown. Each prebattle has its chat, see [`chat`].

mod chat;

use std::time::{SystemTime, UNIX_EPOCH};
use std::io;

use bitflags::bitflags;

use wgtk::app::entity::{Bytes, EntityId, EntityKey};
use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::base::ClientKey;
use wgtk::app::base;

use crate::base::messenger::BROADCAST_UNIT_MESSAGE;
use crate::game::schema;

use super::garage::player::Player;
use super::battle::Team;

use chat::PrebattleChat;


/// The client's `ARENA_BONUS_TYPE.TRAINING`, the bonus type of a training room's battles.
const ARENA_BONUS_TYPE_TRAINING: i64 = 2;
/// The client's `ARENA_GUI_TYPE.TRAINING`, how the client shows a training room's battles.
const ARENA_GUI_TYPE_TRAINING: i64 = 2;
/// The client's `PREBATTLE_TEAM_STATE.NOT_READY`, a team its commander hasn't readied.
const TEAM_STATE_NOT_READY: i64 = 1;
/// How many players a training room's team fights with at most. Our choice: the random
/// battles' team size.
const TRAINING_ASSIGNED_MAX: usize = 15;
/// How many players wait unassigned in a training room's team at most. Our choice:
/// enough for two full teams.
const TRAINING_UNASSIGNED_MAX: usize = 2 * TRAINING_ASSIGNED_MAX;

/// A prebattle.
#[derive(Debug)]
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
    /// Its chat.
    chat: PrebattleChat,
}

/// A kind of prebattle, numbered as the client's `PREBATTLE_TYPE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleType {
    /// A training room.
    Training = 2,
}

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

/// A change of one of a prebattle's settings, each by its `CMD_PRB_CH_*` command.
#[derive(Debug, Clone)]
pub enum PrebattleSettingChange {
    /// Its map, an arena type id.
    Arena(i32),
    /// How long its battles last, in seconds.
    RoundLength(i32),
    /// Whether anyone may join it.
    Opened(bool),
    /// Its creator's comment.
    Comment(String),
    /// The voice channels of its battles.
    ArenaVoip(PrebattleArenaVoip),
}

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
        /// The member's account id.
        member: EntityId,
        /// Where to put it.
        roster: PrebattleRoster,
    },
    /// Swap the teams, each member going to the other team.
    SwapTeams,
    /// Kick out a member.
    Kick {
        /// The member's account id.
        member: EntityId,
    },
    /// Change one of its settings.
    ChangeSetting(PrebattleSettingChange),
}

/// How a member's command on its prebattle went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleCommandOutcome {
    /// It was done.
    Done,
    /// It was done, kicking out the member of this client.
    Kicked(ClientKey),
    /// It was refused, for this reason.
    Refused(&'static str),
}

/// A player in a prebattle.
#[derive(Debug)]
pub struct PrebattleMember {
    /// Its client.
    pub client: ClientKey,
    /// Its account, whose id is the member's id in the prebattle.
    pub account: EntityKey<schema::Account>,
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

/// Where a member is in a prebattle: its team, and whether assigned to it or only
/// waiting, unassigned, with the prebattle's other players.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrebattleRoster {
    /// Its team.
    pub team: Team,
    /// Whether it is assigned to its team, set to fight in it.
    pub assigned: bool,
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

/// Why a player could not join a prebattle, numbered as the client's `JOIN_FAILURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrebattleJoinFailure {
    /// No prebattle of that id.
    NotFound = 2,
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

impl Prebattle {

    /// A prebattle of this id and kind that a player creates from its account, with the
    /// settings it chose: the player is in it, where its kind puts its creator, and told
    /// so.
    pub fn create(
        app: &mut base::App,
        id: EntityId,
        prebattle_type: PrebattleType,
        settings: PrebattleSettings,
        client: ClientKey,
        account: EntityKey<schema::Account>,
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
            chat: PrebattleChat::default(),
        };

        prebattle.members.push(PrebattleMember {
            client,
            account,
            player: creator,
            roster: prebattle_type.creator_roster(),
            state: PrebattleAccountState::NOT_READY,
            roles: prebattle_type.creator_roles(),
            joined: now,
            vehicle_id: None,
            vehicle_descr: Vec::new(),
        });
        prebattle.show(app, account)?;

        Ok(prebattle)

    }

    /// Show the prebattle to the account of one of its members: joined, then its
    /// settings, members and teams' states, and its chat.
    fn show(&self, app: &mut base::App, account: EntityKey<schema::Account>) -> io::Result<()> {

        let roster = pickled(&self.roster_entry());
        let team_states = PickleValue::Tuple(vec![
            PickleValue::I64(TEAM_STATE_NOT_READY),
            PickleValue::I64(TEAM_STATE_NOT_READY),
        ]);

        let mut account_entity = app.entity(account)?;
        account_entity.onPrebattleJoined(self.id)?;
        account_entity.updatePrebattle(PrebattleUpdate::Settings as u8, pickled(&self.settings_entry()))?;
        account_entity.updatePrebattle(PrebattleUpdate::Roster as u8, roster)?;
        account_entity.updatePrebattle(PrebattleUpdate::TeamStates as u8, pickled(&team_states))?;

        self.chat.init(app, account, self.prebattle_type)

    }

    /// Its members, as the client's `ClientPrebattle` reads its roster.
    fn roster_entry(&self) -> PickleValue {
        PickleValue::List(self.members.iter().map(PrebattleMember::roster_entry).collect())
    }

    /// Its settings, as the client's prebattle has them, those left out taking the
    /// client's defaults (`SETTING_DEFAULTS`), except its limits: none per team.
    fn settings_entry(&self) -> PickleValue {
        PickleValue::dict([
            ("type", PickleValue::I64(self.prebattle_type as i64)),
            ("bonusType", PickleValue::I64(self.prebattle_type.arena_bonus_type())),
            ("arenaGuiType", PickleValue::I64(self.prebattle_type.arena_gui_type())),
            ("arenaTypeID", PickleValue::from(self.settings.arena_type_id)),
            ("roundLength", PickleValue::from(self.settings.round_length)),
            ("isOpened", PickleValue::Bool(self.settings.opened)),
            ("comment", PickleValue::from(self.settings.comment.as_str())),
            ("arenaVoipChannels", PickleValue::I64(self.settings.arena_voip as i64)),
            ("creator", PickleValue::from(self.creator.name.as_str())),
            ("creatorDBID", PickleValue::I64(self.creator.id as i64)),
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

    /// Its entry in its kind's list: `(created, id, info)`, the info by the client's
    /// `PREBATTLE_CACHE_KEY`.
    pub fn list_entry(&self) -> PickleValue {
        let info = PickleValue::Dict([
            (1, PickleValue::I64(self.prebattle_type as i64)),
            (2, PickleValue::Bool(self.settings.opened)),
            (5, PickleValue::I64(self.members.len() as i64)),
            (6, PickleValue::from(self.creator.name.as_str())),
            (7, PickleValue::F64(self.created)),
            (9, PickleValue::from(self.settings.comment.as_str())),
            (11, PickleValue::from(self.settings.arena_type_id)),
            (12, PickleValue::from(self.settings.round_length)),
            (18, PickleValue::I64(self.creator.id as i64)),
        ].into_iter().map(|(key, value)| (PickleValue::I64(key), value)).collect());
        PickleValue::Tuple(vec![
            PickleValue::F64(self.created),
            PickleValue::I64(self.id.0.into()),
            info,
        ])
    }

    /// A player joins the prebattle from its account, where its kind puts those joining:
    /// the others are told, and the player shown the prebattle. Refused with why, the
    /// prebattle being closed to those not invited.
    pub fn join(
        &mut self,
        app: &mut base::App,
        client: ClientKey,
        account: EntityKey<schema::Account>,
        player: Player,
    ) -> io::Result<Result<(), PrebattleJoinFailure>> {

        if !self.settings.opened {
            return Ok(Err(PrebattleJoinFailure::Privacy));
        }

        let member = PrebattleMember {
            client,
            account,
            player,
            roster: self.prebattle_type.joiner_roster(),
            state: PrebattleAccountState::NOT_READY,
            roles: self.prebattle_type.joiner_roles(),
            joined: unix_now(),
            vehicle_id: None,
            vehicle_descr: Vec::new(),
        };
        let added = pickled(&member.roster_entry());
        for other in &self.members {
            app.entity(other.account)?.updatePrebattle(PrebattleUpdate::PlayerAdded as u8, added.clone())?;
        }

        self.members.push(member);
        self.show(app, account)?;

        Ok(Ok(()))

    }

    /// A command of the member of this account on the prebattle, see
    /// [`PrebattleCommand`]: every member is told what changed.
    pub fn command(
        &mut self,
        app: &mut base::App,
        account: EntityKey<schema::Account>,
        command: PrebattleCommand,
    ) -> io::Result<PrebattleCommandOutcome> {

        let Some(roles) = self.member(account).map(|member| member.roles) else {
            return Ok(PrebattleCommandOutcome::Refused("not in the prebattle"));
        };

        match command {
            PrebattleCommand::Ready { vehicle_id, vehicle_descr } => self.ready(app, account, vehicle_id, vehicle_descr),
            PrebattleCommand::NotReady => self.not_ready(app, account),
            PrebattleCommand::Assign { member, roster } => self.assign(app, account, roles, member, roster),
            PrebattleCommand::SwapTeams => self.swap_teams(app, roles),
            PrebattleCommand::Kick { member } => self.kick(app, account, roles, member),
            PrebattleCommand::ChangeSetting(change) => self.change_setting(app, roles, change),
        }

    }

    /// The member of this account, if in the prebattle.
    fn member(&self, account: EntityKey<schema::Account>) -> Option<&PrebattleMember> {
        self.members.iter().find(|member| member.account == account)
    }

    /// The member of this account is ready to fight with this vehicle.
    fn ready(
        &mut self,
        app: &mut base::App,
        account: EntityKey<schema::Account>,
        vehicle_id: i64,
        vehicle_descr: Vec<u8>,
    ) -> io::Result<PrebattleCommandOutcome> {

        if let Some(member) = self.member_mut(account) {
            member.state = PrebattleAccountState::READY;
            member.vehicle_id = Some(vehicle_id);
            member.vehicle_descr = vehicle_descr;
        }

        self.tell_state(app, account)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account, if in the prebattle.
    fn member_mut(&mut self, account: EntityKey<schema::Account>) -> Option<&mut PrebattleMember> {
        self.members.iter_mut().find(|member| member.account == account)
    }

    /// Tell every member the state of the member of this account.
    fn tell_state(&self, app: &mut base::App, account: EntityKey<schema::Account>) -> io::Result<()> {
        let Some(member) = self.member(account) else { return Ok(()) };
        self.tell(app, PrebattleUpdate::PlayerState, &member.state_entry())
    }

    /// Tell every member an update.
    fn tell(&self, app: &mut base::App, update: PrebattleUpdate, value: &PickleValue) -> io::Result<()> {

        let data = pickled(value);
        for member in &self.members {
            app.entity(member.account)?.updatePrebattle(update as u8, data.clone())?;
        }

        Ok(())

    }

    /// The member of this account is no longer ready, keeping its vehicle.
    fn not_ready(&mut self, app: &mut base::App, account: EntityKey<schema::Account>) -> io::Result<PrebattleCommandOutcome> {

        if let Some(member) = self.member_mut(account) {
            member.state = PrebattleAccountState::NOT_READY;
        }

        self.tell_state(app, account)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account, with these roles, puts the member of this account id
    /// in this roster: joining a team needs the right to assign to it, changing teams
    /// the right to move players between them.
    fn assign(
        &mut self,
        app: &mut base::App,
        actor: EntityKey<schema::Account>,
        roles: PrebattleRoles,
        member_id: EntityId,
        roster: PrebattleRoster,
    ) -> io::Result<PrebattleCommandOutcome> {

        let previous = self.members
            .iter()
            .find(|member| member.account.id() == member_id)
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

        if let Some(member) = self.members.iter_mut().find(|member| member.account.id() == member_id) {
            member.roster = roster;
        }

        let change = PickleValue::Tuple(vec![
            PickleValue::I64(member_id.0.into()),
            PickleValue::I64(previous.to_wire()),
            PickleValue::I64(roster.to_wire()),
            PickleValue::I64(actor.id().0.into()),
        ]);
        self.tell(app, PrebattleUpdate::PlayerRoster, &change)?;

        Ok(PrebattleCommandOutcome::Done)

    }

    /// A member with these roles swaps the teams, which needs the right to move players
    /// between them: every member goes to the other team, keeping whether assigned, and
    /// every member is told the whole roster.
    fn swap_teams(&mut self, app: &mut base::App, roles: PrebattleRoles) -> io::Result<PrebattleCommandOutcome> {

        if !roles.contains(PrebattleRoles::ASSIGNMENT_1_2) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to swap the teams"));
        }

        for member in &mut self.members {
            member.roster.team = member.roster.team.enemy();
        }

        self.tell(app, PrebattleUpdate::Roster, &self.roster_entry())?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// The member of this account, with these roles, kicks out the member of this
    /// account id, which needs the right to kick from its team: it is told why, the
    /// others that it left.
    fn kick(
        &mut self,
        app: &mut base::App,
        actor: EntityKey<schema::Account>,
        roles: PrebattleRoles,
        member_id: EntityId,
    ) -> io::Result<PrebattleCommandOutcome> {

        let Some(member) = self.members.iter().find(|member| member.account.id() == member_id) else {
            return Ok(PrebattleCommandOutcome::Refused("no such member"));
        };
        if member.account == actor {
            return Ok(PrebattleCommandOutcome::Refused("kicking oneself"));
        }

        let needed = match member.roster.team {
            Team::One => PrebattleRoles::KICK_1,
            Team::Two => PrebattleRoles::KICK_2,
        };
        if !roles.contains(needed) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to kick from that team"));
        }

        let (client, account) = (member.client, member.account);
        self.remove(app, account)?;
        app.entity(account)?.onKickedFromPrebattle(PrebattleKickReason::PlayerKick as u8)?;
        PrebattleChat::deinit(app, account)?;

        Ok(PrebattleCommandOutcome::Kicked(client))

    }

    /// Take the member of this account out of the prebattle, if in it, the others being
    /// told it left. Whether it was its creator, the prebattle then to be closed, see
    /// [`Self::close`].
    pub fn remove(&mut self, app: &mut base::App, account: EntityKey<schema::Account>) -> io::Result<bool> {

        let Some(index) = self.members.iter().position(|member| member.account == account) else {
            return Ok(false);
        };
        let member = self.members.remove(index);

        let removed = PickleValue::Tuple(vec![
            PickleValue::I64(account.id().0.into()),
            PickleValue::I64(member.roster.to_wire()),
        ]);
        self.tell(app, PrebattleUpdate::PlayerRemoved, &removed)?;

        Ok(member.player.id == self.creator.id)

    }

    /// A member with these roles changes one of the prebattle's settings, which needs
    /// the right to change it, see [`PrebattleSettingChange::needed_role`].
    fn change_setting(
        &mut self,
        app: &mut base::App,
        roles: PrebattleRoles,
        change: PrebattleSettingChange,
    ) -> io::Result<PrebattleCommandOutcome> {

        if !roles.contains(change.needed_role()) {
            return Ok(PrebattleCommandOutcome::Refused("not allowed to change that setting"));
        }

        let entry = change.entry();
        change.apply(&mut self.settings);

        self.tell(app, PrebattleUpdate::Setting, &entry)?;
        Ok(PrebattleCommandOutcome::Done)

    }

    /// A chat action of the member of this account, as its request of this id, see
    /// [`chat`]: its messages to every member, the rest ignored.
    pub fn chat(
        &mut self,
        app: &mut base::App,
        account: EntityKey<schema::Account>,
        action_id: i16,
        request_id: u16,
        args: schema::ChatArgs,
    ) -> io::Result<()> {

        let Some(sender) = self.member(account).map(|member| member.player.clone()) else {
            return Ok(());
        };

        if action_id == BROADCAST_UNIT_MESSAGE {
            let text = String::from_utf8_lossy(&args.strArg1.0).into_owned();
            let accounts = self.members.iter().map(|member| member.account).collect::<Vec<_>>();
            self.chat.broadcast(app, account, &sender, request_id, text, accounts)?;
        }

        Ok(())

    }

    /// Take the member of this account out of the prebattle, telling it it left, see
    /// [`Self::remove`].
    pub fn leave(&mut self, app: &mut base::App, account: EntityKey<schema::Account>) -> io::Result<bool> {

        let creator_left = self.remove(app, account)?;
        app.entity(account)?.onPrebattleLeft()?;
        PrebattleChat::deinit(app, account)?;

        Ok(creator_left)

    }

    /// Close the prebattle, its creator gone: those left in it are kicked out, told why.
    pub fn close(self, app: &mut base::App) -> io::Result<()> {

        for member in self.members {
            app.entity(member.account)?.onKickedFromPrebattle(PrebattleKickReason::CreatorLeft as u8)?;
            PrebattleChat::deinit(app, member.account)?;
        }

        Ok(())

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

    /// The bonus type of the battles of a prebattle of this kind, the client's
    /// `ARENA_BONUS_TYPE`.
    fn arena_bonus_type(self) -> i64 {
        match self {
            Self::Training => ARENA_BONUS_TYPE_TRAINING,
        }
    }

    /// How the client shows the battles of a prebattle of this kind, its
    /// `ARENA_GUI_TYPE`.
    fn arena_gui_type(self) -> i64 {
        match self {
            Self::Training => ARENA_GUI_TYPE_TRAINING,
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
            Self::Arena(_) |
            Self::RoundLength(_) => PrebattleRoles::CHANGE_ARENA,
            Self::Opened(_) => PrebattleRoles::OPEN_CLOSE,
            Self::Comment(_) => PrebattleRoles::CHANGE_COMMENT,
            Self::ArenaVoip(_) => PrebattleRoles::CHANGE_ARENA_VOIP,
        }
    }

    /// The changed setting, as the client's prebattle reads it: `(name, value)`.
    fn entry(&self) -> PickleValue {
        let (name, value) = match self {
            Self::Arena(arena_type_id) => ("arenaTypeID", PickleValue::from(*arena_type_id)),
            Self::RoundLength(round_length) => ("roundLength", PickleValue::from(*round_length)),
            Self::Opened(opened) => ("isOpened", PickleValue::Bool(*opened)),
            Self::Comment(comment) => ("comment", PickleValue::from(comment.as_str())),
            Self::ArenaVoip(arena_voip) => ("arenaVoipChannels", PickleValue::I64(*arena_voip as i64)),
        };
        PickleValue::Tuple(vec![PickleValue::from(name), value])
    }

    /// Make the change in these settings.
    fn apply(self, settings: &mut PrebattleSettings) {
        match self {
            Self::Arena(arena_type_id) => settings.arena_type_id = arena_type_id,
            Self::RoundLength(round_length) => settings.round_length = round_length,
            Self::Opened(opened) => settings.opened = opened,
            Self::Comment(comment) => settings.comment = comment,
            Self::ArenaVoip(arena_voip) => settings.arena_voip = arena_voip,
        }
    }

}

impl PrebattleMember {

    /// Its entry in the prebattle's roster, as the client's `ClientPrebattle` reads it:
    /// id, name, account id, badges, roster, state, joining time, vehicle, IGR type,
    /// clan id and abbreviation, group, vehicle enhancements and roles.
    fn roster_entry(&self) -> PickleValue {
        PickleValue::Tuple(vec![
            PickleValue::I64(self.account.id().0.into()),
            PickleValue::from(self.player.name.as_str()),
            PickleValue::I64(self.player.id as i64),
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
            PickleValue::I64(self.account.id().0.into()),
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

/// A value pickled, as `updatePrebattle` carries it.
fn pickled(value: &PickleValue) -> Bytes {
    Bytes(pickle::to_bytes(value))
}

/// Now, in seconds since the Unix epoch.
fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}
