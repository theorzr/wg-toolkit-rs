//! The database the apps of a cluster share, a cluster being the bases of one database: which
//! bases are running, where they are, and which one hosts each client, and each entity that is the only one of its type. It also
//! has the accounts, which clients log in to, and the clients on their way from the login app to
//! a base. Every app uses it by itself, no other process being between them. A game may keep its
//! own data in it too, see [`SqliteDatabase`].
//!
//! A [`Database`] only says where things are, what they hold staying on their base. Its
//! implementations are [`MemoryDatabase`], for the apps of a single process, and the
//! reference of what each method does, and [`SqliteDatabase`], with the `sqlite` feature,
//! for the processes of a single computer.
//!
//! A base is alive for [`LEASE_DURATION`] at a time, its lease, which its app renews every
//! [`RENEW_PERIOD`]. One that stops renewing it, crashed, stuck or cut from the database, is
//! dead for the others once it ends, and what it hosted may be hosted by another:
//!
//! ```text
//!   base A                     database                   base B
//!     │ join                       │                          │
//!     ├───────────────────────────▶│                          │
//!     │ claim "RandomQueue"        │                          │
//!     ├───────────────────────────▶│ on A                     │
//!     │ renew, renew…              │                          │
//!     ├───────────────────────────▶│                          │
//!     ✕                            │ A's lease ends           │
//!                                  │      claim "RandomQueue" │
//!                                  │◀─────────────────────────┤
//!                             on B │                          │
//! ```

mod publish;
mod memory;
#[cfg(feature = "sqlite")]
mod sqlite;

use std::time::{Duration, SystemTime};
use std::net::{IpAddr, SocketAddrV4};
use std::io::{self, Read, Write};
use std::collections::HashMap;
use std::fmt::{self, Debug};

use serde_json::Value as JsonValue;

use crate::util::io::{WgReadExt, WgWriteExt};
use crate::net::codec::SimpleCodec;
use crate::app::entity::EntityId;

pub use memory::MemoryDatabase;
pub use publish::PublishAddr;
#[cfg(feature = "sqlite")]
pub use sqlite::{sqlite_error, SqliteDatabase, SqliteOpenError};


/// How long a base is alive once it joined the database or renewed its lease. Our choice: a
/// base late for a few seconds isn't lost, and one crashed is soon replaced.
pub const LEASE_DURATION: Duration = Duration::from_secs(10);

/// How often a base renews its lease. Our choice: a few renewals may fail before it ends.
pub const RENEW_PERIOD: Duration = Duration::from_secs(2);

/// How long a login waits for its client to reach its base before it is dropped. Our choice,
/// far above the few seconds that a client takes.
pub const LOGIN_DURATION: Duration = Duration::from_secs(60);

/// How long a code confirming an email is accepted. Our choice: its player has the day to read it.
pub const EMAIL_CONFIRMATION_DURATION: Duration = Duration::from_secs(24 * 60 * 60);

/// How many characters an account's name has at least, as the game's names.
const NAME_LEN_MIN: usize = 3;
/// How many characters an account's name has at most, as the game's names.
const NAME_LEN_MAX: usize = 24;

/// The top-level domains reserved for addresses that aren't real, such as those that our mod gives to the
/// logins by name, `<name>@noemail.invalid`.
const UNREAL_DOMAINS: [&str; 2] = ["invalid", "test"];

/// How long the loads of the bases are kept, see [`Database::base_loads`]. Our choice: a whole day, some
/// 43,000 for each base.
pub const LOADS_DURATION: Duration = Duration::from_secs(24 * 60 * 60);


/// The id of a base in its database, from 1, never given to another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BaseId(pub u32);

/// The id of an account, from 1, never given again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountId(pub u64);

/// How a base is doing, by which the others choose where to host something.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BaseStatus {
    /// How busy it is: the time its work took, compared to the time it should have taken at
    /// most. It is above 1 when it is late.
    pub load: f32,
    /// Its number of players.
    pub players: u32,
    /// Whether it drains: it takes nothing new.
    pub draining: bool,
}

/// What a base publishes as it joins a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BasePublication {
    /// Where clients reach it, each told an address by its own, see
    /// [`PublishAddr::told_addr`].
    pub publish_addrs: Box<[PublishAddr]>,
    /// Where the other bases reach it, on their private network.
    pub peer_addr: SocketAddrV4,
    /// The version of what it tells the other bases.
    pub version: u32,
}

/// A base, as its database knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseRecord {
    /// Its id.
    pub id: BaseId,
    /// Where clients reach it, each told an address by its own, see
    /// [`PublishAddr::told_addr`].
    pub publish_addrs: Box<[PublishAddr]>,
    /// Where the other bases reach it, on their private network.
    pub peer_addr: SocketAddrV4,
    /// How it is doing, as it last told.
    pub status: BaseStatus,
    /// How many times it joined: once, and again each time its lease ended. What the others knew of it is over each time.
    pub joins: u32,
}

/// How busy a base was as it renewed its lease.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadRecord {
    /// When it was.
    pub at: SystemTime,
    /// The base, maybe gone since.
    pub base_id: BaseId,
    /// Its load, see [`BaseStatus::load`].
    pub load: f32,
    /// Its number of players.
    pub players: u32,
}

/// An entity found by its type, being the only one of it, as its database knows it. The other entities have none, only those told
/// of them knowing where they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRecord {
    /// The name of its type.
    pub type_name: String,
    /// The base it is on.
    pub base_id: BaseId,
    /// Its id there.
    pub entity_id: EntityId,
}

crate::struct_codec! {
    /// What an account may do besides playing: permissions, each a text of words separated by dots,
    /// `battle.debug`, whose names are the game's to choose. One ending with `*` gives all those starting as
    /// it does: `battle.*`, or `*` for all of them.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct AccountPermissions {
        /// Their names, sorted, each once.
        names: Vec<String>,
    }
}

/// An account, as its database knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRecord {
    /// Its id.
    pub id: AccountId,
    /// Its name, as it was first written, unique whatever its case.
    pub name: String,
    /// The hash of its password, with its salt and how it was made, in PHC format.
    pub password_hash: String,
    /// Its permissions.
    pub permissions: AccountPermissions,
    /// Its email, if its player gave one.
    pub email: Option<AccountEmail>,
    /// When its player was last connected, as it got to a base or left it, none if it never did.
    pub last_seen_at: Option<SystemTime>,
}

/// The email of an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountEmail {
    /// The email itself, unique whatever its case.
    pub address: String,
    /// Whether its player confirmed that it is theirs, else nothing says so.
    pub confirmed: bool,
}

/// An email that an account gets once confirmed, by giving back the code sent to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailConfirmation {
    /// The account.
    pub account_id: AccountId,
    /// The email, which the account may not have until then.
    pub address: String,
    /// The code.
    pub code: String,
}

/// A client that passed the login app, awaited by a base app, as its database knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginRecord {
    /// The key it logs in to the base app with.
    pub login_key: u32,
    /// Its IP, its port maybe changing until then.
    pub client_ip: IpAddr,
    /// The key its channel with the base app is encrypted with.
    pub blowfish_key: Vec<u8>,
    /// What the program needs to know of it, encoded, the database not looking into it.
    pub data: Vec<u8>,
}

/// What a cluster's bases share to know each other, and what each hosts, see the module's
/// documentation.
///
/// It is made to be shared, in an [`Arc`], by the apps and the threads of a program, its methods
/// maybe called by several at once: what implements it says who waits for whom.
///
/// An app calls its methods from its loop: they may block, for the disk say, but well below a
/// tick unless something else is writing. One that can't be done for now fails with [`io::ErrorKind::ResourceBusy`], to be
/// tried again.
///
/// Each is done whole or not at all, whatever the other bases do meanwhile. A dead base is as
/// good as gone, with all it hosted.
///
/// [`Arc`]: std::sync::Arc
pub trait Database: Debug + Send + Sync + 'static {

    // -- Bases --

    /// Add a base publishing this, another one at each call. It is alive for [`LEASE_DURATION`], and idle until its first
    /// renewal says otherwise, see [`BaseStatus::default`]. It fails while bases of another
    /// version are alive.
    fn base_join(&self, publication: &BasePublication) -> io::Result<BaseRecord>;

    /// Tell how a base is doing, alive for [`LEASE_DURATION`] again, its load being kept for
    /// [`LOADS_DURATION`]. False if it is dead, others maybe hosting what it did: it can only join again.
    fn base_renew(&self, base: BaseId, status: &BaseStatus) -> io::Result<bool>;

    /// Have a base whose lease ended join again, keeping its id, and the count of those given to its entities:
    /// nothing else is known of what it hosted. It fails as [`Self::base_join`] does, and if the base left.
    fn base_join_again(&self, base: BaseId, publication: &BasePublication) -> io::Result<BaseRecord>;

    /// Remove a base, with all it hosts: it can't join again.
    fn base_leave(&self, base: BaseId) -> io::Result<()>;

    /// The loads that the bases told for this long, [`LOADS_DURATION`] at most, the oldest first. A base that
    /// is gone still has its own, and one that didn't renew its lease for a while has none for that time.
    /// That is for a tool.
    fn base_loads(&self, during: Duration) -> io::Result<Vec<LoadRecord>>;

    /// All the bases alive, by id. That is for a tool: a base only asks for those it needs.
    fn base_records(&self) -> io::Result<Vec<BaseRecord>>;

    /// Those of these bases that are alive.
    fn base_records_of(&self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>>;

    /// The base alive that the others reach at this address, the last to have joined: any other
    /// is what ran there before, its lease not ended yet.
    fn base_record_at(&self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>>;

    /// The least loaded base alive that isn't draining, but this one if any.
    fn base_least_loaded(&self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>>;

    // -- Entities --

    /// An id for an entity to be created on this base from anywhere, which no other one had there, see
    /// [`EntityId::is_of_anywhere`]. Another base may give the same to one of its own. It fails if this
    /// base is dead.
    fn entity_new_id(&self, base: BaseId) -> io::Result<EntityId>;

    /// The only entity of this type, if a base alive hosts it.
    fn entity_record(&self, type_name: &str) -> io::Result<Option<EntityRecord>>;

    /// The entity of this id on this base, if it is the only one of its type and the base is alive.
    fn entity_record_by_id(&self, base: BaseId, entity: EntityId) -> io::Result<Option<EntityRecord>>;

    /// All those that are the only ones of their type, on the bases alive, by type. That is for a tool.
    fn entity_records(&self) -> io::Result<Vec<EntityRecord>>;

    /// The only entity of this type, a new one to be hosted by this base if there is none: two bases calling
    /// this at once get the same. It fails if this base is dead.
    fn entity_claim(&self, type_name: &str, base: BaseId) -> io::Result<EntityRecord>;

    /// The entity of this id on this base, the only one of its type, is over.
    fn entity_remove(&self, base: BaseId, entity: EntityId) -> io::Result<()>;

    // -- Clients --

    /// The base the client of this account is on, if any.
    fn client_base(&self, account_id: AccountId) -> io::Result<Option<BaseId>>;

    /// The base alive where the client of this account was moved to an entity, if any, for another client logging in to
    /// it to go there too, even if it drains.
    fn client_moved_base(&self, account_id: AccountId) -> io::Result<Option<BaseRecord>>;

    /// The client of this account is now on this base, moved to this entity, or playing that of its account if none. The
    /// base it was on before, if any, maybe the same. Its account is seen now, see [`AccountRecord::last_seen_at`]. It fails if
    /// this base is dead.
    fn client_move(&self, account_id: AccountId, to: BaseId, entity: Option<EntityId>) -> io::Result<Option<BaseId>>;

    /// The client of this account is gone, if still on this base, its account being last seen now.
    fn client_remove(&self, account_id: AccountId, base: BaseId) -> io::Result<()>;

    /// The base the client of each of these accounts is on, those without one left out.
    fn client_bases_of(&self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>>;

    // -- Accounts --

    /// The account of this name, whatever its case, if there is one.
    fn account_record(&self, name: &str) -> io::Result<Option<AccountRecord>>;

    /// The account of this email, whatever its case, if there is one.
    fn account_record_by_email(&self, email: &str) -> io::Result<Option<AccountRecord>>;

    /// The account of this id, if there is one.
    fn account_record_by_id(&self, account_id: AccountId) -> io::Result<Option<AccountRecord>>;

    /// All the accounts, by id. That is for a tool: an app only asks for those it needs.
    fn account_records(&self) -> io::Result<Vec<AccountRecord>>;

    /// Create an account of this name, whose password has this hash, without any permission, with this email
    /// if any, not confirmed. None if its name or its email is taken, whatever its case.
    fn account_create(&self, name: &str, password_hash: &str, email: Option<&str>) -> io::Result<Option<AccountRecord>>;

    /// Give a permission to an account, counting from its next login, if it doesn't have it yet. False if there
    /// is none of this id.
    fn account_add_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool>;

    /// Take a permission from an account, counting from its next login. False if it doesn't have it, by this
    /// very name: one given by another ending with `*` can't be taken alone.
    fn account_remove_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool>;

    /// Replace the password of an account with that of this hash, counting from its next login. False if
    /// there is none of this id.
    fn account_set_password(&self, account_id: AccountId, password_hash: &str) -> io::Result<bool>;

    /// Replace the name of an account with this one, counting from its next login. False if there is none of
    /// this id, or if another one has this name, whatever its case.
    fn account_set_name(&self, account_id: AccountId, name: &str) -> io::Result<bool>;

    /// Replace the email of an account with this one, or remove it, whatever was to be
    /// confirmed being forgotten. False if there is none of this id, or if another one has this email,
    /// whatever its case: nothing changes then.
    fn account_set_email(&self, account_id: AccountId, email: Option<&AccountEmail>) -> io::Result<bool>;

    /// Delete an account with all that is kept of it, a game's own tables included, for good. False if there is
    /// none of this id. It fails with [`io::ErrorKind::ResourceBusy`] while its client is on a base.
    fn account_delete(&self, account_id: AccountId) -> io::Result<bool>;

    /// All that is kept of an account, a game's own tables included, to be given to its player: an array of rows by table,
    /// each an object, but for the hash of its password and the codes sent to it. None if there is none of this id.
    fn account_export(&self, account_id: AccountId) -> io::Result<Option<JsonValue>>;

    /// Keep an email to be confirmed, for [`EMAIL_CONFIRMATION_DURATION`] at most. It replaces any of the
    /// same account, which there must be.
    fn email_confirmation_add(&self, confirmation: &EmailConfirmation) -> io::Result<()>;

    /// Give an account the email that this code confirms, which is taken out. False if it isn't its code, or
    /// if another account has this email by now, whatever its case.
    fn account_confirm_email(&self, account_id: AccountId, code: &str) -> io::Result<bool>;

    // -- Logins --

    /// Keep a login for [`LOGIN_DURATION`] at most, until its client reaches its base app. It
    /// replaces any of the same key.
    fn login_add(&self, login: &LoginRecord) -> io::Result<()>;

    /// Take the login of this key out, for its client to be accepted once. None if there is none
    /// left, or if it is of another IP, which leaves it there.
    fn login_take(&self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>>;

}

impl AccountRecord {

    /// Whether an account may have this name: of ASCII letters, digits, `_`, `-` and `.`, neither too
    /// short nor too long.
    pub fn is_name_allowed(name: &str) -> bool {
        (NAME_LEN_MIN..=NAME_LEN_MAX).contains(&name.len())
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
    }

}

impl AccountPermissions {

    /// Whether a permission may have this name: words of lower case letters, digits, `_` and `-`, separated by
    /// dots, the last one being `*` for all those starting as it does.
    pub fn is_name_allowed(name: &str) -> bool {

        let words = match name.strip_suffix('*') {
            Some("") => return true,
            Some(words) => words.strip_suffix('.'),
            None => Some(name),
        };

        words.is_some_and(|words| words.split('.').all(|word| {
            !word.is_empty()
                && word.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
        }))

    }

    /// Whether they give this one, by its own name or by one ending with `*`.
    pub fn allows(&self, permission: &str) -> bool {
        self.names.iter().any(|name| match name.strip_suffix('*') {
            Some(start) => permission.starts_with(start),
            None => name == permission,
        })
    }

    /// Their names, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// Add this one, if it isn't there.
    pub fn add(&mut self, permission: &str) {
        if let Err(index) = self.names.binary_search_by(|name| name.as_str().cmp(permission)) {
            self.names.insert(index, permission.to_string());
        }
    }

    /// Remove the one of this very name. False if it isn't there.
    pub fn remove(&mut self, permission: &str) -> bool {
        let found = self.names.binary_search_by(|name| name.as_str().cmp(permission));
        found.map(|index| self.names.remove(index)).is_ok()
    }

}

impl<'a> FromIterator<&'a str> for AccountPermissions {
    fn from_iter<I: IntoIterator<Item = &'a str>>(names: I) -> Self {
        let mut permissions = Self::default();
        for name in names {
            permissions.add(name);
        }
        permissions
    }
}

impl AccountEmail {

    /// Whether this may be the address of a real email: written as one, and not of a domain that can't be
    /// real.
    pub fn is_real(address: &str) -> bool {

        let Some((name, domain)) = address.split_once('@') else { return false };
        let Some((domain_name, top_level)) = domain.rsplit_once('.') else { return false };

        !name.is_empty()
            && !domain_name.is_empty()
            && !top_level.is_empty()
            && !domain.contains('@')
            && !address.contains(char::is_whitespace)
            && !UNREAL_DOMAINS.iter().any(|unreal| top_level.eq_ignore_ascii_case(unreal))

    }

}

impl fmt::Display for BaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl SimpleCodec for BaseId {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_u32(self.0)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        read.read_u32().map(Self)
    }

}

impl SimpleCodec for AccountId {

    fn write(&self, write: &mut dyn Write) -> io::Result<()> {
        write.write_u64(self.0)
    }

    fn read(read: &mut dyn Read) -> io::Result<Self> {
        read.read_u64().map(Self)
    }

}

/// The error of joining a database whose bases alive have another version.
fn other_version(version: u32, alive_version: u32) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("the bases of the cluster have the version {alive_version}, this one has the version {version}"),
    )
}

/// The error of deleting an account that is being played.
fn played_account(account_id: AccountId) -> io::Error {
    io::Error::new(io::ErrorKind::ResourceBusy, format!("the account {account_id} is being played"))
}

/// The error of having a dead base host something.
fn dead_base(base: BaseId) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("the base {base} is dead"))
}


#[cfg(test)]
mod tests {

    use std::net::Ipv4Addr;
    use std::thread;

    use super::*;

    /// The lease of the databases tested, for it to end soon.
    pub const TEST_LEASE: Duration = Duration::from_millis(300);

    /// What a base publishes, the others reaching it at this port.
    pub fn publication(port: u16) -> BasePublication {
        BasePublication {
            publish_addrs: Box::new(["0.0.0.0/0=203.0.113.7".parse().unwrap(), "10.0.0.0/8=10.0.0.7:7".parse().unwrap()]),
            peer_addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, port),
            version: 1,
        }
    }

    /// Have a base of this port join.
    fn join(database: &impl Database, port: u16) -> BaseId {
        database.base_join(&publication(port)).unwrap().id
    }

    /// What every database does, this one being empty, its leases, logins,
    /// email confirmations and loads lasting [`TEST_LEASE`].
    pub fn check(database: impl Database) {
        check_versions(&database);
        check_bases(&database);
        check_loads(&database);
        check_entities(&database);
        check_clients(&database);
        check_dead(&database);
        check_accounts(&database);
        check_account_deletion(&database);
        check_emails(&database);
        check_email_confirmations(&database);
        check_logins(&database);
    }

    /// Bases of a single version are alive at once.
    fn check_versions(database: &impl Database) {

        let other = BasePublication { version: 2, ..publication(3) };
        let first = join(database, 1);
        let second = join(database, 2);
        assert!(database.base_join(&other).is_err());

        database.base_leave(first).unwrap();
        assert!(database.base_join(&other).is_err());
        database.base_leave(second).unwrap();

        let third = database.base_join(&other).unwrap().id;
        assert!(database.base_join(&publication(1)).is_err());
        database.base_leave(third).unwrap();

    }

    /// Bases are listed with their last status, until they leave.
    fn check_bases(database: &impl Database) {

        let first = join(database, 1);
        let joined = database.base_join(&publication(2)).unwrap();
        let second = joined.id;
        assert_ne!(first, second);

        let status = BaseStatus { load: 0.5, players: 3, draining: true };
        assert!(database.base_renew(first, &status).unwrap());

        let bases = database.base_records().unwrap();
        assert_eq!(bases.iter().map(|base| base.id).collect::<Vec<_>>(), [first, second]);
        assert_eq!(bases[0].status, status);
        assert_eq!(bases[1], joined);
        assert_eq!(bases[1].status, BaseStatus::default());
        assert_eq!(bases[1].peer_addr.port(), 2);
        assert_eq!(bases[1].publish_addrs, publication(2).publish_addrs);

        assert_eq!(database.base_records_of(&[second]).unwrap(), [joined.clone()]);
        assert_eq!(database.base_least_loaded(None).unwrap().as_ref(), Some(&joined));
        assert_eq!(database.base_least_loaded(Some(second)).unwrap(), None);

        let replacing = join(database, 2);
        assert_eq!(database.base_record_at(joined.peer_addr).unwrap().unwrap().id, replacing);
        assert_eq!(database.base_least_loaded(Some(second)).unwrap().unwrap().id, replacing);
        assert!(database.base_renew(replacing, &BaseStatus { load: 0.1, ..BaseStatus::default() }).unwrap());
        assert_eq!(database.base_least_loaded(None).unwrap().unwrap().id, second);
        database.base_leave(replacing).unwrap();

        database.base_leave(first).unwrap();
        database.base_leave(second).unwrap();
        assert_eq!(database.base_records().unwrap(), []);
        assert_eq!(database.base_records_of(&[first, second]).unwrap(), []);
        assert_eq!(database.base_record_at(joined.peer_addr).unwrap(), None);
        assert!(!database.base_renew(first, &status).unwrap());
        assert_ne!(join(database, 1), first);

    }

    /// The loads told as bases renew their leases are kept for a while, even once they left.
    fn check_loads(database: &impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        for (base, load, players) in [(first, 0.25, 1), (second, 0.5, 2), (first, 0.75, 3)] {
            let status = BaseStatus { load, players, draining: false };
            assert!(database.base_renew(base, &status).unwrap());
            thread::sleep(Duration::from_millis(5));
        }

        database.base_leave(first).unwrap();
        assert!(!database.base_renew(first, &BaseStatus::default()).unwrap());

        let mut loads = database.base_loads(TEST_LEASE).unwrap();
        loads.retain(|record| record.base_id >= first);
        assert!(loads.is_sorted_by_key(|record| record.at));
        assert!(loads.iter().all(|record| record.at.elapsed().unwrap() < TEST_LEASE));
        assert_eq!(
            loads.iter().map(|record| (record.base_id, record.load, record.players)).collect::<Vec<_>>(),
            [(first, 0.25, 1), (second, 0.5, 2), (first, 0.75, 3)],
        );
        assert_eq!(database.base_loads(Duration::ZERO).unwrap(), []);

        // The old ones are deleted as another is told.
        thread::sleep(TEST_LEASE + Duration::from_millis(50));
        let third = join(database, 3);
        assert!(database.base_renew(third, &BaseStatus::default()).unwrap());
        let loads = database.base_loads(LOADS_DURATION).unwrap();
        assert_eq!(loads.iter().map(|record| record.base_id).collect::<Vec<_>>(), [third]);

        database.base_leave(second).unwrap();
        database.base_leave(third).unwrap();

    }

    /// There is one entity of a type at most, on the base that claimed it first, until it is removed or that base leaves.
    fn check_entities(database: &impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.entity_record("Queue").unwrap(), None);
        let queue = database.entity_claim("Queue", first).unwrap();
        assert_eq!((queue.type_name.as_str(), queue.base_id), ("Queue", first));
        assert!(queue.entity_id.is_of_anywhere());
        assert_eq!(database.entity_claim("Queue", second).unwrap(), queue);
        assert_eq!(database.entity_record("Queue").unwrap().as_ref(), Some(&queue));
        assert_eq!(database.entity_record_by_id(first, queue.entity_id).unwrap().as_ref(), Some(&queue));

        // Each base counts its own.
        let created = database.entity_new_id(first).unwrap();
        assert!(created.is_of_anywhere() && created != queue.entity_id);
        assert_eq!(database.entity_record_by_id(first, created).unwrap(), None);
        assert_ne!(database.entity_new_id(first).unwrap(), created);
        assert_eq!(database.entity_new_id(second).unwrap(), queue.entity_id);

        let list = database.entity_claim("List", second).unwrap();
        assert_eq!(database.entity_records().unwrap(), [list.clone(), queue.clone()]);

        database.entity_remove(queue.base_id, queue.entity_id).unwrap();
        assert_eq!(database.entity_record("Queue").unwrap(), None);
        let again = database.entity_claim("Queue", first).unwrap();
        assert_ne!(again.entity_id, queue.entity_id);
        database.entity_remove(queue.base_id, queue.entity_id).unwrap();
        assert_eq!(database.entity_record("Queue").unwrap(), Some(again));

        database.base_leave(second).unwrap();
        assert_eq!(database.entity_record_by_id(list.base_id, list.entity_id).unwrap(), None);
        assert!(database.entity_claim("Queue", second).is_err());
        assert!(database.entity_new_id(second).is_err());
        database.base_leave(first).unwrap();

    }

    /// A client is on the last base it moved to, which only that one removes it from.
    fn check_clients(database: &impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);
        assert_eq!(database.client_move(AccountId(7), first, None).unwrap(), None);
        assert_eq!(database.client_moved_base(AccountId(7)).unwrap(), None);
        assert_eq!(database.client_move(AccountId(7), second, Some(EntityId(12))).unwrap(), Some(first));
        assert_eq!(database.client_moved_base(AccountId(7)).unwrap().map(|base| base.id), Some(second));

        database.client_remove(AccountId(7), first).unwrap();
        assert_eq!(database.client_base(AccountId(7)).unwrap(), Some(second));
        let bases = database.client_bases_of(&[AccountId(6), AccountId(7)]).unwrap();
        assert_eq!(bases, HashMap::from([(AccountId(7), second)]));
        database.client_remove(AccountId(7), second).unwrap();
        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);

    }

    /// An account is found by its name in any case, taken then, and its permissions, password and name change.
    fn check_accounts(database: &impl Database) {

        assert_eq!(database.account_record("Theo").unwrap(), None);
        let created = database.account_create("Theo", "hash", None).unwrap().unwrap();
        assert_eq!(created, AccountRecord {
            id: AccountId(1),
            name: "Theo".to_string(),
            password_hash: "hash".to_string(),
            permissions: AccountPermissions::default(),
            email: None,
            last_seen_at: None,
        });
        assert_eq!(database.account_create("THEO", "other", None).unwrap(), None);
        assert_eq!(database.account_record("theo").unwrap(), Some(created.clone()));
        assert_eq!(database.account_record_by_id(created.id).unwrap(), Some(created.clone()));
        assert_eq!(database.account_record_by_id(AccountId(9)).unwrap(), None);

        for permission in ["fly", "battle.*", "battle.debug", "fly"] {
            assert!(database.account_add_permission(created.id, permission).unwrap());
        }
        assert!(!database.account_add_permission(AccountId(9), "fly").unwrap());
        let permissions = database.account_record("Theo").unwrap().unwrap().permissions;
        assert_eq!(permissions.names().collect::<Vec<_>>(), ["battle.*", "battle.debug", "fly"]);

        assert!(database.account_remove_permission(created.id, "battle.debug").unwrap());
        assert!(!database.account_remove_permission(created.id, "battle.debug").unwrap());
        assert!(!database.account_remove_permission(AccountId(9), "fly").unwrap());
        let other = database.account_create("Other", "hash", None).unwrap().unwrap();
        assert!(other.id > created.id);

        assert!(database.account_set_password(created.id, "changed").unwrap());
        assert!(!database.account_set_password(AccountId(9), "changed").unwrap());
        let changed = AccountRecord {
            password_hash: "changed".to_string(),
            permissions: ["battle.*", "fly"].into_iter().collect(),
            ..created
        };
        assert_eq!(database.account_records().unwrap(), [changed.clone(), other.clone()]);

        assert!(!database.account_set_name(other.id, "THEO").unwrap());
        assert!(!database.account_set_name(AccountId(9), "Nobody").unwrap());
        assert!(database.account_set_name(changed.id, "THEO").unwrap());
        assert!(database.account_set_name(other.id, "Renamed").unwrap());
        assert_eq!(database.account_record("Other").unwrap(), None);
        assert_eq!(database.account_record("renamed").unwrap(), Some(AccountRecord { name: "Renamed".to_string(), ..other }));

    }

    /// Names are as the game's.
    #[test]
    fn allowed_names() {
        assert!(AccountRecord::is_name_allowed("Theo_Rz-2.0"));
        assert!(!AccountRecord::is_name_allowed("Th"));
        assert!(!AccountRecord::is_name_allowed("Theo Rz"));
        assert!(!AccountRecord::is_name_allowed("<b>Theo"));
        assert!(!AccountRecord::is_name_allowed(&"a".repeat(25)));
    }

    /// Permissions give those of their names, and all those starting as the ones ending with `*`.
    #[test]
    fn allowed_permissions() {

        for name in ["fly", "battle.debug", "battle.*", "*", "a.b-c.d_2"] {
            assert!(AccountPermissions::is_name_allowed(name), "{name}");
        }
        for name in ["", ".", "Fly", "battle.", ".debug", "battle*", "battle..*", "*.debug", ".*", "a b", "**"] {
            assert!(!AccountPermissions::is_name_allowed(name), "{name}");
        }

        let permissions = ["fly", "battle.*"].into_iter().collect::<AccountPermissions>();
        assert!(permissions.allows("fly"));
        assert!(permissions.allows("battle.debug"));
        assert!(!permissions.allows("fly.high"));
        assert!(!permissions.allows("battles.debug"));
        assert!(!AccountPermissions::default().allows("fly"));
        assert!(["*"].into_iter().collect::<AccountPermissions>().allows("battle.debug"));

    }

    /// An email, not confirmed.
    fn unconfirmed(address: &str) -> AccountEmail {
        AccountEmail { address: address.to_string(), confirmed: false }
    }

    /// An account is seen as its client comes and leaves, can't be deleted meanwhile, then is for good, its id never given again.
    fn check_account_deletion(database: &impl Database) {

        let base = join(database, 1);
        let account = database.account_create("Leaver", "secret hash", Some("leaver@example.com")).unwrap().unwrap();
        assert_eq!(account.last_seen_at, None);

        let started_at = SystemTime::now() - Duration::from_millis(1);
        database.client_move(account.id, base, None).unwrap();
        let arrived_at = database.account_record_by_id(account.id).unwrap().unwrap().last_seen_at.unwrap();
        assert!(arrived_at >= started_at);
        assert_eq!(database.account_delete(account.id).unwrap_err().kind(), io::ErrorKind::ResourceBusy);

        thread::sleep(Duration::from_millis(5));
        database.client_remove(account.id, base).unwrap();
        let left_at = database.account_record_by_id(account.id).unwrap().unwrap().last_seen_at.unwrap();
        assert!(left_at > arrived_at);

        let export = database.account_export(account.id).unwrap().unwrap().to_string();
        assert!(export.contains("Leaver") && export.contains("leaver@example.com") && !export.contains("secret hash"));

        assert!(database.account_delete(account.id).unwrap());
        assert!(!database.account_delete(account.id).unwrap());
        assert_eq!(database.account_record_by_id(account.id).unwrap(), None);
        assert_eq!(database.account_export(account.id).unwrap(), None);
        let next = database.account_create("Leaver", "hash", Some("leaver@example.com")).unwrap().unwrap();
        assert!(next.id > account.id);

    }

    /// An email is of one account only, found by it in any case, and those without one don't clash.
    fn check_emails(database: &impl Database) {

        let first = database.account_create("first", "hash", Some("First@example.com")).unwrap().unwrap();
        assert_eq!(first.email, Some(AccountEmail { address: "First@example.com".to_string(), confirmed: false }));
        assert_eq!(database.account_record_by_email("first@EXAMPLE.com").unwrap(), Some(first.clone()));
        assert_eq!(database.account_create("second", "hash", Some("first@example.com")).unwrap(), None);

        let second = database.account_create("second", "hash", None).unwrap().unwrap();
        let third = database.account_create("third", "hash", None).unwrap().unwrap();
        assert!(!database.account_set_email(second.id, Some(&unconfirmed("first@example.com"))).unwrap());
        assert!(!database.account_set_email(AccountId(99), Some(&unconfirmed("new@example.com"))).unwrap());
        assert_eq!(database.account_record("second").unwrap(), Some(second.clone()));

        assert!(database.account_set_email(second.id, Some(&unconfirmed("second@example.com"))).unwrap());
        assert!(database.account_set_email(first.id, Some(&unconfirmed("first@example.com"))).unwrap());
        assert_eq!(database.account_record_by_email("second@example.com").unwrap().unwrap().id, second.id);
        assert_eq!(database.account_record_by_email("third@example.com").unwrap(), None);
        assert!(database.account_set_email(second.id, None).unwrap());
        assert!(database.account_set_email(third.id, None).unwrap());
        assert_eq!(database.account_record_by_email("second@example.com").unwrap(), None);
        assert_eq!(database.account_record_by_id(third.id).unwrap().unwrap().email, None);

    }

    /// An email is confirmed once, by the last code of its account, before it expires, unless the account's
    /// email changed or another one has it.
    fn check_email_confirmations(database: &impl Database) {

        let account = database.account_create("confirmed", "hash", Some("old@example.com")).unwrap().unwrap();
        let other = database.account_create("other_confirmed", "hash", None).unwrap().unwrap();
        let confirmation = EmailConfirmation {
            account_id: account.id,
            address: "new@example.com".to_string(),
            code: "code".to_string(),
        };
        assert!(database.email_confirmation_add(&EmailConfirmation { account_id: AccountId(99), ..confirmation.clone() }).is_err());

        database.email_confirmation_add(&EmailConfirmation { code: "first".to_string(), ..confirmation.clone() }).unwrap();
        database.email_confirmation_add(&confirmation).unwrap();
        assert!(!database.account_confirm_email(account.id, "first").unwrap());
        assert!(!database.account_confirm_email(other.id, "code").unwrap());
        assert_eq!(database.account_record_by_id(account.id).unwrap(), Some(account.clone()));

        assert!(database.account_confirm_email(account.id, "code").unwrap());
        assert!(!database.account_confirm_email(account.id, "code").unwrap());
        let confirmed = AccountEmail { address: "new@example.com".to_string(), confirmed: true };
        assert_eq!(database.account_record_by_id(account.id).unwrap().unwrap().email, Some(confirmed));

        database.email_confirmation_add(&EmailConfirmation { account_id: other.id, ..confirmation.clone() }).unwrap();
        assert!(!database.account_confirm_email(other.id, "code").unwrap());

        database.email_confirmation_add(&confirmation).unwrap();
        assert!(database.account_set_email(account.id, Some(&unconfirmed("new@example.com"))).unwrap());
        assert!(!database.account_confirm_email(account.id, "code").unwrap());
        let changed = database.account_record_by_id(account.id).unwrap().unwrap();
        assert_eq!(changed.email, Some(unconfirmed("new@example.com")));

        let forced = AccountEmail { address: "forced@example.com".to_string(), confirmed: true };
        assert!(database.account_set_email(account.id, Some(&forced)).unwrap());
        assert_eq!(database.account_record_by_id(account.id).unwrap().unwrap().email, Some(forced));

        database.email_confirmation_add(&confirmation).unwrap();
        thread::sleep(TEST_LEASE + Duration::from_millis(50));
        assert!(!database.account_confirm_email(account.id, "code").unwrap());

    }

    /// A login is taken once, from its IP, before it expires.
    fn check_logins(database: &impl Database) {

        let login = LoginRecord {
            login_key: u32::MAX,
            client_ip: Ipv4Addr::new(10, 0, 0, 7).into(),
            blowfish_key: vec![1; 16],
            data: vec![2, 3],
        };
        let other_ip = Ipv4Addr::new(10, 0, 0, 8).into();

        database.login_add(&LoginRecord { data: vec![], ..login.clone() }).unwrap();
        database.login_add(&login).unwrap();
        assert_eq!(database.login_take(1, login.client_ip).unwrap(), None);
        assert_eq!(database.login_take(login.login_key, other_ip).unwrap(), None);
        assert_eq!(database.login_take(login.login_key, login.client_ip).unwrap(), Some(login.clone()));
        assert_eq!(database.login_take(login.login_key, login.client_ip).unwrap(), None);

        database.login_add(&login).unwrap();
        thread::sleep(TEST_LEASE + Duration::from_millis(50));
        assert_eq!(database.login_take(login.login_key, login.client_ip).unwrap(), None);

    }

    /// A base no longer renewing its lease loses what it hosts to one that does.
    fn check_dead(database: &impl Database) {

        let dead = join(database, 1);
        let alive = join(database, 2);
        let lost = database.entity_claim("Queue", dead).unwrap();
        let list = database.entity_claim("List", dead).unwrap();
        database.client_move(AccountId(7), dead, Some(EntityId(12))).unwrap();
        database.client_move(AccountId(8), dead, None).unwrap();

        for _ in 0..4 {
            thread::sleep(TEST_LEASE / 3);
            assert!(database.base_renew(alive, &BaseStatus::default()).unwrap());
        }

        assert!(!database.base_renew(dead, &BaseStatus::default()).unwrap());
        assert_eq!(database.base_records().unwrap().iter().map(|base| base.id).collect::<Vec<_>>(), [alive]);
        assert_eq!(database.base_records_of(&[dead]).unwrap(), []);
        assert_eq!(database.entity_record_by_id(dead, lost.entity_id).unwrap(), None);
        assert_eq!(database.entity_record("Queue").unwrap(), None);
        assert_eq!(database.entity_records().unwrap(), []);
        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);
        assert_eq!(database.client_moved_base(AccountId(7)).unwrap(), None);
        assert!(database.client_move(AccountId(7), dead, None).is_err());
        assert!(database.entity_new_id(dead).is_err());

        assert_eq!(database.client_move(AccountId(7), alive, None).unwrap(), None);
        let claimed = database.entity_claim("Queue", alive).unwrap();
        assert_ne!(claimed, lost);

        let again = database.base_join_again(dead, &publication(3)).unwrap();
        assert_eq!((again.id, again.joins, again.peer_addr.port()), (dead, 2, 3));
        assert_eq!(again.status, BaseStatus::default());
        assert_eq!(database.base_records_of(&[dead]).unwrap(), [again]);
        assert_eq!(database.entity_record("Queue").unwrap(), Some(claimed));
        assert_eq!(database.client_base(AccountId(7)).unwrap(), Some(alive));

        // What it hosted is over, but its entities still have the ids they were given.
        assert_eq!(database.entity_record("List").unwrap(), None);
        assert_eq!(database.client_base(AccountId(8)).unwrap(), None);
        assert!(database.entity_new_id(dead).unwrap() > list.entity_id);

        database.base_leave(dead).unwrap();
        assert!(database.base_join_again(dead, &publication(1)).is_err());
        assert!(join(database, 3) > alive);

    }

}
