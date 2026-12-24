//! Who fights a battle, see [`Lineup`].

use std::collections::HashMap;

use wgtk::db::AccountId;

use crate::game::item_def::VehicleDef;

use super::Team;


/// Who fights a battle besides its clients, and which team each of them is on.
#[derive(Debug)]
pub enum Lineup {
    /// A battle of a queue: its clients on either team in turn, and no bots.
    Queue,
    /// A battle of a prebattle: its clients each on their player's team, and its bots
    /// only.
    Prebattle {
        /// Each player's team, by its account id.
        teams: HashMap<AccountId, Team>,
        /// Its bots.
        bots: Vec<LineupBot>,
    },
}

/// A bot to fight a battle.
#[derive(Debug)]
pub struct LineupBot {
    /// Its team.
    pub team: Team,
    /// Its name, which the others see.
    pub name: String,
    /// Its vehicle.
    pub vehicle_def: VehicleDef,
    /// Its vehicle's descriptor, with its modules.
    pub vehicle_descr: Vec<u8>,
}

impl Lineup {

    /// The team of a client entering the battle, the given one to enter, of this
    /// player's account id.
    pub fn team(&self, index: usize, player_id: AccountId) -> Team {
        match self {
            Self::Queue => Team::ALL[index % 2],
            Self::Prebattle { teams, .. } => teams.get(&player_id).copied().unwrap_or(Team::One),
        }
    }

    /// Its bots.
    pub fn into_bots(self) -> Vec<LineupBot> {
        match self {
            Self::Queue => Vec::new(),
            Self::Prebattle { bots, .. } => bots,
        }
    }

}
