//! What a battle comes to for a player, see [`BattleResult`].

use tracing::{info, warn};

use crate::base::garage::account::GarageVehicleId;
use crate::res::item_descr::IntCompactDescr;
use crate::base::BaseState;


/// What a battle comes to for a player, settled in its garage once the battle is over, even if its player left it long
/// before. Nothing changes in its garage until then.
#[derive(Debug)]
pub struct BattleResult {
    /// The vehicle that it fought in.
    garage_vehicle_id: GarageVehicleId,
    /// The consumables that it used, each once however many times it did.
    used_consumable_descrs: Vec<IntCompactDescr>,
}

impl BattleResult {

    /// That of a player who fought in this vehicle and used these consumables of it.
    pub fn new(garage_vehicle_id: GarageVehicleId, used_consumable_descrs: Vec<IntCompactDescr>) -> Self {
        Self { garage_vehicle_id, used_consumable_descrs }
    }

    /// Settle it in the database, which replaces the consumables used, see [`WotDatabase::garage_use_consumable`].
    ///
    /// [`WotDatabase::garage_use_consumable`]: crate::db::WotDatabase::garage_use_consumable
    pub fn settle(self, state: &BaseState) {

        let account_id = self.garage_vehicle_id.account_id;
        let vehicle_id = self.garage_vehicle_id.vehicle_id;
        for descr in self.used_consumable_descrs {

            let Some(price) = state.shop.item_price(descr) else {
                warn!(%account_id, vehicle_id, "Failed to replace a used consumable: no price for {descr:?}");
                continue;
            };

            match state.database.garage_use_consumable(account_id, vehicle_id, descr, price) {
                Ok(supply) => info!(%account_id, vehicle_id, ?descr, "Replaced a used consumable: {supply:?}"),
                Err(e) => warn!(%account_id, vehicle_id, ?descr, "Failed to replace a used consumable: {e}"),
            }

        }

    }

}
