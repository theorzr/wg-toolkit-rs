//! A prebattle's chat, the unit chat of the client's `bw_chat2` messenger, see
//! [`messenger`], through its account:
//!
//! ```text
//!   client                              server
//!                                 <-    INIT_UNIT_CHAT           as it joins:
//!                                         int32Arg1 the prebattle's type
//!                                         strArg1   its history
//!   BROADCAST_UNIT_MESSAGE        ->                             strArg1   its text
//!     (request id)
//!                                 <-    RESPONSE_SUCCESS         (that request id)
//!                                 <-    ON_UNIT_MESSAGE_BROADCAST, to every member:
//!                                         floatArg1 when, in seconds since the epoch
//!                                         int64Arg1 the account id of who sent it
//!                                         strArg1   its text
//!                                         strArg2   the name of who sent it
//!                                 <-    DEINIT_UNIT_CHAT         as it leaves
//! ```
//!
//! Its history holds its last messages, each `(sent, account id, name, text)`. The
//! server's messages, see [`ChatAction::unit_server_message`], the replies to commands
//! say, go to some members only, kept out of the history. Its members are called by
//! account id, wherever their accounts are, see [`AccountCourier`]. The client shows the
//! messages once it has its contacts, see `garage::contact`.

use std::io;

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::Bytes;
use wgtk::db::AccountId;

use crate::base::messenger::{
    self, ChatAction, BROADCAST_UNIT_MESSAGE, DEINIT_UNIT_CHAT, INIT_UNIT_CHAT,
    ON_UNIT_MESSAGE_BROADCAST,
};
use crate::base::courier::AccountCourier;
use crate::base::garage::player::Player;
use crate::res::schema;

use super::{unix_now, PrebattleType};


/// How many messages a prebattle's chat keeps for those joining it, the client's
/// `UNIT_CHAT_HISTORY_ON_SERVER_MAX_LEN`.
const HISTORY_LEN: usize = 20;


/// A prebattle's chat: its last messages.
#[derive(Debug, Clone, Default)]
pub struct PrebattleChat {
    /// Its last messages, oldest first.
    history: Vec<PrebattleChatMessage>,
}

/// A message in a prebattle's chat.
#[derive(Debug, Clone)]
struct PrebattleChatMessage {
    /// When it was sent, in seconds since the Unix epoch.
    sent: f64,
    /// The account id of who sent it.
    sender_id: AccountId,
    /// The name of who sent it.
    sender_name: String,
    /// Its text.
    text: String,
}

impl PrebattleChat {

    /// The chat of these last messages, moved with its prebattle.
    pub fn from_state(messages: Vec<schema::PrebattleMessageState>) -> Self {
        Self {
            history: messages.into_iter()
                .map(|message| PrebattleChatMessage {
                    sent: message.sent,
                    sender_id: message.sender_id,
                    sender_name: message.sender_name,
                    text: message.text,
                })
                .collect(),
        }
    }

    /// Its last messages, to move it with its prebattle.
    pub fn state(&self) -> Vec<schema::PrebattleMessageState> {
        self.history.iter()
            .map(|message| schema::PrebattleMessageState {
                sent: message.sent,
                sender_id: message.sender_id,
                sender_name: message.sender_name.clone(),
                text: message.text.clone(),
            })
            .collect()
    }

    /// Set up the chat of a prebattle of this type for the account of this account id
    /// joining it, with the chat's history.
    pub fn init(&self, courier: &mut AccountCourier<'_>, account_id: AccountId, prebattle_type: PrebattleType) -> io::Result<()> {

        let history = self.history.iter().map(PrebattleChatMessage::history_entry).collect();
        let args = schema::ChatArgs {
            int32Arg1: prebattle_type as i32,
            strArg1: messenger::compressed_history(history)?,
            ..schema::ChatArgs::default()
        };

        ChatAction::new(INIT_UNIT_CHAT, 0, args).send_to_accounts(courier, [account_id])

    }

    /// Take down the chat for the accounts of these account ids leaving the prebattle.
    pub fn deinit(courier: &mut AccountCourier<'_>, account_ids: impl IntoIterator<Item = AccountId>) -> io::Result<()> {
        ChatAction::new(DEINIT_UNIT_CHAT, 0, schema::ChatArgs::default()).send_to_accounts(courier, account_ids)
    }

    /// A message the player of a member sends, as its request of this id: it is
    /// answered, and the members of these account ids shown the message.
    pub fn broadcast(
        &mut self,
        courier: &mut AccountCourier<'_>,
        sender: &Player,
        request_id: u16,
        text: String,
        account_ids: impl IntoIterator<Item = AccountId>,
    ) -> io::Result<()> {

        ChatAction::answer(request_id, BROADCAST_UNIT_MESSAGE).send_to_accounts(courier, [sender.id])?;

        let message = PrebattleChatMessage {
            sent: unix_now(),
            sender_id: sender.id,
            sender_name: sender.name.clone(),
            text,
        };
        let action = ChatAction::new(ON_UNIT_MESSAGE_BROADCAST, 0, message.broadcast_args());
        action.send_to_accounts(courier, account_ids)?;

        if self.history.len() == HISTORY_LEN {
            self.history.remove(0);
        }
        self.history.push(message);

        Ok(())

    }

}

impl PrebattleChatMessage {

    /// Its entry in a chat's history: `(sent, account id, name, text)`.
    fn history_entry(&self) -> PickleValue {
        PickleValue::Tuple(vec![
            PickleValue::F64(self.sent),
            PickleValue::I64(self.sender_id.0 as i64),
            PickleValue::from(self.sender_name.as_str()),
            PickleValue::from(self.text.as_str()),
        ])
    }

    /// The arguments showing it to a member, see the module's documentation.
    fn broadcast_args(&self) -> schema::ChatArgs {
        schema::ChatArgs {
            floatArg1: self.sent,
            int64Arg1: self.sender_id.0 as i64,
            strArg1: Bytes(self.text.as_bytes().to_vec()),
            strArg2: Bytes(self.sender_name.as_bytes().to_vec()),
            ..schema::ChatArgs::default()
        }
    }

}
