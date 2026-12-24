//! What a prebattle's global, `prebattle:<id>`, is sent, as JSON: the state it is hosted
//! from, see [`PrebattleState`], and the calls of its players' base apps, see
//! [`PrebattleCall`].

use std::io;

use serde::{Deserialize, Serialize};

use wgtk::app::entity::EntityId;
use wgtk::db::AccountId;

use crate::base::garage::player::Player;
use crate::base::invalid_data;

use super::{Prebattle, PrebattleCommand, PrebattleSettings, PrebattleType};


/// What a prebattle's global is hosted from.
#[derive(Debug, Serialize, Deserialize)]
pub enum PrebattleState {
    /// The setup of a new prebattle, placed by the `training` global.
    Setup(PrebattleSetup),
    /// A whole prebattle, moved from the draining base app that hosted it.
    Moved(Prebattle),
}

/// What a prebattle is created from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrebattleSetup {
    /// Its id, the client's prebattle id.
    id: EntityId,
    /// Its kind.
    prebattle_type: PrebattleType,
    /// What its creator chose for it.
    settings: PrebattleSettings,
    /// Its creator's player.
    creator: Player,
}

/// A call to a prebattle's global from the base app of one of its players.
#[derive(Debug, Serialize, Deserialize)]
pub enum PrebattleCall {
    /// The player joins it, see `Prebattle::join`.
    Join {
        /// The player.
        player: Player,
    },
    /// The player of this account id leaves it.
    Leave {
        /// The player's account id.
        account_id: AccountId,
    },
    /// A command of the player of this account id on it.
    Command {
        /// The player's account id.
        account_id: AccountId,
        /// The id of the request it answers.
        request_id: i16,
        /// The command.
        command: PrebattleCommand,
    },
    /// A message of the player of this account id in its chat.
    Chat {
        /// The player's account id.
        account_id: AccountId,
        /// The id of the chat request it answers.
        request_id: u16,
        /// The message's text.
        text: String,
    },
    /// The player of this account id came back from its battle, on its account.
    Back {
        /// The player's account id.
        account_id: AccountId,
    },
    /// The client of the player of this account id is gone, from its garage or the
    /// prebattle's battle.
    Gone {
        /// The player's account id.
        account_id: AccountId,
    },
}

impl PrebattleState {

    /// The id of its prebattle.
    pub fn id(&self) -> EntityId {
        match self {
            Self::Setup(setup) => setup.id,
            Self::Moved(prebattle) => prebattle.id,
        }
    }

    /// Read a prebattle's state from its global's.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid prebattle state: {e}")))
    }

    /// Its bytes, as its global's state.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a prebattle state is always written")
    }

}

impl PrebattleSetup {

    /// The setup of a prebattle of this id and kind that a player creates, with the
    /// settings it chose.
    pub fn new(id: EntityId, prebattle_type: PrebattleType, settings: PrebattleSettings, creator: Player) -> Self {
        Self { id, prebattle_type, settings, creator }
    }

    /// Its id.
    pub fn id(&self) -> EntityId {
        self.id
    }

    /// Its kind.
    pub fn prebattle_type(&self) -> PrebattleType {
        self.prebattle_type
    }

    /// What its creator chose for it.
    pub fn settings(&self) -> &PrebattleSettings {
        &self.settings
    }

    /// Its creator's player.
    pub fn creator(&self) -> &Player {
        &self.creator
    }

}

impl PrebattleCall {

    /// Read a call from the data of a `Call`.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid call to a prebattle: {e}")))
    }

    /// Its bytes, as a `Call` carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a prebattle call is always written")
    }

}


#[cfg(test)]
mod tests {

    use crate::base::battle::Team;

    use super::*;

    /// A call reads back as it was written, a member's id included.
    #[test]
    fn calls_round_trip() {

        let call = PrebattleCall::Command {
            account_id: AccountId(4),
            request_id: 9,
            command: PrebattleCommand::Kick { member: EntityId(0x4000_0004) },
        };
        let read = PrebattleCall::from_bytes(&call.to_bytes()).unwrap();
        assert!(matches!(
            read,
            PrebattleCall::Command { account_id: AccountId(4), request_id: 9, command: PrebattleCommand::Kick { member: EntityId(0x4000_0004) } }
        ));

        let call = PrebattleCall::Command {
            account_id: AccountId(4),
            request_id: 10,
            command: PrebattleCommand::TeamReady { team: Team::Two },
        };
        let read = PrebattleCall::from_bytes(&call.to_bytes()).unwrap();
        assert!(matches!(read, PrebattleCall::Command { command: PrebattleCommand::TeamReady { team: Team::Two }, .. }));

    }

}
