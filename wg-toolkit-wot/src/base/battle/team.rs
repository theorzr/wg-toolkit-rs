//! A battle's two teams, see [`Team`].

use serde::{Deserialize, Serialize};

use wgtk::enum_codec;


enum_codec! {
    /// One of a battle's two teams, numbered as the clients know them: a vehicle's `team`
    /// in `vehiclesInfo`, the arena's `team1` and `team2` spawns, a battle's winner.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    pub enum Team {
        /// Team one.
        One = 1,
        /// Team two.
        Two = 2,
    }
}

impl Team {

    /// Both teams, team one first.
    pub const ALL: [Team; 2] = [Team::One, Team::Two];

    /// The team of this number, as the client sends it.
    pub fn from_wire(team: i64) -> Option<Self> {
        match team {
            1 => Some(Self::One),
            2 => Some(Self::Two),
            _ => None,
        }
    }

    /// The team it fights.
    pub fn enemy(self) -> Self {
        match self {
            Self::One => Self::Two,
            Self::Two => Self::One,
        }
    }

    /// Its index among a battle's teams, 0 for team one.
    pub fn index(self) -> usize {
        self as usize - 1
    }

}
