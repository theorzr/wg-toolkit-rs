//! The training list: the training prebattles of the cluster, see [`Training`]. It is a global
//! entity, on the least loaded base app when it is first called. Each prebattle is an entity of its
//! own, which it creates and finds for the players:
//!
//! ```text
//!   Account                             Training                      Prebattle
//!   ctx.call(training,
//!     CREATE_PREBATTLE)            ->   ctx.create_anywhere(…)   ->   from_data
//!     or FIND_PREBATTLE(id)        ->   finds it by its id
//!   watches it, then joins it      <-   ctx.call(account, PREBATTLE_CREATED)
//!     ctx.call(prebattle, JOIN)                                  ->   join
//!   its list, streamed             <-   LIST
//!                                       listed                   <-   ctx.call(training, LISTED)
//! ```
//!
//! It watches those it lists: once gone, they no longer are. It ends as its base app drains: the
//! prebattles, watching it, tell the new one, made on another base app, what it shows of them.

use std::collections::HashMap;
use std::io;

use tracing::info;

use wgtk::app::entity::{ClusterMethod, EntityId, EntityRef, Method};
use wgtk::app::base::{Ctx, Entity, Registration};
use wgtk::pickle::Value as PickleValue;

use super::prebattle::{
    Prebattle, PrebattleData, PrebattleJoinFailure, PrebattleListing, PrebattleSettings, PrebattleType,
};
use super::garage::player::Player;
use super::account::Account;
use super::garage::account;
use super::BaseState;


/// The training prebattles' list, see the module's documentation.
#[derive(Debug, Default)]
pub struct Training {
    /// What it shows of each prebattle, as each tells it.
    listings: HashMap<EntityRef<Prebattle>, PrebattleListing>,
}

impl Entity for Training {

    type State = BaseState;

    const NAME: &'static str = "Training";

    fn register(entity: &mut Registration<Self>) {
        entity
            .global(|_: &mut Ctx<Self>| Self::default())
            .on_drain(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.destroy(ctx.me()))
            .on_gone(Self::prebattle_gone)
            .on(Self::CREATE_PREBATTLE, Self::create_prebattle)
            .on(Self::FIND_PREBATTLE, Self::find_prebattle)
            .on(Self::LIST, Self::list)
            .on(Self::LISTED, Self::listed);
    }

}

impl Training {

    /// This player creates a prebattle from its account, out of any other, with these settings: its
    /// account is told it, and joins it.
    pub const CREATE_PREBATTLE: ClusterMethod<Self, (EntityRef<Account>, Player, PrebattleSettings)> = Method::cluster("create_prebattle");
    /// The player of this account looks for the prebattle that the clients know by this id, to join it: its account is told
    /// it, as once created, or its client that there is none.
    pub const FIND_PREBATTLE: ClusterMethod<Self, (EntityRef<Account>, EntityId)> = Method::cluster("find_prebattle");
    /// The player of this account asks the list, streamed to it as the answer to this request. The
    /// arguments are `[prebattle type, sort key, idle only, first, last]`.
    pub const LIST: ClusterMethod<Self, (EntityRef<Account>, i16, Vec<i32>)> = Method::cluster("list");
    /// A prebattle tells what the list shows of it, after it changed.
    pub const LISTED: ClusterMethod<Self, (PrebattleListing,)> = Method::cluster("listed");

    /// A prebattle it lists closed, or is lost with its base app.
    fn prebattle_gone(&mut self, _ctx: &mut Ctx<Self>, prebattle: EntityRef<Prebattle>) {
        self.listings.remove(&prebattle);
        info!(%prebattle, listed = self.listings.len(), "Unlisted a prebattle gone");
    }

    fn create_prebattle(
        &mut self,
        ctx: &mut Ctx<Self>,
        account: EntityRef<Account>,
        player: Player,
        settings: PrebattleSettings,
    ) {
        let data = PrebattleData::new(PrebattleType::Training, settings, player);
        let prebattle = ctx.create_anywhere::<Prebattle>(data);
        info!(%account, %prebattle, "Created a prebattle");
        ctx.call(account, Account::PREBATTLE_CREATED, (prebattle,));
    }

    fn find_prebattle(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, prebattle_id: EntityId) {
        match self.listed_prebattle(prebattle_id) {
            Some(prebattle) => ctx.call(account, Account::PREBATTLE_CREATED, (prebattle,)),
            None => {
                info!(%account, %prebattle_id, "Refused a prebattle join: it isn't listed");
                ctx.call(account, Account::ON_PREBATTLE_JOIN_FAILURE, (PrebattleJoinFailure::NotFound as u8,));
            }
        }
    }

    /// The prebattle that the clients know by this id, if listed.
    fn listed_prebattle(&self, prebattle_id: EntityId) -> Option<EntityRef<Prebattle>> {
        self.listings.values()
            .find(|listing| listing.id == prebattle_id)
            .map(|listing| listing.prebattle)
    }

    fn list(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>, request_id: i16, args: Vec<i32>) -> io::Result<()> {
        let data = self.list_data(&args)?;
        ctx.call(account, Account::STREAM, (request_id, data));
        Ok(())
    }

    /// The list of the prebattles of the kind asked, `[prebattle type, sort key, idle
    /// only, first, last]`, compressed as the client reads it from its stream.
    fn list_data(&self, args: &[i32]) -> io::Result<Vec<u8>> {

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

    fn listed(&mut self, ctx: &mut Ctx<Self>, listing: PrebattleListing) {
        let prebattle = listing.prebattle;
        if self.listings.insert(prebattle, listing).is_none() {
            ctx.watch(prebattle);
        }
    }

}


#[cfg(test)]
mod tests {

    use wgtk::app::db::{AccountId, BaseId};

    use super::*;

    /// Its prebattles are found by the id that the clients know them by.
    #[test]
    fn found_prebattle() {

        let prebattle = EntityRef::new(BaseId(1), EntityId(7));
        let mut training = Training::default();
        training.listings.insert(prebattle, PrebattleListing {
            prebattle,
            id: EntityId(8),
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

        assert_eq!(training.listed_prebattle(EntityId(8)), Some(prebattle));
        assert_eq!(training.listed_prebattle(EntityId(7)), None);

    }

}
