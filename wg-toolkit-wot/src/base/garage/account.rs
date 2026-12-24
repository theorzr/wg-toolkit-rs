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
use std::io;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use bitflags::bitflags;

use wgtk::res::fs::ResFilesystem;
use wgtk::pickle::{self, Value};
use wgtk::pxml::Element;
use wgtk::struct_codec;

use crate::game::item_descr::{IntCompactDescr, ItemType, TankmanDescr, VehicleDescr};
use crate::game::item_def::{self, VehicleDef, NATIONS};

use super::setting::ClientSettings;
use super::shop::Shop;


/// The free experience of every account. Our choice.
const FREE_XP: i64 = 1_000_000;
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
const EMPTY_VEHICLE_TABLES: [&str; 8] = [
    "customRoleSlots",
    "customizationExpiryTime",
    "enhancements",
    "igrCustomizationLayout",
    "layoutIndexes",
    "postProgression",
    "rent",
    "repair",
];
/// The table of the tankmen's compact descriptors, by inventory id.
const TANKMAN_DESCR_TABLE: &str = "compDescr";
/// The table of the tankmen's vehicle, by inventory id, those in the barracks not in it.
const TANKMAN_VEHICLE_TABLE: &str = "vehicle";
/// `VEHICLE_SETTINGS_FLAG`: auto repair, auto load, auto equip.
const VEHICLE_SETTINGS: i64 = 14;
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
        /// Its tankmen, by inventory id, from 1: those in no vehicle's crew are in the barracks.
        pub tankmen: BTreeMap<i64, TankmanDescr>,
        /// Its shells in the depot, how many of each: the others are held by its vehicles.
        pub depot_shells: HashMap<IntCompactDescr, u32>,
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
    }
}

struct_codec! {
    /// A vehicle of the account, no equipment on it.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct GarageVehicle {
        /// Its descriptor: nation, type and modules.
        pub descr: VehicleDescr,
        /// The inventory id of the tankman in each place of its crew, none in an empty one.
        pub crew: Vec<Option<i64>>,
        /// The shells in it, by integer descriptor, and how many of each.
        pub shells: Vec<(IntCompactDescr, u32)>,
    }
}

/// A vehicle just bought, with the tankmen of its crew.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveredVehicle {
    /// The vehicle.
    pub vehicle: GarageVehicle,
    /// Its new crew, by inventory id.
    pub tankmen: BTreeMap<i64, TankmanDescr>,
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

    /// The descriptors of the tankmen in a vehicle's crew, in crew order.
    pub fn crew_descrs(&self, vehicle: &GarageVehicle) -> impl Iterator<Item = &TankmanDescr> {
        vehicle.crew.iter()
            .flatten()
            .filter_map(|tankman_id| self.tankmen.get(tankman_id))
    }

    /// Add this vehicle and its crew, bought at this price, which it has the money for. Its
    /// inventory id.
    pub fn buy(&mut self, delivered: DeliveredVehicle, price: Money) -> i64 {
        let vehicle_id = self.vehicles.last_key_value().map_or(0, |(&id, _)| id) + 1;
        self.money = self.money.minus(price);
        self.vehicles.insert(vehicle_id, delivered.vehicle);
        self.tankmen.extend(delivered.tankmen);
        vehicle_id
    }

    /// The sections of the account's data a vehicle just bought changes: the inventory, the
    /// money and the research, its modules coming with it.
    pub fn bought_value(&self, vehicle_id: i64) -> [(&'static str, Value); 2] {

        let bought = self.vehicles.get_key_value(&vehicle_id);
        let unlocks = bought.iter()
            .flat_map(|(_, vehicle)| vehicle.descr.module_int_descrs())
            .map(|cd| Value::from(cd.to_int()));
        let crew = bought.iter()
            .flat_map(|(_, vehicle)| vehicle.crew.iter().flatten())
            .filter_map(|tankman_id| self.tankmen.get_key_value(tankman_id));

        [
            ("inventory", Value::Dict(Self::tables_inventory(bought, crew))),
            ("stats", wgtk::pickle!({
                "credits": (self.money.credits),
                "gold": (self.money.gold),
                "unlocks": (Value::Set(unlocks.collect())),
            })),
        ]

    }

    /// The data of a full sync, bringing the client to the given revision, with its
    /// settings, every vehicle of this shop researched.
    pub fn data(&self, revision: i64, settings: &ClientSettings, shop: &Shop) -> Value {
        wgtk::pickle!({
            "rev": revision,
            "inventory": (self.inventory()),
            "stats": (self.stats(shop)),
            "account": {"attrs": (ACCOUNT_ATTRS.bits())},
            "potapovQuests": (potapov_quests()),
            "cache": (cache()),
            "intUserSettings": (settings.to_value()),
        })
    }

    /// The items the account has, by item type: the vehicles' and the tankmen's tables, see
    /// [`Self::tables_inventory`], the crew skins' tables, and the other items in the depot,
    /// how many of each by integer descriptor: only shells for now.
    fn inventory(&self) -> Value {

        let mut inventory = Self::tables_inventory(&self.vehicles, &self.tankmen);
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
            ItemType::OptionalDevice,
            ItemType::Equipment,
            ItemType::Customization,
            ItemType::CrewBook,
        ];
        for item_type in item_types {
            inventory.insert(Value::from(item_type as i64), wgtk::pickle!({}));
        }

        let shell_counts = self.depot_shells.iter()
            .map(|(descr, &count)| (Value::from(descr.to_int()), Value::from(count)))
            .collect();
        inventory.insert(Value::from(ItemType::Shell as i64), Value::Dict(shell_counts));

        Value::Dict(inventory)

    }

    /// The inventory of these vehicles and tankmen, by inventory id: the tables of their state
    /// by inventory id, under their item type. A tankman of none of these vehicles is in the
    /// barracks.
    fn tables_inventory<'a>(
        vehicles: impl IntoIterator<Item = (&'a i64, &'a GarageVehicle)>,
        tankmen: impl IntoIterator<Item = (&'a i64, &'a TankmanDescr)>,
    ) -> BTreeMap<Value, Value> {

        let mut vehicle_tables = VEHICLE_TABLES.into_iter()
            .chain(EMPTY_VEHICLE_TABLES)
            .map(|table| (table, BTreeMap::new()))
            .collect::<BTreeMap<_, BTreeMap<Value, Value>>>();
        let mut tankman_tables = [TANKMAN_DESCR_TABLE, TANKMAN_VEHICLE_TABLE].into_iter()
            .map(|table| (table, BTreeMap::new()))
            .collect::<BTreeMap<_, BTreeMap<Value, Value>>>();

        for (&id, vehicle) in vehicles {

            for (table, value) in VEHICLE_TABLES.into_iter().zip(vehicle.table_values()) {
                vehicle_tables.entry(table).or_default().insert(Value::from(id), value);
            }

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
        wgtk::pickle!({
            "credits": (self.money.credits),
            "gold": (self.money.gold),
            "crystal": 0,
            "freeXP": FREE_XP,
            "equipCoin": 0,
            "eventCoin": 0,
            "bpcoin": 0,
            "slots": SLOTS,
            "berths": BERTHS,
            "unlocks": (Value::Set(unlocks.collect())),
            "eliteVehicles": (Value::Set(BTreeSet::new())),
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
        })
    }

}

impl Money {

    /// Both amounts together.
    pub fn plus(self, other: Self) -> Self {
        Self { credits: self.credits + other.credits, gold: self.gold + other.gold }
    }

    /// What is left of it once this is spent.
    pub fn minus(self, other: Self) -> Self {
        Self { credits: self.credits - other.credits, gold: self.gold - other.gold }
    }

    /// This many times the amount.
    pub fn times(self, count: i64) -> Self {
        Self { credits: self.credits * count, gold: self.gold * count }
    }

    /// Whether it pays this price.
    pub fn covers(self, price: Self) -> bool {
        self.credits >= price.credits && self.gold >= price.gold
    }

}

impl DeliveredVehicle {

    /// A new vehicle of this definition: its default modules and shells, and a new crew
    /// trained for it, with full role experience and no skill, whose inventory ids are from
    /// this one.
    pub fn new(fs: &ResFilesystem, vehicle_def: &VehicleDef, first_tankman_id: i64) -> io::Result<Self> {

        let nation = vehicle_def.descr.nation;
        let passports = Passports::load(fs, nation)?;

        let tankmen = vehicle_def.crew_roles.iter()
            .enumerate()
            .map(|(i, &role)| (first_tankman_id + i as i64, TankmanDescr {
                nation,
                flags: vec![0],
                vehicle_type_id: vehicle_def.descr.type_id,
                role,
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
        };

        Ok(Self { vehicle, tankmen })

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
        Self { vehicle: GarageVehicle { descr, crew, shells }, tankmen }

    }

}

impl GarageVehicle {

    /// Its value in each of the [`VEHICLE_TABLES`].
    fn table_values(&self) -> [Value; 12] {

        let shells = self.shells_value();
        let layout_key = wgtk::pickle!(((self.descr.turret_int_descr().to_int()), (self.descr.gun_int_descr().to_int())));
        let crew_ids = Value::List(self.crew.iter().map(|id| id.map_or(Value::None, Value::from)).collect());

        [
            Value::Bytes(self.descr.encode()),
            crew_ids.clone(),
            crew_ids,
            shells.clone(),
            Value::Dict(BTreeMap::from([(layout_key, Value::List(vec![shells]))])),
            wgtk::pickle!([]),
            empty_layout(),
            empty_layout(),
            wgtk::pickle!([]),
            empty_layout(),
            Value::from(VEHICLE_SETTINGS),
            Value::from(0),
        ]

    }

    /// The vehicle's setups, as the battle gives them to its vehicle: its loadouts of
    /// shells, equipment, optional devices and boosters, only of shells for now.
    pub fn setups(&self) -> Value {
        wgtk::pickle!({
            "boostersSetups": [[]],
            "devicesSetups": [[]],
            "eqsSetups": [[]],
            "shellsSetups": [(self.shells_value())],
        })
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
/// spend its money.
fn cache() -> Value {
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
        "vehsLock": {},
    })
}

/// The ids of the names and portraits a nation's tankmen are given: those of its first
/// normal group of men, which the client checks theirs against.
#[derive(Debug)]
struct Passports {
    first_names: Vec<u16>,
    last_names: Vec<u16>,
    icons: Vec<u16>,
}

impl Passports {

    fn load(fs: &ResFilesystem, nation: u8) -> io::Result<Self> {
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

    use super::*;

    /// Vehicles bought get the next inventory ids, and their price is taken.
    #[test]
    fn bought_vehicles() {

        let money = Money { credits: 100, gold: 10 };
        let mut garage = Garage { money, ..Garage::default() };
        assert!(!garage.money.covers(Money { credits: 0, gold: 11 }));
        assert_eq!(garage.next_tankman_id(), 1);

        let delivered = DeliveredVehicle::sample(1);
        assert_eq!(garage.buy(delivered.clone(), Money { credits: 40, gold: 10 }), 1);
        assert_eq!(garage.next_tankman_id(), 3);
        assert_eq!(garage.buy(DeliveredVehicle::sample(3), Money::default()), 2);

        assert_eq!(garage.money, Money { credits: 60, gold: 0 });
        assert_eq!(garage.vehicle(1), Some(&delivered.vehicle));
        assert!(garage.has_vehicle(delivered.vehicle.descr.int_descr()));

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
        assert_eq!(garage.crew_descrs(garage.vehicle(vehicle_id).unwrap()).count(), 1);

        let Value::Dict(inventory) = garage.inventory() else { panic!("not a dict") };
        assert_eq!(
            inventory[&Value::from(ItemType::Shell as i64)],
            Value::Dict(BTreeMap::from([(Value::from(shell_descr.to_int()), Value::from(30))])),
        );

        let Value::Dict(tankmen) = &inventory[&Value::from(ItemType::Tankman as i64)] else { panic!("not a dict") };
        let vehicles = &tankmen[&Value::from(TANKMAN_VEHICLE_TABLE)];
        assert_eq!(vehicles, &Value::Dict(BTreeMap::from([(Value::from(2), Value::from(vehicle_id))])));

    }

}
