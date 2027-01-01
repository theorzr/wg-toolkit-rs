//! The server's database in an SQLite file, that the apps of a cluster share, all on one computer:
//! an [`SqliteDatabase`] with the game's own tables. All the SQL of those is here.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::io;

use rusqlite::{params, Connection, Row, Transaction};
use rusqlite::types::{FromSql, Type};

use wgtk::app::db::{sqlite_error, AccountId, BaseId, SqliteDatabase, SqliteOpenError};
use wgtk::app::entity::{EntityId, EntityRef};

use crate::base::{
    ClientSettingChanges, ClientSettings, ConsumableSupply, Contact, ContactKind, ContactPresence, ContactRefusal,
    DeliveredVehicle, DeviceRefit, Garage, GarageVehicle, GarageVehicleId, Money, VehicleConsumable, VehicleRefill, CONTACTS_MAX,
};
use crate::res::item_descr::{DescrError, IntCompactDescr};
use crate::base::battle::Battle;

use super::WotDatabase;


/// The statements making its tables, only ever added to, see [`SqliteDatabase::open`].
const SCHEMA: &str = include_str!("../../data/db/sqlite.sql");
/// The contacts of an account, the first parameter: their ids, kinds, and whether they are its friends on their side
/// too. Those that only asked it, or that it ended being the friend of, aren't among them.
const CONTACTS: &str = "
    SELECT asked_account_id AS contact_id, 1 AS kind, status = 1 AS accepted FROM friendships WHERE asking_account_id = ?1
    UNION ALL
    SELECT asking_account_id, 1, 1 FROM friendships WHERE asked_account_id = ?1 AND status = 1
    UNION ALL
    SELECT ignored_id, 2, 0 FROM ignores WHERE account_id = ?1
";
/// What finds the friendship of two accounts, the first two parameters, whichever asked.
const IS_THEIR_FRIENDSHIP: &str = "min(asking_account_id, asked_account_id) = min(?1, ?2)
    AND max(asking_account_id, asked_account_id) = max(?1, ?2)";
/// Whether the contact of a row of `contacts` is played on a base alive: 1 in a battle, 0 in its garage, 2 if it isn't.
const PLAYED: &str = "coalesce((
    SELECT clients.entity_id IS NOT NULL FROM clients JOIN bases ON bases.id = clients.base_id
    WHERE clients.account_id = contacts.contact_id AND bases.alive_until > unixepoch('subsec') * 1000
), 2)";
/// What escapes the characters of a name that `LIKE` would take for any others.
const LIKE_ESCAPE: char = '\\';


/// Open the database in this file, with the game's own tables, see [`SqliteDatabase::open`].
pub fn open(path: &Path) -> Result<SqliteDatabase, SqliteOpenError> {
    SqliteDatabase::open(path, Some(SCHEMA))
}

impl WotDatabase for SqliteDatabase {

    fn settings(&self, account_id: AccountId) -> io::Result<ClientSettings> {
        read_settings(&self.connection(), account_id)
            .map_err(sqlite_error)
    }

    fn settings_change(&self, account_id: AccountId, changes: &ClientSettingChanges) -> io::Result<()> {
        self.write(|transaction| change_settings(transaction, account_id, changes).map_err(sqlite_error))
    }

    fn garage(&self, account_id: AccountId) -> io::Result<Garage> {
        self.write(|transaction| read_garage(transaction, account_id).map_err(sqlite_error))
    }

    fn garage_buy_vehicle(
        &self,
        account_id: AccountId,
        vehicle_id: i64,
        delivered: &DeliveredVehicle,
        price: Money,
    ) -> io::Result<()> {
        self.write(|transaction| buy_vehicle(transaction, account_id, vehicle_id, delivered, price).map_err(sqlite_error))
    }

    fn garage_refill(&self, account_id: AccountId, refill: &VehicleRefill, price: Money) -> io::Result<()> {
        self.write(|transaction| refill_vehicle(transaction, account_id, refill, price).map_err(sqlite_error))
    }

    fn garage_refit(&self, account_id: AccountId, refit: &DeviceRefit, price: Money) -> io::Result<()> {
        self.write(|transaction| refit_vehicle(transaction, account_id, refit, price).map_err(sqlite_error))
    }

    fn garage_choose_slot(&self, account_id: AccountId, vehicle_id: i64, slot_id: u8, price: Money) -> io::Result<()> {
        self.write(|transaction| choose_slot(transaction, account_id, vehicle_id, slot_id, price).map_err(sqlite_error))
    }

    fn garage_use_consumable(
        &self,
        account_id: AccountId,
        vehicle_id: i64,
        descr: IntCompactDescr,
        price: Money,
    ) -> io::Result<ConsumableSupply> {
        self.write(|transaction| use_consumable(transaction, account_id, vehicle_id, descr, price).map_err(sqlite_error))
    }

    fn garage_battle_started(&self, battle: EntityRef<Battle>, vehicles: &[GarageVehicleId]) -> io::Result<()> {
        self.write(|transaction| start_battle(transaction, battle, vehicles).map_err(sqlite_error))
    }

    fn garage_battle_over(&self, battle: EntityRef<Battle>) -> io::Result<()> {
        self.write(|transaction| end_battle(transaction, battle).map_err(sqlite_error))
    }

    fn garage_money(&self, account_id: AccountId) -> io::Result<Money> {
        self.write(|transaction| read_money(transaction, account_id).map_err(sqlite_error))
    }

    fn garage_give_money(&self, account_id: AccountId, given: Money) -> io::Result<Money> {
        self.write(|transaction| give_money(transaction, account_id, given).map_err(sqlite_error))
    }

    fn contacts(&self, account_id: AccountId) -> io::Result<Vec<Contact>> {
        read_contacts(&self.connection(), account_id).map_err(sqlite_error)
    }

    fn friend_requests(&self, account_id: AccountId) -> io::Result<Vec<(AccountId, String)>> {
        read_friend_requests(&self.connection(), account_id).map_err(sqlite_error)
    }

    fn contact_add(
        &self,
        account_id: AccountId,
        contact_id: AccountId,
        kind: ContactKind,
    ) -> io::Result<Result<Contact, ContactRefusal>> {
        self.write(|transaction| add_contact(transaction, account_id, contact_id, kind).map_err(sqlite_error))
    }

    fn contact_remove(&self, account_id: AccountId, contact_id: AccountId, kind: ContactKind) -> io::Result<()> {
        self.write(|transaction| remove_contact(transaction, account_id, contact_id, kind).map_err(sqlite_error))
    }

    fn players_named(&self, name_start: &str, max: usize) -> io::Result<Vec<(AccountId, String)>> {
        find_players(&self.connection(), name_start, max).map_err(sqlite_error)
    }

}

/// See [`WotDatabase::settings`].
fn read_settings(connection: &Connection, account_id: AccountId) -> rusqlite::Result<ClientSettings> {

    let values = connection
        .prepare_cached("SELECT key, value FROM settings WHERE account_id = ?1")?
        .query_map([account_id.0 as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;

    Ok(ClientSettings::new(values))

}

/// See [`WotDatabase::settings_change`].
fn change_settings(transaction: &Transaction<'_>, account_id: AccountId, changes: &ClientSettingChanges) -> rusqlite::Result<()> {

    for (key, value) in changes.iter() {
        if let Some(value) = value {
            transaction
                .prepare_cached("INSERT OR REPLACE INTO settings (account_id, key, value) VALUES (?1, ?2, ?3)")?
                .execute(params![account_id.0 as i64, key, value])?;
        } else {
            transaction
                .prepare_cached("DELETE FROM settings WHERE account_id = ?1 AND key = ?2")?
                .execute(params![account_id.0 as i64, key])?;
        }
    }

    Ok(())

}

/// See [`WotDatabase::garage`].
fn read_garage(transaction: &Transaction<'_>, account_id: AccountId) -> rusqlite::Result<Garage> {

    let money = read_money(transaction, account_id)?;
    let account_id = account_id.0 as i64;

    let mut vehicles = transaction
        .prepare_cached("SELECT id, descr, crew_places, chosen_slot_id FROM vehicles WHERE account_id = ?1")?
        .query_map([account_id], |row| {
            let vehicle = GarageVehicle {
                descr: descr::<Vec<u8>, _>(row, 1)?,
                crew: vec![None; row.get(2)?],
                shells: Vec::new(),
                consumables: Vec::new(),
                chosen_slot_id: row.get(3)?,
            };
            Ok((row.get(0)?, vehicle))
        })?
        .collect::<rusqlite::Result<BTreeMap<i64, _>>>()?;

    let mut depot_shells = HashMap::new();
    let mut shells = transaction
        .prepare_cached("SELECT descr, count, vehicle_id FROM shells WHERE account_id = ?1 ORDER BY vehicle_id, place")?;
    let mut rows = shells.query([account_id])?;
    while let Some(row) = rows.next()? {
        let shell_descr = descr::<i64, _>(row, 0)?;
        let count = row.get(1)?;
        if let Some(vehicle_id) = row.get::<_, Option<i64>>(2)? {
            if let Some(vehicle) = vehicles.get_mut(&vehicle_id) {
                vehicle.shells.push((shell_descr, count));
            }
        } else {
            depot_shells.insert(shell_descr, count);
        }
    }

    let mut depot_consumables = HashMap::new();
    let mut consumables = transaction.prepare_cached(
        "SELECT descr, count, vehicle_id, place FROM consumables WHERE account_id = ?1 ORDER BY vehicle_id, place",
    )?;
    let mut rows = consumables.query([account_id])?;
    while let Some(row) = rows.next()? {
        let consumable_descr = descr::<i64, _>(row, 0)?;
        let count = row.get(1)?;
        if let Some(vehicle_id) = row.get::<_, Option<i64>>(2)? {
            if let Some(vehicle) = vehicles.get_mut(&vehicle_id) {
                vehicle.consumables.resize(row.get(3)?, None);
                vehicle.consumables.push(Some(VehicleConsumable { descr: consumable_descr, carried: count > 0 }));
            }
        } else {
            depot_consumables.insert(consumable_descr, count);
        }
    }

    let depot_devices = transaction
        .prepare_cached("SELECT descr, count FROM devices WHERE account_id = ?1")?
        .query_map([account_id], |row| Ok((descr::<i64, _>(row, 0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;

    let mut tankmen = BTreeMap::new();
    let mut all_tankmen = transaction
        .prepare_cached("SELECT id, descr, vehicle_id, place FROM tankmen WHERE account_id = ?1")?;
    let mut rows = all_tankmen.query([account_id])?;
    while let Some(row) = rows.next()? {
        let tankman_id = row.get::<_, i64>(0)?;
        tankmen.insert(tankman_id, descr::<Vec<u8>, _>(row, 1)?);
        if let Some(vehicle) = row.get::<_, Option<i64>>(2)?.and_then(|id| vehicles.get_mut(&id)) {
            if let Some(place) = vehicle.crew.get_mut(row.get::<_, usize>(3)?) {
                *place = Some(tankman_id);
            }
        }
    }

    let battles = transaction
        .prepare_cached("SELECT vehicle_id, base_id, entity_id FROM battle_vehicles WHERE account_id = ?1")?
        .query_map([account_id], |row| {
            Ok((row.get(0)?, EntityRef::new(BaseId(row.get(1)?), EntityId(row.get(2)?))))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;

    Ok(Garage {
        money,
        vehicles,
        battles,
        tankmen,
        depot_shells,
        depot_consumables,
        depot_devices,
    })

}

/// See [`WotDatabase::garage_money`].
fn read_money(transaction: &Transaction<'_>, account_id: AccountId) -> rusqlite::Result<Money> {

    let account_id = account_id.0 as i64;
    transaction
        .prepare_cached("INSERT INTO garages (account_id) VALUES (?1) ON CONFLICT (account_id) DO NOTHING")?
        .execute([account_id])?;

    transaction
        .prepare_cached("SELECT credits, gold, bonds, free_xp FROM garages WHERE account_id = ?1")?
        .query_row([account_id], |row| Ok(Money {
            credits: row.get(0)?,
            gold: row.get(1)?,
            bonds: row.get(2)?,
            free_xp: row.get(3)?,
        }))

}

/// The compact descriptor in this column of a row, stored as a `T`.
fn descr<T: FromSql, D: TryFrom<T, Error = DescrError>>(row: &Row<'_>, column: usize) -> rusqlite::Result<D> {
    D::try_from(row.get(column)?)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Blob, e.into()))
}

/// See [`WotDatabase::garage_buy_vehicle`].
fn buy_vehicle(
    transaction: &Transaction<'_>,
    account_id: AccountId,
    vehicle_id: i64,
    delivered: &DeliveredVehicle,
    price: Money,
) -> rusqlite::Result<()> {

    let vehicle = &delivered.vehicle;
    let account_id = account_id.0 as i64;

    pay(transaction, account_id, price)?;
    transaction.execute(
        "INSERT INTO vehicles (account_id, id, descr, crew_places) VALUES (?1, ?2, ?3, ?4)",
        params![account_id, vehicle_id, vehicle.descr.encode(), vehicle.crew.len() as i64],
    )?;

    insert_vehicle_shells(transaction, account_id, vehicle_id, &vehicle.shells)?;
    insert_vehicle_consumables(transaction, account_id, vehicle_id, &vehicle.consumables)?;

    for (tankman_id, descr) in &delivered.tankmen {
        let place = vehicle.crew.iter().position(|&id| id == Some(*tankman_id));
        transaction.execute(
            "INSERT INTO tankmen (account_id, id, descr, vehicle_id, place) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![account_id, tankman_id, descr.encode(), place.map(|_| vehicle_id), place.map(|place| place as i64)],
        )?;
    }

    Ok(())

}

/// Take this price from the money of this account.
fn pay(transaction: &Transaction<'_>, account_id: i64, price: Money) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE garages SET credits = credits - ?2, gold = gold - ?3, bonds = bonds - ?4, free_xp = free_xp - ?5
        WHERE account_id = ?1",
        params![account_id, price.credits, price.gold, price.bonds, price.free_xp],
    )?;
    Ok(())
}

/// See [`WotDatabase::garage_give_money`].
fn give_money(transaction: &Transaction<'_>, account_id: AccountId, given: Money) -> rusqlite::Result<Money> {
    let money = read_money(transaction, account_id)?;
    let money_after = money.with_given(given);
    pay(transaction, account_id.0 as i64, money - money_after)?;
    Ok(money_after)
}

/// Add the shells of a vehicle of this account, which has none there yet.
fn insert_vehicle_shells(
    transaction: &Transaction<'_>,
    account_id: i64,
    vehicle_id: i64,
    shells: &[(IntCompactDescr, u32)],
) -> rusqlite::Result<()> {

    for (place, (shell_descr, count)) in shells.iter().enumerate() {
        transaction.execute(
            "INSERT INTO shells (account_id, descr, count, vehicle_id, place) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![account_id, shell_descr.to_int(), count, vehicle_id, place as i64],
        )?;
    }

    Ok(())

}

/// Add the consumables of a vehicle of this account, which has none there yet.
fn insert_vehicle_consumables(
    transaction: &Transaction<'_>,
    account_id: i64,
    vehicle_id: i64,
    consumables: &[Option<VehicleConsumable>],
) -> rusqlite::Result<()> {

    for (place, consumable) in consumables.iter().enumerate() {
        if let Some(consumable) = consumable {
            transaction.execute(
                "INSERT INTO consumables (account_id, descr, count, vehicle_id, place) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![account_id, consumable.descr.to_int(), consumable.carried, vehicle_id, place as i64],
            )?;
        }
    }

    Ok(())

}

/// See [`WotDatabase::garage_refill`].
fn refill_vehicle(transaction: &Transaction<'_>, account_id: AccountId, refill: &VehicleRefill, price: Money) -> rusqlite::Result<()> {

    let account_id = account_id.0 as i64;
    pay(transaction, account_id, price)?;

    if let Some(shells) = &refill.shells {
        transaction.execute(
            "DELETE FROM shells WHERE account_id = ?1 AND vehicle_id = ?2",
            params![account_id, refill.vehicle_id],
        )?;
        insert_vehicle_shells(transaction, account_id, refill.vehicle_id, &shells.shells)?;
        change_depot(transaction, account_id, "shells", &shells.depot_shells)?;
    }

    if let Some(consumables) = &refill.consumables {
        transaction.execute(
            "DELETE FROM consumables WHERE account_id = ?1 AND vehicle_id = ?2",
            params![account_id, refill.vehicle_id],
        )?;
        insert_vehicle_consumables(transaction, account_id, refill.vehicle_id, &consumables.consumables)?;
        change_depot(transaction, account_id, "consumables", &consumables.depot_consumables)?;
    }

    Ok(())

}

/// Have so many of each of these items in the depot of this account, in this table, `shells` or `consumables`.
fn change_depot(
    transaction: &Transaction<'_>,
    account_id: i64,
    table: &str,
    counts: &[(IntCompactDescr, u32)],
) -> rusqlite::Result<()> {

    for &(descr, count) in counts {

        transaction.execute(
            &format!("DELETE FROM {table} WHERE account_id = ?1 AND descr = ?2 AND vehicle_id IS NULL"),
            params![account_id, descr.to_int()],
        )?;

        if count > 0 {
            transaction.execute(
                &format!("INSERT INTO {table} (account_id, descr, count) VALUES (?1, ?2, ?3)"),
                params![account_id, descr.to_int(), count],
            )?;
        }

    }

    Ok(())

}

/// See [`WotDatabase::garage_refit`].
fn refit_vehicle(transaction: &Transaction<'_>, account_id: AccountId, refit: &DeviceRefit, price: Money) -> rusqlite::Result<()> {

    let account_id = account_id.0 as i64;
    pay(transaction, account_id, price)?;
    transaction.execute(
        "UPDATE vehicles SET descr = ?3 WHERE account_id = ?1 AND id = ?2",
        params![account_id, refit.vehicle_id, refit.vehicle_descr.encode()],
    )?;

    for &(device_descr, count) in &refit.depot_devices {
        if count > 0 {
            transaction.execute(
                "INSERT OR REPLACE INTO devices (account_id, descr, count) VALUES (?1, ?2, ?3)",
                params![account_id, device_descr.to_int(), count],
            )?;
        } else {
            transaction.execute(
                "DELETE FROM devices WHERE account_id = ?1 AND descr = ?2",
                params![account_id, device_descr.to_int()],
            )?;
        }
    }

    Ok(())

}

/// See [`WotDatabase::garage_choose_slot`].
fn choose_slot(
    transaction: &Transaction<'_>,
    account_id: AccountId,
    vehicle_id: i64,
    slot_id: u8,
    price: Money,
) -> rusqlite::Result<()> {
    let account_id = account_id.0 as i64;
    pay(transaction, account_id, price)?;
    transaction.execute(
        "UPDATE vehicles SET chosen_slot_id = ?3 WHERE account_id = ?1 AND id = ?2",
        params![account_id, vehicle_id, slot_id],
    )?;
    Ok(())
}

/// See [`WotDatabase::garage_use_consumable`].
fn use_consumable(
    transaction: &Transaction<'_>,
    account_id: AccountId,
    vehicle_id: i64,
    descr: IntCompactDescr,
    price: Money,
) -> rusqlite::Result<ConsumableSupply> {

    let account_id = account_id.0 as i64;
    let used = transaction.execute(
        "UPDATE consumables SET count = 0 WHERE account_id = ?1 AND vehicle_id = ?2 AND descr = ?3 AND count > 0",
        params![account_id, vehicle_id, descr.to_int()],
    )?;
    if used == 0 {
        return Ok(ConsumableSupply::Missing);
    }

    let from_depot = transaction.execute(
        "UPDATE consumables SET count = count - 1 WHERE account_id = ?1 AND descr = ?2 AND vehicle_id IS NULL AND count > 0",
        params![account_id, descr.to_int()],
    )?;

    let supply =
        if from_depot > 0 {
            transaction.execute(
                "DELETE FROM consumables WHERE account_id = ?1 AND vehicle_id IS NULL AND count = 0",
                params![account_id],
            )?;
            ConsumableSupply::Depot
        } else {
            let bought = transaction.execute(
                "UPDATE garages SET credits = credits - ?2, gold = gold - ?3, bonds = bonds - ?4, free_xp = free_xp - ?5
                WHERE account_id = ?1 AND credits >= ?2 AND gold >= ?3 AND bonds >= ?4 AND free_xp >= ?5",
                params![account_id, price.credits, price.gold, price.bonds, price.free_xp],
            )?;
            if bought == 0 {
                return Ok(ConsumableSupply::Missing);
            }
            ConsumableSupply::Bought
        };

    transaction.execute(
        "UPDATE consumables SET count = 1 WHERE account_id = ?1 AND vehicle_id = ?2 AND descr = ?3",
        params![account_id, vehicle_id, descr.to_int()],
    )?;
    Ok(supply)

}

/// See [`WotDatabase::garage_battle_started`].
fn start_battle(transaction: &Transaction<'_>, battle: EntityRef<Battle>, vehicles: &[GarageVehicleId]) -> rusqlite::Result<()> {

    for vehicle in vehicles {
        transaction.execute(
            "INSERT OR REPLACE INTO battle_vehicles (account_id, vehicle_id, base_id, entity_id) VALUES (?1, ?2, ?3, ?4)",
            params![vehicle.account_id.0 as i64, vehicle.vehicle_id, battle.base().0, battle.entity_id().0],
        )?;
    }

    Ok(())

}

/// See [`WotDatabase::garage_battle_over`].
fn end_battle(transaction: &Transaction<'_>, battle: EntityRef<Battle>) -> rusqlite::Result<()> {
    transaction.execute(
        "DELETE FROM battle_vehicles WHERE base_id = ?1 AND entity_id = ?2",
        params![battle.base().0, battle.entity_id().0],
    )?;
    Ok(())
}

/// See [`WotDatabase::contacts`].
fn read_contacts(connection: &Connection, account_id: AccountId) -> rusqlite::Result<Vec<Contact>> {
    connection
        .prepare_cached(&format!("{} ORDER BY accounts.id", contacts_query()))?
        .query_map([account_id.0 as i64], contact_of_row)?
        .collect()
}

/// The query of the [`CONTACTS`] of an account, as [`contact_of_row`] reads them.
fn contacts_query() -> String {
    format!(
        "SELECT accounts.id, name, kind, accepted, {PLAYED}
        FROM ({CONTACTS}) AS contacts JOIN accounts ON accounts.id = contact_id"
    )
}

/// The contact of a row: its account's id and name, its kind, whether it accepted, and where it is [`PLAYED`].
fn contact_of_row(row: &Row<'_>) -> rusqlite::Result<Contact> {

    let kind = row.get(2)?;
    let presence = match (row.get(3)?, row.get::<_, u8>(4)?) {
        (false, _) => ContactPresence::Awaited,
        (true, 0) => ContactPresence::InGarage,
        (true, 1) => ContactPresence::InBattle,
        (true, _) => ContactPresence::Offline,
    };

    Ok(Contact {
        id: account_id_of_row(row)?,
        name: row.get(1)?,
        kind: ContactKind::from_wire(kind).ok_or(rusqlite::Error::IntegralValueOutOfRange(2, kind.into()))?,
        presence,
    })

}

/// The account's id that a row starts with.
fn account_id_of_row(row: &Row<'_>) -> rusqlite::Result<AccountId> {
    row.get::<_, i64>(0).map(|account_id| AccountId(account_id as u64))
}

/// See [`WotDatabase::friend_requests`].
fn read_friend_requests(connection: &Connection, account_id: AccountId) -> rusqlite::Result<Vec<(AccountId, String)>> {
    connection
        .prepare_cached(
            "SELECT accounts.id, name FROM friendships JOIN accounts ON accounts.id = asking_account_id
            WHERE asked_account_id = ?1 AND status = 0
            AND asking_account_id NOT IN (SELECT ignored_id FROM ignores WHERE account_id = ?1)
            ORDER BY name",
        )?
        .query_map([account_id.0 as i64], |row| Ok((account_id_of_row(row)?, row.get(1)?)))?
        .collect()
}

/// See [`WotDatabase::contact_add`].
fn add_contact(
    transaction: &Transaction<'_>,
    account_id: AccountId,
    contact_id: AccountId,
    kind: ContactKind,
) -> rusqlite::Result<Result<Contact, ContactRefusal>> {

    let ids = [account_id.0 as i64, contact_id.0 as i64];
    let is_player = transaction
        .prepare_cached("SELECT 1 FROM accounts WHERE id = ?2 AND id <> ?1")?
        .exists(ids)?;

    if !is_player {
        return Ok(Err(ContactRefusal::NoPlayer));
    }

    let other_contacts = transaction
        .prepare_cached(&format!("SELECT COUNT(*) FROM ({CONTACTS}) WHERE contact_id <> ?2"))?
        .query_row(ids, |row| row.get::<_, usize>(0))?;

    if other_contacts >= CONTACTS_MAX {
        return Ok(Err(ContactRefusal::Full));
    }

    match kind {
        ContactKind::Friend => {
            remove_contact(transaction, account_id, contact_id, ContactKind::Ignored)?;
            // There is one already if the other has this account as a friend, which accepts, or if it asked before, which
            // asks again.
            transaction
                .prepare_cached(
                    "INSERT INTO friendships (asking_account_id, asked_account_id) VALUES (?1, ?2)
                    ON CONFLICT DO UPDATE SET status = (status = 1 OR asked_account_id = ?1)",
                )?
                .execute(ids)?;
        }
        ContactKind::Ignored => {
            remove_contact(transaction, account_id, contact_id, ContactKind::Friend)?;
            transaction
                .prepare_cached("INSERT OR IGNORE INTO ignores (account_id, ignored_id) VALUES (?1, ?2)")?
                .execute(ids)?;
        }
    }

    transaction
        .prepare_cached(&format!("{} WHERE accounts.id = ?2", contacts_query()))?
        .query_row(ids, contact_of_row)
        .map(Ok)

}

/// See [`WotDatabase::contact_remove`].
fn remove_contact(
    transaction: &Transaction<'_>,
    account_id: AccountId,
    contact_id: AccountId,
    kind: ContactKind,
) -> rusqlite::Result<()> {

    let ids = [account_id.0 as i64, contact_id.0 as i64];

    match kind {
        ContactKind::Friend => {
            // Only this account has the other as a friend: nothing is left of it.
            transaction
                .prepare_cached("DELETE FROM friendships WHERE asking_account_id = ?1 AND asked_account_id = ?2 AND status <> 1")?
                .execute(ids)?;
            // Else it is left to the other, which still has this account as one.
            transaction
                .prepare_cached(&format!(
                    "UPDATE friendships SET asking_account_id = ?2, asked_account_id = ?1, status = 2 WHERE {IS_THEIR_FRIENDSHIP}"
                ))?
                .execute(ids)?;
        }
        ContactKind::Ignored => {
            transaction
                .prepare_cached("DELETE FROM ignores WHERE account_id = ?1 AND ignored_id = ?2")?
                .execute(ids)?;
        }
    }

    Ok(())

}

/// See [`WotDatabase::players_named`].
fn find_players(
    connection: &Connection,
    name_start: &str,
    max: usize,
) -> rusqlite::Result<Vec<(AccountId, String)>> {

    let mut pattern = String::new();
    for character in name_start.chars() {
        if matches!(character, '%' | '_' | LIKE_ESCAPE) {
            pattern.push(LIKE_ESCAPE);
        }
        pattern.push(character);
    }
    pattern.push('%');

    connection
        .prepare_cached(&format!(
            "SELECT id, name FROM accounts WHERE name LIKE ?1 ESCAPE '{LIKE_ESCAPE}' ORDER BY name LIMIT ?2"
        ))?
        .query_map(params![pattern, max as i64], |row| Ok((account_id_of_row(row)?, row.get(1)?)))?
        .collect()

}


#[cfg(test)]
mod tests {

    use std::net::{Ipv4Addr, SocketAddrV4};

    use wgtk::app::db::{BasePublication, Database};
    use wgtk::app::entity::EntityId;

    use crate::res::account_command::{CMD_ADD_INT_USER_SETTINGS, CMD_DEL_INT_USER_SETTINGS};
    use crate::res::item_descr::ItemType;

    use super::*;

    /// A vehicle bought is read back whole, its price taken from the money, and one the money
    /// doesn't cover isn't added.
    #[test]
    fn bought_vehicle() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        let mut garage = database.garage(AccountId(1)).unwrap();
        assert_eq!(garage, Garage { money: Money::of_credits(10_000), ..Garage::default() });

        let price = Money::of_credits(6_100);
        let first = DeliveredVehicle::sample(1);
        database.garage_buy_vehicle(AccountId(1), garage.buy(first.clone(), price), &first, price).unwrap();
        let second = DeliveredVehicle::sample(garage.next_tankman_id());
        database.garage_buy_vehicle(AccountId(1), garage.buy(second.clone(), Money::default()), &second, Money::default()).unwrap();
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

        let too_much = Money::of_gold(garage.money.gold + 1);
        let third = DeliveredVehicle::sample(100);
        assert!(database.garage_buy_vehicle(AccountId(1), 3, &third, too_much).is_err());
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

    /// Shells put in a vehicle, those left in the depot and the money are read back, and nothing
    /// changes if the money doesn't cover those bought.
    #[test]
    fn refilled_vehicle() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        let mut garage = database.garage(AccountId(1)).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.garage_buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();

        let [(first, _), (second, _)] = delivered.vehicle.shells[..] else { panic!("not two shells") };
        for shells in [vec![(second, 12), (first, 3)], vec![(first, 20), (second, 0)]] {
            let price = Money::of_credits(700);
            let refill = VehicleRefill {
                vehicle_id,
                shells: garage.shell_refill(vehicle_id, shells),
                consumables: None,
            };
            garage.refill(&refill, price);
            database.garage_refill(AccountId(1), &refill, price).unwrap();
            assert_eq!(database.garage(AccountId(1)).unwrap(), garage);
        }

        let too_much = Money::of_credits(garage.money.credits + 1);
        let refill = VehicleRefill {
            vehicle_id,
            shells: garage.shell_refill(vehicle_id, vec![(second, 25)]),
            consumables: None,
        };
        assert!(database.garage_refill(AccountId(1), &refill, too_much).is_err());
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

    /// Consumables put in a vehicle are read back, in their places, and one used up is replaced from the depot first, then
    /// with money, then not at all.
    #[test]
    fn used_consumables() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        let mut garage = database.garage(AccountId(1)).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.garage_buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();

        let [first, second] = [1531, 1019].map(|descr| IntCompactDescr::from_int(descr).unwrap());
        for descrs in [vec![Some(second)], vec![None, Some(first)], vec![Some(first), None, None]] {
            let refill = VehicleRefill {
                vehicle_id,
                shells: None,
                consumables: garage.consumable_refill(vehicle_id, descrs, &[]),
            };
            garage.refill(&refill, Money::default());
            database.garage_refill(AccountId(1), &refill, Money::default()).unwrap();
            assert_eq!(database.garage(AccountId(1)).unwrap(), garage);
        }
        assert_eq!(garage.depot_consumables, HashMap::from([(second, 1)]));

        // One more of the first in the depot, and money for a single other one.
        let price = Money::of_credits(20_000);
        garage.money = database.garage_give_money(AccountId(1), Money::of_credits(20_000)).unwrap();
        database.connection().execute("INSERT INTO consumables (account_id, descr, count) VALUES (1, 1531, 1)", []).unwrap();

        let used = |descr| database.garage_use_consumable(AccountId(1), vehicle_id, descr, price).unwrap();
        assert_eq!(used(second), ConsumableSupply::Missing);
        assert_eq!(used(first), ConsumableSupply::Depot);
        assert_eq!(used(first), ConsumableSupply::Bought);
        garage.money -= price;
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

        assert_eq!(database.garage_use_consumable(AccountId(1), vehicle_id, first, price).unwrap(), ConsumableSupply::Missing);
        garage.vehicles.get_mut(&vehicle_id).unwrap().consumables[0].as_mut().unwrap().carried = false;
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

    /// Optional devices mounted on a vehicle, then taken off it or moved to another slot, are read back, those left in the depot
    /// too, as is the slot chosen for it, and nothing changes if the money doesn't cover them.
    #[test]
    fn refitted_vehicle() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        database.garage_give_money(AccountId(1), Money::of_credits(20_000)).unwrap();
        let mut garage = database.garage(AccountId(1)).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.garage_buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();

        let [first, second] = [77, 82].map(|id| IntCompactDescr { item_type: ItemType::OptionalDevice, nation: 15, id });
        for device_descrs in [[Some(first), None, Some(second)], [Some(second), None, None], [None, Some(first), None]] {
            let price = Money::of_credits(700);
            let refit = garage.device_refit(vehicle_id, &device_descrs, None).unwrap();
            garage.refit(&refit, price);
            database.garage_refit(AccountId(1), &refit, price).unwrap();
            assert_eq!(database.garage(AccountId(1)).unwrap(), garage);
        }
        assert_eq!(garage.depot_devices, HashMap::from([(second, 1)]));

        garage.choose_slot(vehicle_id, 4, Money::of_credits(300));
        database.garage_choose_slot(AccountId(1), vehicle_id, 4, Money::of_credits(300)).unwrap();
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

        let refit = garage.device_refit(vehicle_id, &[None; 3], None).unwrap();
        let too_much = Money::of_credits(garage.money.credits + 1);
        assert!(database.garage_refit(AccountId(1), &refit, too_much).is_err());
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

    /// A vehicle is in its battle until that one is over, not another, or until its base is gone.
    #[test]
    fn vehicles_in_battle() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        database.garage(AccountId(1)).unwrap();
        for vehicle_id in [1, 2] {
            let delivered = DeliveredVehicle::sample(vehicle_id * 10);
            database.garage_buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();
        }

        let publication = BasePublication {
            publish_addrs: Box::new([]),
            peer_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1),
            version: 1,
        };
        let base = database.base_join(&publication).unwrap().id;
        let [first, second] = [7, 8].map(|id| EntityRef::<Battle>::new(base, EntityId(id)));
        let vehicle = |vehicle_id| GarageVehicleId { account_id: AccountId(1), vehicle_id };
        let battles = || database.garage(AccountId(1)).unwrap().battles;

        database.garage_battle_started(first, &[vehicle(1)]).unwrap();
        database.garage_battle_started(second, &[vehicle(2)]).unwrap();
        assert_eq!(battles(), BTreeMap::from([(1, first), (2, second)]));
        database.garage_battle_over(first).unwrap();
        assert_eq!(battles(), BTreeMap::from([(2, second)]));
        database.base_leave(base).unwrap();
        assert_eq!(battles(), BTreeMap::new());

    }

    /// Money is given and taken, never more than there is, to an account without a garage yet too.
    #[test]
    fn given_money() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();

        for (given, expected) in [
            (
                Money { credits: -500, gold: 20, bonds: 7, free_xp: 8 },
                Money { credits: 9_500, gold: 20, bonds: 7, free_xp: 8 },
            ),
            (
                Money { credits: i64::MAX, gold: i64::MIN, bonds: -8, free_xp: i64::MAX },
                Money { credits: 1_000_000_000, gold: 0, bonds: 0, free_xp: 1_000_000_000 },
            ),
        ] {
            assert_eq!(database.garage_give_money(AccountId(1), given).unwrap(), expected);
            assert_eq!(database.garage_money(AccountId(1)).unwrap(), expected);
            assert_eq!(database.garage(AccountId(1)).unwrap().money, expected);
        }

        assert!(database.garage_give_money(AccountId(2), Money::of_gold(1)).is_err());

    }

    /// Contacts are of one kind at a time, those of an account apart, and no account is its own.
    #[test]
    fn kept_contacts() {

        let database = open(Path::new(":memory:")).unwrap();
        for name in ["Theo", "Friend", "Foe"] {
            database.account_create(name, "hash", None).unwrap().unwrap();
        }
        let (me, friend, foe) = (AccountId(1), AccountId(2), AccountId(3));

        database.contact_add(me, friend, ContactKind::Friend).unwrap().unwrap();
        database.contact_add(me, foe, ContactKind::Friend).unwrap().unwrap();
        let ignored = database.contact_add(me, foe, ContactKind::Ignored).unwrap().unwrap();
        assert_eq!((ignored.name.as_str(), ignored.kind), ("Foe", ContactKind::Ignored));
        assert_eq!(database.contact_add(me, me, ContactKind::Friend).unwrap(), Err(ContactRefusal::NoPlayer));
        assert_eq!(database.contact_add(me, AccountId(9), ContactKind::Friend).unwrap(), Err(ContactRefusal::NoPlayer));

        let kinds = database.contacts(me).unwrap().into_iter()
            .map(|contact| (contact.id, contact.kind))
            .collect::<Vec<_>>();
        assert_eq!(kinds, [(friend, ContactKind::Friend), (foe, ContactKind::Ignored)]);
        assert_eq!(database.contacts(friend).unwrap(), []);

        database.contact_remove(me, friend, ContactKind::Ignored).unwrap();
        assert_eq!(database.contacts(me).unwrap().len(), 2);
        database.contact_remove(me, friend, ContactKind::Friend).unwrap();
        assert_eq!(database.contacts(me).unwrap().len(), 1);

    }

    /// Where a friend is isn't told until it accepts, nor once either ends it, the other still having it as a friend.
    #[test]
    fn accepted_friends() {

        let database = open(Path::new(":memory:")).unwrap();
        for name in ["Theo", "Friend"] {
            database.account_create(name, "hash", None).unwrap().unwrap();
        }
        let (me, friend) = (AccountId(1), AccountId(2));

        let base = database.base_join(&BasePublication {
            publish_addrs: Box::new([]),
            peer_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1),
            version: 1,
        }).unwrap().id;
        database.client_move(friend, base, None).unwrap();

        for _ in 0..2 {
            let asked = database.contact_add(me, friend, ContactKind::Friend).unwrap().unwrap();
            assert_eq!(asked.presence, ContactPresence::Awaited);
        }
        assert_eq!(presences(&database, me), [(friend, ContactPresence::Awaited)]);
        assert_eq!(database.friend_requests(friend).unwrap(), [(me, "Theo".to_string())]);
        assert_eq!(database.friend_requests(me).unwrap(), []);
        assert_eq!(database.contacts(friend).unwrap(), []);

        let accepted = database.contact_add(friend, me, ContactKind::Friend).unwrap().unwrap();
        assert_eq!(accepted.presence, ContactPresence::Offline);
        assert_eq!(database.friend_requests(friend).unwrap(), []);
        assert_eq!(presences(&database, me), [(friend, ContactPresence::InGarage)]);
        database.client_move(friend, base, Some(EntityId(5))).unwrap();
        assert_eq!(presences(&database, me), [(friend, ContactPresence::InBattle)]);
        database.client_remove(friend, base).unwrap();
        assert_eq!(presences(&database, me), [(friend, ContactPresence::Offline)]);

        let export = database.account_export(friend).unwrap().unwrap();
        assert_eq!(export["friendships"][0]["asking_account_id"], 1);

        // Ended by either, whichever asked, then taken back at once.
        for (ending, left) in [(friend, me), (me, friend)] {
            database.contact_remove(ending, left, ContactKind::Friend).unwrap();
            assert_eq!(database.contacts(ending).unwrap(), []);
            assert_eq!(presences(&database, left), [(ending, ContactPresence::Awaited)]);
            assert_eq!(database.friend_requests(ending).unwrap(), []);
            let again = database.contact_add(ending, left, ContactKind::Friend).unwrap().unwrap();
            assert_eq!(again.presence, ContactPresence::Offline);
        }

        // The one left may ask again, or end it too.
        database.contact_remove(friend, me, ContactKind::Friend).unwrap();
        database.contact_add(me, friend, ContactKind::Friend).unwrap().unwrap();
        assert_eq!(database.friend_requests(friend).unwrap().len(), 1);
        database.contact_remove(me, friend, ContactKind::Friend).unwrap();
        assert_eq!(database.friend_requests(friend).unwrap(), []);
        assert_eq!(database.contacts(me).unwrap(), []);
        assert_eq!(database.contacts(friend).unwrap(), []);

    }

    /// What an ignored player asks isn't shown, nor is it told, and a request refused isn't shown again.
    #[test]
    fn unanswered_friends() {

        let database = open(Path::new(":memory:")).unwrap();
        for name in ["Theo", "Other"] {
            database.account_create(name, "hash", None).unwrap().unwrap();
        }
        let (me, other) = (AccountId(1), AccountId(2));

        database.contact_add(me, other, ContactKind::Ignored).unwrap().unwrap();
        database.contact_add(other, me, ContactKind::Friend).unwrap().unwrap();
        assert_eq!(database.friend_requests(me).unwrap(), []);
        assert_eq!(presences(&database, other), [(me, ContactPresence::Awaited)]);
        assert!(database.account_export(other).unwrap().unwrap()["ignores"].as_array().unwrap().is_empty());

        database.contact_remove(me, other, ContactKind::Ignored).unwrap();
        assert_eq!(database.friend_requests(me).unwrap().len(), 1);
        database.contact_remove(me, other, ContactKind::Friend).unwrap();
        assert_eq!(database.friend_requests(me).unwrap(), []);
        assert_eq!(presences(&database, other), [(me, ContactPresence::Awaited)]);

        // The one that refused asks in turn: they are friends at once.
        let friend = database.contact_add(me, other, ContactKind::Friend).unwrap().unwrap();
        assert_eq!(friend.presence, ContactPresence::Offline);
        assert_eq!(presences(&database, other), [(me, ContactPresence::Offline)]);

        assert!(database.account_delete(other).unwrap());
        assert_eq!(database.contacts(me).unwrap(), []);
        assert_eq!(database.friend_requests(me).unwrap(), []);

    }

    /// Where the contacts of this account are, as it is told.
    fn presences(database: &impl WotDatabase, account_id: AccountId) -> Vec<(AccountId, ContactPresence)> {
        database.contacts(account_id).unwrap().into_iter()
            .map(|contact| (contact.id, contact.presence))
            .collect()
    }

    /// Players are found by how their name starts, whatever its case, `_` being only itself.
    #[test]
    fn found_players() {

        let database = open(Path::new(":memory:")).unwrap();
        for name in ["Theo", "theo_2", "Theodore", "Other"] {
            database.account_create(name, "hash", None).unwrap().unwrap();
        }

        let found = database.players_named("THEO", 10).unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(database.players_named("theo", 2).unwrap().len(), 2);
        assert_eq!(database.players_named("theo_", 10).unwrap(), [(AccountId(2), "theo_2".to_string())]);
        assert!(database.players_named("heo", 10).unwrap().is_empty());

    }

    /// Settings are written, those of each account apart, and refused for no account.
    #[test]
    fn written_settings() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        database.account_create("Other", "hash", None).unwrap().unwrap();

        let added = ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &[1, 10, 2, i32::MIN, 1, 11]).unwrap();
        let removed = ClientSettingChanges::of_command(CMD_DEL_INT_USER_SETTINGS, &[1, 9]).unwrap();
        database.settings_change(AccountId(1), &added).unwrap();
        database.settings_change(AccountId(1), &removed).unwrap();

        assert_eq!(database.settings(AccountId(1)).unwrap(), ClientSettings::new(BTreeMap::from([(2, i32::MIN)])));
        assert_eq!(database.settings(AccountId(2)).unwrap(), ClientSettings::default());
        assert!(database.settings_change(AccountId(3), &added).is_err());

    }

    /// A tankman in the barracks and shells in the depot are read back, in no vehicle.
    #[test]
    fn barracks_and_depot() {

        let database = open(Path::new(":memory:")).unwrap();
        database.account_create("Theo", "hash", None).unwrap().unwrap();
        let mut garage = database.garage(AccountId(1)).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.garage_buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();

        let shell_descr = delivered.vehicle.shells[0].0;
        database.connection().execute_batch(&format!(
            "UPDATE tankmen SET vehicle_id = NULL, place = NULL WHERE id = 1;
            INSERT INTO shells (account_id, descr, count) VALUES (1, {}, 30);",
            shell_descr.to_int(),
        )).unwrap();

        garage.vehicles.get_mut(&vehicle_id).unwrap().crew[0] = None;
        garage.depot_shells.insert(shell_descr, 30);
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

}
