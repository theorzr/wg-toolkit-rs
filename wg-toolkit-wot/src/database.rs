//! The server's database, an SQLite file that the apps of a cluster share, all on one
//! computer: the players' accounts, settings and garages. All of its SQL is here.
//!
//! The login app reads all of a player's as it logs in, and hands it over with its client.
//! Base apps only write what changes, see [`DatabaseWriter`].

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;
use std::error::Error;
use std::path::Path;
use std::io;

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use crossbeam_channel::{Receiver, Sender};
use rusqlite::types::{FromSql, Type};
use clap::ValueEnum;
use tracing::warn;

use crate::base::{ClientSettingChanges, ClientSettings, DeliveredVehicle, Garage, GarageVehicle, Money, PlayerRole};
use crate::game::item_descr::DescrError;


/// What makes the tables, a section for each version from 1: a file runs those after its own
/// version, its `user_version`, 0 for a new one.
const SCHEMA: &str = include_str!("../data/database/schema.sql");
/// What starts the line before each section of [`SCHEMA`], then its version.
const SCHEMA_VERSION_HEADER: &str = "\n-- Version ";
/// How long an app waits for another one writing in the file before it fails. Our choice.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);


/// The database, opened once by an app: its clones, for the parts and threads of the app that
/// need it, share the same open file, which one uses at a time.
#[derive(Debug, Clone)]
pub struct Database {
    /// The file, open.
    connection: Arc<Mutex<Connection>>,
}

/// A player's account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Its id, the client's `databaseID`, from 1.
    pub id: u64,
    /// Its name, as it was first written.
    pub name: String,
    /// The hash of its password, with its salt and how it was made, in PHC format.
    pub password_hash: String,
    /// Its player's role.
    pub role: PlayerRole,
}

/// What writes in the database for a base app, on a thread of its own: the app's battles
/// never wait for the disk, nor for another app writing. Dropped, it first writes all it was
/// asked to.
#[derive(Debug)]
pub struct DatabaseWriter {
    /// The writes asked, none once dropped, which ends the thread.
    writes: Option<Sender<DatabaseWrite>>,
    /// The thread, none once dropped.
    thread: Option<JoinHandle<()>>,
}

/// Something to write in the database.
#[derive(Debug)]
enum DatabaseWrite {
    /// A player changed some of its client's settings.
    Settings {
        /// The player's account id.
        account_id: u64,
        /// The changes.
        changes: ClientSettingChanges,
    },
    /// A player bought a vehicle.
    BoughtVehicle {
        /// The player's account id.
        account_id: u64,
        /// The vehicle's inventory id.
        vehicle_id: i64,
        /// The vehicle, with its shells, and its crew.
        delivered: DeliveredVehicle,
        /// What it cost.
        price: Money,
    },
}

impl Database {

    /// Open the database in this file, made if missing and its tables brought to the last
    /// version, or in memory only if `:memory:`. It fails if a newer version of the server made it.
    pub fn open(path: &Path) -> Result<Self, Box<dyn Error>> {

        // A write-ahead log lets the others read while one writes.
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;

        // Several apps may open an old file at once: one updates it, the others wait.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = transaction.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))?;

        let mut last_version = 0;
        for section in schema_sections(SCHEMA) {
            last_version += 1;
            if last_version > version {
                transaction.execute_batch(section)?;
            }
        }

        if version > last_version {
            return Err(format!("its version is {version}, this server knows up to {last_version}").into());
        }

        transaction.pragma_update(None, "user_version", last_version)?;
        transaction.commit()?;
        Ok(Self { connection: Arc::new(Mutex::new(connection)) })

    }

    /// The account of this name, whatever its case, if there is one.
    pub fn account_of_name(&self, name: &str) -> rusqlite::Result<Option<Account>> {
        let connection = self.connection();
        connection
            .prepare_cached("SELECT id, name, password_hash, role FROM accounts WHERE name = ?1")?
            .query_row([name], Self::account)
            .optional()
    }

    /// The open file, once no other thread uses it. One that panicked using it left nothing
    /// half written: SQLite undoes what isn't committed.
    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account of a row, its id, name, password's hash and role.
    fn account(row: &Row<'_>) -> rusqlite::Result<Account> {

        let role = row.get::<_, String>(3)?;
        let role = PlayerRole::from_str(&role, false)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(3, Type::Text, e.into()))?;

        Ok(Account {
            id: row.get::<_, i64>(0)? as u64,
            name: row.get(1)?,
            password_hash: row.get(2)?,
            role,
        })

    }

    /// Create an account of this name and password's hash, with a player's role, unless its
    /// name is taken. Whether it was created.
    pub fn create_account(&self, name: &str, password_hash: &str) -> rusqlite::Result<bool> {
        let created = self.connection().execute(
            "INSERT INTO accounts (name, password_hash) VALUES (?1, ?2) ON CONFLICT (name) DO NOTHING",
            [name, password_hash],
        )?;
        Ok(created != 0)
    }

    /// The settings of the client of this account.
    pub fn settings(&self, account_id: u64) -> rusqlite::Result<ClientSettings> {
        let connection = self.connection();
        let values = connection
            .prepare_cached("SELECT key, value FROM settings WHERE account_id = ?1")?
            .query_map([account_id as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        Ok(ClientSettings::new(values))
    }

    /// Make these changes to the settings of the client of this account, all or none.
    pub fn change_settings(&self, account_id: u64, changes: &ClientSettingChanges) -> rusqlite::Result<()> {

        let mut connection = self.connection();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

        for (key, value) in changes.iter() {
            if let Some(value) = value {
                transaction
                    .prepare_cached("INSERT OR REPLACE INTO settings (account_id, key, value) VALUES (?1, ?2, ?3)")?
                    .execute(params![account_id as i64, key, value])?;
            } else {
                transaction
                    .prepare_cached("DELETE FROM settings WHERE account_id = ?1 AND key = ?2")?
                    .execute(params![account_id as i64, key])?;
            }
        }

        transaction.commit()

    }

    /// The garage of this account.
    pub fn garage(&self, account_id: u64) -> rusqlite::Result<Garage> {

        let connection = self.connection();
        let account_id = account_id as i64;

        let money = connection
            .prepare_cached("SELECT credits, gold FROM accounts WHERE id = ?1")?
            .query_row([account_id], |row| Ok(Money { credits: row.get(0)?, gold: row.get(1)? }))?;

        let mut vehicles = connection
            .prepare_cached("SELECT id, descr, crew_places FROM vehicles WHERE account_id = ?1")?
            .query_map([account_id], |row| {
                let vehicle = GarageVehicle {
                    descr: Self::descr::<Vec<u8>, _>(row, 1)?,
                    crew: vec![None; row.get(2)?],
                    shells: Vec::new(),
                };
                Ok((row.get(0)?, vehicle))
            })?
            .collect::<rusqlite::Result<BTreeMap<i64, _>>>()?;

        let mut depot_shells = HashMap::new();
        let mut shells = connection
            .prepare_cached("SELECT descr, count, vehicle_id FROM shells WHERE account_id = ?1 ORDER BY vehicle_id, place")?;
        let mut rows = shells.query([account_id])?;
        while let Some(row) = rows.next()? {
            let shell_descr = Self::descr::<i64, _>(row, 0)?;
            let count = row.get(1)?;
            if let Some(vehicle_id) = row.get::<_, Option<i64>>(2)? {
                if let Some(vehicle) = vehicles.get_mut(&vehicle_id) {
                    vehicle.shells.push((shell_descr, count));
                }
            } else {
                depot_shells.insert(shell_descr, count);
            }
        }

        let mut tankmen = BTreeMap::new();
        let mut all_tankmen = connection
            .prepare_cached("SELECT id, descr, vehicle_id, place FROM tankmen WHERE account_id = ?1")?;
        let mut rows = all_tankmen.query([account_id])?;
        while let Some(row) = rows.next()? {
            let tankman_id = row.get::<_, i64>(0)?;
            tankmen.insert(tankman_id, Self::descr::<Vec<u8>, _>(row, 1)?);
            if let Some(vehicle) = row.get::<_, Option<i64>>(2)?.and_then(|id| vehicles.get_mut(&id)) {
                if let Some(place) = vehicle.crew.get_mut(row.get::<_, usize>(3)?) {
                    *place = Some(tankman_id);
                }
            }
        }

        Ok(Garage {
            money,
            vehicles,
            tankmen,
            depot_shells,
        })

    }

    /// The compact descriptor in this column of a row, stored as a `T`.
    fn descr<T: FromSql, D: TryFrom<T, Error = DescrError>>(row: &Row<'_>, column: usize) -> rusqlite::Result<D> {
        D::try_from(row.get(column)?)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Blob, e.into()))
    }

    /// Add a vehicle this account bought to its garage, with its crew and its shells, and
    /// take its price from its money: all or none.
    pub fn buy_vehicle(&self, account_id: u64, vehicle_id: i64, delivered: &DeliveredVehicle, price: Money) -> rusqlite::Result<()> {

        let vehicle = &delivered.vehicle;
        let account_id = account_id as i64;
        let mut connection = self.connection();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

        transaction.execute(
            "UPDATE accounts SET credits = credits - ?2, gold = gold - ?3 WHERE id = ?1",
            params![account_id, price.credits, price.gold],
        )?;
        transaction.execute(
            "INSERT INTO vehicles (account_id, id, descr, crew_places) VALUES (?1, ?2, ?3, ?4)",
            params![account_id, vehicle_id, vehicle.descr.encode(), vehicle.crew.len() as i64],
        )?;

        for (place, (shell_descr, count)) in vehicle.shells.iter().enumerate() {
            transaction.execute(
                "INSERT INTO shells (account_id, descr, count, vehicle_id, place) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![account_id, shell_descr.to_int(), count, vehicle_id, place as i64],
            )?;
        }

        for (tankman_id, descr) in &delivered.tankmen {
            let place = vehicle.crew.iter().position(|&id| id == Some(*tankman_id));
            transaction.execute(
                "INSERT INTO tankmen (account_id, id, descr, vehicle_id, place) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![account_id, tankman_id, descr.encode(), place.map(|_| vehicle_id), place.map(|place| place as i64)],
            )?;
        }

        transaction.commit()

    }

}

impl DatabaseWriter {

    /// Start the thread, writing in this database.
    pub fn start(database: Database) -> io::Result<Self> {

        let (writes, writes_receiver) = crossbeam_channel::unbounded();
        let thread = thread::Builder::new()
            .name("database-writer".to_string())
            .spawn(move || Self::run(database, writes_receiver))?;

        Ok(Self { writes: Some(writes), thread: Some(thread) })

    }

    /// Write what is asked, in order, until the writer is dropped.
    fn run(database: Database, writes: Receiver<DatabaseWrite>) {
        for write in writes {
            match write {
                DatabaseWrite::Settings { account_id, changes } => {
                    if let Err(e) = database.change_settings(account_id, &changes) {
                        warn!(account_id, "Failed to save a player's settings: {e}");
                    }
                }
                DatabaseWrite::BoughtVehicle { account_id, vehicle_id, delivered, price } => {
                    if let Err(e) = database.buy_vehicle(account_id, vehicle_id, &delivered, price) {
                        warn!(account_id, vehicle_id, "Failed to save a vehicle bought: {e}");
                    }
                }
            }
        }
    }

    /// Have these changes made to the settings of the client of this account.
    pub fn change_settings(&self, account_id: u64, changes: ClientSettingChanges) {
        self.write(DatabaseWrite::Settings { account_id, changes });
    }

    /// Have this vehicle added to the garage of this account, which bought it at this price,
    /// see [`Database::buy_vehicle`].
    pub fn buy_vehicle(&self, account_id: u64, vehicle_id: i64, delivered: DeliveredVehicle, price: Money) {
        self.write(DatabaseWrite::BoughtVehicle {
            account_id,
            vehicle_id,
            delivered,
            price,
        });
    }

    /// Hand something to write to the thread.
    fn write(&self, write: DatabaseWrite) {
        let sent = self.writes.as_ref().is_some_and(|writes| writes.send(write).is_ok());
        if !sent {
            warn!("Failed to write in the database: the thread writing in it stopped");
        }
    }

}

impl Drop for DatabaseWriter {
    fn drop(&mut self) {
        self.writes = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                warn!("Failed to write everything in the database: its thread panicked");
            }
        }
    }
}

/// The statements of each version's section of this schema, from version 1.
fn schema_sections(schema: &str) -> impl Iterator<Item = &str> {
    schema.split(SCHEMA_VERSION_HEADER)
        .skip(1)
        .map(|section| section.split_once('\n').map_or("", |(_, statements)| statements))
}


#[cfg(test)]
mod tests {

    use crate::game::account_command::{CMD_ADD_INT_USER_SETTINGS, CMD_DEL_INT_USER_SETTINGS};

    use super::*;

    /// An account is found by its name in any case, taken then.
    #[test]
    fn accounts() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        assert_eq!(database.account_of_name("Theo").unwrap(), None);
        assert!(database.create_account("Theo", "hash").unwrap());
        assert!(!database.create_account("THEO", "other").unwrap());

        let account = database.account_of_name("theo").unwrap().unwrap();
        assert_eq!(account, Account {
            id: 1,
            name: "Theo".to_string(),
            password_hash: "hash".to_string(),
            role: PlayerRole::Player,
        });

    }

    /// A role changed in the file is the account's.
    #[test]
    fn changed_role() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        database.create_account("Theo", "hash").unwrap();
        database.connection().execute("UPDATE accounts SET role = 'dev' WHERE name = 'theo'", []).unwrap();

        assert_eq!(database.account_of_name("Theo").unwrap().unwrap().role, PlayerRole::Dev);

    }

    /// Settings are written once the writer is dropped, those of each account apart, and
    /// refused for no account.
    #[test]
    fn written_settings() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        database.create_account("Theo", "hash").unwrap();
        database.create_account("Other", "hash").unwrap();

        let writer = DatabaseWriter::start(database.clone()).unwrap();
        let added = ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &[1, 10, 2, i32::MIN, 1, 11]).unwrap();
        writer.change_settings(1, added.clone());
        writer.change_settings(1, ClientSettingChanges::of_command(CMD_DEL_INT_USER_SETTINGS, &[1, 9]).unwrap());
        drop(writer);

        assert_eq!(database.settings(1).unwrap(), ClientSettings::new(BTreeMap::from([(2, i32::MIN)])));
        assert_eq!(database.settings(2).unwrap(), ClientSettings::default());
        assert!(database.change_settings(3, &added).is_err());

    }

    /// A vehicle bought is read back whole, its price taken from the money, and one the money
    /// doesn't cover isn't added.
    #[test]
    fn bought_vehicle() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        database.create_account("Theo", "hash").unwrap();
        let mut garage = database.garage(1).unwrap();
        assert_eq!(garage, Garage { money: garage.money, ..Garage::default() });

        let price = Money { credits: 6_100_000, gold: 200 };
        let first = DeliveredVehicle::sample(1);
        database.buy_vehicle(1, garage.buy(first.clone(), price), &first, price).unwrap();
        let second = DeliveredVehicle::sample(garage.next_tankman_id());
        database.buy_vehicle(1, garage.buy(second.clone(), Money::default()), &second, Money::default()).unwrap();
        assert_eq!(database.garage(1).unwrap(), garage);

        let too_much = Money { credits: 0, gold: garage.money.gold + 1 };
        let third = DeliveredVehicle::sample(100);
        assert!(database.buy_vehicle(1, 3, &third, too_much).is_err());
        assert_eq!(database.garage(1).unwrap(), garage);

    }

    /// A tankman in the barracks and shells in the depot are read back, in no vehicle.
    #[test]
    fn barracks_and_depot() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        database.create_account("Theo", "hash").unwrap();
        let mut garage = database.garage(1).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.buy_vehicle(1, vehicle_id, &delivered, Money::default()).unwrap();

        let shell_descr = delivered.vehicle.shells[0].0;
        database.connection().execute_batch(&format!(
            "UPDATE tankmen SET vehicle_id = NULL, place = NULL WHERE id = 1;
            INSERT INTO shells (account_id, descr, count) VALUES (1, {}, 30);",
            shell_descr.to_int(),
        )).unwrap();

        garage.vehicles.get_mut(&vehicle_id).unwrap().crew[0] = None;
        garage.depot_shells.insert(shell_descr, 30);
        assert_eq!(database.garage(1).unwrap(), garage);

    }

    /// The schema has a section for each version, in order from 1.
    #[test]
    fn schema_versions() {

        let schema = "-- Tables.\n\n-- Version 1\nA;\n\n-- Version 2\nB;\n";
        assert_eq!(schema_sections(schema).collect::<Vec<_>>(), ["A;\n", "B;\n"]);

        for (header, version) in SCHEMA.split(SCHEMA_VERSION_HEADER).skip(1).zip(1..) {
            assert_eq!(header.lines().next(), Some(version.to_string().as_str()));
        }

    }

    /// A clone, used by another thread, has the same accounts.
    #[test]
    fn shared_by_threads() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        let shared = database.clone();
        std::thread::spawn(move || shared.create_account("Theo", "hash").unwrap())
            .join()
            .unwrap();

        assert!(database.account_of_name("Theo").unwrap().is_some());

    }

    /// A file opened again, by another app say, has the same accounts, and one of a newer
    /// version is refused.
    #[test]
    fn shared_file() {

        let path = std::env::temp_dir().join(format!("wot-database-{}.sqlite", std::process::id()));
        let first = Database::open(&path).unwrap();
        let second = Database::open(&path).unwrap();
        first.create_account("Theo", "hash").unwrap();
        assert!(second.account_of_name("Theo").unwrap().is_some());

        first.connection().pragma_update(None, "user_version", 1000).unwrap();
        assert!(Database::open(&path).is_err());

        drop((first, second));
        std::fs::remove_file(&path).unwrap();

    }

}
