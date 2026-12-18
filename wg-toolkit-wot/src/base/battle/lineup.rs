//! Who fights a battle, see [`Lineup`].

use std::collections::HashMap;

use crate::game::item_defs::VehicleDef;

use super::{BattleOptions, Team};


/// Who fights a battle besides its clients, and which team each of them is on.
#[derive(Debug)]
pub enum Lineup {
    /// A battle of the queue: its clients on either team in turn, or on the first until
    /// it is full, as the options say, and bots filling both teams to the options' size.
    Queue,
    /// A battle of a prebattle: its clients each on their player's team, and its bots
    /// only.
    Prebattle {
        /// Each player's team, by its account id.
        teams: HashMap<u64, Team>,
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
    pub fn team(&self, index: usize, player_id: u64, options: &BattleOptions) -> Team {
        match self {
            Self::Queue => {
                let side = if options.same_team { usize::from(index as u32 >= options.team_size) } else { index % 2 };
                Team::ALL[side]
            }
            Self::Prebattle { teams, .. } => teams.get(&player_id).copied().unwrap_or(Team::One),
        }
    }

    /// Its bots, once its clients are on their teams, this many on each. The queue's
    /// fill each team to the options' size, team one's first, driving the options'
    /// vehicles in turn, or else this one: the first client's, with its descriptor.
    pub fn into_bots(
        self,
        team_sizes: [u32; 2],
        options: &BattleOptions,
        own: Option<(&VehicleDef, &[u8])>,
    ) -> Vec<LineupBot> {
        match self {
            Self::Queue => Team::ALL.into_iter()
                .flat_map(|team| (team_sizes[team.index()]..options.team_size).map(move |_| team))
                .enumerate()
                .map(|(index, team)| {
                    let (vehicle_def, vehicle_descr) = match own {
                        Some((own_def, own_descr)) => (own_def.clone(), own_descr.to_vec()),
                        None => {
                            let vehicle_def = &options.bot_vehicle_defs[index % options.bot_vehicle_defs.len()];
                            (vehicle_def.clone(), vehicle_def.descr.encode())
                        }
                    };
                    LineupBot {
                        team,
                        name: format!("Bot {}", index + 1),
                        vehicle_def,
                        vehicle_descr,
                    }
                })
                .collect(),
            Self::Prebattle { bots, .. } => bots,
        }
    }

}
