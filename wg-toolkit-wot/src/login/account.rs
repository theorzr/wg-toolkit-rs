//! The accounts' ids, standing in for stored accounts: the id of a player's account comes
//! from its name, so that every login app of a cluster gives it the same, and gives it
//! again once started again. Base apps get it with each client they host, so that a player
//! keeps its id from one base app to another.

/// How many account ids there are: base apps give each account an entity id of its own
/// from it, in a range this long, see `FIRST_ACCOUNT_ENTITY_ID`.
const ACCOUNT_IDS: u32 = 0x3F00_0000;


/// The account id of the player of this name, from 1, as 0 is no account.
pub fn account_id(name: &str) -> u64 {
    u64::from(crc32fast::hash(name.as_bytes()) % (ACCOUNT_IDS - 1)) + 1
}


#[cfg(test)]
mod tests {

    use super::*;

    /// A name keeps its id, others having theirs.
    #[test]
    fn ids_of_names() {
        assert_eq!(account_id("theo"), account_id("theo"));
        assert_ne!(account_id("theo"), account_id("Player"));
        assert!((1..u64::from(ACCOUNT_IDS)).contains(&account_id("")));
    }

}
