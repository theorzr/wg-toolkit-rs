//! The `training` global: the list of the training prebattles of the cluster, and their
//! ids, each prebattle being a global of its own, see the `prebattle` module. What the
//! players ask of it goes to it as a [`TrainingCluster`], from base app to base app, the
//! least loaded one hosting it at the first call, see [`App::call_global`]:
//!
//! ```text
//!   player's base app                              training's base app
//!   Create, Join, List    ->    call_global  ->    Training
//!                                 "training"         creates a prebattle with the first
//!                                                    call to its global, forwards a join
//!   prebattle's base app
//!   Listed, Closed        ->    call_global  ->      its list kept up to date
//! ```
//!
//! It is told of the prebattles lost, see [`App::follow_global`]: they are no longer listed,
//! and one lost before it was ever listed couldn't be created, which its creator is told.
//!
//! A draining base app moves the global to another one with its list. If no other one takes
//! it, it keeps it, or drops it once its list is empty, the next call then hosting it again.
//!
//! [`TrainingCluster`]: crate::res::schema::TrainingCluster
//! [`App::call_global`]: wgtk::app::base::App::call_global
//! [`App::follow_global`]: wgtk::app::base::App::follow_global

mod request;

use std::collections::HashMap;
use std::io;

use rsa::rand_core::OsRng;
use rand::Rng;

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::EntityId;
use wgtk::db::AccountId;

use crate::base::garage::account;
use crate::res::schema;

use super::prebattle::{PrebattleListing, PrebattleType};

pub use request::TrainingRequests;


/// What the ids of the prebattles are below, drawn at random: a list hosted again
/// doesn't know those of the prebattles there already. Our choice, positive for the
/// client.
const MAX_PREBATTLE_ID: u32 = 0x4000_0000;


/// The training prebattles' list, on the base app hosting the global, see the module's
/// documentation.
#[derive(Debug, Default)]
pub struct Training {
    /// What the list shows of each prebattle, by id, as each tells it.
    listings: HashMap<EntityId, PrebattleListing>,
    /// The account id of the creator of each prebattle that didn't tell what the list shows of
    /// it yet, by the prebattle's id.
    creators: HashMap<EntityId, AccountId>,
}

impl Training {

    /// The list in this state, moved from the draining base app that hosted it.
    pub fn from_state(state: schema::TrainingState) -> Self {
        let mut training = Self::default();
        for listing in state.listings {
            training.listed(listing);
        }
        training
    }

    /// Its state, to move it to another base app.
    pub fn state(&self) -> schema::TrainingState {
        schema::TrainingState {
            listings: self.listings.values().cloned().collect(),
        }
    }

    /// Whether its list is empty.
    pub fn is_empty(&self) -> bool {
        self.listings.is_empty()
    }

    /// Whether some prebattles are being created, their creators to be told if they can't be.
    pub fn is_creating(&self) -> bool {
        !self.creators.is_empty()
    }

    /// The ids of the prebattles listed.
    pub fn ids(&self) -> Vec<EntityId> {
        self.listings.keys().copied().collect()
    }

    /// The random id of a prebattle that the player of this account id creates.
    pub fn create(&mut self, creator_id: AccountId) -> EntityId {
        let id = EntityId(OsRng.gen_range(1..MAX_PREBATTLE_ID));
        self.creators.insert(id, creator_id);
        id
    }

    /// Whether the prebattle of this id is listed.
    pub fn is_listed(&self, id: EntityId) -> bool {
        self.listings.contains_key(&id)
    }

    /// The list of the prebattles of the kind asked, `[prebattle type, sort key, idle
    /// only, first, last]`, compressed as the client reads it from its stream.
    pub fn list(&self, args: &[i32]) -> io::Result<Vec<u8>> {

        let prebattle_type = args.first().copied().unwrap_or_default();
        let wanted_type = PrebattleType::from_wire(prebattle_type.into());
        let entries = self.listings.values()
            .filter(|listing| Some(listing.prebattle_type) == wanted_type)
            .map(PrebattleListing::list_entry)
            .collect::<Vec<_>>();

        let list = PickleValue::Tuple(vec![
            PickleValue::from(prebattle_type),
            PickleValue::I64(entries.len() as i64),
            PickleValue::List(entries),
        ]);
        account::compress(&list)

    }

    /// What the list shows of a prebattle changed.
    pub fn listed(&mut self, listing: PrebattleListing) {
        self.creators.remove(&listing.id);
        self.listings.insert(listing.id, listing);
    }

    /// The prebattle of this id closed, or is lost. The account id of its creator, if it was
    /// still being created.
    pub fn closed(&mut self, id: EntityId) -> Option<AccountId> {
        self.listings.remove(&id);
        self.creators.remove(&id)
    }

}


#[cfg(test)]
mod tests {

    use wgtk::net::codec::SimpleCodec;

    use super::*;

    /// The creator of a prebattle is known until the prebattle is listed, and the list moves
    /// whole.
    #[test]
    fn listed_prebattles() {

        let mut training = Training::default();
        let refused = training.create(AccountId(4));
        let created = training.create(AccountId(5));
        training.listed(PrebattleListing {
            id: created,
            prebattle_type: PrebattleType::Training,
            opened: true,
            members: 1,
            creator_name: "Creator".to_string(),
            creator_id: AccountId(5),
            created: 1766533326.5,
            comment: String::new(),
            arena_type_id: 23,
            round_length: 900,
        });
        assert!(training.is_creating() && training.is_listed(created) && !training.is_listed(refused));
        assert_eq!(training.closed(refused), Some(AccountId(4)));
        assert!(!training.is_creating());

        let mut data = Vec::new();
        training.state().write(&mut data).unwrap();
        let mut moved = Training::from_state(schema::TrainingState::read(&mut &data[..]).unwrap());
        assert_eq!(moved.ids(), [created]);
        assert_eq!(moved.closed(created), None);
        assert!(moved.is_empty());

    }

}
