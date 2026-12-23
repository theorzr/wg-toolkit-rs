//! A player's contacts, as the client's old chat (`chat_shared`) asks for them through
//! its account's `chatCommandFromClient`: none.
//!
//! The client holds back every chat message it gets until it has its contacts, so that
//! it can hide those of the players it ignores: answering its request for them, even
//! with none, lets a prebattle's chat show.

use std::time::{SystemTime, UNIX_EPOCH};
use std::io;

use wgtk::app::entity::{EntityId, EntityKey, Pickle};
use wgtk::pickle::Value as PickleValue;
use wgtk::app::base;

use crate::game::schema;


/// The old chat's command asking for the player's contacts, `requestUsersRoster` in the
/// client's `CHAT_COMMANDS`.
pub const REQUEST_USERS_ROSTER_COMMAND: u8 = 9;
/// The old chat's action answering it, `requestUsersRoster` in the client's
/// `CHAT_ACTIONS`.
const REQUEST_USERS_ROSTER_ACTION: u8 = 13;
/// The old chat's `CHAT_RESPONSES.success`.
const RESPONSE_SUCCESS: u8 = 0;
/// The old chat's `CHAT_MEMBER_GROUP.member`.
const GROUP_MEMBER: u8 = 0;

/// Answer the client's request of this id for its contacts: none.
pub fn answer_users_roster(app: &mut base::App, account: EntityKey<schema::Account>, request_id: i64) -> io::Result<()> {

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());

    app.entity(account)?.onChatAction(schema::ChatActionData {
        requestID: request_id,
        action: REQUEST_USERS_ROSTER_ACTION,
        actionResponse: RESPONSE_SUCCESS,
        time: now,
        sentTime: now,
        channel: EntityId(0),
        originator: -1,
        originatorNickName: String::new(),
        group: GROUP_MEMBER,
        data: Pickle(PickleValue::List(Vec::new())),
        flags: 0,
    })

}
