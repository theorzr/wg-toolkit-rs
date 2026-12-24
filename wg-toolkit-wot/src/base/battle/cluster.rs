//! What a battle's global, `battle:<id>`, is told by the base apps, see [`entity_schema!`]. It has
//! no state there: a battle ends where it started, its fighters being there.

use wgtk::entity_schema;

use crate::base::global::GlobalName;

use super::BattlePlacement;


entity_schema! {
    pub Battle {
        cluster {
            /// It is created, to gather its fighters. It is its only call. What launched it is told
            /// whether its fighters may come.
            fn create(
                /// The global that launched it, the random queue or a prebattle.
                starter: GlobalName,
                /// What it is.
                placement: BattlePlacement,
            );
        }
    }
}
