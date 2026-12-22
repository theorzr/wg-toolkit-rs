//! The `training` global: the list of the training prebattles of the cluster, and their
//! ids, each prebattle being a global of its own, see the `prebattle` module. What the
//! players ask of it goes to it as a [`TrainingCall`], through the login app, which
//! hosts it on its least loaded base app at the first call:
//!
//! ```text
//!   player's base app           login app          training's base app
//!   Create, Join, List    ->    GlobalCall   ->    Training
//!                                 "training"         creates a prebattle by placing
//!                                                    its global, forwards a join
//!   prebattle's base app
//!   Listed, Closed        ->    GlobalCall   ->      its list kept up to date
//! ```
//!
//! A draining base app keeps the global until the list is empty, then drops it, and
//! the next call hosts it again.

mod call;
mod request;

use std::collections::HashMap;
use std::io;

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::EntityId;

use crate::base::garage::player::Player;
use crate::base::garage::account;

use super::prebattle::{PrebattleListing, PrebattleSettings, PrebattleSetup, PrebattleType};

pub use request::TrainingRequests;
pub use call::TrainingCall;


/// The training prebattles' list, on the base app hosting the global, see the module's
/// documentation.
#[derive(Debug)]
pub struct Training {
    /// What the list shows of each prebattle, by id, as each tells it.
    listings: HashMap<EntityId, PrebattleListing>,
    /// The id of the next prebattle.
    next_prebattle: u32,
    /// The account ids of the creators of the prebattles it asked the login app to
    /// place, by the id of the request waiting for a reply.
    placements: HashMap<u32, u64>,
}

impl Training {

    /// The global with an empty list.
    pub fn new() -> Self {
        Self {
            listings: HashMap::new(),
            next_prebattle: 1,
            placements: HashMap::new(),
        }
    }

    /// Whether it lists no prebattle and places none.
    pub fn is_empty(&self) -> bool {
        self.listings.is_empty() && self.placements.is_empty()
    }

    /// The setup of the training prebattle the player creates with these settings, of
    /// the next id, its global to be placed from it.
    pub fn create(&mut self, player: Player, settings: PrebattleSettings) -> PrebattleSetup {
        let id = EntityId(self.next_prebattle);
        self.next_prebattle += 1;
        PrebattleSetup::new(id, PrebattleType::Training, settings, player)
    }

    /// It asked the login app to place the prebattle of this creator, as the request of
    /// this id.
    pub fn add_placement(&mut self, request_id: u32, creator_id: u64) {
        self.placements.insert(request_id, creator_id);
    }

    /// Take out the account id of the creator of the prebattle placed as the request of
    /// this id, if any.
    pub fn take_placement(&mut self, request_id: u32) -> Option<u64> {
        self.placements.remove(&request_id)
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
