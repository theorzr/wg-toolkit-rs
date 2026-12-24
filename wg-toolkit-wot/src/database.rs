//! The server's database, an SQLite file that the apps of a cluster share, all on one
//! computer: the players' accounts. All of its SQL is here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::error::Error;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};
use rusqlite::types::Type;
use clap::ValueEnum;

use crate::base::PlayerRole;


/// The version of the tables, the file's `user_version`: 0 for a new file.
const SCHEMA_VERSION: i64 = 1;
/// The tables of a new file, as `data/database/schema.sql` has them.
const SCHEMA: &str = include_str!("../data/database/schema.sql");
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

impl Database {

    /// Open the database in this file, made with its tables if missing, or in memory only if
    /// `:memory:`. It fails if a newer version of the server made it.
    pub fn open(path: &Path) -> Result<Self, Box<dyn Error>> {

        // A write-ahead log lets the others read while one writes.
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;

        // Several apps may open a new file at once: one makes its tables, the others wait.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version = transaction.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
        if version > SCHEMA_VERSION {
            return Err(format!("its version is {version}, this server knows up to {SCHEMA_VERSION}").into());
        }

        if version == 0 {
            transaction.execute_batch(SCHEMA)?;
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }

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

    /// Create an account of this name, password's hash and role, unless its name is taken.
    /// Whether it was created.
    pub fn create_account(&self, name: &str, password_hash: &str, role: PlayerRole) -> rusqlite::Result<bool> {
        let created = self.connection().execute(
            "INSERT INTO accounts (name, password_hash, role) VALUES (?1, ?2, ?3) ON CONFLICT (name) DO NOTHING",
            params![name, password_hash, role.to_string()],
        )?;
        Ok(created != 0)
    }

    /// Give the account of this name, if there is one, this role. Whether there is one.
    pub fn set_role(&self, name: &str, role: PlayerRole) -> rusqlite::Result<bool> {
        let changed = self.connection().execute(
            "UPDATE accounts SET role = ?2 WHERE name = ?1",
            params![name, role.to_string()],
        )?;
        Ok(changed != 0)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// An account is found by its name in any case, taken then.
    #[test]
    fn accounts() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        assert_eq!(database.account_of_name("Theo").unwrap(), None);
        assert!(database.create_account("Theo", "hash", PlayerRole::Player).unwrap());
        assert!(!database.create_account("THEO", "other", PlayerRole::Dev).unwrap());

        let account = database.account_of_name("theo").unwrap().unwrap();
        assert_eq!(account, Account {
            id: 1,
            name: "Theo".to_string(),
            password_hash: "hash".to_string(),
            role: PlayerRole::Player,
        });

    }

    /// A role given to an account stays.
    #[test]
    fn given_role() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        assert!(!database.set_role("Theo", PlayerRole::Dev).unwrap());
        database.create_account("Theo", "hash", PlayerRole::Player).unwrap();
        assert!(database.set_role("Theo", PlayerRole::Dev).unwrap());

        assert_eq!(database.account_of_name("Theo").unwrap().unwrap().role, PlayerRole::Dev);

    }

    /// A clone, used by another thread, has the same accounts.
    #[test]
    fn shared_by_threads() {

        let database = Database::open(Path::new(":memory:")).unwrap();
        let shared = database.clone();
        std::thread::spawn(move || shared.create_account("Theo", "hash", PlayerRole::Dev).unwrap())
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
        first.create_account("Theo", "hash", PlayerRole::Dev).unwrap();
        assert!(second.account_of_name("Theo").unwrap().is_some());

        first.connection().pragma_update(None, "user_version", SCHEMA_VERSION + 1).unwrap();
        assert!(Database::open(&path).is_err());

        drop((first, second));
        std::fs::remove_file(&path).unwrap();

    }

}
