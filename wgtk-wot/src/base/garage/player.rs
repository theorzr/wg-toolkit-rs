//! The players, as the login app hands them over from their accounts. Each has its
//! own garage, see `Garage`.

use wgtk::app::db::{AccountId, AccountPermissions};
use wgtk::struct_codec;


struct_codec! {
    /// A client's player.
    #[derive(Debug, Clone)]
    pub struct Player {
        /// Its account's id, its `databaseID`.
        pub id: AccountId,
        /// Its account's name, which it logs in with.
        pub name: String,
        /// The revision of the account's data, which each update brings to the next.
        pub revision: i64,
        /// Its permissions, which say the chat commands it may use.
        pub permissions: AccountPermissions,
    }
}

impl Player {

    /// The player of this account id, name and permissions, its account's data at its first
    /// revision.
    pub fn new(id: AccountId, name: &str, permissions: AccountPermissions) -> Self {
        Self {
            id,
            name: name.to_string(),
            revision: 1,
            permissions,
        }
    }

}
