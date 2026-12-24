//! The database the apps of a cluster share, a cluster being the bases of one database: which
//! bases are running, where they are, and which one hosts each global and each client. It also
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
//!     │ claim "random_queue"       │                          │
//!     ├───────────────────────────▶│ on A                     │
//!     │ renew, renew…              │                          │
//!     ├───────────────────────────▶│                          │
//!     ✕                            │ A's lease ends           │
//!                                  │     claim "random_queue" │
//!                                  │◀─────────────────────────┤
//!                             on B │                          │
//! ```

mod publish;
mod memory;
#[cfg(feature = "sqlite")]
mod sqlite;

use std::net::{IpAddr, SocketAddrV4};
use std::io::{self, Read, Write};
use std::collections::HashMap;
use std::fmt::{self, Debug};
use std::time::Duration;

use crate::util::io::{WgReadExt, WgWriteExt};
use crate::net::codec::SimpleCodec;

pub use memory::MemoryDatabase;
pub use publish::PublishAddr;
#[cfg(feature = "sqlite")]
pub use sqlite::{SqliteDatabase, SqliteOpenError};


/// How long a base is alive once it joined the database or renewed its lease. Our choice: a
/// base late for a few seconds isn't lost, and one crashed is soon replaced.
pub const LEASE_DURATION: Duration = Duration::from_secs(10);

/// How often a base renews its lease. Our choice: a few renewals may fail before it ends.
pub const RENEW_PERIOD: Duration = Duration::from_secs(2);

/// How long a login waits for its client to reach its base before it is dropped. Our choice,
/// far above the few seconds that a client takes.
pub const LOGIN_DURATION: Duration = Duration::from_secs(60);

/// How long a dead base is kept once its lease ended, before one joining deletes it. Our
/// choice: long enough for every other base to have seen what it hosted.
const DEAD_BASE_WAIT: Duration = Duration::from_secs(60);


/// The id of a base in its database, never given again: a base joining again has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BaseId(pub u32);

/// The id of a global in its database, never given again. It keeps it as it moves to another
/// base, whereas one claimed again, once lost with its base, has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlobalId(pub u32);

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
}

/// A global, as its database knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalRecord {
    /// Its id.
    pub id: GlobalId,
    /// Its name, unique in the cluster.
    pub name: String,
    /// The base hosting it.
    pub base: BaseId,
}

crate::enum_codec! {
    /// What an account may do, each role being allowed all that those before it are.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub enum AccountRole {
        /// What every player may: a new account's.
        Default,
        /// What only those running the server may.
        Admin,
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
    /// Its role.
    pub role: AccountRole,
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
/// documentation. Its clones, if any, are the same database.
///
/// An app calls its methods from its loop: they may block, for the disk say, but well below a
/// tick. One that can't be done for now fails with [`io::ErrorKind::ResourceBusy`], to be
/// tried again.
///
/// Each is done whole or not at all, whatever the other bases do meanwhile. A dead base is as
/// good as gone, with all it hosted.
pub trait Database: Debug + Send + 'static {

    // -- Bases --

    /// Add a base publishing this, another one at each call. It is alive for [`LEASE_DURATION`], and idle until its first
    /// renewal says otherwise, see [`BaseStatus::default`]. It fails while bases of another
    /// version are alive.
    fn base_join(&mut self, publication: &BasePublication) -> io::Result<BaseRecord>;

    /// Tell how a base is doing, alive for [`LEASE_DURATION`] again. False if it is dead, others
    /// maybe hosting what it did: it can only join again, as another base.
    fn base_renew(&mut self, base: BaseId, status: &BaseStatus) -> io::Result<bool>;

    /// Remove a base, with all it hosts.
    fn base_leave(&mut self, base: BaseId) -> io::Result<()>;

    /// All the bases alive, by id. That is for a tool: a base only asks for those it needs.
    fn base_records(&mut self) -> io::Result<Vec<BaseRecord>>;

    /// Those of these bases that are alive.
    fn base_records_of(&mut self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>>;

    /// The base alive that the others reach at this address, the last to have joined: any other
    /// is what ran there before, its lease not ended yet.
    fn base_record_at(&mut self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>>;

    /// The least loaded base alive that isn't draining, but this one if any.
    fn base_least_loaded(&mut self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>>;

    // -- Globals --

    /// The global of this name, if a base hosts it.
    fn global_record(&mut self, name: &str) -> io::Result<Option<GlobalRecord>>;

    /// All the globals hosted by the bases alive, by id. That is for a tool: a base only asks for
    /// those it needs.
    fn global_records(&mut self) -> io::Result<Vec<GlobalRecord>>;

    /// Those of these globals that a base still hosts.
    fn global_records_of(&mut self, globals: &[GlobalId]) -> io::Result<Vec<GlobalRecord>>;

    /// Have this base host the global of this name, unless another one does already: the
    /// global tells which. It fails if this base is dead.
    fn global_claim(&mut self, name: &str, base: BaseId) -> io::Result<GlobalRecord>;

    /// Have another base host the global of this name, hosted by the first. False if the
    /// first doesn't host it, or if the other is dead, nothing changing then.
    fn global_move(&mut self, name: &str, from: BaseId, to: BaseId) -> io::Result<bool>;

    /// The global of this name is over, if still hosted by this base.
    fn global_remove(&mut self, name: &str, base: BaseId) -> io::Result<()>;

    // -- Clients --

    /// The base the client of this account is on, if any.
    fn client_base(&mut self, account_id: AccountId) -> io::Result<Option<BaseId>>;

    /// The client of this account is now on this base. The one it was on before, if any,
    /// maybe the same. It fails if this base is dead.
    fn client_move(&mut self, account_id: AccountId, to: BaseId) -> io::Result<Option<BaseId>>;

    /// The client of this account is gone, if still on this base.
    fn client_remove(&mut self, account_id: AccountId, base: BaseId) -> io::Result<()>;

    /// The base the client of each of these accounts is on, those without one left out.
    fn client_bases_of(&mut self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>>;

    // -- Accounts --

    /// The account of this name, whatever its case, if there is one.
    fn account_record(&mut self, name: &str) -> io::Result<Option<AccountRecord>>;

    /// Create an account of this name, whose password has this hash, of the default role. None
    /// if its name is taken, whatever its case.
    fn account_create(&mut self, name: &str, password_hash: &str) -> io::Result<Option<AccountRecord>>;

    /// Change the role of an account, counting from its next login. False if there is none of this
    /// id.
    fn account_set_role(&mut self, account_id: AccountId, role: AccountRole) -> io::Result<bool>;

    // -- Logins --

    /// Keep a login for [`LOGIN_DURATION`] at most, until its client reaches its base app. It
    /// replaces any of the same key.
    fn login_add(&mut self, login: &LoginRecord) -> io::Result<()>;

    /// Take the login of this key out, for its client to be accepted once. None if there is none
    /// left, or if it is of another IP, which leaves it there.
    fn login_take(&mut self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>>;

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

impl AccountRole {

    /// Every role.
    pub const ALL: [Self; 2] = [Self::Default, Self::Admin];

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Admin => "admin",
        }
    }

    /// The role of this name, if one.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.name() == name)
    }

}

impl fmt::Display for AccountRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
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
    fn join(database: &mut impl Database, port: u16) -> BaseId {
        database.base_join(&publication(port)).unwrap().id
    }

    /// What every database does, this one being empty, its leases and
    /// logins lasting [`TEST_LEASE`].
    pub fn check(mut database: impl Database) {
        check_versions(&mut database);
        check_bases(&mut database);
        check_globals(&mut database);
        check_clients(&mut database);
        check_dead(&mut database);
        check_accounts(&mut database);
        check_logins(&mut database);
    }

    /// Bases of a single version are alive at once.
    fn check_versions(database: &mut impl Database) {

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
    fn check_bases(database: &mut impl Database) {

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

    /// A global is on the first base claiming it, and only that one moves or removes it.
    fn check_globals(database: &mut impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.global_record("queue").unwrap(), None);
        let queue = database.global_claim("queue", first).unwrap();
        assert_eq!((queue.name.as_str(), queue.base), ("queue", first));
        assert_eq!(database.global_claim("queue", second).unwrap(), queue);
        let list = database.global_claim("list", second).unwrap();

        assert!(!database.global_move("queue", second, first).unwrap());
        assert!(!database.global_move("other", first, second).unwrap());
        assert!(database.global_move("queue", first, second).unwrap());
        let moved = GlobalRecord { base: second, ..queue };
        assert_eq!(database.global_record("queue").unwrap().as_ref(), Some(&moved));

        database.global_remove("queue", first).unwrap();
        assert_eq!(database.global_records().unwrap(), [moved.clone(), list.clone()]);
        assert_eq!(database.global_records_of(&[moved.id]).unwrap(), [moved.clone()]);
        database.global_remove("queue", second).unwrap();
        assert_eq!(database.global_record("queue").unwrap(), None);

        assert!(database.global_claim("queue", second).unwrap().id > list.id);
        database.base_leave(second).unwrap();
        assert_eq!(database.global_record("queue").unwrap(), None);
        assert!(database.global_claim("queue", second).is_err());

    }

    /// A client is on the last base it moved to, which only that one removes it from.
    fn check_clients(database: &mut impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);
        assert_eq!(database.client_move(AccountId(7), first).unwrap(), None);
        assert_eq!(database.client_move(AccountId(7), second).unwrap(), Some(first));

        database.client_remove(AccountId(7), first).unwrap();
        assert_eq!(database.client_base(AccountId(7)).unwrap(), Some(second));
        let bases = database.client_bases_of(&[AccountId(6), AccountId(7)]).unwrap();
        assert_eq!(bases, HashMap::from([(AccountId(7), second)]));
        database.client_remove(AccountId(7), second).unwrap();
        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);

    }

    /// An account is found by its name in any case, taken then, and its role changes.
    fn check_accounts(database: &mut impl Database) {

        assert_eq!(database.account_record("Theo").unwrap(), None);
        let created = database.account_create("Theo", "hash").unwrap().unwrap();
        assert_eq!(created, AccountRecord {
            id: AccountId(1),
            name: "Theo".to_string(),
            password_hash: "hash".to_string(),
            role: AccountRole::Default,
        });
        assert_eq!(database.account_create("THEO", "other").unwrap(), None);
        assert_eq!(database.account_record("theo").unwrap(), Some(created.clone()));

        assert!(database.account_set_role(created.id, AccountRole::Admin).unwrap());
        assert!(!database.account_set_role(AccountId(9), AccountRole::Admin).unwrap());
        assert_eq!(database.account_record("Theo").unwrap().unwrap().role, AccountRole::Admin);
        assert!(database.account_create("Other", "hash").unwrap().unwrap().id > created.id);

    }

    /// A login is taken once, from its IP, before it expires.
    fn check_logins(database: &mut impl Database) {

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
    fn check_dead(database: &mut impl Database) {

        let dead = join(database, 1);
        let alive = join(database, 2);
        let lost = database.global_claim("queue", dead).unwrap();
        database.client_move(AccountId(7), dead).unwrap();

        for _ in 0..4 {
            thread::sleep(TEST_LEASE / 3);
            assert!(database.base_renew(alive, &BaseStatus::default()).unwrap());
        }

        assert!(!database.base_renew(dead, &BaseStatus::default()).unwrap());
        assert_eq!(database.base_records().unwrap().iter().map(|base| base.id).collect::<Vec<_>>(), [alive]);
        assert_eq!(database.global_record("queue").unwrap(), None);
        assert_eq!(database.global_records().unwrap(), []);
        assert_eq!(database.base_records_of(&[dead]).unwrap(), []);
        assert_eq!(database.global_records_of(&[lost.id]).unwrap(), []);
        assert_eq!(database.client_base(AccountId(7)).unwrap(), None);
        assert!(database.global_claim("queue", dead).is_err());
        assert!(database.client_move(AccountId(7), dead).is_err());

        let queue = database.global_claim("queue", alive).unwrap();
        assert_eq!(queue.base, alive);
        assert_ne!(queue.id, lost.id);
        assert_eq!(database.client_move(AccountId(7), alive).unwrap(), None);
        assert!(!database.global_move("queue", alive, dead).unwrap());
        assert_eq!(database.global_record("queue").unwrap(), Some(queue));

    }

}
