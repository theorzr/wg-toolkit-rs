//! The client's `bw_chat2` messenger, shared by a battle's chat and a prebattle's: its
//! actions, by `MESSENGER_ACTION_IDS`, the client's through its entity's base
//! (`messenger_onActionByClient_chat2`), the server's to its client
//! (`messenger_onActionByServer_chat2`), each with its arguments, see
//! [`schema::ChatArgs`]. A client in a battle has them on its avatar, one in its garage
//! on its account, see [`ChatReceiver`].
//!
//! The client awaits an answer to each of its requests: [`ChatReceiver::answer`]. A
//! chat's history is the zlib-compressed pickle of its messages, see
//! [`compressed_history`]. A message of the server is HTML in its colour, see
//! [`server_text`], escaped as the client escapes its players' messages.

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

    /// Send the client an action, for its request of this id, 0 for none.
    pub fn send(self, app: &mut base::App, action_id: i16, request_id: u16, args: schema::ChatArgs) -> io::Result<()> {
        match self {
            Self::Avatar(avatar) => app.entity(avatar)?.messenger_onActionByServer_chat2(action_id, request_id, args),
            Self::Account(account) => app.entity(account)?.messenger_onActionByServer_chat2(action_id, request_id, args),
        }
    }

}

/// A chat's history of these messages, as the client loads it (`transport.z_loads`).
pub fn compressed_history(messages: Vec<PickleValue>) -> io::Result<Bytes> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    pickle::to_writer(&mut encoder, &PickleValue::List(messages))?;
    Ok(Bytes(encoder.finish()?))
}

/// The text of a message of the server, in its colour: an error's red, else gold.
pub fn server_text(text: &str, error: bool) -> String {
    let color = if error { SERVER_ERROR_COLOR } else { SERVER_COLOR };
    format!("<font color='{color}'>{}</font>", escape(text))
}

/// A text escaped for HTML, as the client escapes its players' messages.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
