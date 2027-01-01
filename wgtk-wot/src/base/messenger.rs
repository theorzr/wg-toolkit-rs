//! The client's `bw_chat2` messenger, shared by a battle's chat and a prebattle's: its
//! actions, by `MESSENGER_ACTION_IDS`, the client's through its entity's base
//! (`messenger_onActionByClient_chat2`), the server's to its client
//! (`messenger_onActionByServer_chat2`), each with its arguments, see
//! [`ChatArgs`]. A client in a battle has them on its avatar, one in its garage
//! on its account, see [`ChatAction`]. In its garage, it also searches players by name with it.
//!
//! The client awaits an answer to each of its requests: [`ChatAction::answer`]. A
//! chat's history is the zlib-compressed pickle of its messages, see
//! [`compressed_history`].
//!
//! A message of the server, see [`ChatAction::battle_server_message`] and
//! [`ChatAction::unit_server_message`], is from no sender: from no vehicle in a battle,
//! from account 0 in a prebattle. The client then filters none of its text, which is
//! HTML in the server's colour, see [`server_text`], escaped as the client escapes its
//! players' messages.

use std::time::{SystemTime, UNIX_EPOCH};
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::Compression;

use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::base::{Ctx, Entity};
use wgtk::app::entity::EntityRef;
use wgtk::app::db::AccountId;
use wgtk::script::Bytes;
use wgtk::script_dict;

use super::battle::avatar::Avatar;
use super::account::Account;


/// The actions, `MESSENGER_ACTION_IDS` in the client's `messenger_common_chat2.pyc`.
pub const RESPONSE_SUCCESS: i16 = 0;
pub const RESPONSE_FAILURE: i16 = 1;
pub const FIND_USERS_BY_NAME: i16 = 2;
pub const INIT_BATTLE_CHAT: i16 = 19;
pub const REINIT_BATTLE_CHAT: i16 = 20;
pub const BROADCAST_BATTLE_MESSAGE: i16 = 22;
pub const ON_BATTLE_MESSAGE_BROADCAST: i16 = 23;
pub const INIT_UNIT_CHAT: i16 = 127;
pub const DEINIT_UNIT_CHAT: i16 = 128;
pub const BROADCAST_UNIT_MESSAGE: i16 = 129;
pub const ON_UNIT_MESSAGE_BROADCAST: i16 = 130;
/// The client's `MESSENGER_ERRORS.IS_BUSY`, which it shows as the server being busy.
const ERROR_IS_BUSY: i32 = 6;
/// The colours of a message of the server, see [`server_text`]: gold, the client's own
/// warnings', or red for an error.
const SERVER_COLOR: &str = "#FFC364";
const SERVER_ERROR_COLOR: &str = "#FF5A4A";
/// The name a message of the server comes from in a prebattle's chat. Our choice: a
/// battle's chat shows none.
const SERVER_NAME: &str = "Server";

/// A battle chat's channel, numbered as a battle message's `int32Arg1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleChannel {
    /// To the sender's team.
    Team = 0,
    /// To all, which only battles of a bonus type with all-chat have.
    Common = 1,
}

script_dict! {
    /// `GENERIC_MESSENGER_ARGS_chat2`: the arguments of a chat action, each meaning what
    /// its action says, see the battle's `chat` module. Its strings are bytes: a text in
    /// UTF-8, or a zlib-compressed pickle.
    #[derive(Debug, Clone, Default)]
    pub struct ChatArgs {
        /// An integer, its channel say.
        pub int32Arg1: i32,
        /// A longer integer, its sender's account or vehicle say.
        pub int64Arg1: i64,
        /// A number, when it was sent say.
        pub floatArg1: f64,
        /// A string, its text say.
        pub strArg1: Bytes,
        /// Another string, its sender's name say.
        pub strArg2: Bytes,
        /// A short integer.
        pub int8Arg1: i8,
    }
}

/// An action of the server's to a client's messenger, with its arguments.
#[derive(Debug)]
pub struct ChatAction {
    /// The action, see the module's constants.
    action_id: i16,
    /// The client's request it answers, 0 for none.
    request_id: u16,
    /// Its arguments.
    args: ChatArgs,
}

impl ChatAction {

    /// The answer to the client's request of this id, of this action: done.
    pub fn answer(request_id: u16, action_id: i16) -> Self {
        Self::new(RESPONSE_SUCCESS, request_id, ChatArgs {
            int32Arg1: action_id.into(),
            ..ChatArgs::default()
        })
    }

    /// The answer to the client's request of this id for the players of a name: these, by account and name.
    pub fn found_players(request_id: u16, players: &[(AccountId, String)]) -> Self {

        // Each with its clan's tag, which none has.
        let players = players.iter()
            .map(|(account_id, name)| PickleValue::Tuple(vec![
                PickleValue::from(name.as_str()),
                PickleValue::from(account_id.0 as i64),
                PickleValue::from(""),
            ]))
            .collect();

        Self::new(RESPONSE_SUCCESS, request_id, ChatArgs {
            int32Arg1: FIND_USERS_BY_NAME.into(),
            strArg1: Bytes(pickle::to_bytes(&PickleValue::List(players))),
            ..ChatArgs::default()
        })

    }

    /// The answer to the client's request of this id: not done, the server being busy.
    pub fn busy(request_id: u16) -> Self {
        Self::new(RESPONSE_FAILURE, request_id, ChatArgs {
            int32Arg1: ERROR_IS_BUSY,
            ..ChatArgs::default()
        })
    }

    /// This action, for the client's request of this id, 0 for none.
    pub fn new(action_id: i16, request_id: u16, args: ChatArgs) -> Self {
        Self { action_id, request_id, args }
    }

    /// A message of the server's in a battle, an error's or not, see the module's
    /// documentation, sent now on this channel.
    pub fn battle_server_message(channel: BattleChannel, text: &str, error: bool) -> Self {
        Self::new(ON_BATTLE_MESSAGE_BROADCAST, 0, ChatArgs {
            int32Arg1: channel as i32,
            floatArg1: unix_now(),
            strArg1: Bytes(server_text(text, error).into_bytes()),
            ..ChatArgs::default()
        })
    }

    /// A message of the server's in a prebattle's chat, an error's or not, sent now.
    pub fn unit_server_message(text: &str, error: bool) -> Self {
        Self::new(ON_UNIT_MESSAGE_BROADCAST, 0, ChatArgs {
            floatArg1: unix_now(),
            strArg1: Bytes(server_text(text, error).into_bytes()),
            strArg2: Bytes(SERVER_NAME.as_bytes().to_vec()),
            ..ChatArgs::default()
        })
    }

    /// Send it to the client of this avatar, in a battle.
    pub fn send_to_avatar(self, ctx: &mut Ctx<impl Entity>, avatar: EntityRef<Avatar>) {
        ctx.call(avatar, Avatar::MESSENGER_ON_ACTION_BY_SERVER_CHAT2, (self.action_id, self.request_id, self.args));
    }

    /// Send it to the clients of these accounts, in their garage, wherever they are.
    pub fn send_to_accounts(self, ctx: &mut Ctx<impl Entity>, accounts: impl IntoIterator<Item = EntityRef<Account>>) {
        for account in accounts {
            ctx.call(account, Account::MESSENGER_ON_ACTION_BY_SERVER_CHAT2, (self.action_id, self.request_id, self.args.clone()));
        }
    }

}

impl BattleChannel {

    /// The channel of a battle message's `int32Arg1`: all of any but 0.
    pub fn from_wire(channel: i32) -> Self {
        if channel == 0 { Self::Team } else { Self::Common }
    }

}

/// A chat's history of these messages, as the client loads it (`transport.z_loads`).
pub fn compressed_history(messages: Vec<PickleValue>) -> Bytes {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    let written = encoder.write_all(&pickle::to_bytes(&PickleValue::List(messages)));
    let data = written.and_then(|()| encoder.finish()).expect("writing to memory");
    Bytes(data)
}

/// Now, in seconds since the Unix epoch.
pub fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// The text of a message of the server, in its colour: an error's red, else gold. Its
/// lines are broken with `<br>`, which the client's chats show as they show its HTML.
fn server_text(text: &str, error: bool) -> String {
    let color = if error { SERVER_ERROR_COLOR } else { SERVER_COLOR };
    let lines = text.lines().map(escape).collect::<Vec<_>>();
    format!("<font color='{color}'>{}</font>", lines.join("<br>"))
}

/// A text escaped for HTML, as the client escapes its players' messages.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
