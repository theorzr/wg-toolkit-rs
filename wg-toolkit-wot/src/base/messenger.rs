//! The client's `bw_chat2` messenger, shared by a battle's chat and a prebattle's: its
//! actions, by `MESSENGER_ACTION_IDS`, the client's through its entity's base
//! (`messenger_onActionByClient_chat2`), the server's to its client
//! (`messenger_onActionByServer_chat2`), each with its arguments, see
//! [`schema::ChatArgs`]. A client in a battle has them on its avatar, one in its garage
//! on its account, see [`ChatReceiver`].
//!
//! The client awaits an answer to each of its requests: [`ChatReceiver::answer`]. A
//! chat's history is the zlib-compressed pickle of its messages, see
//! [`compressed_history`].
//!
//! A message of the server, see [`ChatReceiver::server_message`], is from no sender:
//! from no vehicle in a battle, from account 0 in a prebattle. The client then filters
//! none of its text, which is HTML in the server's colour, see [`server_text`],
//! escaped as the client escapes its players' messages.

use std::time::{SystemTime, UNIX_EPOCH};
use std::io;

use flate2::write::ZlibEncoder;
use flate2::Compression;

use wgtk::app::entity::{Bytes, EntityKey};
use wgtk::pickle::{self, Value as PickleValue};
use wgtk::app::base;

use crate::game::schema;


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

/// The entity a client's messenger is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatReceiver {
    /// Its avatar, in a battle.
    Avatar(EntityKey<schema::Avatar>),
    /// Its account, in its garage.
    Account(EntityKey<schema::Account>),
}

impl ChatReceiver {

    /// Answer the client's request of this id, of this action, done.
    pub fn answer(self, app: &mut base::App, request_id: u16, action_id: i16) -> io::Result<()> {
        self.send(app, RESPONSE_SUCCESS, request_id, schema::ChatArgs {
            int32Arg1: action_id.into(),
            ..schema::ChatArgs::default()
        })
    }

    /// Answer the client's message, its request of this id, of this action, sent on this
    /// channel in a battle, with a message of the server's on it: what its command did,
    /// or what is wrong with it.
    pub fn reply(
        self,
        app: &mut base::App,
        request_id: u16,
        action_id: i16,
        channel: BattleChannel,
        text: &str,
        error: bool,
    ) -> io::Result<()> {
        self.answer(app, request_id, action_id)?;
        self.server_message(app, channel, text, error)
    }

    /// Show the client a message of the server's, an error's or not, see the module's
    /// documentation, sent now: in a battle on this channel, a prebattle's chat having
    /// only one.
    pub fn server_message(self, app: &mut base::App, channel: BattleChannel, text: &str, error: bool) -> io::Result<()> {

        let sent = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |since| since.as_secs_f64());
        let text = Bytes(server_text(text, error).into_bytes());

        match self {
            Self::Avatar(_) => self.send(app, ON_BATTLE_MESSAGE_BROADCAST, 0, schema::ChatArgs {
                int32Arg1: channel as i32,
                floatArg1: sent,
                strArg1: text,
                ..schema::ChatArgs::default()
            }),
            Self::Account(_) => self.send(app, ON_UNIT_MESSAGE_BROADCAST, 0, schema::ChatArgs {
                floatArg1: sent,
                strArg1: text,
                strArg2: Bytes(SERVER_NAME.as_bytes().to_vec()),
                ..schema::ChatArgs::default()
            }),
        }

    }

    /// Send the client an action, for its request of this id, 0 for none.
    pub fn send(self, app: &mut base::App, action_id: i16, request_id: u16, args: schema::ChatArgs) -> io::Result<()> {
        match self {
            Self::Avatar(avatar) => app.entity(avatar)?.messenger_onActionByServer_chat2(action_id, request_id, args),
            Self::Account(account) => app.entity(account)?.messenger_onActionByServer_chat2(action_id, request_id, args),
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
pub fn compressed_history(messages: Vec<PickleValue>) -> io::Result<Bytes> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    pickle::to_writer(&mut encoder, &PickleValue::List(messages))?;
    Ok(Bytes(encoder.finish()?))
}

/// The text of a message of the server, in its colour: an error's red, else gold. Its
/// lines are broken with `<br>`, which the client's chats show as they show its HTML.
fn server_text(text: &str, error: bool) -> String {
    let color = if error { SERVER_ERROR_COLOR } else { SERVER_COLOR };
    let lines = text.lines().map(escape).collect::<Vec<_>>();
    format!("<font color='{color}'>{}</font>", lines.join("<br>"))
}

/// A text escaped for HTML, as the client escapes its players' messages.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
