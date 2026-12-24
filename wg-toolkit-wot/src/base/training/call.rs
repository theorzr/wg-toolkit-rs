//! What the `training` global is sent, as JSON: the calls of the players' base apps, and
//! of the prebattles' globals, see [`TrainingCall`].

use std::io;

use serde::{Deserialize, Serialize};

use wgtk::app::entity::EntityId;
use wgtk::db::AccountId;

use crate::base::prebattle::{PrebattleListing, PrebattleSettings};
use crate::base::garage::player::Player;
use crate::base::invalid_data;


/// A call to the `training` global, written as JSON in a `Call`.
#[derive(Debug, Serialize, Deserialize)]
pub enum TrainingCall {
    /// The player creates a prebattle with these settings, from its base app, which had
    /// it leave its prebattle first.
    Create {
        /// The player.
        player: Player,
        /// The prebattle's settings.
        settings: PrebattleSettings,
    },
    /// The player joins the prebattle of this id, from its base app, which had it leave
    /// its prebattle first.
    Join {
        /// The player.
        player: Player,
        /// The prebattle's id.
        prebattle: EntityId,
    },
    /// The player of this account id asks the list, from its base app.
    List {
        /// The player's account id.
        account_id: AccountId,
        /// The id of the request the list answers, streamed.
        request_id: i16,
        /// What it asks, `[prebattle type, sort key, idle only, first, last]`.
        args: Vec<i32>,
    },
    /// What the list shows of a prebattle, from its global after it changed.
    Listed(PrebattleListing),
    /// The prebattle of this id closed, from its global.
    Closed {
        /// The prebattle's id.
        prebattle: EntityId,
    },
}

impl TrainingCall {

    /// Read a call from the data of a `Call`.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid call to the training global: {e}")))
    }

    /// Its bytes, as a `Call` carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a training call is always written")
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A call reads back as it was written, a prebattle's id included.
    #[test]
    fn calls_round_trip() {
        let call = TrainingCall::Closed { prebattle: EntityId(12) };
        let read = TrainingCall::from_bytes(&call.to_bytes()).unwrap();
        assert!(matches!(read, TrainingCall::Closed { prebattle: EntityId(12) }));
    }

}
