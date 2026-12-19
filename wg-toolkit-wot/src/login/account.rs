//! The accounts' ids, standing in for stored accounts: each name logging in has an
//! account id of its own, given by the login app at its first login and kept until the
//! login app stops. Base apps get it with each client they host, so that a player keeps
//! its id from one base app to another.

use std::collections::HashMap;


/// The account ids given to names, see the module's documentation.
#[derive(Debug, Default)]
pub struct AccountIds {
    ids: HashMap<String, u64>,
}

impl AccountIds {

    /// The account id of a player of this name logging in, given now if it is its first
    /// login: from 1, as 0 is no account.
    pub fn id(&mut self, name: &str) -> u64 {
        let next = self.ids.len() as u64 + 1;
        *self.ids.entry(name.to_string()).or_insert(next)
    }

}
