//! The server's database, an SQLite file that the apps of a cluster share, all on one
//! computer: the players' accounts and settings. All of its SQL is here.
//!
//! The login app reads all of a player's as it logs in, and hands it over with its client.
//! Base apps only write what changes, see [`DatabaseWriter`].

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::collections::BTreeMap;
use std::time::Duration;
use std::error::Error;
use std::path::Path;
use std::io;

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use crossbeam_channel::{Receiver, Sender};
use rusqlite::types::Type;
use clap::ValueEnum;
use tracing::warn;

use crate::base::{ClientSettingChanges, ClientSettings, PlayerRole};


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
            }
        }
    }

    /// Have these changes made to the settings of the client of this account.
    pub fn change_settings(&self, account_id: u64, changes: ClientSettingChanges) {
        let write = DatabaseWrite::Settings { account_id, changes };
        let sent = self.writes.as_ref().is_some_and(|writes| writes.send(write).is_ok());
        if !sent {
            warn!(account_id, "Failed to save a player's settings: the thread writing them stopped");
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
