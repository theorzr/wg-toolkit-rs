//! A database in an SQLite file, beside a game's own tables, see [`SqliteDatabase`].

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, UNIX_EPOCH};
use std::net::{IpAddr, SocketAddrV4};
use std::collections::HashMap;
use std::path::Path;
use std::{fs, io, mem};

use rusqlite::{params, Connection, ErrorCode, OpenFlags, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde_json::{Map as JsonMap, Value as JsonValue};
use rusqlite::types::{Type, ValueRef};
use sha2::{Digest, Sha256};

use crate::app::entity::EntityId;

use super::{
    dead_base, other_version, played_account, AccountEmail, AccountId, AccountRecord, BaseId, BasePublication, BaseRecord, BaseStatus,
    Database, EmailConfirmation, EntityRecord, LoadRecord, LoginRecord, PublishAddr, EMAIL_CONFIRMATION_DURATION, LEASE_DURATION,
    LOADS_DURATION, LOGIN_DURATION,
};


/// The statements making the tables of the cluster, see [`SqliteDatabase::open`].
const SCHEMA: &str = include_str!("../../../data/db/sqlite.sql");
/// The name the statements of [`SCHEMA`] are counted under.
const WGTK_SCHEMA_NAME: &str = "wgtk";
/// The name a game's own statements are counted under.
const GAME_SCHEMA_NAME: &str = "game";
/// What makes the table of the statements run, each with its hash, by schema, from 1.
const STATEMENTS_TABLE: &str = "CREATE TABLE IF NOT EXISTS schema_statements (
    schema TEXT NOT NULL,
    number INTEGER NOT NULL,
    hash BLOB NOT NULL,
    PRIMARY KEY (schema, number)
) WITHOUT ROWID";
/// The columns of an account, as [`SqliteDatabase::account_of_row`] reads them, its permissions as one text.
const ACCOUNT_COLUMNS: &str = "id, name, password_hash, email, email_confirmed,
    (SELECT group_concat(permission, ' ') FROM account_permissions WHERE account_id = accounts.id), last_seen_at";
/// The columns left out of an account's export, as having them would let anyone in its place.
const SECRET_COLUMNS: [&str; 2] = ["password_hash", "code"];
/// The path of a database in memory only.
const MEMORY_PATH: &str = ":memory:";
/// What may read and write a database's file: its user, nobody else.
#[cfg(unix)]
const PRIVATE_MODE: u32 = 0o600;
/// How long a query waits for another process writing in the file before it fails. Our choice:
/// much longer than any writes for, but short enough for the loop of an app, which may wait too.
const BUSY_TIMEOUT: Duration = Duration::from_secs(1);


/// A database in an SQLite file, which the processes of a computer share, each opening it.
///
/// It has a single connection to it, used by one thread at a time.
///
/// A game may keep its own tables in it, see [`Self::open`], and use them through
/// [`Self::connection`] and [`Self::write`], never for long as the app's loop may wait for them.
/// Its queries may read the tables of the cluster, but only change them with the methods of
/// [`Database`]. A table of its own referring to them says what becomes of its rows once those
/// are deleted, `ON DELETE SET NULL` say: a base couldn't leave otherwise. What it keeps of an account is in
/// rows with its id in a column whose name ends in `account_id`, deleted with it, `ON DELETE CASCADE`: they are what the
/// account's export has. A column about it that isn't for it to know, one ignoring it say, has another name.
#[derive(Debug)]
pub struct SqliteDatabase {
    /// The open file.
    connection: Mutex<Connection>,
    /// How long a base is alive once renewed.
    lease: Duration,
    /// How long a login is kept.
    login_duration: Duration,
    /// How long an email waits to be confirmed, [`EMAIL_CONFIRMATION_DURATION`] but in the tests.
    email_confirmation_duration: Duration,
    /// How long a load is kept.
    loads_duration: Duration,
}

/// Why a database's file couldn't be opened.
#[derive(Debug, thiserror::Error)]
pub enum SqliteOpenError {
    /// SQLite failed.
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
    /// Its file couldn't be kept from the other users of the computer.
    #[error("failed to make it private: {0}")]
    Private(#[from] io::Error),
    /// A newer program ran statements in it that this one doesn't know.
    #[error("{run} statements of the {schema} schema were run in it, this program only knows {known}")]
    Newer {
        /// The schema.
        schema: &'static str,
        /// How many of its statements were run.
        run: usize,
        /// How many this program knows.
        known: usize,
    },
    /// A program is yet to run statements in it that this one relies on.
    #[error("only {run} statements of the {schema} schema were run in it, this program needs {known}")]
    Older {
        /// The schema.
        schema: &'static str,
        /// How many of its statements were run.
        run: usize,
        /// How many this program knows.
        known: usize,
    },
    /// A statement isn't the one that was run in it.
    #[error("the statement {number} of the {schema} schema changed since it was run in it")]
    Changed {
        /// The schema.
        schema: &'static str,
        /// The statement's number, from 1.
        number: usize,
    },
}

impl SqliteDatabase {

    /// Open the database in this file, made if missing, or in memory only if `:memory:`. Only the file's user may
    /// read it from then on, on Unix, whatever it was before.
    ///
    /// The game's own tables are made there by its schema, SQL statements each ended by a `;`.
    /// Each is run once in a file, in order, after those of the cluster's tables: a file has
    /// the version of how many were run. The schema is only ever added to, at its end, as it
    /// fails if a statement already run changed, its comments and spaces aside. It can't
    /// have a trigger, whose statements have a `;` of their own.
    ///
    /// An app knowing nothing of the game, such as the login app, gives no schema: it only makes the cluster's
    /// tables, and leaves the game's as they are, there or not yet.
    pub fn open(path: &Path, game_schema: Option<&str>) -> Result<Self, SqliteOpenError> {

        if path != Path::new(MEMORY_PATH) {
            Self::make_private(path)?;
        }

        // A write-ahead log lets the others read while one writes.
        let mut connection = Self::connect(path, OpenFlags::default())?;
        connection.pragma_update(None, "journal_mode", "WAL")?;

        // Several processes may open an old file at once: one updates it, the others wait.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(STATEMENTS_TABLE, [])?;
        Self::run_schema(&transaction, WGTK_SCHEMA_NAME, SCHEMA)?;
        if let Some(game_schema) = game_schema {
            Self::run_schema(&transaction, GAME_SCHEMA_NAME, game_schema)?;
        }
        transaction.commit()?;

        Ok(Self {
            connection: Mutex::new(connection),
            lease: LEASE_DURATION,
            login_duration: LOGIN_DURATION,
            email_confirmation_duration: EMAIL_CONFIRMATION_DURATION,
            loads_duration: LOADS_DURATION,
        })

    }

    /// Open the database that is already in this file, for a tool knowing nothing of the game's own
    /// tables. Its tables are left as they are: it fails if those of the cluster aren't of this
    /// version.
    pub fn open_existing(path: &Path) -> Result<Self, SqliteOpenError> {

        let connection = Self::connect(path, OpenFlags::default() & !OpenFlags::SQLITE_OPEN_CREATE)?;
        let statements = schema_statements(SCHEMA);
        let run = Self::check_schema(&connection, WGTK_SCHEMA_NAME, &statements)?;
        if run < statements.len() {
            return Err(SqliteOpenError::Older {
                schema: WGTK_SCHEMA_NAME,
                run,
                known: statements.len(),
            });
        }

        Ok(Self {
            connection: Mutex::new(connection),
            lease: LEASE_DURATION,
            login_duration: LOGIN_DURATION,
            email_confirmation_duration: EMAIL_CONFIRMATION_DURATION,
            loads_duration: LOADS_DURATION,
        })

    }

    /// Have only its user read and write this file, made if missing, and those SQLite already has beside it: it makes
    /// others as private as this one.
    #[cfg(unix)]
    fn make_private(path: &Path) -> io::Result<()> {

        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(PRIVATE_MODE)
            .open(path)?;

        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            match fs::set_permissions(&file, fs::Permissions::from_mode(PRIVATE_MODE)) {
                Err(e) if suffix.is_empty() || e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }

        Ok(())

    }

    /// Files have no such permissions here: the folder's are what counts.
    #[cfg(not(unix))]
    fn make_private(_path: &Path) -> io::Result<()> {
        Ok(())
    }

    /// Connect to the database in this file. What is deleted there is overwritten, not only forgotten.
    ///
    /// It doesn't wait for the disk to have what it writes, which takes milliseconds: only a
    /// computer stopping at once loses the last writes, each still whole or not there at all.
    fn connect(path: &Path, flags: OpenFlags) -> rusqlite::Result<Connection> {
        let connection = Connection::open_with_flags(path, flags)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "secure_delete", true)?;
        Ok(connection)
    }

    /// Run the statements of this schema that weren't yet, those that were being the same.
    fn run_schema(transaction: &Transaction<'_>, schema: &'static str, sql: &str) -> Result<(), SqliteOpenError> {

        let statements = schema_statements(sql);
        let run = Self::check_schema(transaction, schema, &statements)?;

        for (index, statement) in statements.iter().enumerate().skip(run) {
            transaction.execute(statement, [])?;
            transaction.execute(
                "INSERT INTO schema_statements (schema, number, hash) VALUES (?1, ?2, ?3)",
                params![schema, (index + 1) as i64, &Sha256::digest(statement)[..]],
            )?;
        }

        Ok(())

    }

    /// How many statements of this schema were run, all being the first of these, the same.
    fn check_schema(connection: &Connection, schema: &'static str, statements: &[String]) -> Result<usize, SqliteOpenError> {

        let hashes = connection
            .prepare("SELECT hash FROM schema_statements WHERE schema = ?1 ORDER BY number")?
            .query_map([schema], |row| row.get::<_, Vec<u8>>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;

        if hashes.len() > statements.len() {
            return Err(SqliteOpenError::Newer {
                schema,
                run: hashes.len(),
                known: statements.len(),
            });
        }

        for (index, (hash, statement)) in hashes.iter().zip(statements).enumerate() {
            if hash[..] != Sha256::digest(statement)[..] {
                return Err(SqliteOpenError::Changed { schema, number: index + 1 });
            }
        }

        Ok(hashes.len())

    }

    /// The open file, once no other thread uses it: the others
    /// wait as long as it is held. One that panicked using it left nothing half written:
    /// SQLite undoes what isn't committed.
    pub fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do this in a transaction, no other process writing meanwhile, committed unless it fails.
    pub fn write<T>(&self, write: impl FnOnce(&Transaction<'_>) -> io::Result<T>) -> io::Result<T> {

        let mut connection = self.connection();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sqlite_error)?;

        let written = write(&transaction)?;
        transaction.commit().map_err(sqlite_error)?;
        Ok(written)

    }

    /// Fail if a base alive has another version.
    fn check_version(connection: &Connection, version: u32) -> io::Result<()> {

        let alive_version = connection
            .query_row(
                "SELECT version FROM bases
                WHERE version != ?1 AND alive_until > unixepoch('subsec') * 1000",
                [version],
                |row| row.get(0),
            )
            .optional()
            .map_err(sqlite_error)?;

        match alive_version {
            Some(alive_version) => Err(other_version(version, alive_version)),
            None => Ok(()),
        }

    }

    /// Fail if this base is dead.
    fn check_alive(connection: &Connection, base: BaseId) -> io::Result<()> {

        let alive = connection
            .prepare_cached("SELECT 1 FROM bases WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000")
            .and_then(|mut statement| statement.exists([base.0]))
            .map_err(sqlite_error)?;

        if alive { Ok(()) } else { Err(dead_base(base)) }

    }

    /// The addresses a base's clients are told, as its row has them.
    fn publish_addrs_text(publication: &BasePublication) -> String {
        publication.publish_addrs.iter()
            .map(PublishAddr::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Another id for an entity of this base, failing if it is dead.
    fn new_entity_id(transaction: &Transaction<'_>, base: BaseId) -> io::Result<EntityId> {

        let entity_id = transaction
            .prepare_cached(
                "SELECT next_entity_id FROM bases
                WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| statement.query_row([base.0], |row| row.get(0).map(EntityId)).optional())
            .map_err(sqlite_error)?
            .ok_or_else(|| dead_base(base))?;

        transaction
            .prepare_cached("UPDATE bases SET next_entity_id = ?2 WHERE id = ?1")
            .and_then(|mut statement| statement.execute([base.0, entity_id.next_of_anywhere().0]))
            .map_err(sqlite_error)?;

        Ok(entity_id)

    }

    /// The only entity of this type, if a base alive hosts it.
    fn alive_entity(connection: &Connection, type_name: &str) -> io::Result<Option<EntityRecord>> {
        connection
            .prepare_cached(
                "SELECT type, base_id, entity_id FROM entities JOIN bases ON bases.id = base_id
                WHERE type = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| statement.query_row([type_name], Self::entity_of_row).optional())
            .map_err(sqlite_error)
    }

    /// The only entity of a type of a row, its type, base and id there.
    fn entity_of_row(row: &Row<'_>) -> rusqlite::Result<EntityRecord> {
        Ok(EntityRecord {
            type_name: row.get(0)?,
            base_id: BaseId(row.get(1)?),
            entity_id: EntityId(row.get(2)?),
        })
    }

    /// The base alive the client of this account is on, if any.
    fn alive_client_base(connection: &Connection, account_id: AccountId) -> io::Result<Option<BaseId>> {
        connection
            .prepare_cached(
                "SELECT base_id FROM clients JOIN bases ON bases.id = base_id
                WHERE account_id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| statement.query_row([account_id.0 as i64], |row| row.get(0).map(BaseId)).optional())
            .map_err(sqlite_error)
    }

    /// The account of a row, of the [`ACCOUNT_COLUMNS`].
    fn account_of_row(row: &Row<'_>) -> rusqlite::Result<AccountRecord> {

        let confirmed = row.get(4)?;
        let email = row.get::<_, Option<String>>(3)?
            .map(|address| AccountEmail { address, confirmed });

        let permissions = row.get::<_, Option<String>>(5)?.unwrap_or_default();

        Ok(AccountRecord {
            id: AccountId(row.get::<_, i64>(0)? as u64),
            name: row.get(1)?,
            password_hash: row.get(2)?,
            permissions: permissions.split_whitespace().collect(),
            email,
            last_seen_at: row.get::<_, Option<i64>>(6)?.map(|millis| UNIX_EPOCH + Duration::from_millis(millis as u64)),
        })

    }

    /// The player of this account is connected, or leaves.
    fn see_account(transaction: &Transaction<'_>, account_id: AccountId) -> io::Result<()> {
        transaction
            .prepare_cached("UPDATE accounts SET last_seen_at = CAST(unixepoch('subsec') * 1000 AS INTEGER) WHERE id = ?1")
            .and_then(|mut statement| statement.execute([account_id.0 as i64]))
            .map(|_| ())
            .map_err(sqlite_error)
    }

    /// All the rows of an account, by table: its own, and those having it in a column whose name ends in `account_id`.
    fn export_account(connection: &Connection, account_id: AccountId) -> rusqlite::Result<Option<JsonValue>> {

        let account_rows = Self::export_rows(connection, "SELECT * FROM accounts WHERE id = ?1", account_id)?;
        if account_rows.is_empty() {
            return Ok(None);
        }

        let mut tables = JsonMap::new();
        tables.insert("accounts".to_string(), JsonValue::Array(account_rows));

        let mut statement = connection.prepare(
            "SELECT tables.name, group_concat(columns.name) FROM sqlite_schema AS tables, pragma_table_info(tables.name) AS columns
            WHERE tables.type = 'table' AND columns.name LIKE '%account_id'
            GROUP BY tables.name ORDER BY tables.name",
        )?;
        let owned_tables = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        for owned_table in owned_tables {
            let (table, account_columns) = owned_table?;
            let query = format!("SELECT * FROM \"{table}\" WHERE ?1 IN ({account_columns})");
            tables.insert(table, JsonValue::Array(Self::export_rows(connection, &query, account_id)?));
        }

        Ok(Some(JsonValue::Object(tables)))

    }

    /// The rows that this query finds of an account, each as an object, without the [`SECRET_COLUMNS`].
    fn export_rows(connection: &Connection, query: &str, account_id: AccountId) -> rusqlite::Result<Vec<JsonValue>> {

        let mut statement = connection.prepare(query)?;
        let columns = statement.column_names().into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();

        statement
            .query_map([account_id.0 as i64], |row| {
                let mut exported = JsonMap::new();
                for (index, column) in columns.iter().enumerate() {
                    if !SECRET_COLUMNS.contains(&column.as_str()) {
                        exported.insert(column.clone(), json_value(row.get_ref(index)?));
                    }
                }
                Ok(JsonValue::Object(exported))
            })?
            .collect()

    }

    /// Replace the email of an account, or remove it, forgetting the one to be confirmed. False if there is no
    /// such account, or if another one has this email, nothing changing then.
    fn replace_email(
        transaction: &Transaction<'_>,
        account_id: AccountId,
        email: Option<&AccountEmail>,
    ) -> rusqlite::Result<bool> {

        let changed = transaction.execute(
            "UPDATE OR IGNORE accounts SET email = ?2, email_confirmed = ?3 WHERE id = ?1",
            params![
                account_id.0 as i64,
                email.map(|email| &email.address),
                email.is_some_and(|email| email.confirmed),
            ],
        )?;

        if changed != 0 {
            transaction.execute("DELETE FROM email_confirmations WHERE account_id = ?1", [account_id.0 as i64])?;
        }

        Ok(changed != 0)

    }

    /// The base of a row, its id, addresses for clients, address for the other bases, load,
    /// number of players, whether it drains and how many times it joined.
    fn base_of_row(row: &Row<'_>) -> rusqlite::Result<BaseRecord> {

        let publish_addrs = row.get::<_, String>(1)?
            .split_whitespace()
            .map(str::parse)
            .collect::<Result<Box<[PublishAddr]>, String>>()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, Type::Text, e.into()))?;

        let peer_addr = row.get::<_, String>(2)?
            .parse()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(e)))?;

        Ok(BaseRecord {
            id: BaseId(row.get(0)?),
            publish_addrs,
            peer_addr,
            status: BaseStatus {
                load: row.get(3)?,
                players: row.get(4)?,
                draining: row.get(5)?,
            },
            joins: row.get(6)?,
        })

    }

}

impl Database for SqliteDatabase {

    fn base_join(&self, publication: &BasePublication) -> io::Result<BaseRecord> {
        self.write(|transaction| {

            Self::check_version(transaction, publication.version)?;
            transaction
                .query_row(
                    "INSERT INTO bases (publish_addrs, peer_addr, version, joins, next_entity_id, alive_until)
                    VALUES (?1, ?2, ?3, 1, ?4, CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?5)
                    RETURNING id, publish_addrs, peer_addr, load, players, draining, joins",
                    params![
                        Self::publish_addrs_text(publication),
                        publication.peer_addr.to_string(),
                        publication.version,
                        EntityId::FIRST_ANYWHERE.0,
                        self.lease.as_millis() as i64,
                    ],
                    Self::base_of_row,
                )
                .map_err(sqlite_error)

        })
    }

    fn base_renew(&self, base: BaseId, status: &BaseStatus) -> io::Result<bool> {
        self.write(|transaction| {

            let renewed = transaction
                .prepare_cached(
                    "UPDATE bases SET load = ?2, players = ?3, draining = ?4,
                        alive_until = CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?5
                    WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000",
                )
                .and_then(|mut statement| {
                    statement.execute(params![base.0, status.load, status.players, status.draining, self.lease.as_millis() as i64])
                })
                .map_err(sqlite_error)?;

            if renewed == 0 {
                return Ok(false);
            }

            transaction
                .prepare_cached("DELETE FROM base_loads WHERE at <= unixepoch('subsec') * 1000 - ?1")
                .and_then(|mut statement| statement.execute([self.loads_duration.as_millis() as i64]))
                .map_err(sqlite_error)?;

            // Two renewals may be in the same millisecond: the last one counts.
            transaction
                .prepare_cached(
                    "INSERT OR REPLACE INTO base_loads (at, base_id, load, players)
                    VALUES (CAST(unixepoch('subsec') * 1000 AS INTEGER), ?1, ?2, ?3)",
                )
                .and_then(|mut statement| statement.execute(params![base.0, status.load, status.players]))
                .map_err(sqlite_error)?;

            Ok(true)

        })
    }

    fn base_join_again(&self, base: BaseId, publication: &BasePublication) -> io::Result<BaseRecord> {
        self.write(|transaction| {

            Self::check_version(transaction, publication.version)?;
            transaction
                .execute("DELETE FROM entities WHERE base_id = ?1", [base.0])
                .map_err(sqlite_error)?;
            transaction
                .execute("DELETE FROM clients WHERE base_id = ?1", [base.0])
                .map_err(sqlite_error)?;

            transaction
                .query_row(
                    "UPDATE bases SET publish_addrs = ?2, peer_addr = ?3, version = ?4,
                        load = 0, players = 0, draining = 0, joins = joins + 1,
                        alive_until = CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?5
                    WHERE id = ?1
                    RETURNING id, publish_addrs, peer_addr, load, players, draining, joins",
                    params![
                        base.0,
                        Self::publish_addrs_text(publication),
                        publication.peer_addr.to_string(),
                        publication.version,
                        self.lease.as_millis() as i64,
                    ],
                    Self::base_of_row,
                )
                .optional()
                .map_err(sqlite_error)?
                .ok_or_else(|| dead_base(base))

        })
    }

    fn base_leave(&self, base: BaseId) -> io::Result<()> {
        self.connection()
            .execute("DELETE FROM bases WHERE id = ?1", [base.0])
            .map(|_| ())
            .map_err(sqlite_error)
    }

    fn base_loads(&self, during: Duration) -> io::Result<Vec<LoadRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT at, base_id, load, players FROM base_loads
                WHERE at > unixepoch('subsec') * 1000 - ?1 ORDER BY at, base_id",
            )
            .and_then(|mut statement| {
                statement
                    .query_map([during.as_millis() as i64], |row| Ok(LoadRecord {
                        at: UNIX_EPOCH + Duration::from_millis(row.get::<_, i64>(0)? as u64),
                        base_id: BaseId(row.get(1)?),
                        load: row.get(2)?,
                        players: row.get(3)?,
                    }))?
                    .collect()
            })
            .map_err(sqlite_error)
    }

    fn base_records(&self) -> io::Result<Vec<BaseRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining, joins FROM bases
                WHERE alive_until > unixepoch('subsec') * 1000 ORDER BY id",
            )
            .and_then(|mut statement| statement.query_map([], Self::base_of_row)?.collect())
            .map_err(sqlite_error)
    }

    fn base_records_of(&self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>> {
        let connection = self.connection();
        let mut statement = connection
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining, joins FROM bases
                WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .map_err(sqlite_error)?;

        bases.iter()
            .filter_map(|base| statement.query_row([base.0], Self::base_of_row).optional().transpose())
            .collect::<rusqlite::Result<_>>()
            .map_err(sqlite_error)
    }

    fn base_record_at(&self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining, joins FROM bases
                WHERE peer_addr = ?1 AND alive_until > unixepoch('subsec') * 1000 ORDER BY id DESC LIMIT 1",
            )
            .and_then(|mut statement| statement.query_row([peer_addr.to_string()], Self::base_of_row).optional())
            .map_err(sqlite_error)
    }

    fn base_least_loaded(&self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining, joins FROM bases
                WHERE id IS NOT ?1 AND NOT draining AND alive_until > unixepoch('subsec') * 1000
                ORDER BY load, id LIMIT 1",
            )
            .and_then(|mut statement| statement.query_row([except.map(|base| base.0)], Self::base_of_row).optional())
            .map_err(sqlite_error)
    }

    fn entity_new_id(&self, base: BaseId) -> io::Result<EntityId> {
        self.write(|transaction| Self::new_entity_id(transaction, base))
    }

    fn entity_record(&self, type_name: &str) -> io::Result<Option<EntityRecord>> {
        Self::alive_entity(&self.connection(), type_name)
    }

    fn entity_record_by_id(&self, base: BaseId, entity: EntityId) -> io::Result<Option<EntityRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT type, base_id, entity_id FROM entities JOIN bases ON bases.id = base_id
                WHERE base_id = ?1 AND entity_id = ?2 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| {
                statement.query_row([base.0, entity.0], Self::entity_of_row).optional()
            })
            .map_err(sqlite_error)
    }

    fn entity_records(&self) -> io::Result<Vec<EntityRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT type, base_id, entity_id FROM entities JOIN bases ON bases.id = base_id
                WHERE alive_until > unixepoch('subsec') * 1000 ORDER BY type",
            )
            .and_then(|mut statement| statement.query_map([], Self::entity_of_row)?.collect())
            .map_err(sqlite_error)
    }

    fn entity_claim(&self, type_name: &str, base: BaseId) -> io::Result<EntityRecord> {
        self.write(|transaction| {

            Self::check_alive(transaction, base)?;
            if let Some(record) = Self::alive_entity(transaction, type_name)? {
                return Ok(record);
            }

            let entity = Self::new_entity_id(transaction, base)?;
            transaction
                .query_row(
                    "INSERT OR REPLACE INTO entities (type, base_id, entity_id) VALUES (?1, ?2, ?3)
                    RETURNING type, base_id, entity_id",
                    params![type_name, base.0, entity.0],
                    Self::entity_of_row,
                )
                .map_err(sqlite_error)

        })
    }

    fn entity_remove(&self, base: BaseId, entity: EntityId) -> io::Result<()> {
        self.connection()
            .execute("DELETE FROM entities WHERE base_id = ?1 AND entity_id = ?2", [base.0, entity.0])
            .map(|_| ())
            .map_err(sqlite_error)
    }

    fn client_base(&self, account_id: AccountId) -> io::Result<Option<BaseId>> {
        Self::alive_client_base(&self.connection(), account_id)
    }

    fn client_moved_base(&self, account_id: AccountId) -> io::Result<Option<BaseRecord>> {
        self.connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining, joins
                FROM clients JOIN bases ON bases.id = base_id
                WHERE account_id = ?1 AND entity_id IS NOT NULL AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| statement.query_row([account_id.0 as i64], Self::base_of_row).optional())
            .map_err(sqlite_error)
    }

    fn client_move(&self, account_id: AccountId, to: BaseId, entity: Option<EntityId>) -> io::Result<Option<BaseId>> {
        self.write(|transaction| {

            Self::check_alive(transaction, to)?;
            Self::see_account(transaction, account_id)?;
            let before = Self::alive_client_base(transaction, account_id)?;

            transaction
                .execute(
                    "INSERT OR REPLACE INTO clients (account_id, base_id, entity_id) VALUES (?1, ?2, ?3)",
                    params![account_id.0 as i64, to.0, entity.map(|entity| entity.0)],
                )
                .map(|_| before)
                .map_err(sqlite_error)

        })
    }

    fn client_remove(&self, account_id: AccountId, base: BaseId) -> io::Result<()> {
        self.write(|transaction| {

            let removed = transaction
                .execute("DELETE FROM clients WHERE account_id = ?1 AND base_id = ?2", params![account_id.0 as i64, base.0])
                .map_err(sqlite_error)?;

            if removed != 0 {
                Self::see_account(transaction, account_id)?;
            }
            Ok(())

        })
    }

    fn client_bases_of(&self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>> {
        let connection = self.connection();
        account_ids.iter()
            .filter_map(|&account_id| {
                let base = Self::alive_client_base(&connection, account_id).transpose()?;
                Some(base.map(|base| (account_id, base)))
            })
            .collect()
    }

    fn account_record(&self, name: &str) -> io::Result<Option<AccountRecord>> {
        self.connection()
            .prepare_cached(&format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE name = ?1"))
            .and_then(|mut statement| statement.query_row([name], Self::account_of_row).optional())
            .map_err(sqlite_error)
    }

    fn account_record_by_email(&self, email: &str) -> io::Result<Option<AccountRecord>> {
        self.connection()
            .prepare_cached(&format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE email = ?1"))
            .and_then(|mut statement| statement.query_row([email], Self::account_of_row).optional())
            .map_err(sqlite_error)
    }

    fn account_record_by_id(&self, account_id: AccountId) -> io::Result<Option<AccountRecord>> {
        self.connection()
            .prepare_cached(&format!("SELECT {ACCOUNT_COLUMNS} FROM accounts WHERE id = ?1"))
            .and_then(|mut statement| statement.query_row([account_id.0 as i64], Self::account_of_row).optional())
            .map_err(sqlite_error)
    }

    fn account_records(&self) -> io::Result<Vec<AccountRecord>> {
        self.connection()
            .prepare_cached(&format!("SELECT {ACCOUNT_COLUMNS} FROM accounts ORDER BY id"))
            .and_then(|mut statement| statement.query_map([], Self::account_of_row)?.collect())
            .map_err(sqlite_error)
    }

    fn account_create(&self, name: &str, password_hash: &str, email: Option<&str>) -> io::Result<Option<AccountRecord>> {
        self.connection()
            .query_row(
                &format!(
                    "INSERT INTO accounts (name, password_hash, email) VALUES (?1, ?2, ?3) ON CONFLICT DO NOTHING
                    RETURNING {ACCOUNT_COLUMNS}"
                ),
                params![name, password_hash, email],
                Self::account_of_row,
            )
            .optional()
            .map_err(sqlite_error)
    }

    fn account_add_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool> {
        // Replaced if it has it already, to be told from there being no such account.
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO account_permissions (account_id, permission)
                SELECT id, ?2 FROM accounts WHERE id = ?1",
                params![account_id.0 as i64, permission],
            )
            .map(|changed| changed != 0)
            .map_err(sqlite_error)
    }

    fn account_remove_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool> {
        self.connection()
            .execute(
                "DELETE FROM account_permissions WHERE account_id = ?1 AND permission = ?2",
                params![account_id.0 as i64, permission],
            )
            .map(|changed| changed != 0)
            .map_err(sqlite_error)
    }

    fn account_set_password(&self, account_id: AccountId, password_hash: &str) -> io::Result<bool> {
        self.connection()
            .execute("UPDATE accounts SET password_hash = ?2 WHERE id = ?1", params![account_id.0 as i64, password_hash])
            .map(|changed| changed != 0)
            .map_err(sqlite_error)
    }

    fn account_set_name(&self, account_id: AccountId, name: &str) -> io::Result<bool> {
        self.connection()
            .execute("UPDATE OR IGNORE accounts SET name = ?2 WHERE id = ?1", params![account_id.0 as i64, name])
            .map(|changed| changed != 0)
            .map_err(sqlite_error)
    }

    fn account_set_email(&self, account_id: AccountId, email: Option<&AccountEmail>) -> io::Result<bool> {
        self.write(|transaction| Self::replace_email(transaction, account_id, email).map_err(sqlite_error))
    }

    fn account_delete(&self, account_id: AccountId) -> io::Result<bool> {
        self.write(|transaction| {

            if Self::alive_client_base(transaction, account_id)?.is_some() {
                return Err(played_account(account_id));
            }

            // That of a dead base, which refers to no account.
            transaction
                .execute("DELETE FROM clients WHERE account_id = ?1", [account_id.0 as i64])
                .map_err(sqlite_error)?;

            transaction
                .execute("DELETE FROM accounts WHERE id = ?1", [account_id.0 as i64])
                .map(|deleted| deleted != 0)
                .map_err(sqlite_error)

        })
    }

    fn account_export(&self, account_id: AccountId) -> io::Result<Option<JsonValue>> {
        Self::export_account(&self.connection(), account_id).map_err(sqlite_error)
    }

    fn email_confirmation_add(&self, confirmation: &EmailConfirmation) -> io::Result<()> {
        self.connection()
            .execute(
                "INSERT OR REPLACE INTO email_confirmations (account_id, email, code, expires_at)
                VALUES (?1, ?2, ?3, CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?4)",
                params![
                    confirmation.account_id.0 as i64,
                    confirmation.address,
                    confirmation.code,
                    self.email_confirmation_duration.as_millis() as i64,
                ],
            )
            .map(|_| ())
            .map_err(sqlite_error)
    }

    fn account_confirm_email(&self, account_id: AccountId, code: &str) -> io::Result<bool> {
        self.write(|transaction| {

            let email = transaction
                .query_row(
                    "DELETE FROM email_confirmations
                    WHERE account_id = ?1 AND code = ?2 AND expires_at > unixepoch('subsec') * 1000
                    RETURNING email",
                    params![account_id.0 as i64, code],
                    |row| Ok(AccountEmail { address: row.get(0)?, confirmed: true }),
                )
                .optional()
                .map_err(sqlite_error)?;

            match email {
                Some(email) => Self::replace_email(transaction, account_id, Some(&email)).map_err(sqlite_error),
                None => Ok(false),
            }

        })
    }

    fn login_add(&self, login: &LoginRecord) -> io::Result<()> {
        self.write(|transaction| {

            transaction
                .execute("DELETE FROM logins WHERE expires_at <= unixepoch('subsec') * 1000", [])
                .map_err(sqlite_error)?;

            transaction
                .execute(
                    "INSERT OR REPLACE INTO logins (login_key, client_ip, blowfish_key, data, expires_at)
                    VALUES (?1, ?2, ?3, ?4, CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?5)",
                    params![
                        login.login_key,
                        login.client_ip.to_string(),
                        login.blowfish_key,
                        login.data,
                        self.login_duration.as_millis() as i64,
                    ],
                )
                .map(|_| ())
                .map_err(sqlite_error)

        })
    }

    fn login_take(&self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>> {
        self.connection()
            .query_row(
                "DELETE FROM logins
                WHERE login_key = ?1 AND client_ip = ?2 AND expires_at > unixepoch('subsec') * 1000
                RETURNING blowfish_key, data",
                params![login_key, client_ip.to_string()],
                |row| Ok(LoginRecord {
                    login_key,
                    client_ip,
                    blowfish_key: row.get(0)?,
                    data: row.get(1)?,
                }),
            )
            .optional()
            .map_err(sqlite_error)
    }

}

/// A value of a row as JSON, bytes as their hexadecimal text.
fn json_value(value: ValueRef<'_>) -> JsonValue {
    match value {
        ValueRef::Null => JsonValue::Null,
        ValueRef::Integer(integer) => integer.into(),
        ValueRef::Real(real) => real.into(),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into(),
        ValueRef::Blob(bytes) => bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>().into(),
    }
}

/// The error of a method of [`Database`], or of a game's own, another process writing too long said
/// as such.
pub fn sqlite_error(error: rusqlite::Error) -> io::Error {
    if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) {
        io::Error::new(io::ErrorKind::ResourceBusy, error)
    } else {
        io::Error::other(error)
    }
}

/// The statements of a schema, in order, without their comments, any spaces being a single
/// one: the same statement written otherwise is the same here.
fn schema_statements(schema: &str) -> Vec<String> {

    let mut statements = Vec::new();
    let mut statement = String::new();
    let mut quote = None;
    let mut chars = schema.chars().peekable();

    while let Some(c) = chars.next() {
        if let Some(end) = quote {
            statement.push(c);
            if c == end {
                quote = None;
            }
        } else if c == '-' && chars.peek() == Some(&'-') {
            chars.by_ref().find(|&c| c == '\n');
            push_space(&mut statement);
        } else if c == ';' {
            statements.push(mem::take(&mut statement));
        } else if c.is_whitespace() {
            push_space(&mut statement);
        } else {
            if c == '\'' || c == '"' {
                quote = Some(c);
            }
            statement.push(c);
        }
    }

    statements.push(statement);
    statements.iter_mut().for_each(|statement| statement.truncate(statement.trim_end().len()));
    statements.retain(|statement| !statement.is_empty());
    statements

}

/// Add a space to a statement, unless it starts there or has one already.
fn push_space(statement: &mut String) {
    if !statement.is_empty() && !statement.ends_with(' ') {
        statement.push(' ');
    }
}


#[cfg(test)]
mod tests {

    use std::{env, fs, process};

    use crate::app::db::tests::{check, publication, TEST_LEASE};

    use super::*;

    /// The schema of a game, one of its tables referring to the cluster's.
    const NOTES_SCHEMA: &str = "
        -- What was noted; by whom.
        CREATE TABLE notes (text TEXT, base_id INTEGER REFERENCES bases (id) ON DELETE SET NULL);
        INSERT INTO notes (text) VALUES ('a;  -- b');
    ";

    /// It does all a database does.
    #[test]
    fn as_reference() {
        let database = SqliteDatabase::open(Path::new(":memory:"), None).unwrap();
        check(SqliteDatabase {
            lease: TEST_LEASE,
            login_duration: TEST_LEASE,
            email_confirmation_duration: TEST_LEASE,
            loads_duration: TEST_LEASE,
            ..database
        });
    }

    /// Statements are the same whatever their comments and spaces, but in quotes.
    #[test]
    fn statements() {
        assert_eq!(schema_statements(NOTES_SCHEMA), [
            "CREATE TABLE notes (text TEXT, base_id INTEGER REFERENCES bases (id) ON DELETE SET NULL)",
            "INSERT INTO notes (text) VALUES ('a;  -- b')",
        ]);
        assert_eq!(schema_statements("-- Nothing;\n ; A\n\n B -- c\n;C"), ["A B", "C"]);
    }

    /// A file opened again only runs the statements added since, and is refused if one
    /// changed or is unknown. Its opens share the same database.
    #[test]
    fn versions() {

        let path = env::temp_dir().join(format!("wgtk-db-{}.sqlite", process::id()));
        fs::write(&path, "").unwrap();
        // The login app may be the first there, or open it again later.
        drop(SqliteDatabase::open(&path, None).unwrap());
        let first = SqliteDatabase::open(&path, Some(NOTES_SCHEMA)).unwrap();
        assert_eq!(SqliteDatabase::open(&path, None).unwrap().base_records().unwrap().len(), 0);
        #[cfg(unix)]
        for suffix in ["", "-wal", "-shm"] {
            let metadata = fs::metadata(format!("{}{suffix}", path.display())).unwrap();
            assert_eq!(std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o777, 0o600, "{suffix}");
        }
        let base = first.base_join(&publication(1)).unwrap().id;

        let longer = format!("{NOTES_SCHEMA} ALTER TABLE notes ADD COLUMN author TEXT;");
        let second = SqliteDatabase::open(&path, Some(&longer)).unwrap();
        assert_eq!(second.base_records().unwrap().len(), 1);
        second.connection().execute("UPDATE notes SET author = 'me', base_id = ?1", [base.0]).unwrap();

        let renoted = longer.replace("What was noted", "Notes");
        assert!(SqliteDatabase::open(&path, Some(&renoted)).is_ok());
        let changed = longer.replace("a;", "b;");
        assert!(matches!(SqliteDatabase::open(&path, Some(&changed)), Err(SqliteOpenError::Changed { schema: "game", number: 2 })));
        assert!(matches!(SqliteDatabase::open(&path, Some(NOTES_SCHEMA)), Err(SqliteOpenError::Newer { run: 3, known: 2, .. })));

        let tool = SqliteDatabase::open_existing(&path).unwrap();
        assert_eq!(tool.base_records().unwrap().len(), 1);
        assert!(SqliteDatabase::open_existing(&path.with_extension("missing")).is_err());

        first.base_leave(base).unwrap();
        let notes = second.connection()
            .query_row("SELECT COUNT(*), COUNT(base_id) FROM notes", [], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();

        assert_eq!(notes, (1, 0));

        drop((first, second, tool));
        fs::remove_file(&path).unwrap();

    }

}
