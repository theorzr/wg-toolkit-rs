//! The server's database, an SQLite file that the apps of a cluster share, all on one
//! computer: the players' settings and garages. All of its SQL is here, but that of the
//! cluster's own tables, the accounts among them, in the same file, see [`SqliteDatabase`].
//!
//! The base app that a player logs in to reads all of theirs, then only writes what changes, see
//! [`DatabaseWorker`].

use std::collections::{BTreeMap, HashMap};
use std::thread::{self, JoinHandle};
use std::sync::MutexGuard;
use std::path::Path;
use std::io;

use rusqlite::{params, Connection, Row, TransactionBehavior};
use crossbeam_channel::{Receiver, Sender};
use rusqlite::types::{FromSql, Type};
use tracing::warn;
use mio::Waker;

use wgtk::db::{AccountId, SqliteDatabase, SqliteOpenError};

use crate::base::{ClientSettingChanges, ClientSettings, DeliveredVehicle, Garage, GarageVehicle, Money};
use crate::res::item_descr::DescrError;


/// The statements making its tables, only ever added to, see [`SqliteDatabase::open`].
const SCHEMA: &str = include_str!("../data/database/schema.sql");


/// The database, opened once by an app: its clones, for the parts and threads of the app that
/// need it, share the same open file, which one uses at a time.
#[derive(Debug, Clone)]
pub struct WotDatabase {
    /// The database of the cluster, which these tables are in too.
    sqlite_database: SqliteDatabase,
}

/// What reads and writes in the database for a base app, on a thread of its own: the app's battles
/// never wait for the disk, nor for another app writing. It does what it is asked in order, so that
/// a player is read with all that was written of them before. Dropped, it first writes all it was
/// asked to.
#[derive(Debug)]
pub struct DatabaseWorker {
    /// What it is asked, none once dropped, which ends the thread.
    requests: Option<Sender<DatabaseRequest>>,
    /// What it answers, in the same order.
    answers: Receiver<DatabaseAnswer>,
    /// The thread, none once dropped.
    thread: Option<JoinHandle<()>>,
}

/// Something to do in the database.
#[derive(Debug)]
enum DatabaseRequest {
    /// A player changed some of its client's settings.
    Settings {
        /// The player's account id.
        account_id: AccountId,
        /// The changes.
        changes: ClientSettingChanges,
    },
    /// A player bought a vehicle.
    BoughtVehicle {
        /// The player's account id.
        account_id: AccountId,
        /// The vehicle's inventory id.
        vehicle_id: i64,
        /// The vehicle, with its shells, and its crew.
        delivered: DeliveredVehicle,
        /// What it cost.
        price: Money,
    },
    /// A player logs in.
    Load {
        /// The key its client logs in with.
        login_key: u32,
        /// The player's account id.
        account_id: AccountId,
    },
    /// The base app is done with a player, once all of the above is written.
    Finish {
        /// The player's account id.
        account_id: AccountId,
        /// How it is done with it.
        end: AccountEnd,
    },
}

/// What a [`DatabaseWorker`] did, that the base app waits for.
#[derive(Debug)]
pub enum DatabaseAnswer {
    /// A player logging in was read.
    Loaded {
        /// The key its client logs in with.
        login_key: u32,
        /// Its settings and its garage.
        loaded: rusqlite::Result<(ClientSettings, Garage)>,
    },
    /// All that was to write of a player is written.
    Finished {
        /// The player's account id.
        account_id: AccountId,
        /// How the base app is done with it.
        end: AccountEnd,
    },
}

/// How a base app is done with an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountEnd {
    /// A client of it left, see [`App::leave_account`].
    ///
    /// [`App::leave_account`]: wgtk::app::base::App::leave_account
    Left,
    /// Another base app has it now, see [`App::release_account`].
    ///
    /// [`App::release_account`]: wgtk::app::base::App::release_account
    Released,
}

impl WotDatabase {

    /// Open the database in this file, made if missing and its tables brought to the last
    /// version, or in memory only if `:memory:`, see [`SqliteDatabase::open`].
    pub fn open(path: &Path) -> Result<Self, SqliteOpenError> {
        SqliteDatabase::open(path, SCHEMA)
            .map(|sqlite_database| Self { sqlite_database })
    }

    /// The database of the cluster, which these tables are in too.
    pub fn sqlite_database(&self) -> &SqliteDatabase {
        &self.sqlite_database
    }

    /// The open file, once no other thread uses it.
    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.sqlite_database.connection()
    }

    /// The settings of the client of this account.
    pub fn settings(&self, account_id: AccountId) -> rusqlite::Result<ClientSettings> {
        let connection = self.connection();
        let values = connection
            .prepare_cached("SELECT key, value FROM settings WHERE account_id = ?1")?
            .query_map([account_id.0 as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
        Ok(ClientSettings::new(values))
    }

    /// Make these changes to the settings of the client of this account, all or none.
    pub fn change_settings(&self, account_id: AccountId, changes: &ClientSettingChanges) -> rusqlite::Result<()> {

        let mut connection = self.connection();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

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

        transaction.commit()

    }

    /// The garage of this account, a new one if it has none yet.
    pub fn garage(&self, account_id: AccountId) -> rusqlite::Result<Garage> {

        let connection = self.connection();
        let account_id = account_id.0 as i64;

        connection
            .prepare_cached("INSERT INTO garages (account_id) VALUES (?1) ON CONFLICT (account_id) DO NOTHING")?
            .execute([account_id])?;

        let money = connection
            .prepare_cached("SELECT credits, gold FROM garages WHERE account_id = ?1")?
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
    pub fn buy_vehicle(&self, account_id: AccountId, vehicle_id: i64, delivered: &DeliveredVehicle, price: Money) -> rusqlite::Result<()> {

        let vehicle = &delivered.vehicle;
        let account_id = account_id.0 as i64;
        let mut connection = self.connection();
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;

        transaction.execute(
            "UPDATE garages SET credits = credits - ?2, gold = gold - ?3 WHERE account_id = ?1",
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

impl DatabaseWorker {

    /// Start the thread, on this database, waking the base app after each answer.
    pub fn start(database: WotDatabase, waker: Waker) -> io::Result<Self> {

        let (requests, requests_receiver) = crossbeam_channel::unbounded();
        let (answers_sender, answers) = crossbeam_channel::unbounded();
        let thread = thread::Builder::new()
            .name("database-worker".to_string())
            .spawn(move || Self::run(database, requests_receiver, answers_sender, waker))?;

        Ok(Self {
            requests: Some(requests),
            answers,
            thread: Some(thread),
        })

    }

    /// Do what is asked, in order, until the worker is dropped.
    fn run(database: WotDatabase, requests: Receiver<DatabaseRequest>, answers: Sender<DatabaseAnswer>, waker: Waker) {
        for request in requests {

            let answer = match request {
                DatabaseRequest::Settings { account_id, changes } => {
                    if let Err(e) = database.change_settings(account_id, &changes) {
                        warn!(%account_id, "Failed to save a player's settings: {e}");
                    }
                    continue;
                }
                DatabaseRequest::BoughtVehicle { account_id, vehicle_id, delivered, price } => {
                    if let Err(e) = database.buy_vehicle(account_id, vehicle_id, &delivered, price) {
                        warn!(%account_id, vehicle_id, "Failed to save a vehicle bought: {e}");
                    }
                    continue;
                }
                DatabaseRequest::Load { login_key, account_id } => {
                    let loaded = database.settings(account_id)
                        .and_then(|settings| Ok((settings, database.garage(account_id)?)));
                    DatabaseAnswer::Loaded { login_key, loaded }
                }
                DatabaseRequest::Finish { account_id, end } => DatabaseAnswer::Finished { account_id, end },
            };

            // Not waited for once the worker is dropped, which still writes the rest.
            if answers.send(answer).is_ok() {
                if let Err(e) = waker.wake() {
                    warn!("Failed to wake the base app for the database: {e}");
                }
            }

        }
    }

    /// The next answer, if there is one yet, without blocking.
    pub fn answer(&self) -> Option<DatabaseAnswer> {
        self.answers.try_recv().ok()
    }

    /// Have the settings and the garage of this account read, for the client logging in with this
    /// key, see [`DatabaseAnswer::Loaded`].
    pub fn load(&self, login_key: u32, account_id: AccountId) {
        self.ask(DatabaseRequest::Load { login_key, account_id });
    }

    /// The base app is done with this account: be told once all is written of it, see
    /// [`DatabaseAnswer::Finished`].
    pub fn finish(&self, account_id: AccountId, end: AccountEnd) {
        self.ask(DatabaseRequest::Finish { account_id, end });
    }

    /// Have these changes made to the settings of the client of this account.
    pub fn change_settings(&self, account_id: AccountId, changes: ClientSettingChanges) {
        self.ask(DatabaseRequest::Settings { account_id, changes });
    }

    /// Have this vehicle added to the garage of this account, which bought it at this price,
    /// see [`WotDatabase::buy_vehicle`].
    pub fn buy_vehicle(&self, account_id: AccountId, vehicle_id: i64, delivered: DeliveredVehicle, price: Money) {
        self.ask(DatabaseRequest::BoughtVehicle {
            account_id,
            vehicle_id,
            delivered,
            price,
        });
    }

    /// Hand something to do to the thread.
    fn ask(&self, request: DatabaseRequest) {
        let sent = self.requests.as_ref().is_some_and(|requests| requests.send(request).is_ok());
        if !sent {
            warn!("Failed to use the database: the thread using it stopped");
        }
    }

}

impl Drop for DatabaseWorker {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                warn!("Failed to write everything in the database: its thread panicked");
            }
        }
    }
}


#[cfg(test)]
mod tests {

    use std::time::Duration;

    use mio::{Events, Poll, Token};

    use wgtk::db::Database;

    use crate::res::account_command::{CMD_ADD_INT_USER_SETTINGS, CMD_DEL_INT_USER_SETTINGS};

    use super::*;

    /// Create an account of this name in the database.
    fn create_account(database: &WotDatabase, name: &str) {
        database.sqlite_database().clone().account_create(name, "hash").unwrap().unwrap();
    }

    /// Settings are written once the worker is dropped, those of each account apart, and
    /// refused for no account.
    #[test]
    fn written_settings() {

        let database = WotDatabase::open(Path::new(":memory:")).unwrap();
        create_account(&database, "Theo");
        create_account(&database, "Other");

        let poll = Poll::new().unwrap();
        let worker = DatabaseWorker::start(database.clone(), Waker::new(poll.registry(), Token(0)).unwrap()).unwrap();
        let added = ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &[1, 10, 2, i32::MIN, 1, 11]).unwrap();
        worker.change_settings(AccountId(1), added.clone());
        worker.change_settings(AccountId(1), ClientSettingChanges::of_command(CMD_DEL_INT_USER_SETTINGS, &[1, 9]).unwrap());
        drop(worker);

        assert_eq!(database.settings(AccountId(1)).unwrap(), ClientSettings::new(BTreeMap::from([(2, i32::MIN)])));
        assert_eq!(database.settings(AccountId(2)).unwrap(), ClientSettings::default());
        assert!(database.change_settings(AccountId(3), &added).is_err());

    }

    /// A vehicle bought is read back whole, its price taken from the money, and one the money
    /// doesn't cover isn't added.
    #[test]
    fn bought_vehicle() {

        let database = WotDatabase::open(Path::new(":memory:")).unwrap();
        create_account(&database, "Theo");
        let mut garage = database.garage(AccountId(1)).unwrap();
        assert_eq!(garage, Garage { money: garage.money, ..Garage::default() });

        let price = Money { credits: 6_100_000, gold: 200 };
        let first = DeliveredVehicle::sample(1);
        database.buy_vehicle(AccountId(1), garage.buy(first.clone(), price), &first, price).unwrap();
        let second = DeliveredVehicle::sample(garage.next_tankman_id());
        database.buy_vehicle(AccountId(1), garage.buy(second.clone(), Money::default()), &second, Money::default()).unwrap();
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

        let too_much = Money { credits: 0, gold: garage.money.gold + 1 };
        let third = DeliveredVehicle::sample(100);
        assert!(database.buy_vehicle(AccountId(1), 3, &third, too_much).is_err());
        assert_eq!(database.garage(AccountId(1)).unwrap(), garage);

    }

    /// A tankman in the barracks and shells in the depot are read back, in no vehicle.
    #[test]
    fn barracks_and_depot() {

        let database = WotDatabase::open(Path::new(":memory:")).unwrap();
        create_account(&database, "Theo");
        let mut garage = database.garage(AccountId(1)).unwrap();
        let delivered = DeliveredVehicle::sample(1);
        let vehicle_id = garage.buy(delivered.clone(), Money::default());
        database.buy_vehicle(AccountId(1), vehicle_id, &delivered, Money::default()).unwrap();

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

    /// A player is read with what was written before, then said finished, waking the base app.
    #[test]
    fn answers_in_order() {

        let database = WotDatabase::open(Path::new(":memory:")).unwrap();
        create_account(&database, "Theo");
        let mut poll = Poll::new().unwrap();
        let worker = DatabaseWorker::start(database, Waker::new(poll.registry(), Token(0)).unwrap()).unwrap();

        worker.change_settings(AccountId(1), ClientSettingChanges::of_command(CMD_ADD_INT_USER_SETTINGS, &[1, 10]).unwrap());
        worker.load(5, AccountId(1));
        worker.finish(AccountId(1), AccountEnd::Released);

        let mut answers = Vec::new();
        let mut poll_events = Events::with_capacity(8);
        while answers.len() < 2 {
            poll.poll(&mut poll_events, Some(Duration::from_secs(20))).unwrap();
            assert!(!poll_events.is_empty(), "not woken");
            answers.extend(std::iter::from_fn(|| worker.answer()));
        }

        let DatabaseAnswer::Loaded { login_key: 5, loaded: Ok(loaded) } = &answers[0] else { panic!("{answers:?}") };
        assert_eq!(loaded.0, ClientSettings::new(BTreeMap::from([(1, 10)])));
        assert!(matches!(answers[1], DatabaseAnswer::Finished { account_id: AccountId(1), end: AccountEnd::Released }));

    }

}
