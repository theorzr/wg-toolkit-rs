//! The players, standing in for their stored accounts: each has the account id the
//! login app gives its name. They all have the same garage, see `Garage`.

use serde::{Deserialize, Serialize};

use super::role::PlayerRole;


/// A client's player, standing in for its stored account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    /// Its account's id, its `databaseID`.
    pub id: u64,
    /// Its name, which it logs in with.
    pub name: String,
    /// The revision of the account's data, which each update brings to the next.
    pub revision: i64,
    /// Its role, which says the chat commands it may use.
    pub role: PlayerRole,
}

impl Player {

    /// The player of this account id, name and role, its account's data at its first
    /// revision.
    pub fn new(id: u64, name: &str, role: PlayerRole) -> Self {
        Self {
            id,
            name: name.to_string(),
            revision: 1,
            role,
        }
    }

}
