//! The `training` global: the list of the training prebattles of the cluster, and their
//! ids, each prebattle being a global of its own, see the `prebattle` module. What the
//! players ask of it goes to it as a [`TrainingCall`], through the hub, which
//! hosts it on its least loaded base app at the first call:
//!
//! ```text
//!   player's base app           hub                training's base app
//!   Create, Join, List    ->    Call         ->    Training
//!                                 "training"         creates a prebattle by placing
//!                                                    its global, forwards a join
//!   prebattle's base app
//!   Listed, Closed        ->    Call         ->      its list kept up to date
//! ```
//!
//! A draining base app moves the global to another one with its list. If no other one takes
//! it, it keeps it, or drops it once its list is empty, the next call then hosting it again.

mod call;
mod request;

use std::collections::HashMap;
use std::io;

use rsa::rand_core::OsRng;
use serde::{Deserialize, Serialize};
use rand::Rng;

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::EntityId;

use crate::base::garage::player::Player;
use crate::base::garage::account;
use crate::base::invalid_data;

use super::prebattle::{PrebattleListing, PrebattleSettings, PrebattleSetup, PrebattleType};

pub use request::TrainingRequests;
pub use call::TrainingCall;


/// What the ids of the prebattles are below, drawn at random: a list hosted again
/// doesn't know those of the prebattles there already. Our choice, positive for the
/// client.
const MAX_PREBATTLE_ID: u32 = 0x4000_0000;


/// The training prebattles' list, on the base app hosting the global, see the module's
/// documentation.
#[derive(Debug, Serialize, Deserialize)]
pub struct Training {
    /// What the list shows of each prebattle, by id, as each tells it.
    listings: HashMap<EntityId, PrebattleListing>,
}

impl Training {

    /// The global with an empty list.
    pub fn new() -> Self {
        Self {
            listings: HashMap::new(),
        }
    }

    /// Read the global from its state: empty when a call has it hosted, else its list,
    /// moved from the draining base app that hosted it.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        if data.is_empty() {
            Ok(Self::new())
        } else {
            serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid training state: {e}")))
        }
    }

    /// Its bytes, as its global's state.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a training state is always written")
    }

    /// Whether its list is empty.
    pub fn is_empty(&self) -> bool {
        self.listings.is_empty()
    }

    /// The setup of the training prebattle the player creates with these settings, of
    /// a random id, its global to be placed from it.
    pub fn create(&self, player: Player, settings: PrebattleSettings) -> PrebattleSetup {
        let id = EntityId(OsRng.gen_range(1..MAX_PREBATTLE_ID));
        PrebattleSetup::new(id, PrebattleType::Training, settings, player)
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
            .filter(|listing| Some(listing.prebattle_type()) == wanted_type)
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
        self.listings.insert(listing.id(), listing);
    }

    /// The prebattle of this id closed, or couldn't be placed.
    pub fn closed(&mut self, id: EntityId) {
        self.listings.remove(&id);
    }

}
