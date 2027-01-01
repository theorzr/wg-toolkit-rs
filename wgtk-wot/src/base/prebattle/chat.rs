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
//! say, go to some members only, kept out of the history. The client shows the messages once
//! it has its contacts, see `garage::contact`.

use wgtk::pickle::Value as PickleValue;
use wgtk::app::base::{Ctx, Entity};
use wgtk::app::entity::EntityRef;
use wgtk::app::db::AccountId;
use wgtk::script::Bytes;
use wgtk::struct_codec;

use crate::base::messenger::{
    self, ChatAction, ChatArgs, DEINIT_UNIT_CHAT, INIT_UNIT_CHAT, ON_UNIT_MESSAGE_BROADCAST,
};
use crate::base::garage::player::Player;
use crate::base::account::Account;

use super::{Prebattle, PrebattleType, unix_now};


/// How many messages a prebattle's chat keeps for those joining it, the client's
/// `UNIT_CHAT_HISTORY_ON_SERVER_MAX_LEN`.
const HISTORY_LEN: usize = 20;


struct_codec! {
    /// A prebattle's chat: its last messages.
    #[derive(Debug, Clone, Default)]
    pub struct PrebattleChat {
        /// Its last messages, oldest first.
        history: Vec<PrebattleChatMessage>,
    }
}

struct_codec! {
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
}

impl PrebattleChat {

    /// Set up the chat of a prebattle of this type for this account joining it, with the chat's
    /// history.
    pub fn init(&self, ctx: &mut Ctx<Prebattle>, account: EntityRef<Account>, prebattle_type: PrebattleType) {

        let history = self.history.iter().map(PrebattleChatMessage::history_entry).collect();
        let args = ChatArgs {
            int32Arg1: prebattle_type as i32,
            strArg1: messenger::compressed_history(history),
            ..ChatArgs::default()
        };

        ChatAction::new(INIT_UNIT_CHAT, 0, args).send_to_accounts(ctx, [account]);

    }

    /// Take down the chat for these accounts leaving the prebattle.
    pub fn deinit(ctx: &mut Ctx<impl Entity>, accounts: impl IntoIterator<Item = EntityRef<Account>>) {
        ChatAction::new(DEINIT_UNIT_CHAT, 0, ChatArgs::default()).send_to_accounts(ctx, accounts);
    }

    /// A message the player of a member sends, shown to the members of these accounts.
    pub fn broadcast(
        &mut self,
        ctx: &mut Ctx<Prebattle>,
        sender: &Player,
        text: String,
        accounts: impl IntoIterator<Item = EntityRef<Account>>,
    ) {

        let message = PrebattleChatMessage {
            sent: unix_now(),
            sender_id: sender.id,
            sender_name: sender.name.clone(),
            text,
        };
        let action = ChatAction::new(ON_UNIT_MESSAGE_BROADCAST, 0, message.broadcast_args());
        action.send_to_accounts(ctx, accounts);

        if self.history.len() == HISTORY_LEN {
            self.history.remove(0);
        }
        self.history.push(message);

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
    fn broadcast_args(&self) -> ChatArgs {
        ChatArgs {
            floatArg1: self.sent,
            int64Arg1: self.sender_id.0 as i64,
            strArg1: Bytes(self.text.as_bytes().to_vec()),
            strArg2: Bytes(self.sender_name.as_bytes().to_vec()),
            ..ChatArgs::default()
        }
    }

}
