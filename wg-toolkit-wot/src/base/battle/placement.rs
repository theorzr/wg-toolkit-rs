//! What a battle is hosted from, as the state of its global `battle:<id>`, see
//! [`BattlePlacement`]: the base app starting it, the queue's or a prebattle's, places it
//! on the least loaded base app, which gathers its fighters as their own base apps
//! switch them there, see [`Gathering`].
//!
//! [`Gathering`]: super::Gathering

use std::collections::HashMap;
use std::io;

use serde::{Deserialize, Serialize};

use wgtk::res::fs::ResFilesystem;

use crate::game::item_defs::VehicleDef;
use crate::game::arena_defs::ArenaGameplay;
use crate::game::items::VehicleDescr;
use crate::base::invalid_data;

use super::{ArenaBonusType, ArenaGuiType, Lineup, LineupBot, Team};


/// A battle placed on a base app, as JSON in its global's state.
#[derive(Debug, Serialize, Deserialize)]
pub struct BattlePlacement {
    /// Its id, that of its global, see `GlobalName::Battle`.
    id: u32,
    /// The arena type id of its map.
    arena_type_id: i32,
    /// The gameplay it is of.
    gameplay: ArenaGameplay,
    /// Who fights it besides its fighters, and on which team.
    lineup: PlacedLineup,
    /// Its bonus type, as its clients know it.
    bonus_type: ArenaBonusType,
    /// How its clients show it.
    gui_type: ArenaGuiType,
    /// How many fighters are switched into it.
    fighters: usize,
}

/// A battle's lineup as it is placed, see [`Lineup`], its bots by their vehicle's
/// descriptor, their definitions read again by the base app hosting it.
#[derive(Debug, Serialize, Deserialize)]
enum PlacedLineup {
    /// A battle of the queue, see [`Lineup::Queue`].
    Queue,
    /// A battle of a prebattle, see [`Lineup::Prebattle`].
    Prebattle {
        /// Each player's team, by its account id.
        teams: HashMap<u64, Team>,
        /// Its bots.
        bots: Vec<PlacedBot>,
    },
}

/// A bot of a placed battle, see [`LineupBot`].
#[derive(Debug, Serialize, Deserialize)]
struct PlacedBot {
    /// Its team.
    team: Team,
    /// Its name, which the others see.
    name: String,
    /// Its vehicle's descriptor, with its modules.
    vehicle_descr: Vec<u8>,
}

impl BattlePlacement {

    /// The battle of this id, on the map of this arena type id, of this gameplay, with
    /// this lineup, of these bonus and GUI types, for this many fighters.
    pub fn new(
        id: u32,
        arena_type_id: i32,
        gameplay: ArenaGameplay,
        lineup: &Lineup,
        bonus_type: ArenaBonusType,
        gui_type: ArenaGuiType,
        fighters: usize,
    ) -> Self {

        let lineup = match lineup {
            Lineup::Queue => PlacedLineup::Queue,
            Lineup::Prebattle { teams, bots } => PlacedLineup::Prebattle {
                teams: teams.clone(),
                bots: bots.iter()
                    .map(|bot| PlacedBot {
                        team: bot.team,
                        name: bot.name.clone(),
                        vehicle_descr: bot.vehicle_descr.clone(),
                    })
                    .collect(),
            },
        };

        Self {
            id,
            arena_type_id,
            gameplay,
            lineup,
            bonus_type,
            gui_type,
            fighters,
        }

    }

    /// Read a placement from the state of a `GlobalHost`.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid battle placement: {e}")))
    }

    /// Its bytes, as a `GlobalPlace` carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a battle placement is always written")
    }

    /// Its id.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// The arena type id of its map.
    pub fn arena_type_id(&self) -> i32 {
        self.arena_type_id
    }

    /// The gameplay it is of.
    pub fn gameplay(&self) -> ArenaGameplay {
        self.gameplay
    }

    /// Its lineup, its bots' vehicles read from these resources.
    pub fn lineup(&self, fs: &ResFilesystem) -> io::Result<Lineup> {
        match &self.lineup {
            PlacedLineup::Queue => Ok(Lineup::Queue),
            PlacedLineup::Prebattle { teams, bots } => {
                let bots = bots.iter()
                    .map(|bot| bot.lineup_bot(fs))
                    .collect::<io::Result<Vec<_>>>()?;
                Ok(Lineup::Prebattle { teams: teams.clone(), bots })
            }
        }
    }

    /// Its bonus type.
    pub fn bonus_type(&self) -> ArenaBonusType {
        self.bonus_type
    }

    /// How its clients show it.
    pub fn gui_type(&self) -> ArenaGuiType {
        self.gui_type
    }

    /// How many fighters are switched into it.
    pub fn fighters(&self) -> usize {
        self.fighters
    }

}

impl PlacedBot {

    /// The bot of a lineup, its vehicle read from these resources.
    fn lineup_bot(&self, fs: &ResFilesystem) -> io::Result<LineupBot> {

        let decoded = VehicleDescr::decode(&self.vehicle_descr)
            .map_err(|e| invalid_data(&format!("Invalid bot vehicle: {e}")))?;
        let vehicle_def = VehicleDef::load_by_id(fs, decoded.nation, decoded.type_id)?;

        Ok(LineupBot {
            team: self.team,
            name: self.name.clone(),
            vehicle_def,
            vehicle_descr: self.vehicle_descr.clone(),
        })

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A placement reads back as it was written.
    #[test]
    fn placements_round_trip() {

        let lineup = Lineup::Prebattle { teams: HashMap::from([(7, Team::Two)]), bots: Vec::new() };
        let placement = BattlePlacement::new(
            3,
            42,
            ArenaGameplay::Ctf,
            &lineup,
            ArenaBonusType::Training,
            ArenaGuiType::Training,
            1,
        );

        let read = BattlePlacement::from_bytes(&placement.to_bytes()).unwrap();
        assert_eq!(read.id(), 3);
        assert_eq!(read.arena_type_id(), 42);
        assert_eq!(read.fighters(), 1);
        assert!(matches!(read.lineup, PlacedLineup::Prebattle { ref teams, .. } if teams[&7] == Team::Two));

    }

}
