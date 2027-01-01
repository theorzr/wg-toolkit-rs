//! The server's database, that the apps of a cluster share: with the cluster's own part, the
//! accounts among it, the players' settings, garages and contacts, see [`WotDatabase`].
//!
//! ```text
//!   login app ──▶ Arc<dyn Database>       the cluster's part, all that the apps of wgtk know
//!                        ▲
//!                        │ extends
//!   base app ───▶ Arc<dyn WotDatabase>    the game's part, on its thread for what may block
//!                        ▲
//!                        │ implements
//!                 SqliteDatabase          in a file, on one computer
//! ```
//!
//! The base app that a player logs in to reads all of theirs, then only writes what changes, see
//! [`Ctx::run_apart`].
//!
//! [`Ctx::run_apart`]: wgtk::app::base::Ctx::run_apart

mod sqlite;

use std::path::Path;
use std::sync::Arc;
use std::io;

use wgtk::app::db::{AccountId, Database};
use wgtk::app::entity::EntityRef;

use crate::base::{
    ClientSettingChanges, ClientSettings, ConsumableSupply, Contact, ContactKind, ContactRefusal, DeliveredVehicle, DeviceRefit, Garage,
    GarageVehicleId, Money, VehicleRefill,
};
use crate::res::item_descr::IntCompactDescr;
use crate::base::battle::Battle;


/// The database of a cluster of this server: a [`Database`] also keeping what the players have,
/// shared the same way.
///
/// Its methods may wait for longer than those of [`Database`], a base app calling them on its
/// worker threads, see [`Ctx::run_apart`]. As with them, each is done whole or not at all.
///
/// [`Ctx::run_apart`]: wgtk::app::base::Ctx::run_apart
/// [`CONTACTS_MAX`]: crate::base::CONTACTS_MAX
pub trait WotDatabase: Database {

    // -- Settings --

    /// The settings of the client of this account.
    fn settings(&self, account_id: AccountId) -> io::Result<ClientSettings>;

    /// Make these changes to the settings of the client of this account. It fails if there is no
    /// such account.
    fn settings_change(&self, account_id: AccountId, changes: &ClientSettingChanges) -> io::Result<()>;

    // -- Garages --

    /// The garage of this account, a new one if it has none yet.
    fn garage(&self, account_id: AccountId) -> io::Result<Garage>;

    /// Add a vehicle this account bought to its garage, of this inventory id, with its crew and
    /// its shells, and take its price from its money. It fails if there isn't enough of it.
    fn garage_buy_vehicle(
        &self,
        account_id: AccountId,
        vehicle_id: i64,
        delivered: &DeliveredVehicle,
        price: Money,
    ) -> io::Result<()>;

    /// Put these shells and consumables in a vehicle of this account, keep what is left of them in its
    /// depot, and take the price of those bought from its money. It fails if there isn't enough of it.
    fn garage_refill(&self, account_id: AccountId, refill: &VehicleRefill, price: Money) -> io::Result<()>;

    /// Change the optional devices of a vehicle of this account, keep what is left of them in its depot, and take the price of
    /// this, those bought and those taken off, from its money. It fails if there isn't enough of it.
    fn garage_refit(&self, account_id: AccountId, refit: &DeviceRefit, price: Money) -> io::Result<()>;

    /// Choose this slot for optional devices of a vehicle of this account, and take the price of it from its money. It fails if
    /// there isn't enough of it.
    fn garage_choose_slot(&self, account_id: AccountId, vehicle_id: i64, slot_id: u8, price: Money) -> io::Result<()>;

    /// A vehicle of this account used up this consumable in a battle: it is replaced by one of the depot, else by one
    /// bought at this price, else its place is left without it. How it was.
    fn garage_use_consumable(
        &self,
        account_id: AccountId,
        vehicle_id: i64,
        descr: IntCompactDescr,
        price: Money,
    ) -> io::Result<ConsumableSupply>;

    /// These vehicles are in this battle until [`Self::garage_battle_over`], see [`Garage::battles`].
    fn garage_battle_started(&self, battle: EntityRef<Battle>, vehicles: &[GarageVehicleId]) -> io::Result<()>;

    /// This battle is over, or lost: no vehicle is in it anymore.
    fn garage_battle_over(&self, battle: EntityRef<Battle>) -> io::Result<()>;

    /// The money of this account, a new one's if it has no garage yet.
    fn garage_money(&self, account_id: AccountId) -> io::Result<Money>;

    /// Give this much money to this account, taken from it if negative, see [`Money::with_given`]: what it has then. It
    /// fails if there is no such account.
    fn garage_give_money(&self, account_id: AccountId, given: Money) -> io::Result<Money>;

    // -- Contacts --

    /// The contacts of this account, by id: its friends, those it asked to be one or that ended it, and those it ignores.
    fn contacts(&self, account_id: AccountId) -> io::Result<Vec<Contact>>;

    /// The accounts asking this one to be their friend, by name, but for those it ignores.
    fn friend_requests(&self, account_id: AccountId) -> io::Result<Vec<(AccountId, String)>>;

    /// Make this other account a contact of this one, of this kind, no longer of another. A friend is asked to be one, or
    /// accepted if it asked first. It is refused if there is no such account, or no room for one more, see
    /// [`CONTACTS_MAX`].
    fn contact_add(
        &self,
        account_id: AccountId,
        contact_id: AccountId,
        kind: ContactKind,
    ) -> io::Result<Result<Contact, ContactRefusal>>;

    /// This other account is no longer a contact of this kind of this one, if it was. A friend still has this one as its own,
    /// no longer being told where it is, and so has one whose request is refused so.
    fn contact_remove(&self, account_id: AccountId, contact_id: AccountId, kind: ContactKind) -> io::Result<()>;

    /// The accounts whose name starts with this, whatever its case, by name, this many at most.
    fn players_named(&self, name_start: &str, max: usize) -> io::Result<Vec<(AccountId, String)>>;

}

/// Open the database in this file, an SQLite one, made if missing and its tables brought to the
/// last version, or in memory only if `:memory:`.
pub fn open(path: &Path) -> io::Result<Arc<dyn WotDatabase>> {
    match sqlite::open(path) {
        Ok(database) => Ok(Arc::new(database)),
        Err(e) => Err(io::Error::other(e)),
    }
}
