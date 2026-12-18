//! A battle's chat, on the client's `bw_chat2` messenger, see [`messenger`], through
//! its avatar:
//!
//! ```text
//!   client                              server
//!   REINIT_BATTLE_CHAT            ->
//!                                 <-    INIT_BATTLE_CHAT         its history, none
//!   BROADCAST_BATTLE_MESSAGE      ->                             strArg1   its text
//!     (request id)                                               int32Arg1 to all, not
//!                                                                          only its team
//!                                 <-    RESPONSE_SUCCESS         (that request id)
//!                                 <-    ON_BATTLE_MESSAGE_BROADCAST, to each it is for:
//!                                         floatArg1 when, in seconds since the epoch
//!                                         int32Arg1 to all
//!                                         int64Arg1 the vehicle of who sent it
//!                                         strArg1   its text
//! ```
//!
//! The client only sends once its battle chat is set up, given its history, empty here:
//! once it is ready, and again whenever it asks. It awaits an answer to each of its
//! messages, 10 at most. A line starting with `/` is a command to the server, answered
//! to it alone, see `Battle::chat`, as a message of the server, see [`server_message`].
//!
//! A message of the server is from no vehicle, 0: the client finds no sender in its
//! arena, and so filters none of its text, which may hold HTML, see
//! [`messenger::server_text`]. It shows it after an empty name.

use std::time::{SystemTime, UNIX_EPOCH};
use std::io;

use wgtk::app::entity::{Bytes, EntityId, EntityKey};
use wgtk::app::base;

use crate::base::messenger::{self, ChatReceiver, INIT_BATTLE_CHAT, ON_BATTLE_MESSAGE_BROADCAST};
use crate::game::schema;


/// Set up a client's battle chat, as its avatar is told: its history, none.
pub fn init(app: &mut base::App, avatar: EntityKey<schema::Avatar>) -> io::Result<()> {
    ChatReceiver::Avatar(avatar).send(app, INIT_BATTLE_CHAT, 0, schema::ChatArgs {
        strArg1: messenger::compressed_history(Vec::new())?,
        ..schema::ChatArgs::default()
    })
}

/// Show a client a message from the vehicle of this entity id, sent now, to all if
/// `common`, else to its team.
pub fn message(
    app: &mut base::App,
    avatar: EntityKey<schema::Avatar>,
    from: EntityId,
    common: bool,
    text: &str,
) -> io::Result<()> {

    let sent = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());

    ChatReceiver::Avatar(avatar).send(app, ON_BATTLE_MESSAGE_BROADCAST, 0, schema::ChatArgs {
        int32Arg1: common.into(),
        int64Arg1: from.0.into(),
        floatArg1: sent,
        strArg1: Bytes(text.as_bytes().to_vec()),
        ..schema::ChatArgs::default()
    })

}

/// Show a client a message of the server, to its team, see the module's documentation:
/// an error's, else not.
pub fn server_message(app: &mut base::App, avatar: EntityKey<schema::Avatar>, text: &str, error: bool) -> io::Result<()> {
    message(app, avatar, EntityId(0), false, &messenger::server_text(text, error))
}
