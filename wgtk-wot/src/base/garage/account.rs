//! The account data: everything the client knows about the account (inventory, stats,
//! quests...), sent as a resource in answer to `CMD_SYNC_DATA`, as a zlib-compressed
//! pickled dict. The client merges it in `Account._update`: a key `(name, '_r')`
//! replaces the cache entry `name` whole, a plain `name` is merged into it. A full sync
//! (the first, with revision 0) carries the `rev` it brings the client to; later syncs
//! give `prevRev` and `rev` in the `onCmdResponseExt` answer instead.
//!
//! Only the sections the client needs are given: the inventory, the stats with the
//! money, the account's rights, the personal missions, the cache allowing to spend the
//! money and the client's settings.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};
use std::fmt::{self, Display, Formatter};
use std::io;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use bitflags::bitflags;

use wgtk::res::fs::ResFilesystem;
use wgtk::app::entity::EntityRef;
use wgtk::app::db::AccountId;
use wgtk::pickle::{self, Value};
use wgtk::pxml::Element;
use wgtk::struct_codec;

use crate::res::item_descr::{IntCompactDescr, ItemType, TankmanDescr, VehicleDescr};
use crate::res::item_def::{self, VehicleDef, NATIONS};
use crate::res::consumable::ConsumableDef;
use crate::base::battle::Battle;

use super::setting::ClientSettings;
use super::shop::Shop;


/// How much of each kind of its [`Money`] an account can be given at most. Our choice, far from what its client can't show.
const MONEY_MAX: i64 = 1_000_000_000;
/// How many vehicles every account may have. Our choice, plenty.
const SLOTS: i64 = 100;
/// The barracks berths of every account. Our choice, plenty.
const BERTHS: i64 = 100;
/// The tables of the vehicles' state, by inventory id.
const VEHICLE_TABLES: [&str; 12] = [
    "compDescr",
    "crew",
    "lastCrew",
    "shells",
    "shellsLayout",
    "eqs",
    "eqsLayout",
    "devicesLayout",
    "boosters",
    "boostersLayout",
    "settings",
    "extraSettings",
];
/// The tables of the vehicles the client reads too, which have no entry when empty.
const EMPTY_VEHICLE_TABLES: [&str; 6] = [
    "customizationExpiryTime",
    "enhancements",
    "igrCustomizationLayout",
    "layoutIndexes",
    "rent",
    "repair",
];
/// The table of the slot that the player chose for each vehicle, by integer descriptor.
const CHOSEN_SLOT_TABLE: &str = "customRoleSlots";
/// The table of the field modifications of each vehicle, by integer descriptor.
const FIELD_MODIFICATION_TABLE: &str = "postProgression";
/// The number of the feature of the field modifications that lets a player choose a slot, `roleSlot` in the game's
/// `post_progression/features.xml`.
const SLOT_CHOICE_FEATURE: i64 = 3;
/// The table of the tankmen's compact descriptors, by inventory id.
const TANKMAN_DESCR_TABLE: &str = "compDescr";
/// The table of the tankmen's vehicle, by inventory id, those in the barracks not in it.
const TANKMAN_VEHICLE_TABLE: &str = "vehicle";
/// `VEHICLE_SETTINGS_FLAG`: auto repair, auto load, auto equip.
const VEHICLE_SETTINGS: i64 = 14;
/// `LOCK_REASON.ON_ARENA`: a vehicle that is in a battle.
const LOCK_ON_ARENA: i64 = 1;
/// `LOCK_REASON.BREAKER`: a vehicle that the server keeps out of its battles.
const LOCK_BREAKER: i64 = 16;
/// The rights of every account.
const ACCOUNT_ATTRS: AccountAttrs = AccountAttrs::RANDOM_BATTLES;

bitflags! {

    /// What an account may do, numbered as the client's `ACCOUNT_ATTR`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AccountAttrs: i64 {
        /// Play random battles: without it the client shows the mode as unavailable, and
        /// doesn't let the player go back to it from another one.
        const RANDOM_BATTLES = 1;
    }

}

struct_codec! {
    /// A player's garage, kept in the database.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Garage {
        /// Its money.
        pub money: Money,
        /// Its vehicles, by inventory id, from 1.
        pub vehicles: BTreeMap<i64, GarageVehicle>,
        /// The battle that each of its vehicles in one is in, by inventory id, until it is over, even if the player left it: such
        /// a vehicle can't be changed, nor fight another one.
        pub battles: BTreeMap<i64, EntityRef<Battle>>,
        /// Its tankmen, by inventory id, from 1: those in no vehicle's crew are in the barracks.
        pub tankmen: BTreeMap<i64, TankmanDescr>,
        /// Its shells in the depot, how many of each: the others are held by its vehicles.
        pub depot_shells: HashMap<IntCompactDescr, u32>,
        /// Its consumables in the depot, how many of each: the others are held by its vehicles.
        pub depot_consumables: HashMap<IntCompactDescr, u32>,
        /// Its optional devices in the depot, how many of each: the others are mounted on its vehicles.
        pub depot_devices: HashMap<IntCompactDescr, u32>,
    }
}

struct_codec! {
    /// An amount of the game's money, a price or what an account has.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
    pub struct Money {
        /// Credits.
        pub credits: i64,
        /// Gold.
        pub gold: i64,
        /// Bonds, the game's `crystal`.
        pub bonds: i64,
        /// Free experience.
        pub free_xp: i64,
    }
}

struct_codec! {
    /// A vehicle of the account.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct GarageVehicle {
        /// Its descriptor: nation, type, modules and optional devices.
        pub descr: VehicleDescr,
        /// The inventory id of the tankman in each place of its crew, none in an empty one.
        pub crew: Vec<Option<i64>>,
        /// The shells in it, by integer descriptor, and how many of each.
        pub shells: Vec<(IntCompactDescr, u32)>,
        /// The consumable of each of its places, none in an empty one, without its last empty places.
        pub consumables: Vec<Option<VehicleConsumable>>,
        /// The slot for optional devices that its player chose for it, `customRoleSlotTypeId`, if any.
        pub chosen_slot_id: Option<u8>,
    }
}

struct_codec! {
    /// A consumable that a player chose for a place of a vehicle.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct VehicleConsumable {
        /// Which one.
        pub descr: IntCompactDescr,
        /// Whether the vehicle has it: it was used up in a battle otherwise, and couldn't be replaced.
        pub carried: bool,
    }
}

struct_codec! {
    /// A vehicle of the account with its crew, as it goes to battle: it stays so whatever happens to the
    /// garage meanwhile.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct CrewedVehicle {
        /// Its inventory id.
        pub vehicle_id: i64,
        /// The vehicle.
        pub vehicle: GarageVehicle,
        /// Its crew's descriptors, in crew order.
        pub crew_descrs: Vec<TankmanDescr>,
    }
}

/// Which vehicle of which garage one in a battle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GarageVehicleId {
    /// The account of the garage.
    pub account_id: AccountId,
    /// The vehicle's inventory id there.
    pub vehicle_id: i64,
}

/// A vehicle just bought, with the tankmen of its crew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredVehicle {
    /// The vehicle.
    pub vehicle: GarageVehicle,
    /// Its new crew, by inventory id.
    pub tankmen: BTreeMap<i64, TankmanDescr>,
}

/// What is put in a vehicle of a garage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VehicleRefill {
    /// The vehicle's inventory id.
    pub vehicle_id: i64,
    /// Its shells, if they change.
    pub shells: Option<ShellRefill>,
    /// Its consumables, if they change.
    pub consumables: Option<ConsumableRefill>,
}

/// Shells put in a vehicle of a garage: those it had and those of the depot are used first, the
/// others are bought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellRefill {
    /// Its shells from now on, in order, and how many of each.
    pub shells: Vec<(IntCompactDescr, u32)>,
    /// How many of each of them are left in the depot then.
    pub depot_shells: Vec<(IntCompactDescr, u32)>,
    /// The shells to buy, and how many of each.
    pub bought_shells: Vec<(IntCompactDescr, u32)>,
}

/// Consumables put in a vehicle of a garage: as with its shells, only those that the account doesn't have are bought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumableRefill {
    /// Its consumables from now on, as [`GarageVehicle::consumables`], all carried.
    pub consumables: Vec<Option<VehicleConsumable>>,
    /// How many of each of them, and of those taken out, are left in the depot then.
    pub depot_consumables: Vec<(IntCompactDescr, u32)>,
    /// The consumables to buy, one of each.
    pub bought_descrs: Vec<IntCompactDescr>,
}

/// Optional devices mounted on a vehicle of a garage, or taken off it: as with its shells, only those that the account doesn't
/// have are bought.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRefit {
    /// The vehicle's inventory id.
    pub vehicle_id: i64,
    /// Its descriptor from now on, which its devices are in.
    pub vehicle_descr: VehicleDescr,
    /// How many of each of those mounted or taken off are left in the depot then.
    pub depot_devices: Vec<(IntCompactDescr, u32)>,
    /// The devices to buy, one of each.
    pub bought_descrs: Vec<IntCompactDescr>,
}

/// How a consumable used up in a battle was replaced in its vehicle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumableSupply {
    /// By another one of the depot.
    Depot,
    /// By another one bought.
    Bought,
    /// It wasn't: there isn't enough money for it.
    Missing,
}

impl Garage {

    /// A vehicle, by inventory id.
    pub fn vehicle(&self, vehicle_id: i64) -> Option<&GarageVehicle> {
        self.vehicles.get(&vehicle_id)
    }

    /// Whether it has a vehicle of this type.
    pub fn has_vehicle(&self, vehicle_descr: IntCompactDescr) -> bool {
        self.vehicles.values().any(|vehicle| vehicle.descr.int_descr() == vehicle_descr)
    }

    /// Whether it has no room for another vehicle.
    pub fn is_full(&self) -> bool {
        self.vehicles.len() as i64 >= SLOTS
    }

    /// The inventory id its next tankman gets, those after it following.
    pub fn next_tankman_id(&self) -> i64 {
        self.tankmen.last_key_value().map_or(0, |(&id, _)| id) + 1
    }

    /// A vehicle with its crew, by inventory id.
    pub fn crewed_vehicle(&self, vehicle_id: i64) -> Option<CrewedVehicle> {

        let vehicle = self.vehicle(vehicle_id)?;
        let crew_descrs = vehicle.crew.iter()
            .flatten()
            .filter_map(|tankman_id| self.tankmen.get(tankman_id))
            .cloned()
            .collect();

        Some(CrewedVehicle { vehicle_id, vehicle: vehicle.clone(), crew_descrs })

    }

    /// Add this vehicle and its crew, bought at this price, which it has the money for. Its
    /// inventory id.
    pub fn buy(&mut self, delivered: DeliveredVehicle, price: Money) -> i64 {
        let vehicle_id = self.vehicles.last_key_value().map_or(0, |(&id, _)| id) + 1;
        self.money -= price;
        self.vehicles.insert(vehicle_id, delivered.vehicle);
        self.tankmen.extend(delivered.tankmen);
        vehicle_id
    }

    /// The sections of the account's data a vehicle just bought changes: the inventory, the
    /// money, the research, its modules coming with it, and the locks, if this shop has it locked.
    pub fn bought_value(&self, vehicle_id: i64, shop: &Shop) -> [(&'static str, Value); 3] {

        let bought = self.vehicles.get_key_value(&vehicle_id);
        let unlocks = bought.iter()
            .flat_map(|(_, vehicle)| vehicle.descr.module_int_descrs())
            .map(|cd| Value::from(cd.to_int()));

        let crew = bought.iter()
            .flat_map(|(_, vehicle)| vehicle.crew.iter().flatten())
            .filter_map(|tankman_id| self.tankmen.get_key_value(tankman_id));

        [
            ("inventory", Value::Dict(Self::tables_inventory(bought, crew, shop))),
            ("stats", Value::dict(self.money.stats_values().into_iter()
                .chain([("unlocks", Value::Set(unlocks.collect()))]))),
            ("cache", wgtk::pickle!({
                "vehsLock": (self.vehicle_locks_value(bought, shop)),
            })),
        ]

    }

    /// The section of the account's data that its money is in.
    pub fn money_value(&self) -> [(&'static str, Value); 1] {
        [("stats", Value::dict(self.money.stats_values()))]
    }

    /// What putting these shells in this vehicle takes, none if there is no such vehicle. Those that it
    /// has but aren't given are all taken out of it.
    pub fn shell_refill(&self, vehicle_id: i64, mut shells: Vec<(IntCompactDescr, u32)>) -> Option<ShellRefill> {

        let vehicle = self.vehicle(vehicle_id)?;
        for &(shell_descr, _) in &vehicle.shells {
            if !shells.iter().any(|&(given_descr, _)| given_descr == shell_descr) {
                shells.push((shell_descr, 0));
            }
        }

        let mut depot_shells = Vec::new();
        let mut bought_shells = Vec::new();
        for &(shell_descr, count) in &shells {
            let owned = vehicle.shell_count(shell_descr) + self.depot_shells.get(&shell_descr).copied().unwrap_or(0);
            depot_shells.push((shell_descr, owned.saturating_sub(count)));
            if count > owned {
                bought_shells.push((shell_descr, count - owned));
            }
        }

        Some(ShellRefill { shells, depot_shells, bought_shells })

    }

    /// What putting these consumables in the places of this vehicle takes, none if there is no such vehicle, all those
    /// there are being these. Those that it has but aren't given are all taken out of it.
    pub fn consumable_refill(
        &self,
        vehicle_id: i64,
        mut descrs: Vec<Option<IntCompactDescr>>,
        consumable_defs: &[ConsumableDef],
    ) -> Option<ConsumableRefill> {

        let vehicle = self.vehicle(vehicle_id)?;
        while let Some(None) = descrs.last() {
            descrs.pop();
        }

        let taken_out = vehicle.consumables.iter()
            .flatten()
            .map(|consumable| consumable.descr)
            .filter(|&descr| !descrs.contains(&Some(descr)));

        let mut depot_consumables = Vec::new();
        let mut bought_descrs = Vec::new();
        for descr in descrs.iter().copied().flatten().chain(taken_out) {

            // Those coming with their vehicle are neither bought nor kept elsewhere.
            if consumable_defs.iter().any(|def| def.compact_descr == descr && def.builtin) {
                continue;
            }

            let needed = u32::from(descrs.contains(&Some(descr)));
            let owned = u32::from(vehicle.carries_consumable(descr)) + self.depot_consumables.get(&descr).copied().unwrap_or(0);
            depot_consumables.push((descr, owned.saturating_sub(needed)));
            if needed > owned {
                bought_descrs.push(descr);
            }

        }

        Some(ConsumableRefill {
            consumables: descrs.into_iter()
                .map(|descr| Some(VehicleConsumable { descr: descr?, carried: true }))
                .collect(),
            depot_consumables,
            bought_descrs,
        })

    }

    /// Put all this in its vehicle, what is bought of it at this price, which it has the money for.
    pub fn refill(&mut self, refill: &VehicleRefill, price: Money) {

        self.money -= price;
        let Some(vehicle) = self.vehicles.get_mut(&refill.vehicle_id) else { return };

        if let Some(shells) = &refill.shells {
            vehicle.shells = shells.shells.clone();
            change_depot(&mut self.depot_shells, &shells.depot_shells);
        }

        if let Some(consumables) = &refill.consumables {
            vehicle.consumables = consumables.consumables.clone();
            change_depot(&mut self.depot_consumables, &consumables.depot_consumables);
        }

    }

    /// The sections of the account's data that this refill, just done, changes: what the vehicle has, what is left in
    /// the depot, none being left of an item there removing it, and the money.
    pub fn refilled_value(&self, refill: &VehicleRefill) -> [(&'static str, Value); 2] {
        self.changed_value(
            refill.vehicle_id,
            refill.shells.as_ref().map(|shells| &shells.depot_shells[..]),
            refill.consumables.as_ref().map(|consumables| &consumables.depot_consumables[..]),
        )
    }

    /// What having these optional devices in the slots of this vehicle takes, one for each slot, none if there is no such
    /// vehicle. Those that it has but aren't given are taken off it and kept in the depot, but for the one `destroyed`.
    pub fn device_refit(
        &self,
        vehicle_id: i64,
        device_descrs: &[Option<IntCompactDescr>],
        destroyed: Option<IntCompactDescr>,
    ) -> Option<DeviceRefit> {

        let mut vehicle_descr = self.vehicle(vehicle_id)?.descr.clone();
        let mounted_descrs = vehicle_descr.device_int_descrs(device_descrs.len());

        let mut depot_devices = Vec::new();
        let mut bought_descrs = Vec::new();
        for &descr in device_descrs.iter().flatten().filter(|&&descr| !mounted_descrs.contains(&Some(descr))) {
            match self.depot_device_count(descr).checked_sub(1) {
                Some(left) => depot_devices.push((descr, left)),
                None => bought_descrs.push(descr),
            }
        }

        for &descr in mounted_descrs.iter().flatten().filter(|&&descr| !device_descrs.contains(&Some(descr))) {
            if destroyed != Some(descr) {
                depot_devices.push((descr, self.depot_device_count(descr) + 1));
            }
        }

        vehicle_descr.set_devices(device_descrs);
        Some(DeviceRefit { vehicle_id, vehicle_descr, depot_devices, bought_descrs })

    }

    /// How many of this optional device are in the depot.
    fn depot_device_count(&self, device_descr: IntCompactDescr) -> u32 {
        self.depot_devices.get(&device_descr).copied().unwrap_or(0)
    }

    /// Have these optional devices on their vehicle, for this price in all, which it has the money for.
    pub fn refit(&mut self, refit: &DeviceRefit, price: Money) {
        self.money -= price;
        if let Some(vehicle) = self.vehicles.get_mut(&refit.vehicle_id) {
            vehicle.descr = refit.vehicle_descr.clone();
            change_depot(&mut self.depot_devices, &refit.depot_devices);
        }
    }

    /// The sections of the account's data that this refit, just done, changes, as [`Self::refilled_value`].
    pub fn refitted_value(&self, refit: &DeviceRefit, shop: &Shop) -> [(&'static str, Value); 2] {

        let mut vehicle_tables = BTreeMap::new();
        if let Some(vehicle) = self.vehicle(refit.vehicle_id) {
            let vehicle_id = Value::from(refit.vehicle_id);
            vehicle_tables.insert("compDescr", BTreeMap::from([(vehicle_id.clone(), Value::Bytes(vehicle.descr.encode()))]));
            vehicle_tables.insert("devicesLayout", BTreeMap::from([(vehicle_id, vehicle.devices_layout_value(shop))]));
        }

        [
            ("inventory", Value::Dict(BTreeMap::from([
                (Value::from(ItemType::Vehicle as i64), tables_value(vehicle_tables)),
                (Value::from(ItemType::OptionalDevice as i64), depot_change_value(&refit.depot_devices)),
            ]))),
            ("stats", Value::dict(self.money.stats_values())),
        ]

    }

    /// Choose this slot for optional devices of a vehicle, for this price, which it has the money for.
    pub fn choose_slot(&mut self, vehicle_id: i64, slot_id: u8, price: Money) {
        self.money -= price;
        if let Some(vehicle) = self.vehicles.get_mut(&vehicle_id) {
            vehicle.chosen_slot_id = Some(slot_id);
        }
    }

    /// The sections of the account's data that the slot of this vehicle, just chosen, changes.
    pub fn chosen_slot_value(&self, vehicle_id: i64) -> [(&'static str, Value); 2] {

        let chosen_slots = self.vehicle(vehicle_id).into_iter()
            .filter_map(GarageVehicle::chosen_slot_entry)
            .collect();

        [
            ("inventory", Value::Dict(BTreeMap::from([
                (Value::from(ItemType::Vehicle as i64), tables_value(BTreeMap::from([(CHOSEN_SLOT_TABLE, chosen_slots)]))),
            ]))),
            ("stats", Value::dict(self.money.stats_values())),
        ]

    }

    /// The inventory id of its vehicle in this battle, if any.
    pub fn vehicle_in_battle(&self, battle: EntityRef<Battle>) -> Option<i64> {
        self.battles.iter()
            .find(|(_, vehicle_battle)| **vehicle_battle == battle)
            .map(|(&vehicle_id, _)| vehicle_id)
    }

    /// The section of the account's data that the lock of this vehicle is in, as it gets one or loses it.
    pub fn vehicle_lock_change(&self, vehicle_id: i64, shop: &Shop) -> (&'static str, Value) {
        ("cache", wgtk::pickle!({
            "vehsLock": { (vehicle_id): (self.vehicle_lock_value(vehicle_id, shop)) },
        }))
    }

    /// It becomes this one, as it is in the database once the battle of this vehicle is over. The sections of the account's
    /// data that it changes: the consumables that the vehicle has, those left in the depot, the money, and the lock.
    pub fn settle(&mut self, settled: Self, vehicle_id: i64, shop: &Shop) -> [(&'static str, Value); 3] {

        let depot_consumables = self.depot_consumables.keys()
            .chain(settled.depot_consumables.keys())
            .map(|descr| (*descr, settled.depot_consumables.get(descr).copied().unwrap_or(0)))
            .collect::<Vec<_>>();

        *self = settled;
        let [inventory, stats] = self.changed_value(vehicle_id, None, Some(&depot_consumables));
        [inventory, stats, self.vehicle_lock_change(vehicle_id, shop)]

    }

    /// The sections of the account's data about the shells of this vehicle and so many of them left in the depot, if given, its
    /// consumables and so many of them, if given, and the money.
    fn changed_value(
        &self,
        vehicle_id: i64,
        depot_shells: Option<&[(IntCompactDescr, u32)]>,
        depot_consumables: Option<&[(IntCompactDescr, u32)]>,
    ) -> [(&'static str, Value); 2] {

        let mut vehicle_tables = BTreeMap::new();
        let mut inventory = BTreeMap::new();
        if let Some(vehicle) = self.vehicle(vehicle_id) {

            let vehicle_id = Value::from(vehicle_id);
            if let Some(depot_shells) = depot_shells {
                vehicle_tables.insert("shells", BTreeMap::from([(vehicle_id.clone(), vehicle.shells_value())]));
                vehicle_tables.insert("shellsLayout", BTreeMap::from([(vehicle_id.clone(), vehicle.shells_layout_value())]));
                inventory.insert(Value::from(ItemType::Shell as i64), depot_change_value(depot_shells));
            }

            if let Some(depot_consumables) = depot_consumables {
                vehicle_tables.insert("eqs", BTreeMap::from([(vehicle_id.clone(), vehicle.consumables_value())]));
                vehicle_tables.insert("eqsLayout", BTreeMap::from([(vehicle_id, vehicle.consumables_layout_value())]));
                inventory.insert(Value::from(ItemType::Equipment as i64), depot_change_value(depot_consumables));
            }

        }

        inventory.insert(Value::from(ItemType::Vehicle as i64), tables_value(vehicle_tables));

        [
            ("inventory", Value::Dict(inventory)),
            ("stats", Value::dict(self.money.stats_values())),
        ]

    }

    /// The data of a full sync, bringing the client to the given revision, with its
    /// settings, every vehicle of this shop researched.
    pub fn data(&self, revision: i64, settings: &ClientSettings, shop: &Shop) -> Value {
        wgtk::pickle!({
            "rev": revision,
            "inventory": (self.inventory(shop)),
            "stats": (self.stats(shop)),
            "account": {"attrs": (ACCOUNT_ATTRS.bits())},
            "potapovQuests": (potapov_quests()),
            "cache": (cache(self.vehicle_locks_value(&self.vehicles, shop))),
            "intUserSettings": (settings.to_value()),
        })
    }

    /// The items the account has, by item type: the vehicles' and the tankmen's tables, see
    /// [`Self::tables_inventory`], the crew skins' tables, and the other items in the depot,
    /// how many of each by integer descriptor: only shells, consumables and optional devices for now.
    fn inventory(&self, shop: &Shop) -> Value {

        let mut inventory = Self::tables_inventory(&self.vehicles, &self.tankmen, shop);
        inventory.extend([
            // `SkinInvData`: the skins by id, and those worn by tankman, which the
            // client reads without a default.
            (Value::from(ItemType::CrewSkin as i64), wgtk::pickle!({1: {}, 2: {}})),
            (Value::from("enhancements"), wgtk::pickle!({})),
            (Value::from("telecomOrders"), wgtk::pickle!({})),
        ]);

        let item_types = [
            ItemType::Chassis,
            ItemType::Turret,
            ItemType::Gun,
            ItemType::Engine,
            ItemType::FuelTank,
            ItemType::Radio,
            ItemType::Customization,
            ItemType::CrewBook,
        ];
        for item_type in item_types {
            inventory.insert(Value::from(item_type as i64), wgtk::pickle!({}));
        }

        inventory.insert(Value::from(ItemType::Shell as i64), depot_value(&self.depot_shells));
        inventory.insert(Value::from(ItemType::Equipment as i64), depot_value(&self.depot_consumables));
        inventory.insert(Value::from(ItemType::OptionalDevice as i64), depot_value(&self.depot_devices));

        Value::Dict(inventory)

    }

    /// The locks of these vehicles of it, by inventory id, those without one not in it.
    fn vehicle_locks_value<'a>(&self, vehicles: impl IntoIterator<Item = (&'a i64, &'a GarageVehicle)>, shop: &Shop) -> Value {
        Value::Dict(vehicles.into_iter()
            .map(|(&vehicle_id, _)| (Value::from(vehicle_id), self.vehicle_lock_value(vehicle_id, shop)))
            .filter(|(_, lock)| *lock != Value::None)
            .collect())
    }

    /// The lock of a vehicle, in a battle or locked by this shop: its reason and the id of what locks it, never given. None if it
    /// has no lock.
    fn vehicle_lock_value(&self, vehicle_id: i64, shop: &Shop) -> Value {

        let reason =
            if self.battles.contains_key(&vehicle_id) {
                LOCK_ON_ARENA
            } else if self.vehicle(vehicle_id).is_some_and(|vehicle| shop.is_vehicle_locked(vehicle.descr.int_descr())) {
                LOCK_BREAKER
            } else {
                return Value::None;
            };

        Value::Tuple(vec![Value::from(reason), Value::from(0i64)])

    }

    /// The inventory of these vehicles, as this shop has them, and tankmen, by inventory id: the tables of their state
    /// by inventory id, under their item type. A tankman of none of these vehicles is in the
    /// barracks.
    fn tables_inventory<'a>(
        vehicles: impl IntoIterator<Item = (&'a i64, &'a GarageVehicle)>,
        tankmen: impl IntoIterator<Item = (&'a i64, &'a TankmanDescr)>,
        shop: &Shop,
    ) -> BTreeMap<Value, Value> {

        let mut vehicle_tables = VEHICLE_TABLES.into_iter()
            .chain(EMPTY_VEHICLE_TABLES)
            .chain([CHOSEN_SLOT_TABLE, FIELD_MODIFICATION_TABLE])
            .map(|table| (table, BTreeMap::new()))
            .collect::<BTreeMap<_, BTreeMap<Value, Value>>>();

        let mut tankman_tables = [TANKMAN_DESCR_TABLE, TANKMAN_VEHICLE_TABLE].into_iter()
            .map(|table| (table, BTreeMap::new()))
            .collect::<BTreeMap<_, BTreeMap<Value, Value>>>();

        for (&id, vehicle) in vehicles {

            for (table, value) in VEHICLE_TABLES.into_iter().zip(vehicle.table_values(shop)) {
                vehicle_tables.entry(table).or_default().insert(Value::from(id), value);
            }

            vehicle_tables.entry(CHOSEN_SLOT_TABLE).or_default().extend(vehicle.chosen_slot_entry());
            vehicle_tables.entry(FIELD_MODIFICATION_TABLE).or_default().extend(vehicle.field_modifications_entry(shop));

            for &tankman_id in vehicle.crew.iter().flatten() {
                tankman_tables.entry(TANKMAN_VEHICLE_TABLE).or_default().insert(Value::from(tankman_id), Value::from(id));
            }

        }

        for (&id, descr) in tankmen {
            tankman_tables.entry(TANKMAN_DESCR_TABLE).or_default().insert(Value::from(id), Value::Bytes(descr.encode()));
        }

        BTreeMap::from([
            (Value::from(ItemType::Vehicle as i64), tables_value(vehicle_tables)),
            (Value::from(ItemType::Tankman as i64), tables_value(tankman_tables)),
        ])

    }

    /// The account's money, its research (every vehicle of this shop, and the modules of
    /// its own) and its limits, a new account's.
    fn stats(&self, shop: &Shop) -> Value {

        let unlocks = self.vehicles.values()
            .flat_map(|vehicle| vehicle.descr.module_int_descrs())
            .chain(shop.vehicle_descrs())
            .map(|cd| Value::from(cd.to_int()));

        // Only those of an elite vehicle can have its slot chosen.
        let elite_vehicles = shop.slot_choice_vehicle_descrs()
            .map(|cd| Value::from(cd.to_int()));

        let mut stats = wgtk::pickle!({
            "equipCoin": 0,
            "eventCoin": 0,
            "bpcoin": 0,
            "slots": SLOTS,
            "berths": BERTHS,
            "unlocks": (Value::Set(unlocks.collect())),
            "eliteVehicles": (Value::Set(elite_vehicles.collect())),
            "multipliedXPVehs": (Value::Set(BTreeSet::new())),
            "multipliedRankedBattlesVehs": (Value::Set(BTreeSet::new())),
            "vehTypeXP": {},
            "vehTypeLocks": {},
            "globalVehicleLocks": {},
            "maxResearchedLevelByNation": {},
            "prestigeMilestonesAchieved": {},
            "weeklyVehicleCrystals": {},
            "restrictions": {},
            "dossier": (Value::Bytes(Vec::new())),
            "clanInfo": None,
            "language": "en",
            "XPpp": 0.0,
            "accOnline": 0,
            "accOffline": 0,
            "applyAdditionalXPCount": 0,
            "applyAdditionalWoTPlusXPCount": 0,
            "dailyPlayHours": [0],
            "playLimits": ((172800, ""), (1209600, "")),
            "dummySessionStats": {
                "base": {"credits": 0, "xp": 0},
                "premium": {"credits": 0, "xp": 0},
                "totalDailyAppliedAdditionalXP": 0,
            },
            "denunciationsLeft": 10,
            "finPswdAttemptsLeft": 5,
            "hasFinPassword": false,
            "freeTMenLeft": 0,
            "freeVehiclesLeft": 0,
            "vehicleSellsLeft": 5,
            "fortResource": 0,
            "tkillIsSuspected": false,
        });

        if let Value::Dict(stats) = &mut stats {
            stats.extend(self.money.stats_values().map(|(name, amount)| (Value::from(name), amount)));
        }

        stats

    }

}

/// Have so many of each of these items in this depot, none of one removing it.
fn change_depot(depot: &mut HashMap<IntCompactDescr, u32>, counts: &[(IntCompactDescr, u32)]) {
    for &(descr, count) in counts {
        if count > 0 {
            depot.insert(descr, count);
        } else {
            depot.remove(&descr);
        }
    }
}

/// What the client is told to have so many of each of these items in the depot, as [`change_depot`] does.
fn depot_change_value(counts: &[(IntCompactDescr, u32)]) -> Value {
    Value::Dict(counts.iter()
        .map(|&(descr, count)| (Value::from(descr.to_int()), if count > 0 { Value::from(count) } else { Value::None }))
        .collect())
}

/// How many of each item are in this depot, as the client reads them.
fn depot_value(depot: &HashMap<IntCompactDescr, u32>) -> Value {
    Value::Dict(depot.iter()
        .map(|(descr, &count)| (Value::from(descr.to_int()), Value::from(count)))
        .collect())
}

/// What this amount is once given this much more, or less, staying between none and [`MONEY_MAX`].
fn given_amount(amount: i64, given: i64) -> i64 {
    amount.saturating_add(given).clamp(0, amount.max(MONEY_MAX))
}

impl Money {

    /// None at all.
    pub const NONE: Self = Self {
        credits: 0,
        gold: 0,
        bonds: 0,
        free_xp: 0,
    };

    /// So many credits.
    pub const fn of_credits(credits: i64) -> Self {
        Self { credits, ..Self::NONE }
    }

    /// So much gold.
    pub const fn of_gold(gold: i64) -> Self {
        Self { gold, ..Self::NONE }
    }

    /// So many bonds.
    pub const fn of_bonds(bonds: i64) -> Self {
        Self { bonds, ..Self::NONE }
    }

    /// So much free experience.
    pub const fn of_free_xp(free_xp: i64) -> Self {
        Self { free_xp, ..Self::NONE }
    }

    /// Whether it pays this price.
    pub fn covers(self, price: Self) -> bool {
        self.credits >= price.credits &&
            self.gold >= price.gold &&
            self.bonds >= price.bonds &&
            self.free_xp >= price.free_xp
    }

    /// What it is once given this much more, taken if negative: no amount goes below none, nor above [`MONEY_MAX`] by it.
    pub fn with_given(self, given: Self) -> Self {
        Self {
            credits: given_amount(self.credits, given.credits),
            gold: given_amount(self.gold, given.gold),
            bonds: given_amount(self.bonds, given.bonds),
            free_xp: given_amount(self.free_xp, given.free_xp),
        }
    }

    /// Each of its amounts, by its name in the `stats` of the account's data.
    fn stats_values(self) -> [(&'static str, Value); 4] {
        [
            ("credits", Value::from(self.credits)),
            ("gold", Value::from(self.gold)),
            ("crystal", Value::from(self.bonds)),
            ("freeXP", Value::from(self.free_xp)),
        ]
    }

}

impl Display for Money {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} credits, {} gold, {} bonds and {} free experience", self.credits, self.gold, self.bonds, self.free_xp)
    }
}

impl Add for Money {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            credits: self.credits + other.credits,
            gold: self.gold + other.gold,
            bonds: self.bonds + other.bonds,
            free_xp: self.free_xp + other.free_xp,
        }
    }
}

impl AddAssign for Money {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sub for Money {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        self + -other
    }
}

impl SubAssign for Money {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl Neg for Money {
    type Output = Self;
    fn neg(self) -> Self {
        self * -1
    }
}

impl Mul<i64> for Money {
    type Output = Self;
    fn mul(self, count: i64) -> Self {
        Self {
            credits: self.credits * count,
            gold: self.gold * count,
            bonds: self.bonds * count,
            free_xp: self.free_xp * count,
        }
    }
}

impl DeliveredVehicle {

    /// A new vehicle of this definition: its default modules and shells, those of these consumables
    /// built in it, and a new crew trained for it, with full role experience and no skill, whose
    /// inventory ids are from this one. The passports are those of its nation.
    pub fn new(
        vehicle_def: &VehicleDef,
        consumable_defs: &[ConsumableDef],
        passports: &Passports,
        first_tankman_id: i64,
    ) -> Self {

        let nation = vehicle_def.descr.nation;
        let tankmen = vehicle_def.crew_defs.iter()
            .enumerate()
            .map(|(i, member_def)| (first_tankman_id + i as i64, TankmanDescr {
                nation,
                flags: vec![0],
                vehicle_type_id: vehicle_def.descr.type_id,
                role: member_def.main_role() as u8,
                skills_efficiency_xp: 100_000,
                skills: Vec::new(),
                last_skill_level: 0,
                free_skills: 0,
                bonus_skills: Vec::new(),
                first_name_id: passports.first_names[i % passports.first_names.len()],
                last_name_id: passports.last_names[i % passports.last_names.len()],
                icon_id: passports.icons[i % passports.icons.len()],
                free_xp: 0,
                dossier: Vec::new(),
            }))
            .collect::<BTreeMap<_, _>>();

        let vehicle = GarageVehicle {
            descr: vehicle_def.descr.clone(),
            crew: tankmen.keys().copied().map(Some).collect(),
            shells: vehicle_def.default_ammo(),
            consumables: consumable_defs.iter()
                .filter(|def| def.builtin && def.filter.allows(vehicle_def.descr.nation, &vehicle_def.tags))
                .map(|def| Some(VehicleConsumable { descr: def.compact_descr, carried: true }))
                .take(vehicle_def.consumable_places)
                .collect(),
            chosen_slot_id: None,
        };

        Self { vehicle, tankmen }

    }

    /// A vehicle to test with: a T110E4 with two tankmen, whose ids are from this one.
    #[cfg(test)]
    pub fn sample(first_tankman_id: i64) -> Self {

        let descr = VehicleDescr {
            nation: 2,
            type_id: 51,
            chassis: 1,
            engine: 2,
            fuel_tank: 3,
            radio: 4,
            turret: 5,
            gun: 6,
            optional_devices: Vec::new(),
            extra_flags: 0,
            extra: Vec::new(),
        };

        let tankmen = (first_tankman_id..first_tankman_id + 2)
            .map(|id| (id, TankmanDescr {
                nation: 2,
                flags: vec![0],
                vehicle_type_id: 51,
                role: 1,
                skills_efficiency_xp: 100_000,
                skills: Vec::new(),
                last_skill_level: 0,
                free_skills: 0,
                bonus_skills: Vec::new(),
                first_name_id: id as u16,
                last_name_id: 7,
                icon_id: 8,
                free_xp: 0,
                dossier: Vec::new(),
            }))
            .collect::<BTreeMap<_, _>>();

        let shells = [(9, 20), (1, 5)].into_iter()
            .map(|(id, count)| (IntCompactDescr { item_type: ItemType::Shell, nation: 2, id }, count))
            .collect();

        let crew = tankmen.keys().copied().map(Some).collect();
        let vehicle = GarageVehicle {
            descr,
            crew,
            shells,
            consumables: Vec::new(),
            chosen_slot_id: None,
        };

        Self { vehicle, tankmen }

    }

}

impl GarageVehicle {

    /// Its value in each of the [`VEHICLE_TABLES`], this shop knowing its slots.
    fn table_values(&self, shop: &Shop) -> [Value; 12] {

        let crew_ids = Value::List(self.crew.iter().map(|id| id.map_or(Value::None, Value::from)).collect());

        [
            Value::Bytes(self.descr.encode()),
            crew_ids.clone(),
            crew_ids,
            self.shells_value(),
            self.shells_layout_value(),
            self.consumables_value(),
            self.consumables_layout_value(),
            self.devices_layout_value(shop),
            wgtk::pickle!([]),
            empty_layout(),
            Value::from(VEHICLE_SETTINGS),
            Value::from(0),
        ]

    }

    /// The slot that its player chose, if any, in the [`CHOSEN_SLOT_TABLE`].
    fn chosen_slot_entry(&self) -> Option<(Value, Value)> {
        Some((Value::from(self.descr.int_descr().to_int()), Value::from(u32::from(self.chosen_slot_id?))))
    }

    /// Its field modifications in the [`FIELD_MODIFICATION_TABLE`], if its player can choose a slot: only that one is unlocked,
    /// for free, this server not having the others. They are the steps unlocked, the choices made in some, the features that
    /// they give, and the setups switched off.
    fn field_modifications_entry(&self, shop: &Shop) -> Option<(Value, Value)> {
        let vehicle_descr = self.descr.int_descr();
        let step_id = shop.slot_choice_step_id(vehicle_descr)?;
        Some((Value::from(vehicle_descr.to_int()), Value::List(vec![
            Value::Set(BTreeSet::from([Value::from(u32::from(step_id))])),
            Value::Dict(BTreeMap::new()),
            Value::Set(BTreeSet::from([Value::from(SLOT_CHOICE_FEATURE)])),
            Value::List(Vec::new()),
        ])))
    }

    /// Its layout of shells, those it is filled up with, by its turret and gun: the shells it has.
    fn shells_layout_value(&self) -> Value {
        let layout_key = wgtk::pickle!(((self.descr.turret_int_descr().to_int()), (self.descr.gun_int_descr().to_int())));
        Value::Dict(BTreeMap::from([(layout_key, Value::List(vec![self.shells_value()]))]))
    }

    /// How many of this shell are in it.
    pub fn shell_count(&self, shell_descr: IntCompactDescr) -> u32 {
        self.shells.iter()
            .find(|&&(descr, _)| descr == shell_descr)
            .map_or(0, |&(_, count)| count)
    }

    /// Whether this consumable is in it, not used up.
    fn carries_consumable(&self, descr: IntCompactDescr) -> bool {
        self.consumables.iter()
            .flatten()
            .any(|consumable| consumable.carried && consumable.descr == descr)
    }

    /// The vehicle's setups, as the battle gives them to its vehicle: its loadouts of
    /// shells, equipment, optional devices in its `device_slot_count` slots, and boosters, of which there are none yet.
    pub fn setups(&self, device_slot_count: usize) -> Value {
        wgtk::pickle!({
            "boostersSetups": [[]],
            "devicesSetups": [(self.devices_value(device_slot_count))],
            "eqsSetups": [(self.consumables_value())],
            "shellsSetups": [(self.shells_value())],
        })
    }

    /// Its layout of optional devices, in its slots as this shop knows them: those that it has.
    fn devices_layout_value(&self, shop: &Shop) -> Value {
        let slot_count = shop.device_slot_count(self.descr.int_descr());
        Value::List(vec![self.devices_value(slot_count)])
    }

    /// The optional devices that it has as the account lists them, in each of its `slot_count` slots, 0 in an empty one.
    fn devices_value(&self, slot_count: usize) -> Value {
        Value::List(self.descr.device_int_descrs(slot_count).into_iter()
            .map(|device_descr| Value::from(device_descr.map_or(0, |device_descr| device_descr.to_int())))
            .collect())
    }

    /// The consumables that it has as the account lists them, by place, 0 in an empty one.
    fn consumables_value(&self) -> Value {
        Value::List(self.consumables.iter()
            .map(|consumable| match consumable {
                Some(consumable) if consumable.carried => Value::from(consumable.descr.to_int()),
                _ => Value::from(0),
            })
            .collect())
    }

    /// Its layout of consumables, those chosen for it, as [`Self::consumables_value`].
    fn consumables_layout_value(&self) -> Value {
        let descrs = self.consumables.iter()
            .map(|consumable| Value::from(consumable.map_or(0, |consumable| consumable.descr.to_int())))
            .collect();
        Value::List(vec![Value::List(descrs)])
    }

    /// Its shells as the account lists them, `[shell, count, ...]`.
    fn shells_value(&self) -> Value {
        Value::List(self.shells.iter()
            .flat_map(|&(cd, count)| [Value::from(cd.to_int()), Value::from(count)])
            .collect())
    }

}

/// The layout of a vehicle without any item of a kind.
fn empty_layout() -> Value {
    wgtk::pickle!([[]])
}

/// The tables of an item type, by name, as the client reads them.
fn tables_value(tables: BTreeMap<&str, BTreeMap<Value, Value>>) -> Value {
    Value::dict(tables.into_iter().map(|(name, table)| (name, Value::Dict(table))))
}

/// The personal missions of an account that has none.
fn potapov_quests() -> Value {
    wgtk::pickle!({
        "activeCampaigns": [],
        // The progress of no quest.
        "compDescr": (Value::Bytes(Vec::new())),
        "lastActiveOperationID": None,
        "regular": (empty_campaign()),
        "pm2": (empty_campaign()),
        "pm3": (empty_campaign()),
        "pm4": (empty_campaign()),
        "tiles": (Value::Set(BTreeSet::new())),
    })
}

/// A campaign of personal missions with none selected.
fn empty_campaign() -> Value {
    wgtk::pickle!({
        "lastIDs": {},
        "rewards": ({}, {}),
        "selected": (Value::Set(BTreeSet::new())),
        "slots": 3,
    })
}

/// What the client caches of the account's state on the server, notably that it may
/// spend its money, and the locks of its vehicles.
fn cache(vehicle_locks: Value) -> Value {
    wgtk::pickle!({
        "isResourcesConsumptionAllowed": true,
        "isEmergencyModeEnabled": false,
        "isFinPswdVerified": false,
        "isSsrPlayEnabled": false,
        "SPA": {},
        "activeOrders": {},
        "clanFortState": 0,
        "clanMembers": {},
        "comp7": {"isOnline": false, "qualification": {"battles": [], "state": "in_progress"}},
        "dynamicCurrencies": {},
        "entitlements": {},
        "gameRestrictions": {"payment": {}, "privateChat": {}, "publicChat": {}, "session": {}, "settings": {}},
        "giftsData": {"isReady": false},
        "potapovQuestIDs": {},
        "vehsLock": (vehicle_locks),
    })
}

/// The ids of the names and portraits a nation's tankmen are given: those of its first
/// normal group of men, which the client checks theirs against.
#[derive(Debug)]
pub struct Passports {
    /// The ids of the first names.
    first_names: Vec<u16>,
    /// The ids of the last names.
    last_names: Vec<u16>,
    /// The ids of the portraits.
    icons: Vec<u16>,
}

impl Passports {

    /// Read those of this nation, by its index in [`NATIONS`].
    pub fn load(fs: &ResFilesystem, nation: u8) -> io::Result<Self> {
        let nation_name = NATIONS.get(nation as usize)
            .ok_or_else(|| item_def::invalid(format!("no nation {nation}")))?;
        let config = item_def::read_xml(fs, &format!("scripts/item_defs/tankmen/{nation_name}.xml"))?;
        let group = config.get_child_element("normalGroups").into_iter()
            .flat_map(Element::iter_child_elements)
            .map(|(_, group)| group)
            .find(|group| group.get_child_string("sex").map(str::trim) == Some("male")
                && group.get_child_boolean("notInShop") != Some(true))
            .ok_or_else(|| item_def::invalid(format!("no group of men among the {nation_name} tankmen")))?;

        Ok(Self {
            first_names: Self::read_ids(group, "firstNames", nation_name)?,
            last_names: Self::read_ids(group, "lastNames", nation_name)?,
            icons: Self::read_ids(group, "icons", nation_name)?,
        })
    }

    /// The ids of this section of a nation's group of tankmen, each named `_<id>` there.
    fn read_ids(group: &Element, name: &str, nation_name: &str) -> io::Result<Vec<u16>> {

        let ids = group.get_child_element(name).into_iter()
            .flat_map(Element::iter_children_all)
            .filter_map(|(key, _)| key.strip_prefix('_')?.parse().ok())
            .collect::<Vec<_>>();

        if ids.is_empty() {
            return Err(item_def::invalid(format!("no {name} for the {nation_name} tankmen")));
        }

        Ok(ids)

    }

}

/// A value as streamed: pickled, then zlib-compressed.
pub fn compress(value: &Value) -> io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    pickle::to_writer(&mut encoder, value)?;
    encoder.finish()
}

/// The description of a resource stream: the pickled `(len, crc32)` the client checks
/// the data against (`game.onStreamComplete`), the CRC signed as Python 2's
/// `zlib.crc32` gives it.
pub fn resource_description(data: &[u8]) -> Vec<u8> {
    let crc32 = crc32fast::hash(data) as i32;
    let description = Value::Tuple(vec![Value::I64(data.len() as i64), Value::I64(crc32.into())]);
    pickle::to_bytes(&description)
}


#[cfg(test)]
mod tests {

    use wgtk::app::entity::EntityId;
    use wgtk::app::db::BaseId;

    use crate::res::consumable::{ConsumableFilter, ConsumableKind};
    use crate::res::item_price::{ItemPrices, ListedVehicle};
    use crate::res::item_def::VehicleClass;

    use super::*;

    /// Vehicles bought get the next inventory ids, and their price is taken.
    #[test]
    fn bought_vehicles() {

        let money = Money { credits: 100, gold: 10, ..Money::NONE };
        let mut garage = Garage { money, ..Garage::default() };
        assert!(!garage.money.covers(Money::of_gold(11)));
        assert_eq!(garage.next_tankman_id(), 1);

        let delivered = DeliveredVehicle::sample(1);
        assert_eq!(garage.buy(delivered.clone(), Money { credits: 40, gold: 10, ..Money::NONE }), 1);
        assert_eq!(garage.next_tankman_id(), 3);
        assert_eq!(garage.buy(DeliveredVehicle::sample(3), Money::default()), 2);

        assert_eq!(garage.money, Money::of_credits(60));
        assert_eq!(garage.vehicle(1), Some(&delivered.vehicle));
        assert!(garage.has_vehicle(delivered.vehicle.descr.int_descr()));

    }

    /// A vehicle that the shop has locked is shown so, bought or already there, another isn't.
    #[test]
    fn locked_vehicles() {

        let mut garage = Garage::default();
        let locked = DeliveredVehicle::sample(1);
        let locked_descr = locked.vehicle.descr.int_descr();
        let vehicle_id = garage.buy(locked, Money::default());

        let mut prices = ItemPrices::default();
        prices.vehicles.push(ListedVehicle {
            descr: locked_descr,
            class: VehicleClass::HeavyTank,
            reserved: false,
            locked: true,
            device_slot_count: 3,
            slot_choice_step_id: Some(6),
        });
        let shop = Shop::new(&prices).unwrap();
        prices.vehicles[0].locked = false;
        let open_shop = Shop::new(&prices).unwrap();

        let locks = wgtk::pickle!({ (vehicle_id): (Value::Tuple(vec![Value::from(16i64), Value::from(0i64)])) });
        assert_eq!(garage.bought_value(vehicle_id, &shop)[2].1, wgtk::pickle!({ "vehsLock": (locks.clone()) }));
        assert_eq!(garage.vehicle_locks_value(&garage.vehicles, &shop), locks);
        assert_eq!(garage.vehicle_locks_value(&garage.vehicles, &open_shop), wgtk::pickle!({}));

    }

    /// The client is given all the money, whole or changed, and a price is paid in each of its kinds.
    #[test]
    fn all_money() {

        let money = Money { credits: 4, gold: 3, bonds: 2, free_xp: 1 };
        for price in [Money::of_credits(5), Money::of_gold(4), Money::of_bonds(3), Money::of_free_xp(2)] {
            assert!(!money.covers(price) && (money + price).covers(price));
            assert_eq!(money + price - price, money);
        }

        let garage = Garage { money, ..Garage::default() };
        let Value::Dict(stats) = garage.stats(&Shop::new(&ItemPrices::default()).unwrap()) else { panic!("not a dict") };
        let [(_, Value::Dict(changed))] = garage.money_value() else { panic!("not a dict") };
        for (name, amount) in [("credits", 4i64), ("gold", 3), ("crystal", 2), ("freeXP", 1)] {
            assert_eq!(stats[&Value::from(name)], Value::from(amount));
            assert_eq!(changed[&Value::from(name)], Value::from(amount));
        }

    }

    /// Shells put in a vehicle come from it and from the depot first, those taken out go there, and
    /// only the others are bought.
    #[test]
    fn refilled_shells() {

        let mut garage = Garage { money: Money::of_credits(100), ..Garage::default() };
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        let [(first, _), (second, _)] = garage.vehicle(vehicle_id).unwrap().shells[..] else { panic!("not two shells") };
        garage.depot_shells.insert(second, 4);
        assert_eq!(garage.shell_refill(vehicle_id + 1, vec![(second, 12)]), None);

        let refill = garage.shell_refill(vehicle_id, vec![(second, 12)]).unwrap();
        assert_eq!(refill, ShellRefill {
            shells: vec![(second, 12), (first, 0)],
            depot_shells: vec![(second, 0), (first, 20)],
            bought_shells: vec![(second, 3)],
        });

        let shells = refill.shells.clone();
        let refill = VehicleRefill { vehicle_id, shells: Some(refill), consumables: None };
        garage.refill(&refill, Money::of_credits(30));
        assert_eq!(garage.money, Money::of_credits(70));
        assert_eq!(garage.vehicle(vehicle_id).unwrap().shells, shells);
        assert_eq!(garage.depot_shells, HashMap::from([(first, 20)]));

        let back = garage.shell_refill(vehicle_id, vec![(first, 15), (second, 12)]).unwrap();
        assert!(back.bought_shells.is_empty());

    }

    /// Consumables put in a vehicle come from it and from the depot first, those taken out go there, but for the
    /// built-in ones, and one used up is bought again.
    #[test]
    fn refilled_consumables() {

        let [first, second, builtin] = [5, 3, 180].map(|id| IntCompactDescr { item_type: ItemType::Equipment, nation: 15, id });
        let builtin_def = ConsumableDef {
            compact_descr: builtin,
            kind: ConsumableKind::RepairKit,
            filter: ConsumableFilter::Any,
            builtin: true,
            cooldown: 60.0,
            repair_speed_factor: 1.15,
            stun_duration_factor: 1.0,
            crew_hit_chance_factor: 1.0,
            fire_chance_factor: 1.0,
            automatic: false,
            engine_power_factor: 1.0,
            turret_speed_factor: 1.0,
            crew_level_increase: 0.0,
        };
        let defs = [builtin_def];

        let mut garage = Garage::default();
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        garage.depot_consumables.insert(first, 1);
        assert_eq!(garage.consumable_refill(vehicle_id + 1, vec![Some(first)], &defs), None);

        let refill = garage.consumable_refill(vehicle_id, vec![Some(first), None, Some(second), None], &defs).unwrap();
        assert_eq!(refill.consumables.len(), 3);
        assert_eq!(refill.depot_consumables, [(first, 0), (second, 0)]);
        assert_eq!(refill.bought_descrs, [second]);

        garage.refill(&VehicleRefill { vehicle_id, shells: None, consumables: Some(refill) }, Money::default());
        assert!(garage.depot_consumables.is_empty());
        let vehicle = garage.vehicles.get_mut(&vehicle_id).unwrap();
        assert_eq!(vehicle.consumables_value(), wgtk::pickle!([1531, 0, 1019]));
        vehicle.consumables[2].as_mut().unwrap().carried = false;
        assert_eq!(vehicle.consumables_value(), wgtk::pickle!([1531, 0, 0]));
        assert_eq!(vehicle.consumables_layout_value(), wgtk::pickle!([[1531, 0, 1019]]));

        let refill = garage.consumable_refill(vehicle_id, vec![Some(builtin), Some(second)], &defs).unwrap();
        assert_eq!(refill.depot_consumables, [(second, 0), (first, 1)]);
        assert_eq!(refill.bought_descrs, [second]);
        garage.refill(&VehicleRefill { vehicle_id, shells: None, consumables: Some(refill) }, Money::default());

        let refill = garage.consumable_refill(vehicle_id, vec![None], &defs).unwrap();
        assert!(refill.consumables.is_empty() && refill.bought_descrs.is_empty());
        assert_eq!(refill.depot_consumables, [(second, 1)]);

    }

    /// A slot chosen is told by the vehicle's type, as is the only field modification that it has.
    #[test]
    fn chosen_slot() {

        let mut garage = Garage { money: Money::of_credits(100), ..Garage::default() };
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        let vehicle_descr = garage.vehicle(vehicle_id).unwrap().descr.int_descr();
        let mut prices = ItemPrices::default();
        prices.vehicles.push(ListedVehicle {
            descr: vehicle_descr,
            class: VehicleClass::TankDestroyer,
            reserved: false,
            locked: false,
            device_slot_count: 3,
            slot_choice_step_id: Some(6),
        });
        let shop = Shop::new(&prices).unwrap();
        let vehicle = garage.vehicle(vehicle_id).unwrap();
        assert_eq!(vehicle.chosen_slot_entry(), None);
        assert_eq!(vehicle.field_modifications_entry(&shop).unwrap().1, Value::List(vec![
            Value::Set(BTreeSet::from([Value::from(6)])),
            wgtk::pickle!({}),
            Value::Set(BTreeSet::from([Value::from(3)])),
            wgtk::pickle!([]),
        ]));

        garage.choose_slot(vehicle_id, 4, Money::of_credits(30));
        assert_eq!(garage.money, Money::of_credits(70));
        let vehicle = garage.vehicle(vehicle_id).unwrap();
        assert_eq!(vehicle.chosen_slot_entry(), Some((Value::from(vehicle_descr.to_int()), Value::from(4))));

    }

    /// Optional devices mounted come from the depot first, one only moved to another slot neither bought nor kept, and those
    /// taken off go to the depot unless destroyed.
    #[test]
    fn refitted_devices() {

        let [first, second, third] = [77, 82, 87].map(|id| IntCompactDescr { item_type: ItemType::OptionalDevice, nation: 15, id });
        let mut garage = Garage { money: Money::of_credits(100), ..Garage::default() };
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        garage.depot_devices.insert(first, 1);
        assert_eq!(garage.device_refit(vehicle_id + 1, &[Some(first)], None), None);

        let refit = garage.device_refit(vehicle_id, &[Some(first), None, Some(second)], None).unwrap();
        assert_eq!((&refit.depot_devices[..], &refit.bought_descrs[..]), (&[(first, 0)][..], &[second][..]));
        garage.refit(&refit, Money::of_credits(30));
        assert_eq!(garage.money, Money::of_credits(70));
        assert!(garage.depot_devices.is_empty());
        let vehicle = garage.vehicle(vehicle_id).unwrap();
        assert_eq!(vehicle.devices_value(3), wgtk::pickle!([(first.to_int()), 0, (second.to_int())]));

        let refit = garage.device_refit(vehicle_id, &[Some(second), Some(third), None], None).unwrap();
        assert_eq!((&refit.depot_devices[..], &refit.bought_descrs[..]), (&[(first, 1)][..], &[third][..]));
        garage.refit(&refit, Money::NONE);

        let refit = garage.device_refit(vehicle_id, &[None, Some(third), None], Some(second)).unwrap();
        assert!(refit.depot_devices.is_empty() && refit.bought_descrs.is_empty());
        garage.refit(&refit, Money::NONE);
        assert_eq!(garage.depot_devices, HashMap::from([(first, 1)]));
        assert_eq!(garage.vehicle(vehicle_id).unwrap().descr.optional_devices, [None, Some(87)]);

    }

    /// A garage is told what a battle took from it once settled: the last spare of the depot gone, the money paid. Its vehicle,
    /// locked until then, no longer is.
    #[test]
    fn settled_battle() {

        let [first, second] = [5, 3].map(|id| IntCompactDescr { item_type: ItemType::Equipment, nation: 15, id });
        let mut garage = Garage { money: Money::of_credits(100), ..Garage::default() };
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        garage.vehicles.get_mut(&vehicle_id).unwrap().consumables = vec![Some(VehicleConsumable { descr: first, carried: true })];
        garage.depot_consumables.extend([(first, 1), (second, 2)]);

        let shop = Shop::new(&ItemPrices::default()).unwrap();
        let battle = EntityRef::new(BaseId(1), EntityId(7));
        let mut settled = garage.clone();
        garage.battles.insert(vehicle_id, battle);
        let lock = Value::Tuple(vec![Value::from(1i64), Value::from(0i64)]);
        assert_eq!(garage.vehicle_in_battle(battle), Some(vehicle_id));
        assert_eq!(garage.vehicle_locks_value(&garage.vehicles, &shop), wgtk::pickle!({ (vehicle_id): (lock) }));

        settled.depot_consumables.remove(&first);
        settled.money = Money::of_credits(40);
        let expected = settled.clone();
        let [(_, inventory), (_, stats), (_, cache)] = garage.settle(settled, vehicle_id, &shop);
        assert_eq!(garage, expected);
        assert_eq!(stats, Value::dict(Money::of_credits(40).stats_values()));
        assert_eq!(cache, wgtk::pickle!({ "vehsLock": { (vehicle_id): (Value::None) } }));

        let Value::Dict(inventory) = inventory else { panic!("not a dict") };
        assert_eq!(
            inventory[&Value::from(ItemType::Equipment as i64)],
            Value::Dict(BTreeMap::from([
                (Value::from(first.to_int()), Value::None),
                (Value::from(second.to_int()), Value::from(2)),
            ])),
        );

    }

    /// Tankmen out of any crew are in the barracks, an empty place has none, and shells in
    /// no vehicle are in the depot.
    #[test]
    fn barracks_and_depot() {

        let mut garage = Garage::default();
        let vehicle_id = garage.buy(DeliveredVehicle::sample(1), Money::default());
        let vehicle = garage.vehicles.get_mut(&vehicle_id).unwrap();
        let shell_descr = vehicle.shells[0].0;
        vehicle.crew[0] = None;
        garage.depot_shells.insert(shell_descr, 30);
        assert_eq!(garage.crewed_vehicle(vehicle_id).unwrap().crew_descrs.len(), 1);

        let Value::Dict(inventory) = garage.inventory(&Shop::new(&ItemPrices::default()).unwrap()) else { panic!("not a dict") };
        assert_eq!(
            inventory[&Value::from(ItemType::Shell as i64)],
            Value::Dict(BTreeMap::from([(Value::from(shell_descr.to_int()), Value::from(30))])),
        );

        let Value::Dict(tankmen) = &inventory[&Value::from(ItemType::Tankman as i64)] else { panic!("not a dict") };
        let vehicles = &tankmen[&Value::from(TANKMAN_VEHICLE_TABLE)];
        assert_eq!(vehicles, &Value::Dict(BTreeMap::from([(Value::from(2), Value::from(vehicle_id))])));

    }

}
