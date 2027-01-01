//! The shop: prices, exchange rates and costs of the game, sent in answer to
//! `CMD_SYNC_SHOP` as a zlib-compressed pickled dict that the client keeps in its
//! persistent cache, and read through its `Shop.pyc` and its `ShopRequester`.
//!
//! The constants are the EU server's, the items' prices those of the game's definitions.
//! Every vehicle but those reserved to the game is sold, its hidden ones included.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::io;

use bitflags::bitflags;

use wgtk::pickle::{Global, Value};

use crate::res::item_def::{VehicleClass, VehicleDef, NATIONS};
use crate::res::item_descr::{IntCompactDescr, ItemType};
use crate::res::item_price::{ItemPrices, Price};
use crate::res::device::DeviceDef;

use super::account::{self, Money};


/// What each member of a new crew costs by its training, `tankmanCost`: 50 %, 75 % or 100 %.
const TANKMAN_COSTS: [Money; 3] = [
    Money::NONE,
    Money::of_credits(20_000),
    Money::of_gold(200),
];
/// What taking an optional device off a vehicle costs, without destroying it, `paidRemovalCost`.
const DEVICE_REMOVAL_PRICE: Money = Money::of_gold(10);
/// The same for one sold for bonds, tagged `deluxe`, `paidDeluxeRemovalCost`.
const DELUXE_DEVICE_REMOVAL_PRICE: Money = Money::of_bonds(200);
/// What choosing another slot of a vehicle costs, by its level, in credits, `customRoleSlotChangeCost`: the first choice is free.
const SLOT_CHANGE_CREDITS: [(i64, i64); 6] = [
    (6, 10_000),
    (7, 25_000),
    (8, 50_000),
    (9, 100_000),
    (10, 150_000),
    (11, 200_000),
];
/// Why an optional device isn't put in a slot that its vehicle doesn't have.
const NO_DEVICE_SLOT_REFUSAL: &str = "This vehicle doesn't have this equipment slot";
/// The `rentPeriod` of a vehicle bought for good.
const NOT_RENTED: i32 = -1;

bitflags! {

    /// What comes with a vehicle bought, as the client's `BUY_VEHICLE_FLAG`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct BuyVehicleFlags: i32 {
        /// Its crew.
        const CREW = 1;
        /// Its shells.
        const SHELLS = 16;
    }

}


/// The shop.
#[derive(Debug)]
pub struct Shop {
    /// Its data, as streamed.
    pub data: Vec<u8>,
    /// Every item's price.
    prices: HashMap<IntCompactDescr, Price>,
    /// The vehicles it sells, and their class.
    vehicles: HashMap<IntCompactDescr, VehicleClass>,
    /// The vehicles that can't go into battle, see [`Self::is_vehicle_locked`].
    locked_vehicle_descrs: HashSet<IntCompactDescr>,
    /// How many slots each vehicle has for optional devices.
    device_slot_counts: HashMap<IntCompactDescr, usize>,
    /// The step of their field modifications that lets a player choose a slot of each vehicle that has options for it.
    slot_choice_step_ids: HashMap<IntCompactDescr, u16>,
}

/// A vehicle a client buys, as it asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VehiclePurchase {
    /// Which one.
    pub vehicle_descr: IntCompactDescr,
    /// Whether it is only rented.
    pub rented: bool,
    /// Whether its shells are paid with it.
    shells: bool,
    /// What each member of its crew costs, if paid with it.
    tankman_cost: Option<Money>,
}

/// What a client puts in one of its vehicles, as it asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VehicleLayoutRequest {
    /// The vehicle's inventory id.
    pub vehicle_id: i64,
    /// Its shells in their new order, and how many of each, none if they don't change.
    pub shells: Option<Vec<(IntCompactDescr, u32)>>,
    /// The consumable of each of its places, then the booster of each of those of its boosters if given, none in an empty
    /// one, or none at all if they don't change.
    pub consumables: Option<Vec<Option<IntCompactDescr>>>,
}

/// What a client does with the optional devices of one of its vehicles, as it asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRequest {
    /// The vehicle's inventory id.
    pub vehicle_id: i64,
    /// What it does.
    pub change: DeviceChange,
}

/// A change of the optional devices of a vehicle, see [`DeviceRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceChange {
    /// It has these in its slots, from the first, those that the player doesn't have being bought.
    All {
        /// The device of each slot, none in an empty one.
        device_descrs: Vec<Option<IntCompactDescr>>,
    },
    /// It has another one in a slot, or none.
    Slot {
        /// Which slot, from 0.
        slot_index: usize,
        /// The device put there, none to only take off the one that is there.
        device_descr: Option<IntCompactDescr>,
        /// Whether the one that is there is paid for to be kept, destroyed otherwise.
        keeps_mounted: bool,
        /// Whether it is taken off with a demount kit, rather than paid for.
        uses_demount_kit: bool,
    },
}

impl Shop {

    /// The shop of these prices.
    pub fn new(prices: &ItemPrices) -> io::Result<Self> {
        let vehicles = prices.vehicles.iter()
            .filter(|vehicle| !vehicle.reserved)
            .map(|vehicle| (vehicle.descr, vehicle.class))
            .collect::<HashMap<_, _>>();
        Ok(Self {
            data: account::compress(&shop(prices, &vehicles))?,
            prices: prices.prices.iter().copied().collect(),
            vehicles,
            locked_vehicle_descrs: prices.vehicles.iter()
                .filter(|vehicle| vehicle.locked)
                .map(|vehicle| vehicle.descr)
                .collect(),
            device_slot_counts: prices.vehicles.iter()
                .map(|vehicle| (vehicle.descr, vehicle.device_slot_count))
                .collect(),
            slot_choice_step_ids: prices.vehicles.iter()
                .filter_map(|vehicle| Some((vehicle.descr, vehicle.slot_choice_step_id?)))
                .collect(),
        })
    }

    /// If the client's cached shop, given by the `(len, crc32)` of its data, is this one.
    pub fn is_cached(&self, len: i64, crc32: i64) -> bool {
        len == self.data.len() as i64 && crc32 == i64::from(crc32fast::hash(&self.data) as i32)
    }

    /// The vehicles it sells.
    pub fn vehicle_descrs(&self) -> impl Iterator<Item = IntCompactDescr> + '_ {
        self.vehicles.keys().copied()
    }

    /// The class of this vehicle, if it sells it.
    pub fn vehicle_class(&self, vehicle_descr: IntCompactDescr) -> Option<VehicleClass> {
        self.vehicles.get(&vehicle_descr).copied()
    }

    /// Whether this vehicle can't go into battle, see [`ListedVehicle::locked`]: a player may own it, its
    /// client showing it as locked.
    ///
    /// [`ListedVehicle::locked`]: crate::res::item_price::ListedVehicle::locked
    pub fn is_vehicle_locked(&self, vehicle_descr: IntCompactDescr) -> bool {
        self.locked_vehicle_descrs.contains(&vehicle_descr)
    }

    /// How many slots this vehicle has for optional devices.
    pub fn device_slot_count(&self, vehicle_descr: IntCompactDescr) -> usize {
        self.device_slot_counts.get(&vehicle_descr).copied().unwrap_or(0)
    }

    /// The vehicles whose player can choose a slot for optional devices.
    pub fn slot_choice_vehicle_descrs(&self) -> impl Iterator<Item = IntCompactDescr> + '_ {
        self.slot_choice_step_ids.keys().copied()
    }

    /// The step of the field modifications of this vehicle that lets its player choose a slot, if it has options for it.
    pub fn slot_choice_step_id(&self, vehicle_descr: IntCompactDescr) -> Option<u16> {
        self.slot_choice_step_ids.get(&vehicle_descr).copied()
    }

    /// What choosing another slot of a vehicle of this level costs, one being chosen already.
    pub fn slot_change_price(vehicle_level: i64) -> Money {
        SLOT_CHANGE_CREDITS.into_iter()
            .find(|&(level, _)| level == vehicle_level)
            .map_or(Money::NONE, |(_, credits)| Money::of_credits(credits))
    }

    /// What taking this optional device off a vehicle costs, without destroying it, none if it can't be: the third kind, tagged
    /// `modernized_2` or `modernized_3`, is only for a money that this server doesn't have.
    pub fn device_removal_price(device_def: &DeviceDef) -> Option<Money> {
        if device_def.removable {
            Some(Money::NONE)
        } else if device_def.has_tag("modernized_2") || device_def.has_tag("modernized_3") {
            None
        } else if device_def.has_tag("deluxe") {
            Some(DELUXE_DEVICE_REMOVAL_PRICE)
        } else {
            Some(DEVICE_REMOVAL_PRICE)
        }
    }

    /// What this purchase of the vehicle of this definition costs, as the client's
    /// `getSumPrice` counts it, none if it isn't all sold for credits, gold or bonds.
    pub fn vehicle_price(&self, purchase: &VehiclePurchase, vehicle_def: &VehicleDef) -> Option<Money> {

        let mut total = self.item_price(purchase.vehicle_descr)?;
        if let Some(tankman_cost) = purchase.tankman_cost {
            total += tankman_cost * vehicle_def.crew_defs.len() as i64;
        }

        if purchase.shells {
            for (shell_descr, count) in vehicle_def.default_ammo() {
                total += self.item_price(shell_descr)? * i64::from(count);
            }
        }

        Some(total)

    }

    /// The price of an item, if in credits, gold or bonds.
    pub fn item_price(&self, descr: IntCompactDescr) -> Option<Money> {
        let price = self.prices.get(&descr)?;
        match price.currency {
            "credits" => Some(Money::of_credits(price.amount)),
            "gold" => Some(Money::of_gold(price.amount)),
            "crystal" => Some(Money::of_bonds(price.amount)),
            _ => None,
        }
    }

}

impl VehiclePurchase {

    /// Read the arguments of `CMD_BUY_VEHICLE`, none if invalid: `[shop's revision, vehicle,
    /// flags, crew's training, rent period, consumables count, consumable...]`. No
    /// consumable comes with it.
    pub fn from_args(args: &[i32]) -> Option<Self> {

        let &[_, vehicle, flags, training, rent_period, ..] = args else { return None };
        let vehicle_descr = IntCompactDescr::from_int(vehicle.into())
            .filter(|descr| descr.item_type == ItemType::Vehicle)?;

        let flags = BuyVehicleFlags::from_bits_truncate(flags);
        let tankman_cost =
            if flags.contains(BuyVehicleFlags::CREW) {
                Some(*TANKMAN_COSTS.get(usize::try_from(training).ok()?)?)
            } else {
                None
            };

        Some(Self {
            vehicle_descr,
            rented: rent_period != NOT_RENTED,
            shells: flags.contains(BuyVehicleFlags::SHELLS),
            tankman_cost,
        })

    }

}

impl VehicleLayoutRequest {

    /// Read the arguments of `CMD_SET_AND_FILL_LAYOUTS`, none if invalid: `[shop's revision, vehicle's
    /// inventory id, shells' length, shell, count..., equipment type, equipment's length, equipment,
    /// count...]`. One bought for its other price has its descriptor negated, an empty place for
    /// equipment is 0.
    pub fn from_args(args: &[i32]) -> Option<Self> {

        let &[_, vehicle_id, shells_len, ref args @ ..] = args else { return None };
        let (shells, args) = args.split_at_checked(usize::try_from(shells_len).ok()?)?;
        let &[_equipment_type, equipment_len, ref equipment @ ..] = args else { return None };
        if shells.len() % 2 != 0 || equipment.len() % 2 != 0 || usize::try_from(equipment_len).ok()? != equipment.len() {
            return None;
        }

        let shells = shells.chunks_exact(2)
            .map(|shell| {
                let descr = IntCompactDescr::from_int(shell[0].unsigned_abs().into())
                    .filter(|descr| descr.item_type == ItemType::Shell)?;
                Some((descr, u32::try_from(shell[1]).ok()?))
            })
            .collect::<Option<Vec<_>>>()?;

        let consumables = equipment.chunks_exact(2)
            .map(|equipment| {
                if equipment[0] == 0 {
                    return Some(None);
                }
                IntCompactDescr::from_int(equipment[0].unsigned_abs().into())
                    .filter(|descr| descr.item_type == ItemType::Equipment)
                    .map(Some)
            })
            .collect::<Option<Vec<_>>>()?;

        Some(Self {
            vehicle_id: vehicle_id.into(),
            shells: (!shells.is_empty()).then_some(shells),
            consumables: (!consumables.is_empty()).then_some(consumables),
        })

    }

}

/// The optional devices that a vehicle has after a [`DeviceChange`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePlan {
    /// The device of each of its slots, none in an empty one.
    pub device_descrs: Vec<Option<IntCompactDescr>>,
    /// What taking off those that it has no more costs.
    pub removal_price: Money,
    /// The one destroyed as it is taken off, if any.
    pub destroyed: Option<IntCompactDescr>,
}

impl DeviceRequest {

    /// Read the arguments of `CMD_EQUIP_OPT_DEVS_SEQUENCE`, none if invalid: `[shop's revision, vehicle's inventory id, devices'
    /// length, device...]`, an empty slot being 0.
    pub fn from_sequence_args(args: &[i32]) -> Option<Self> {

        let &[_, vehicle_id, devices_len, ref devices @ ..] = args else { return None };
        if usize::try_from(devices_len).ok()? != devices.len() {
            return None;
        }

        let device_descrs = devices.iter()
            .map(|&device| read_device(device))
            .collect::<Option<Vec<_>>>()?;
        Some(Self { vehicle_id: vehicle_id.into(), change: DeviceChange::All { device_descrs } })

    }

    /// Read the arguments of `CMD_EQUIP_OPTDEV`, none if invalid: `[shop's revision, vehicle's inventory id, device, slot, in all
    /// its setups, paid for, with a demount kit]`, the device being 0 to take off the one there.
    pub fn from_slot_args(args: &[i32]) -> Option<Self> {
        let &[_, vehicle_id, device, slot_index, _, paid, demount_kit] = args else { return None };
        Some(Self {
            vehicle_id: vehicle_id.into(),
            change: DeviceChange::Slot {
                slot_index: usize::try_from(slot_index).ok()?,
                device_descr: read_device(device)?,
                keeps_mounted: paid != 0,
                uses_demount_kit: demount_kit != 0,
            },
        })
    }

}

impl DeviceChange {

    /// What a vehicle has after this change, with these devices in its slots before it, or why it is refused.
    pub fn plan(self, mounted_descrs: &[Option<IntCompactDescr>], device_defs: &[DeviceDef]) -> Result<DevicePlan, &'static str> {
        match self {
            Self::All { device_descrs } => {
                Self::plan_all(device_descrs, mounted_descrs, device_defs)
            }
            Self::Slot { uses_demount_kit: true, .. } => {
                Err("You don't have a demount kit")
            }
            Self::Slot { slot_index, device_descr, keeps_mounted, .. } => {
                Self::plan_slot(slot_index, device_descr, keeps_mounted, mounted_descrs, device_defs)
            }
        }
    }

    /// See [`Self::plan`], for all the slots: only the devices that cost nothing to take off may be.
    fn plan_all(
        mut device_descrs: Vec<Option<IntCompactDescr>>,
        mounted_descrs: &[Option<IntCompactDescr>],
        device_defs: &[DeviceDef],
    ) -> Result<DevicePlan, &'static str> {

        if device_descrs.iter().skip(mounted_descrs.len()).any(Option::is_some) {
            return Err(NO_DEVICE_SLOT_REFUSAL);
        }

        device_descrs.resize(mounted_descrs.len(), None);
        let drops_fixed = device_defs.iter()
            .filter(|def| !def.removable)
            .map(|def| Some(def.compact_descr))
            .any(|descr| mounted_descrs.contains(&descr) && !device_descrs.contains(&descr));
        if drops_fixed {
            return Err("Demount the equipment that is there first");
        }

        Ok(DevicePlan { device_descrs, removal_price: Money::NONE, destroyed: None })

    }

    /// See [`Self::plan`], for one slot: the device there is paid for, or destroyed unless it costs nothing to take off.
    fn plan_slot(
        slot_index: usize,
        device_descr: Option<IntCompactDescr>,
        keeps_mounted: bool,
        mounted_descrs: &[Option<IntCompactDescr>],
        device_defs: &[DeviceDef],
    ) -> Result<DevicePlan, &'static str> {

        let mounted_descr = *mounted_descrs.get(slot_index).ok_or(NO_DEVICE_SLOT_REFUSAL)?;
        let mut device_descrs = mounted_descrs.to_vec();
        device_descrs[slot_index] = device_descr;

        let removed_def = device_defs.iter()
            .filter(|_| mounted_descr != device_descr)
            .find(|def| Some(def.compact_descr) == mounted_descr);

        let mut plan = DevicePlan { device_descrs, removal_price: Money::NONE, destroyed: None };
        if let Some(removed_def) = removed_def {
            if keeps_mounted {
                plan.removal_price = Shop::device_removal_price(removed_def)
                    .ok_or("This equipment can't be demounted on this server")?;
            } else if !removed_def.removable {
                plan.destroyed = mounted_descr;
            }
        }

        Ok(plan)

    }

}

/// The optional device that a client gives in a command, 0 for no device. None if it is something else.
fn read_device(device: i32) -> Option<Option<IntCompactDescr>> {
    if device == 0 {
        return Some(None);
    }
    IntCompactDescr::from_int(device.unsigned_abs().into())
        .filter(|descr| descr.item_type == ItemType::OptionalDevice)
        .map(Some)
}

/// The shop's data, selling these vehicles.
fn shop(prices: &ItemPrices, vehicles: &HashMap<IntCompactDescr, VehicleClass>) -> Value {

    let item_prices = Value::Dict(prices.prices.iter()
        .map(|(cd, price)| (Value::from(cd.to_int()), Value::dict([(price.currency, Value::from(price.amount))])))
        .collect());
    let item_prices = Value::object(Global::new("items", "ItemsPrices"), Value::dict([("_itemsPriceInfo", item_prices)]));
    let slot_change_costs = Value::Dict(SLOT_CHANGE_CREDITS.into_iter()
        .map(|(level, credits)| (Value::from(level), wgtk::pickle!({"credits": (credits)})))
        .collect());

    let not_in_shop = Value::Set(prices.not_in_shop_descrs.iter()
        .filter(|cd| !vehicles.contains_key(cd))
        .map(|cd| Value::from(cd.to_int()))
        .collect());


    wgtk::pickle!({
        "rev": 1,
        "battlePassLevelCost": {"gold": 250},
        "berthsPrices": (16, 16, [300]),
        "camouflageCost": {0: (250, 1), 7: (25000, 0), 30: (100000, 0)},
        "changeRoleCost": 0,
        "clanCreationCost": 2500,
        "crystalExchangeRate": 200,
        "customRoleSlotChangeCost": slot_change_costs,
        "dailyXPFactor": 2,
        "defaults": {"goodies": {"prices": {}}, "items": {}},
        "dropSkillsCost": {
            0: {"credits": 0, "gold": 0, "recertificationForm": 0, "xpReuseFraction": 0.8},
            1: {"credits": 20000, "gold": 0, "recertificationForm": 0, "xpReuseFraction": 0.9},
            2: {"credits": 0, "gold": 200, "recertificationForm": 0, "xpReuseFraction": 1.0},
            3: {"credits": 0, "gold": 0, "recertificationForm": 1, "xpReuseFraction": 1.0},
            4: {"credits": 100000, "gold": 0, "recertificationForm": 0, "xpReuseFraction": 1.0},
        },
        "exchangeRate": 400,
        "exchangeRateForShellsAndEqs": 400,
        "freeXPConversion": (25, 1),
        "freeXPToTManXPRate": 5,
        "goodies": {"goodies": {}, "notInShop": (empty_set()), "prices": {}},
        "isEnabledBuyingGoldEqsForCredits": true,
        "isEnabledBuyingGoldShellsForCredits": true,
        "items": {
            "camouflagePriceFactors": (per_nation(wgtk::pickle!({}))),
            "inscriptionGroupPriceFactors": (per_nation(wgtk::pickle!({}))),
            "itemPrices": item_prices,
            "notInShopCamouflages": (per_nation(empty_set())),
            "notInShopInscriptionGroups": (per_nation(empty_set())),
            "notInShopItems": not_in_shop,
            "notInShopPlayerEmblemGroups": (empty_set()),
            "notInShopProgressionLvlItems": {},
            "operationPrices": {},
            "playerEmblemGroupPriceFactors": {},
            "progressionLvlPrices": {},
            "vehicleCamouflagePriceFactors": {},
            "vehicleSellPriceFactors": {},
            "vehiclesNotToBuy": (empty_set()),
            "vehiclesRentPrices": {},
            "vehiclesToSellForGold": (empty_set()),
        },
        "paidDeluxeRemovalCost": {"crystal": (DELUXE_DEVICE_REMOVAL_PRICE.bonds)},
        "paidModernized1RemovalCost": {"gold": (DEVICE_REMOVAL_PRICE.gold)},
        "paidModernized2RemovalCost": {"equipCoin": 50},
        "paidModernized3RemovalCost": {"equipCoin": 100},
        "paidRemovalCost": {"gold": (DEVICE_REMOVAL_PRICE.gold)},
        "paidTrophyBasicRemovalCost": {"gold": (DEVICE_REMOVAL_PRICE.gold)},
        "paidTrophyUpgradedRemovalCost": {"gold": (DEVICE_REMOVAL_PRICE.gold)},
        "playerEmblemCost": {0: (15, 1), 7: (1500, 0), 30: (6000, 0)},
        "playerInscriptionCost": {"nations": {}, 0: (15, 1), 7: (1500, 0), 30: (6000, 0)},
        "premiumCost": {1: 250, 3: 650, 7: 1250, 14: 1800, 30: 2500, 90: 7500, 180: 13500, 360: 24000},
        "restore_config": {
            "tankmen": {
                "creditsCost": 60000, "creditsDuration": 2764800, "freeDuration": 172800,
                "goldCost": 20, "goldDuration": 2764800, "limit": 100,
            },
            "vehicles": {"actionCooldown": 259200, "premiumDuration": 259200, "sellToRestoreFactor": 1.1},
        },
        "sellPriceFactor": 0.5,
        "slotsPrices": (12, [("credits", 250000)]),
        "specialPrices": {},
        "spgRedesignFeatures": {"markTargetAreaEnabled": true, "stunEnabled": true},
        "tankman": {
            "recruit": {"options": ({"credits": 0, "gold": 0, "xp": 0},)},
            "retrain": {"options": (
                {"discounts": {}, "skillsEfficiency": 0.3, "skillsEfficiencyWithRoleChange": (-1.0)},
                {"discounts": {"perk_0": 0.0, "perk_1": 0.5}, "skillsEfficiency": 0.6, "skillsEfficiencyWithRoleChange": 0.4},
                {"discounts": {"perk_0": 0.0, "perk_1": 0.5}, "skillsEfficiency": 1.0, "skillsEfficiencyWithRoleChange": 1.0},
            )},
        },
        "tankmanCost": (
            {"baseRoleLoss": 0.2, "classChangeRoleLoss": 0.2, "credits": (TANKMAN_COSTS[0].credits), "gold": (TANKMAN_COSTS[0].gold), "isPremium": false, "roleLevel": 50},
            {"baseRoleLoss": 0.1, "classChangeRoleLoss": 0.1, "credits": (TANKMAN_COSTS[1].credits), "gold": (TANKMAN_COSTS[1].gold), "isPremium": false, "roleLevel": 75},
            {"baseRoleLoss": 0.0, "classChangeRoleLoss": 0.0, "credits": (TANKMAN_COSTS[2].credits), "gold": (TANKMAN_COSTS[2].gold), "isPremium": true, "roleLevel": 100},
        ),
        "winXPFactorMode": 0,
    })

}

/// An empty set.
fn empty_set() -> Value {
    Value::Set(BTreeSet::new())
}

/// A list of this value for each nation.
fn per_nation(value: Value) -> Value {
    Value::List(vec![value; NATIONS.len()])
}


#[cfg(test)]
mod tests {

    use wgtk::res::fs::ResFilesystem;

    use super::*;

    /// A purchase is read from its command, one of no vehicle or of an unknown training
    /// refused.
    #[test]
    fn read_purchase() {

        let vehicle_descr = IntCompactDescr { item_type: ItemType::Vehicle, nation: 5, id: 24 };
        let vehicle = vehicle_descr.to_int() as i32;
        assert_eq!(VehiclePurchase::from_args(&[1, vehicle, 17, 1, -1, 0]), Some(VehiclePurchase {
            vehicle_descr,
            rented: false,
            shells: true,
            tankman_cost: Some(TANKMAN_COSTS[1]),
        }));

        let bare = VehiclePurchase::from_args(&[1, vehicle, 0, -1, 7, 0]).unwrap();
        assert!(bare.rented && !bare.shells && bare.tankman_cost.is_none());

        assert_eq!(VehiclePurchase::from_args(&[1, vehicle, 1, 3, -1, 0]), None);
        assert_eq!(VehiclePurchase::from_args(&[1, vehicle + 1, 0, -1, -1, 0]), None);
        assert_eq!(VehiclePurchase::from_args(&[1, vehicle]), None);

    }

    /// The optional devices of a vehicle are read from their commands, all of them or one, and anything else is refused.
    #[test]
    fn read_devices() {

        let device_descr = IntCompactDescr { item_type: ItemType::OptionalDevice, nation: 15, id: 82 };
        let device = device_descr.to_int() as i32;
        assert_eq!(DeviceRequest::from_sequence_args(&[1, 7, 3, 0, device, 0]), Some(DeviceRequest {
            vehicle_id: 7,
            change: DeviceChange::All { device_descrs: vec![None, Some(device_descr), None] },
        }));
        assert_eq!(DeviceRequest::from_sequence_args(&[1, 7, 3, 0, device]), None);
        assert_eq!(DeviceRequest::from_sequence_args(&[1, 7, 1, 1531]), None);

        let removal = DeviceChange::Slot {
            slot_index: 2,
            device_descr: None,
            keeps_mounted: true,
            uses_demount_kit: false,
        };
        assert_eq!(DeviceRequest::from_slot_args(&[1, 7, 0, 2, 1, 1, 0]), Some(DeviceRequest { vehicle_id: 7, change: removal }));
        assert_eq!(DeviceRequest::from_slot_args(&[1, 7, device, -1, 1, 1, 0]), None);

    }

    /// An optional device is paid for to be kept, 10 gold or 200 bonds, or destroyed, and one that isn't free to take off has to
    /// be before others are put, with the game's `res` directory in `WGT_RES_PATH`.
    #[test]
    fn real_device_plans() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let mut device_defs = DeviceDef::load_all(&ResFilesystem::new(res).unwrap()).unwrap();
        let [rammer, deluxe, free] = [82, 43, 93].map(|id| Some(IntCompactDescr { item_type: ItemType::OptionalDevice, nation: 15, id }));
        let deluxe_def = device_defs.iter().find(|def| Some(def.compact_descr) == deluxe).unwrap();
        assert!(deluxe_def.has_tag("deluxe"));

        // None of the game's is free to take off for now.
        device_defs.iter_mut().find(|def| Some(def.compact_descr) == free).unwrap().removable = true;

        let mounted_descrs = [rammer, deluxe, None];
        for (slot_index, keeps_mounted, removal_price, destroyed) in [
            (0, true, Money::of_gold(10), None),
            (1, true, Money::of_bonds(200), None),
            (1, false, Money::NONE, deluxe),
            (2, false, Money::NONE, None),
        ] {
            let change = DeviceChange::Slot { slot_index, device_descr: None, keeps_mounted, uses_demount_kit: false };
            let plan = change.plan(&mounted_descrs, &device_defs).unwrap();
            assert_eq!((plan.device_descrs[slot_index], plan.removal_price, plan.destroyed), (None, removal_price, destroyed));
        }

        let beyond = DeviceChange::Slot { slot_index: 3, device_descr: None, keeps_mounted: true, uses_demount_kit: false };
        assert!(beyond.plan(&mounted_descrs, &device_defs).is_err());
        let with_kit = DeviceChange::Slot { slot_index: 0, device_descr: None, keeps_mounted: true, uses_demount_kit: true };
        assert!(with_kit.plan(&mounted_descrs, &device_defs).is_err());

        let added = DeviceChange::All { device_descrs: vec![deluxe, rammer, free] };
        assert_eq!(added.plan(&mounted_descrs, &device_defs).unwrap().device_descrs, [deluxe, rammer, free]);
        let dropped = DeviceChange::All { device_descrs: vec![rammer] };
        assert!(dropped.plan(&mounted_descrs, &device_defs).is_err());
        let dropped_free = DeviceChange::All { device_descrs: vec![] };
        assert_eq!(dropped_free.plan(&[free, None], &device_defs).unwrap().device_descrs, [None, None]);

    }

    /// The shells and the consumables put in a vehicle are read from their command, with empty places or
    /// without any, and one cut short is refused.
    #[test]
    fn read_layout() {

        let shell_descrs = [9, 1].map(|id| IntCompactDescr { item_type: ItemType::Shell, nation: 2, id });
        let [first, second] = shell_descrs.map(|descr| descr.to_int() as i32);
        let request = VehicleLayoutRequest {
            vehicle_id: 7,
            shells: Some(vec![(shell_descrs[0], 20), (shell_descrs[1], 0)]),
            consumables: None,
        };

        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, 4, first, 20, -second, 0, 0, 0]), Some(request.clone()));
        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, 4, first, 20, second, 0, 0, 4, 1531, 1, 0, 0]), Some(VehicleLayoutRequest {
            consumables: Some(vec![Some(IntCompactDescr::from_int(1531).unwrap()), None]),
            ..request
        }));

        let emptied = VehicleLayoutRequest::from_args(&[1, 7, 0, 0, 2, 0, 0]).unwrap();
        assert_eq!((emptied.shells, emptied.consumables), (None, Some(vec![None])));
        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, 0, 0, 2, first, 1]), None);

        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, 4, first, 20]), None);
        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, 2, first, -1, 0, 0]), None);
        assert_eq!(VehicleLayoutRequest::from_args(&[1, 7, -1, 0, 0]), None);

    }

}
