//! What a prebattle's global, `prebattle:<id>`, is told by the base apps, see
//! [`entity_schema!`]. It has no state there: it is moved as the [`Prebattle`] it is.
//!
//! [`Prebattle`]: super::Prebattle

use wgtk::entity_schema;
use wgtk::db::AccountId;

use crate::base::garage::player::Player;

use super::{PrebattleCommand, PrebattleSettings, PrebattleType};


entity_schema! {
    pub Prebattle {
        cluster {
            /// It is created, by the `training` global. It is its first call, the only one that
            /// starts it.
            fn create(
                /// Its kind.
                prebattle_type: PrebattleType,
                /// What its creator chose for it.
                settings: PrebattleSettings,
                /// Its creator's player.
                creator: Player,
            );
            /// A player joins it.
            fn join(
                /// The player.
                player: Player,
            );
            /// A player leaves it.
            fn leave(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A player gives a command on it.
            fn command(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the request it answers.
                request_id: i16,
                /// The command.
                command: PrebattleCommand,
            );
            /// A player writes in its chat.
            fn chat(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the chat request it answers.
                request_id: u16,
                /// The message's text.
                text: String,
            );
            /// A player came back from its battle, on its account.
            fn back(
                /// The player's account id.
                account_id: AccountId,
            );
            /// The client of a player is gone, from its garage or the prebattle's battle.
            fn gone(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A battle it launched is ready for its fighters, or can't be hosted.
            fn battle_placed(
                /// The battle's id.
                battle: u32,
                /// Whether it is ready.
                placed: bool,
            );
        }
    }
}
