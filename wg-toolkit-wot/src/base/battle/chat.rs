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
//! to it alone, see `Battle::chat`, as a message of the server, see
//! [`ChatAction::battle_server_message`]: from no vehicle, 0, which the client finds no
//! sender for in its arena, and shows after an empty name.

use std::time::{SystemTime, UNIX_EPOCH};
use std::io;

use wgtk::app::entity::{Bytes, EntityId, EntityKey};
use wgtk::app::base;

use crate::base::messenger::{self, BattleChannel, ChatAction, INIT_BATTLE_CHAT, ON_BATTLE_MESSAGE_BROADCAST};
use crate::game::schema;


/// Set up a client's battle chat, as its avatar is told: its history, none.
pub fn init(app: &mut base::App, avatar: EntityKey<schema::Avatar>) -> io::Result<()> {
    let args = schema::ChatArgs {
        strArg1: messenger::compressed_history(Vec::new())?,
        ..schema::ChatArgs::default()
    };
    ChatAction::new(INIT_BATTLE_CHAT, 0, args).send_to_avatar(app, avatar)
}

/// Show a client a message from the vehicle of this entity id, sent now, on this
/// channel.
pub fn message(
    app: &mut base::App,
    avatar: EntityKey<schema::Avatar>,
    from: EntityId,
    channel: BattleChannel,
    text: &str,
) -> io::Result<()> {

    let sent = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());

    let args = schema::ChatArgs {
        int32Arg1: channel as i32,
        int64Arg1: from.0.into(),
        floatArg1: sent,
        strArg1: Bytes(text.as_bytes().to_vec()),
        ..schema::ChatArgs::default()
    };

    ChatAction::new(ON_BATTLE_MESSAGE_BROADCAST, 0, args).send_to_avatar(app, avatar)

}

