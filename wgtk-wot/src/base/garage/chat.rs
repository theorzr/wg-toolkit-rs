//! The client's old chat (`chat_shared`), which it still has in its garage for its contacts, see the
//! `contact` module, and its channels, see `server_chat`. Its commands come through its account's
//! `chatCommandFromClient`, and the server's actions go to its `onChatAction`, see [`ChatActionData`].
//!
//! A battle's chat and a prebattle's are on another one, see the `messenger` module, and so is the search
//! of a player by name.

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::EntityId;
use wgtk::script::Pickle;
use wgtk::script_dict;

use crate::base::messenger::unix_now;


/// The request an action answers when it answers none.
pub const NO_REQUEST_ID: i64 = -1;
/// The account an action is from when it is from none.
const NO_ORIGINATOR: i64 = -1;
/// The old chat's `CHAT_MEMBER_GROUP.member`.
const GROUP_MEMBER: u8 = 0;


/// The commands of the client that are answered, by their index in its `CHAT_COMMANDS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GarageChatCommand {
    /// Make a player its friend.
    AddFriend = 3,
    /// Ignore a player.
    AddIgnored = 4,
    /// A player is no longer its friend.
    RemoveFriend = 5,
    /// It no longer ignores a player.
    RemoveIgnored = 6,
    /// Ask for all its contacts.
    RequestUsersRoster = 9,
    /// Write a line in a channel.
    Broadcast = 39,
}

/// The actions of the server, by their index in the client's `CHAT_ACTIONS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GarageChatAction {
    /// A message in a channel, its text.
    Broadcast = 1,
    /// A channel is no more: nothing if the client didn't know it.
    ChannelDestroyed = 4,
    /// The channels that the client may enter, a list of their dicts.
    RequestChannels = 6,
    /// The client is in a channel.
    SelfEnter = 7,
    /// All the contacts of the client.
    RequestUsersRoster = 13,
    /// The client now ignores this player.
    AddIgnored = 14,
    /// This player is now the client's friend.
    AddFriend = 15,
    /// The client no longer ignores this player.
    RemoveIgnored = 16,
    /// This player is no longer the client's friend.
    RemoveFriend = 17,
    /// Whether a friend of the client is online, and more of it by the flags.
    FriendStatusUpdate = 19,
}

/// How a command of the client went, by its index in its `CHAT_RESPONSES`, each but the first being shown to the
/// player as an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GarageChatResponse {
    /// It is done.
    Success = 0,
    /// It failed on the server.
    InternalError = 1,
    /// There is no such player.
    UserNotExists = 12,
    /// It has as many contacts as it may.
    UsersRosterLimitReached = 13,
}

script_dict! {
    /// `CHAT_ACTION_DATA`: an action of the old chat, as `chat_shared` builds it.
    #[derive(Debug, Clone)]
    pub struct ChatActionData {
        /// The request it answers, -1 for none.
        pub requestID: i64,
        /// The action, a [`GarageChatAction`].
        pub action: u8,
        /// How it went, a [`GarageChatResponse`].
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

impl GarageChatCommand {

    /// The command of this index, none if it isn't answered.
    pub fn from_wire(command: u8) -> Option<Self> {
        [
            Self::AddFriend,
            Self::AddIgnored,
            Self::RemoveFriend,
            Self::RemoveIgnored,
            Self::RequestUsersRoster,
            Self::Broadcast,
        ].into_iter().find(|&known| known as u8 == command)
    }

}

impl ChatActionData {

    /// The answer to the client's request of this id, this action done, carrying this.
    pub fn answer(request_id: i64, action: GarageChatAction, data: PickleValue) -> Self {
        Self { requestID: request_id, ..Self::new(action, data) }
    }

    /// The answer to the client's request of this id, this action not done, which its player is told.
    pub fn refusal(request_id: i64, action: GarageChatAction, response: GarageChatResponse) -> Self {
        Self {
            requestID: request_id,
            actionResponse: response as u8,
            ..Self::new(action, PickleValue::None)
        }
    }

    /// This action happening now, in no channel and from nobody, carrying this.
    pub fn new(action: GarageChatAction, data: PickleValue) -> Self {
        let now = unix_now();
        Self {
            requestID: NO_REQUEST_ID,
            action: action as u8,
            actionResponse: GarageChatResponse::Success as u8,
            time: now,
            sentTime: now,
            channel: EntityId(0),
            originator: NO_ORIGINATOR,
            originatorNickName: String::new(),
            group: GROUP_MEMBER,
            data: Pickle(data),
            flags: 0,
        }
    }

}
