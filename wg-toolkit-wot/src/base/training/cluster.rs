//! What the base apps tell each other of the `training` global, see
//! [`entity_schema!`].

use wgtk::app::entity::EntityId;
use wgtk::entity_schema;
use wgtk::db::AccountId;

use crate::base::prebattle::{PrebattleListing, PrebattleSettings};
use crate::base::garage::player::Player;


entity_schema! {
    pub Training {
        cluster {
            /// A player creates a prebattle, out of any other.
            fn create(
                /// The player.
                player: Player,
                /// The prebattle's settings.
                settings: PrebattleSettings,
            );
            /// A player joins a prebattle, out of any other.
            fn join(
                /// The player.
                player: Player,
                /// The prebattle's id.
                prebattle: EntityId,
            );
            /// A player asks the list, streamed to its account.
            fn list(
                /// The player's account id.
                account_id: AccountId,
                /// The id of the request the list answers.
                request_id: i16,
                /// What it asks, `[prebattle type, sort key, idle only, first, last]`.
                args: Vec<i32>,
            );
            /// A prebattle tells what the list shows of it, after it changed.
            fn listed(
                /// What the list shows of it.
                listing: PrebattleListing,
            );
            /// A prebattle closed.
            fn closed(
                /// The prebattle's id.
                prebattle: EntityId,
            );
            /// What the list shows of each prebattle.
            listings: Vec<PrebattleListing>,
        }
    }
}
