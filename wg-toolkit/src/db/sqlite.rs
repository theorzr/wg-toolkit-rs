//! A database in an SQLite file, beside a game's own tables, see [`SqliteDatabase`].

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::net::{IpAddr, SocketAddrV4};
use std::collections::HashMap;
use std::time::Duration;
use std::path::Path;
use std::{io, mem};

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use rusqlite::types::Type;

use super::{
    dead_base, other_version, AccountId, AccountRecord, AccountRole, BaseId, BasePublication, BaseRecord, BaseStatus, Database,
    GlobalId, GlobalRecord, LoginRecord, PublishAddr, DEAD_BASE_WAIT, LEASE_DURATION, LOGIN_DURATION,
};


/// The statements making the tables of the cluster, see [`SqliteDatabase::open`].
const SCHEMA: &str = include_str!("../../data/db/sqlite.sql");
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
/// How long a game's queries wait for another process writing in the file before they fail.
/// Our choice.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Same as [`BUSY_TIMEOUT`] for the methods of [`Database`], called from the loop of an app.
/// Our choice, a tick of the game's.
const CLUSTER_BUSY_TIMEOUT: Duration = Duration::from_millis(100);


/// A database in an SQLite file, which the processes of a computer share, each opening it.
/// Its clones share the same open file, which one uses at a time.
///
/// A game may keep its own tables in it, see [`Self::open`], and use them through
/// [`Self::connection`]. Its queries may read the tables of the cluster, but only change them
/// with the methods of [`Database`]. A table of its own referring to them says what becomes of
/// its rows once those are deleted, `ON DELETE SET NULL` say: a dead base couldn't be deleted
/// otherwise.
#[derive(Debug, Clone)]
pub struct SqliteDatabase {
    /// The file, open for a game's own queries.
    connection: Arc<Mutex<Connection>>,
    /// The file, open for the methods of [`Database`], which so never wait for a game's own
    /// queries but to write. The same connection if in memory only.
    cluster_connection: Arc<Mutex<Connection>>,
    /// How long a base is alive once renewed.
    lease: Duration,
    /// How long a login is kept.
    login_duration: Duration,
}

/// Why a database's file couldn't be opened.
#[derive(Debug, thiserror::Error)]
pub enum SqliteOpenError {
    /// SQLite failed.
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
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

    /// Open the database in this file, made if missing, or in memory only if `:memory:`.
    ///
    /// The game's own tables are made there by its schema, SQL statements each ended by a `;`.
    /// Each is run once in a file, in order, after those of the cluster's tables: a file has
    /// the version of how many were run. The schema is only ever added to, at its end, as it
    /// fails if a statement already run changed, its comments and spaces aside. It can't
    /// have a trigger, whose statements have a `;` of their own.
    pub fn open(path: &Path, game_schema: &str) -> Result<Self, SqliteOpenError> {

        // A write-ahead log lets the others read while one writes.
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(BUSY_TIMEOUT)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;

        // Several processes may open an old file at once: one updates it, the others wait.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(STATEMENTS_TABLE, [])?;
        Self::run_schema(&transaction, WGTK_SCHEMA_NAME, SCHEMA)?;
        Self::run_schema(&transaction, GAME_SCHEMA_NAME, game_schema)?;
        transaction.commit()?;

        // One more connection to a database in memory would be to another database.
        let connection = Arc::new(Mutex::new(connection));
        let cluster_connection = if path == Path::new(":memory:") {
            Arc::clone(&connection)
        } else {
            Arc::new(Mutex::new(Self::open_cluster_connection(path)?))
        };

        Ok(Self {
            connection,
            cluster_connection,
            lease: LEASE_DURATION,
            login_duration: LOGIN_DURATION,
        })

    }

    /// Open the connection for the methods of [`Database`], in this file already updated.
    ///
    /// It doesn't wait for the disk to have what it writes, which takes milliseconds: only a
    /// computer stopping at once loses it, with the bases it is about.
    fn open_cluster_connection(path: &Path) -> rusqlite::Result<Connection> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(CLUSTER_BUSY_TIMEOUT)?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        Ok(connection)
    }

    /// Run the statements of this schema that weren't yet, those that were being the same.
    fn run_schema(transaction: &Transaction<'_>, schema: &'static str, sql: &str) -> Result<(), SqliteOpenError> {

        let statements = schema_statements(sql);
        let hashes = transaction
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

        for (index, statement) in statements.iter().enumerate() {

            let number = index + 1;
            let hash = Sha256::digest(statement);

            if let Some(run_hash) = hashes.get(index) {
                if run_hash[..] != hash[..] {
                    return Err(SqliteOpenError::Changed { schema, number });
                }
            } else {
                transaction.execute(statement, [])?;
                transaction.execute(
                    "INSERT INTO schema_statements (schema, number, hash) VALUES (?1, ?2, ?3)",
                    params![schema, number as i64, &hash[..]],
                )?;
            }

        }

        Ok(())

    }

    /// The open file, once no other clone uses it, for a game's own queries: the others
    /// wait as long as it is held. One that panicked using it left nothing half written:
    /// SQLite undoes what isn't committed.
    pub fn connection(&self) -> MutexGuard<'_, Connection> {
        self.connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Same as [`Self::connection`], for the methods of [`Database`].
    fn cluster_connection(&self) -> MutexGuard<'_, Connection> {
        self.cluster_connection.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Do this in a transaction, no other process writing meanwhile, committed unless it
    /// fails.
    fn write<T>(&self, write: impl FnOnce(&Transaction<'_>) -> io::Result<T>) -> io::Result<T> {

        let mut connection = self.cluster_connection();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(database_error)?;

        let written = write(&transaction)?;
        transaction.commit().map_err(database_error)?;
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
            .map_err(database_error)?;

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
            .map_err(database_error)?;

        if alive { Ok(()) } else { Err(dead_base(base)) }

    }

    /// The global of this name, if a base alive hosts it.
    fn alive_global(connection: &Connection, name: &str) -> io::Result<Option<GlobalRecord>> {
        connection
            .prepare_cached(
                "SELECT globals.id, name, base_id FROM globals JOIN bases ON bases.id = base_id
                WHERE name = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| statement.query_row([name], Self::global_of_row).optional())
            .map_err(database_error)
    }

    /// The global of a row, its id, name and base.
    fn global_of_row(row: &Row<'_>) -> rusqlite::Result<GlobalRecord> {
        Ok(GlobalRecord {
            id: GlobalId(row.get(0)?),
            name: row.get(1)?,
            base: BaseId(row.get(2)?),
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
            .map_err(database_error)
    }

    /// The account of a row, its id, name, password's hash and role.
    fn account_of_row(row: &Row<'_>) -> rusqlite::Result<AccountRecord> {

        let role = row.get::<_, String>(3)?;
        let role = AccountRole::from_name(&role)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(3, Type::Text, format!("no role {role}").into()))?;

        Ok(AccountRecord {
            id: AccountId(row.get::<_, i64>(0)? as u64),
            name: row.get(1)?,
            password_hash: row.get(2)?,
            role,
        })

    }

    /// The base of a row, its id, addresses for clients, address for the other bases, load,
    /// number of players and whether it drains.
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
        })

    }

}

impl Database for SqliteDatabase {

    fn base_join(&mut self, publication: &BasePublication) -> io::Result<BaseRecord> {

        let publish_addrs = publication.publish_addrs.iter()
            .map(PublishAddr::to_string)
            .collect::<Vec<_>>()
            .join(" ");

        self.write(|transaction| {

            transaction
                .execute(
                    "DELETE FROM bases WHERE alive_until + ?1 <= unixepoch('subsec') * 1000",
                    [DEAD_BASE_WAIT.as_millis() as i64],
                )
                .map_err(database_error)?;

            Self::check_version(transaction, publication.version)?;
            transaction
                .query_row(
                    "INSERT INTO bases (publish_addrs, peer_addr, version, alive_until)
                    VALUES (?1, ?2, ?3, CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?4)
                    RETURNING id, publish_addrs, peer_addr, load, players, draining",
                    params![
                        publish_addrs,
                        publication.peer_addr.to_string(),
                        publication.version,
                        self.lease.as_millis() as i64,
                    ],
                    Self::base_of_row,
                )
                .map_err(database_error)

        })

    }

    fn base_renew(&mut self, base: BaseId, status: &BaseStatus) -> io::Result<bool> {
        self.cluster_connection()
            .prepare_cached(
                "UPDATE bases SET load = ?2, players = ?3, draining = ?4,
                    alive_until = CAST(unixepoch('subsec') * 1000 AS INTEGER) + ?5
                WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .and_then(|mut statement| {
                statement.execute(params![base.0, status.load, status.players, status.draining, self.lease.as_millis() as i64])
            })
            .map(|renewed| renewed != 0)
            .map_err(database_error)
    }

    fn base_leave(&mut self, base: BaseId) -> io::Result<()> {
        self.cluster_connection()
            .execute("DELETE FROM bases WHERE id = ?1", [base.0])
            .map(|_| ())
            .map_err(database_error)
    }

    fn base_records(&mut self) -> io::Result<Vec<BaseRecord>> {
        self.cluster_connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining FROM bases
                WHERE alive_until > unixepoch('subsec') * 1000 ORDER BY id",
            )
            .and_then(|mut statement| statement.query_map([], Self::base_of_row)?.collect())
            .map_err(database_error)
    }

    fn base_records_of(&mut self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>> {
        let connection = self.cluster_connection();
        let mut statement = connection
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining FROM bases
                WHERE id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .map_err(database_error)?;

        bases.iter()
            .filter_map(|base| statement.query_row([base.0], Self::base_of_row).optional().transpose())
            .collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }

    fn base_record_at(&mut self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>> {
        self.cluster_connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining FROM bases
                WHERE peer_addr = ?1 AND alive_until > unixepoch('subsec') * 1000 ORDER BY id DESC LIMIT 1",
            )
            .and_then(|mut statement| statement.query_row([peer_addr.to_string()], Self::base_of_row).optional())
            .map_err(database_error)
    }

    fn base_least_loaded(&mut self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>> {
        self.cluster_connection()
            .prepare_cached(
                "SELECT id, publish_addrs, peer_addr, load, players, draining FROM bases
                WHERE id IS NOT ?1 AND NOT draining AND alive_until > unixepoch('subsec') * 1000
                ORDER BY load, id LIMIT 1",
            )
            .and_then(|mut statement| statement.query_row([except.map(|base| base.0)], Self::base_of_row).optional())
            .map_err(database_error)
    }

    fn global_record(&mut self, name: &str) -> io::Result<Option<GlobalRecord>> {
        Self::alive_global(&self.cluster_connection(), name)
    }

    fn global_records(&mut self) -> io::Result<Vec<GlobalRecord>> {
        self.cluster_connection()
            .prepare_cached(
                "SELECT globals.id, name, base_id FROM globals JOIN bases ON bases.id = base_id
                WHERE alive_until > unixepoch('subsec') * 1000 ORDER BY globals.id",
            )
            .and_then(|mut statement| statement.query_map([], Self::global_of_row)?.collect())
            .map_err(database_error)
    }

    fn global_records_of(&mut self, globals: &[GlobalId]) -> io::Result<Vec<GlobalRecord>> {
        let connection = self.cluster_connection();
        let mut statement = connection
            .prepare_cached(
                "SELECT globals.id, name, base_id FROM globals JOIN bases ON bases.id = base_id
                WHERE globals.id = ?1 AND alive_until > unixepoch('subsec') * 1000",
            )
            .map_err(database_error)?;

        globals.iter()
            .filter_map(|global| statement.query_row([global.0], Self::global_of_row).optional().transpose())
            .collect::<rusqlite::Result<_>>()
            .map_err(database_error)
    }

    fn global_claim(&mut self, name: &str, base: BaseId) -> io::Result<GlobalRecord> {
        self.write(|transaction| {

            Self::check_alive(transaction, base)?;
            if let Some(global) = Self::alive_global(transaction, name)? {
                return Ok(global);
            }

            transaction
                .query_row(
                    "INSERT OR REPLACE INTO globals (name, base_id) VALUES (?1, ?2) RETURNING id, name, base_id",
                    params![name, base.0],
                    Self::global_of_row,
                )
                .map_err(database_error)

        })
    }

    fn global_move(&mut self, name: &str, from: BaseId, to: BaseId) -> io::Result<bool> {
        self.cluster_connection()
            .execute(
                "UPDATE globals SET base_id = ?3 WHERE name = ?1 AND base_id = ?2
                AND EXISTS (SELECT 1 FROM bases WHERE id = ?3 AND alive_until > unixepoch('subsec') * 1000)",
                params![name, from.0, to.0],
            )
            .map(|moved| moved != 0)
            .map_err(database_error)
    }

    fn global_remove(&mut self, name: &str, base: BaseId) -> io::Result<()> {
        self.cluster_connection()
            .execute("DELETE FROM globals WHERE name = ?1 AND base_id = ?2", params![name, base.0])
            .map(|_| ())
            .map_err(database_error)
    }

    fn client_base(&mut self, account_id: AccountId) -> io::Result<Option<BaseId>> {
        Self::alive_client_base(&self.cluster_connection(), account_id)
    }

    fn client_move(&mut self, account_id: AccountId, to: BaseId) -> io::Result<Option<BaseId>> {
        self.write(|transaction| {

            Self::check_alive(transaction, to)?;
            let before = Self::alive_client_base(transaction, account_id)?;

            transaction
                .execute(
                    "INSERT OR REPLACE INTO clients (account_id, base_id) VALUES (?1, ?2)",
                    params![account_id.0 as i64, to.0],
                )
                .map(|_| before)
                .map_err(database_error)

        })
    }

    fn client_remove(&mut self, account_id: AccountId, base: BaseId) -> io::Result<()> {
        self.cluster_connection()
            .execute("DELETE FROM clients WHERE account_id = ?1 AND base_id = ?2", params![account_id.0 as i64, base.0])
            .map(|_| ())
            .map_err(database_error)
    }

    fn client_bases_of(&mut self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>> {
        let connection = self.cluster_connection();
        account_ids.iter()
            .filter_map(|&account_id| {
                let base = Self::alive_client_base(&connection, account_id).transpose()?;
                Some(base.map(|base| (account_id, base)))
            })
            .collect()
    }

    fn account_record(&mut self, name: &str) -> io::Result<Option<AccountRecord>> {
        self.cluster_connection()
            .prepare_cached("SELECT id, name, password_hash, role FROM accounts WHERE name = ?1")
            .and_then(|mut statement| statement.query_row([name], Self::account_of_row).optional())
            .map_err(database_error)
    }

    fn account_create(&mut self, name: &str, password_hash: &str) -> io::Result<Option<AccountRecord>> {
        self.cluster_connection()
            .query_row(
                "INSERT INTO accounts (name, password_hash) VALUES (?1, ?2) ON CONFLICT (name) DO NOTHING
                RETURNING id, name, password_hash, role",
                [name, password_hash],
                Self::account_of_row,
            )
            .optional()
            .map_err(database_error)
    }

    fn account_set_role(&mut self, account_id: AccountId, role: AccountRole) -> io::Result<bool> {
        self.cluster_connection()
            .execute("UPDATE accounts SET role = ?2 WHERE id = ?1", params![account_id.0 as i64, role.name()])
            .map(|changed| changed != 0)
            .map_err(database_error)
    }

    fn login_add(&mut self, login: &LoginRecord) -> io::Result<()> {
        self.write(|transaction| {

            transaction
                .execute("DELETE FROM logins WHERE expires_at <= unixepoch('subsec') * 1000", [])
                .map_err(database_error)?;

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
                .map_err(database_error)

        })
    }

    fn login_take(&mut self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>> {
        self.cluster_connection()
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
            .map_err(database_error)
    }

}

/// The error of a method of [`Database`], another process writing too long said as such.
fn database_error(error: rusqlite::Error) -> io::Error {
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

    use crate::db::tests::{check, publication, TEST_LEASE};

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
        let database = SqliteDatabase::open(Path::new(":memory:"), "").unwrap();
        check(SqliteDatabase { lease: TEST_LEASE, login_duration: TEST_LEASE, ..database });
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
        let mut first = SqliteDatabase::open(&path, NOTES_SCHEMA).unwrap();
        let base = first.base_join(&publication(1)).unwrap().id;

        let longer = format!("{NOTES_SCHEMA} ALTER TABLE notes ADD COLUMN author TEXT;");
        let mut second = SqliteDatabase::open(&path, &longer).unwrap();
        assert_eq!(second.base_records().unwrap().len(), 1);
        second.connection().execute("UPDATE notes SET author = 'me', base_id = ?1", [base.0]).unwrap();

        let renoted = longer.replace("What was noted", "Notes");
        assert!(SqliteDatabase::open(&path, &renoted).is_ok());
        let changed = longer.replace("a;", "b;");
        assert!(matches!(SqliteDatabase::open(&path, &changed), Err(SqliteOpenError::Changed { schema: "game", number: 2 })));
        assert!(matches!(SqliteDatabase::open(&path, NOTES_SCHEMA), Err(SqliteOpenError::Newer { run: 3, known: 2, .. })));

        first.base_leave(base).unwrap();
        let notes = second.connection()
            .query_row("SELECT COUNT(*), COUNT(base_id) FROM notes", [], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        assert_eq!(notes, (1, 0));

        drop((first, second));
        fs::remove_file(&path).unwrap();

    }

}
