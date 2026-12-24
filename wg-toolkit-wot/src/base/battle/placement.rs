//! What a battle is created from, by the first call to its global `battle:<id>`, see
//! [`BattlePlacement`]: the base app launching it, a queue's or a prebattle's, places it
//! on the least loaded base app, which gathers its fighters as their own base apps
//! switch them there, see [`Gathering`].
//!
//! [`Gathering`]: super::Gathering

use std::collections::HashMap;
use std::io;

use wgtk::{enum_codec, struct_codec};
use wgtk::res::fs::ResFilesystem;
use wgtk::db::AccountId;

use crate::game::arena_def::ArenaGameplay;
use crate::game::item_descr::VehicleDescr;
use crate::game::item_def::VehicleDef;
use crate::base::invalid_data;

use super::{ArenaBonusType, ArenaGuiType, Lineup, LineupBot, Team};


struct_codec! {
    /// A battle placed on a base app, by the first call to its global, see [`BattleCluster`].
    ///
    /// [`BattleCluster`]: super::cluster::BattleCluster
    #[derive(Debug)]
    pub struct BattlePlacement {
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
        fighters: u32,
    }
}

enum_codec! {
    /// A battle's lineup as it is placed, see [`Lineup`], its bots by their vehicle's
    /// descriptor, their definitions read again by the base app hosting it.
    #[derive(Debug)]
    pub enum PlacedLineup {
        /// A battle of a queue, see [`Lineup::Queue`].
        Queue,
        /// A battle of a prebattle, see [`Lineup::Prebattle`].
        Prebattle {
            /// Each player's team, by its account id.
            teams: HashMap<AccountId, Team>,
            /// Its bots.
            bots: Vec<PlacedBot>,
        },
    }
}

struct_codec! {
    /// A bot of a placed battle, see [`LineupBot`].
    #[derive(Debug)]
    pub struct PlacedBot {
        /// Its team.
        pub team: Team,
        /// Its name, which the others see.
        pub name: String,
        /// Its vehicle's descriptor, with its modules.
        pub vehicle_descr: Vec<u8>,
    }
}

impl BattlePlacement {

    /// A battle on the map of this arena type id, of this gameplay, with
    /// this lineup, of these bonus and GUI types, for this many fighters.
    pub fn new(
        arena_type_id: i32,
        gameplay: ArenaGameplay,
        lineup: PlacedLineup,
        bonus_type: ArenaBonusType,
        gui_type: ArenaGuiType,
        fighters: u32,
    ) -> Self {
        Self {
            arena_type_id,
            gameplay,
            lineup,
            bonus_type,
            gui_type,
            fighters,
        }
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
    pub fn fighters(&self) -> u32 {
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

    use wgtk::net::codec::SimpleCodec;

    use super::*;

    /// A placement reads back as it was written.
    #[test]
    fn placements_round_trip() {

        let lineup = PlacedLineup::Prebattle { teams: HashMap::from([(AccountId(7), Team::Two)]), bots: Vec::new() };
        let placement = BattlePlacement::new(
            42,
            ArenaGameplay::Ctf,
            lineup,
            ArenaBonusType::Training,
            ArenaGuiType::Training,
            1,
        );

        let mut data = Vec::new();
        placement.write(&mut data).unwrap();
        let read = BattlePlacement::read(&mut &data[..]).unwrap();
        assert_eq!(read.arena_type_id(), 42);
        assert_eq!(read.fighters(), 1);
        assert!(matches!(read.lineup, PlacedLineup::Prebattle { ref teams, .. } if teams[&AccountId(7)] == Team::Two));

    }

}
