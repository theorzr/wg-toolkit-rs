//! The players, standing in for their stored accounts: each has the account id the
//! login app gives its name. They all have the same garage, see `Garage`.

use serde::{Deserialize, Serialize};


/// A client's player, standing in for its stored account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    /// Its account's id, its `databaseID`.
    pub id: u64,
    /// Its name, which it logs in with.
    pub name: String,
    /// The revision of the account's data, which each update brings to the next.
    pub revision: i64,
    /// Whether it may use the server's dev commands, `/debug` in a battle's chat: every
    /// player, for now.
    pub dev: bool,
}

impl Player {

    /// The player of this account id and name, its account's data at its first
    /// revision.
    pub fn new(id: u64, name: &str) -> Self {
        Self {
            id,
            name: name.to_string(),
            revision: 1,
            dev: true,
        }
    }

}
