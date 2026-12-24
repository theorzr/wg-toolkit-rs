//! The client's `bw_chat2` messenger, shared by a battle's chat and a prebattle's: its
//! actions, by `MESSENGER_ACTION_IDS`, the client's through its entity's base
//! (`messenger_onActionByClient_chat2`), the server's to its client
//! (`messenger_onActionByServer_chat2`), each with its arguments, see
//! [`schema::ChatArgs`]. A client in a battle has them on its avatar, one in its garage
//! on its account, see [`ChatAction`].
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
use std::io;

use flate2::write::ZlibEncoder;
use flate2::Compression;

use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::entity::{Bytes, EntityKey};
use wgtk::db::AccountId;
use wgtk::app::base;

use crate::game::schema;

use super::courier::AccountCourier;


/// The actions, `MESSENGER_ACTION_IDS` in the client's `messenger_common_chat2.py`.
pub const RESPONSE_SUCCESS: i16 = 0;
pub const INIT_BATTLE_CHAT: i16 = 19;
pub const REINIT_BATTLE_CHAT: i16 = 20;
pub const BROADCAST_BATTLE_MESSAGE: i16 = 22;
pub const ON_BATTLE_MESSAGE_BROADCAST: i16 = 23;
pub const INIT_UNIT_CHAT: i16 = 127;
pub const DEINIT_UNIT_CHAT: i16 = 128;
pub const BROADCAST_UNIT_MESSAGE: i16 = 129;
pub const ON_UNIT_MESSAGE_BROADCAST: i16 = 130;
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

/// An action of the server's to a client's messenger, with its arguments.
#[derive(Debug)]
pub struct ChatAction {
    /// The action, see the module's constants.
    action_id: i16,
    /// The client's request it answers, 0 for none.
    request_id: u16,
    /// Its arguments.
    args: schema::ChatArgs,
}

impl ChatAction {

    /// The answer to the client's request of this id, of this action: done.
    pub fn answer(request_id: u16, action_id: i16) -> Self {
        Self::new(RESPONSE_SUCCESS, request_id, schema::ChatArgs {
            int32Arg1: action_id.into(),
            ..schema::ChatArgs::default()
        })
    }

    /// This action, for the client's request of this id, 0 for none.
    pub fn new(action_id: i16, request_id: u16, args: schema::ChatArgs) -> Self {
        Self { action_id, request_id, args }
    }

    /// A message of the server's in a battle, an error's or not, see the module's
    /// documentation, sent now on this channel.
    pub fn battle_server_message(channel: BattleChannel, text: &str, error: bool) -> Self {
        Self::new(ON_BATTLE_MESSAGE_BROADCAST, 0, schema::ChatArgs {
            int32Arg1: channel as i32,
            floatArg1: unix_now(),
            strArg1: Bytes(server_text(text, error).into_bytes()),
            ..schema::ChatArgs::default()
        })
    }

    /// A message of the server's in a prebattle's chat, an error's or not, sent now.
    pub fn unit_server_message(text: &str, error: bool) -> Self {
        Self::new(ON_UNIT_MESSAGE_BROADCAST, 0, schema::ChatArgs {
            floatArg1: unix_now(),
            strArg1: Bytes(server_text(text, error).into_bytes()),
            strArg2: Bytes(SERVER_NAME.as_bytes().to_vec()),
            ..schema::ChatArgs::default()
        })
    }

    /// Send it to the client of this avatar, in a battle.
    pub fn send_to_avatar(self, app: &mut base::App, avatar: EntityKey<schema::Avatar>) -> io::Result<()> {
        app.entity(avatar)?.messenger_onActionByServer_chat2(self.action_id, self.request_id, self.args)
    }

    /// Send it to the clients of the accounts of these account ids, in their garage,
    /// wherever they are.
    pub fn send_to_accounts(
        self,
        courier: &mut AccountCourier<'_>,
        account_ids: impl IntoIterator<Item = AccountId>,
    ) -> io::Result<()> {
        courier.call(account_ids, |account| {
            account.messenger_onActionByServer_chat2(self.action_id, self.request_id, self.args)
        })
    }

}

impl BattleChannel {

    /// The channel of a battle message's `int32Arg1`: all of any but 0.
    pub fn from_wire(channel: i32) -> Self {
        if channel == 0 { Self::Team } else { Self::Common }
    }

}

/// A chat's history of these messages, as the client loads it (`transport.z_loads`).
pub fn compressed_history(messages: Vec<PickleValue>) -> io::Result<Bytes> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    pickle::to_writer(&mut encoder, &PickleValue::List(messages))?;
    Ok(Bytes(encoder.finish()?))
}

/// Now, in seconds since the Unix epoch.
fn unix_now() -> f64 {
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
