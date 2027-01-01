//! Who fights a battle, see [`Lineup`].

use std::io;

use tracing::warn;

use wgtk::app::entity::EntityRef;
use wgtk::res::fs::ResFilesystem;
use wgtk::struct_codec;

use crate::base::garage::account::CrewedVehicle;
use crate::res::item_descr::VehicleDescr;
use crate::base::garage::player::Player;
use crate::res::item_def::VehicleDef;
use crate::base::account::Account;
use crate::base::invalid_data;

use super::loadout::VehicleLoadout;
use super::Team;


/// Who fights a battle, its vehicles read.
#[derive(Debug)]
pub struct Lineup {
    /// Its players.
    pub players: Vec<LineupPlayer>,
    /// The accounts of its players whose vehicle couldn't be read, who don't fight it.
    pub refused: Vec<EntityRef<Account>>,
    /// Its bots.
    pub bots: Vec<LineupBot>,
}

/// A player to fight a battle.
#[derive(Debug)]
pub struct LineupPlayer {
    /// Its account.
    pub account: EntityRef<Account>,
    /// Who it is: the name and id the others see.
    pub player: Player,
    /// Its team.
    pub team: Team,
    /// Its vehicle.
    pub loadout: VehicleLoadout,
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

    /// The lineup of this data, its vehicles read from these resources.
    pub fn load(data: LineupData, fs: &ResFilesystem) -> io::Result<Self> {

        let mut players = Vec::new();
        let mut refused = Vec::new();
        for player in data.players {
            match VehicleLoadout::of_garage(&player.vehicle, fs) {
                Ok(loadout) => players.push(LineupPlayer {
                    account: player.account,
                    player: player.player,
                    team: player.team,
                    loadout,
                }),
                Err(e) => {
                    warn!(account = %player.account, "Failed to read the vehicle of a player: {e}");
                    refused.push(player.account);
                }
            }
        }

        let bots = data.bots.into_iter()
            .map(|bot| LineupBot::load(bot, fs))
            .collect::<io::Result<Vec<_>>>()?;

        Ok(Self { players, refused, bots })

    }

}

impl LineupBot {

    /// The bot of this data, its vehicle read from these resources.
    fn load(data: LineupBotData, fs: &ResFilesystem) -> io::Result<Self> {

        let decoded = VehicleDescr::decode(&data.vehicle_descr)
            .map_err(|e| invalid_data(&format!("Invalid bot vehicle: {e}")))?;
        let vehicle_def = VehicleDef::load_by_id(fs, decoded.nation, decoded.type_id)?;

        Ok(Self {
            team: data.team,
            name: data.name,
            vehicle_def,
            vehicle_descr: data.vehicle_descr,
        })

    }

}

struct_codec! {
    /// Who fights a battle, as whoever creates it says: its base app reads their vehicles' definitions
    /// itself, see [`Lineup::load`].
    #[derive(Debug)]
    pub struct LineupData {
        /// Its players.
        pub players: Vec<LineupPlayerData>,
        /// Its bots.
        pub bots: Vec<LineupBotData>,
    }
}

struct_codec! {
    /// A player to fight a battle, see [`LineupData`].
    #[derive(Debug)]
    pub struct LineupPlayerData {
        /// Its account.
        pub account: EntityRef<Account>,
        /// Who it is.
        pub player: Player,
        /// Its team.
        pub team: Team,
        /// Its vehicle, as its account gave it.
        pub vehicle: CrewedVehicle,
    }
}

struct_codec! {
    /// A bot to fight a battle, see [`LineupData`].
    #[derive(Debug)]
    pub struct LineupBotData {
        /// Its team.
        pub team: Team,
        /// Its name, which the others see.
        pub name: String,
        /// Its vehicle's descriptor, with its modules.
        pub vehicle_descr: Vec<u8>,
    }
}
