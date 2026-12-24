//! Who fights a battle, see [`Lineup`].

use std::collections::HashMap;
use std::io;

use wgtk::res::fs::ResFilesystem;
use wgtk::db::AccountId;

use crate::res::item_descr::VehicleDescr;
use crate::res::item_def::VehicleDef;
use crate::base::invalid_data;
use crate::res::schema;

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

    /// The lineup of a battle placed here, its bots' vehicles read from these resources.
    pub fn of_placed(lineup: &schema::PlacedLineup, fs: &ResFilesystem) -> io::Result<Self> {
        match lineup {
            schema::PlacedLineup::Queue => Ok(Self::Queue),
            schema::PlacedLineup::Prebattle { teams, bots } => {
                let bots = bots.iter()
                    .map(|bot| LineupBot::of_placed(bot, fs))
                    .collect::<io::Result<Vec<_>>>()?;
                Ok(Self::Prebattle { teams: teams.clone(), bots })
            }
        }
    }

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

impl LineupBot {

    /// The bot of a battle placed here, its vehicle read from these resources.
    fn of_placed(bot: &schema::PlacedBot, fs: &ResFilesystem) -> io::Result<Self> {

        let decoded = VehicleDescr::decode(&bot.vehicle_descr)
            .map_err(|e| invalid_data(&format!("Invalid bot vehicle: {e}")))?;
        let vehicle_def = VehicleDef::load_by_id(fs, decoded.nation, decoded.type_id)?;

        Ok(Self {
            team: bot.team,
            name: bot.name.clone(),
            vehicle_def,
            vehicle_descr: bot.vehicle_descr.clone(),
        })

    }

}
