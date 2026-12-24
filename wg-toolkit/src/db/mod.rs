//! The database the apps of a cluster share: which bases are running, where they are, and
//! which one hosts each global and each client. Every app uses it by itself, no other process
//! being between them. A game may keep its own data in it too, see [`SqliteDatabase`].
//!
//! A [`Database`] only says where things are, what they hold staying on their base. Its
//! implementations are [`MemoryDatabase`], for the apps of a single process, and the
//! reference of what each method does, and [`SqliteDatabase`], with the `sqlite` feature,
//! for the processes of a single computer.
//!
//! A base is alive for [`LEASE_DURATION`] at a time, which it renews every [`RENEW_PERIOD`], see
//! [`BaseLease`]. One that stops renewing it, crashed or cut from the database, is dead
//! for the others once it ends, and what it hosted may be hosted by another:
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

mod lease;
mod memory;
#[cfg(feature = "sqlite")]
mod sqlite;

use std::net::SocketAddrV4;
use std::time::Duration;
use std::{fmt, io};

pub use memory::MemoryDatabase;
pub use lease::BaseLease;
#[cfg(feature = "sqlite")]
pub use sqlite::{SqliteDatabase, SqliteOpenError};


/// How long a base is alive once it joined the database or renewed its lease. Our choice: a
/// base late for a few seconds isn't lost, and one crashed is soon replaced.
pub const LEASE_DURATION: Duration = Duration::from_secs(10);

/// How often a base renews its lease. Our choice: a few renewals may fail before it ends.
pub const RENEW_PERIOD: Duration = Duration::from_secs(2);

/// How long a dead base is kept once its lease ended, before one joining deletes it. Our
/// choice: long enough for every other base to have seen what it hosted.
const DEAD_BASE_WAIT: Duration = Duration::from_secs(60);


/// The id of a base in its database, never given again: a base joining again has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BaseId(pub u32);

/// How a base is doing, by which the others choose where to host something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BaseStatus {
    /// How busy it is: the time its work took, compared to the time it should have taken at
    /// most. It is above 1 when it is late.
    pub load: f32,
    /// Its number of players.
    pub players: u32,
    /// Whether it drains: it takes nothing new.
    pub draining: bool,
}

/// A base, as its database knows it.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseRecord {
    /// Its id.
    pub id: BaseId,
    /// Where the other bases reach it.
    pub peer_addr: SocketAddrV4,
    /// How it is doing, as it last told.
    pub status: BaseStatus,
}

/// What a cluster's bases share to know each other, and what each hosts, see the module's
/// documentation. Its clones, if any, are the same database.
///
/// Its methods may block, for the disk or the network: an app calls them away from its loop.
/// Each is done whole or not at all, whatever the other bases do meanwhile. A dead base is as
/// good as gone, with all it hosted.
pub trait Database: Send + 'static {

    // -- Bases --

    /// Add a base, which the others reach there, alive for [`LEASE_DURATION`].
    fn join(&mut self, peer_addr: SocketAddrV4, status: &BaseStatus) -> io::Result<BaseId>;

    /// Tell how a base is doing, alive for [`LEASE_DURATION`] again. False if it is dead, others
    /// maybe hosting what it did: it can only join again, as another base.
    fn renew(&mut self, base: BaseId, status: &BaseStatus) -> io::Result<bool>;

    /// Remove a base, with all it hosts.
    fn leave(&mut self, base: BaseId) -> io::Result<()>;

    /// The bases alive, by id.
    fn bases(&mut self) -> io::Result<Vec<BaseRecord>>;

    // -- Globals --

    /// The base hosting the global of this name, if any.
    fn global(&mut self, name: &str) -> io::Result<Option<BaseId>>;

    /// Have this base host the global of this name, unless another one does already. The base
    /// hosting it. It fails if this base is dead.
    fn claim_global(&mut self, name: &str, base: BaseId) -> io::Result<BaseId>;

    /// Have another base host the global of this name, hosted by the first. False if the
    /// first doesn't host it, or if the other is dead, nothing changing then.
    fn move_global(&mut self, name: &str, from: BaseId, to: BaseId) -> io::Result<bool>;

    /// The global of this name is over, if still hosted by this base.
    fn remove_global(&mut self, name: &str, base: BaseId) -> io::Result<()>;

    // -- Clients --

    /// The base the client of this account is on, if any.
    fn client(&mut self, account_id: u64) -> io::Result<Option<BaseId>>;

    /// The client of this account is now on this base. The one it was on before, if any,
    /// maybe the same. It fails if this base is dead.
    fn move_client(&mut self, account_id: u64, to: BaseId) -> io::Result<Option<BaseId>>;

    /// The client of this account is gone, if still on this base.
    fn remove_client(&mut self, account_id: u64, base: BaseId) -> io::Result<()>;

}

impl fmt::Display for BaseId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// The error of having a dead base host something.
fn dead_base(base: BaseId) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, format!("the base {base} is dead"))
}


#[cfg(test)]
mod tests {

    use std::thread;

    use super::*;

    /// The lease of the databases tested, for it to end soon.
    pub const TEST_LEASE: Duration = Duration::from_millis(300);

    /// The status of an idle base.
    pub fn idle() -> BaseStatus {
        BaseStatus { load: 0.0, players: 0, draining: false }
    }

    /// Have a base of this port join.
    fn join(database: &mut impl Database, port: u16) -> BaseId {
        database.join(SocketAddrV4::new([127, 0, 0, 1].into(), port), &idle()).unwrap()
    }

    /// What every database does, this one being empty, its leases being [`TEST_LEASE`].
    pub fn check(mut database: impl Database) {
        check_bases(&mut database);
        check_globals(&mut database);
        check_clients(&mut database);
        check_dead(&mut database);
    }

    /// Bases are listed with their last status, until they leave.
    fn check_bases(database: &mut impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);
        assert_ne!(first, second);

        let status = BaseStatus { load: 0.5, players: 3, draining: true };
        assert!(database.renew(first, &status).unwrap());

        let bases = database.bases().unwrap();
        assert_eq!(bases.iter().map(|base| base.id).collect::<Vec<_>>(), [first, second]);
        assert_eq!(bases[0].status, status);
        assert_eq!(bases[1].status, idle());
        assert_eq!(bases[1].peer_addr.port(), 2);

        database.leave(first).unwrap();
        database.leave(second).unwrap();
        assert_eq!(database.bases().unwrap(), []);
        assert!(!database.renew(first, &status).unwrap());
        assert_ne!(join(database, 1), first);

    }

    /// A global is on the first base claiming it, and only that one moves or removes it.
    fn check_globals(database: &mut impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.global("queue").unwrap(), None);
        assert_eq!(database.claim_global("queue", first).unwrap(), first);
        assert_eq!(database.claim_global("queue", second).unwrap(), first);

        assert!(!database.move_global("queue", second, first).unwrap());
        assert!(!database.move_global("other", first, second).unwrap());
        assert!(database.move_global("queue", first, second).unwrap());
        assert_eq!(database.global("queue").unwrap(), Some(second));

        database.remove_global("queue", first).unwrap();
        assert_eq!(database.global("queue").unwrap(), Some(second));
        database.remove_global("queue", second).unwrap();
        assert_eq!(database.global("queue").unwrap(), None);

        database.claim_global("queue", second).unwrap();
        database.leave(second).unwrap();
        assert_eq!(database.global("queue").unwrap(), None);
        assert!(database.claim_global("queue", second).is_err());

    }

    /// A client is on the last base it moved to, which only that one removes it from.
    fn check_clients(database: &mut impl Database) {

        let first = join(database, 1);
        let second = join(database, 2);

        assert_eq!(database.client(7).unwrap(), None);
        assert_eq!(database.move_client(7, first).unwrap(), None);
        assert_eq!(database.move_client(7, second).unwrap(), Some(first));

        database.remove_client(7, first).unwrap();
        assert_eq!(database.client(7).unwrap(), Some(second));
        database.remove_client(7, second).unwrap();
        assert_eq!(database.client(7).unwrap(), None);

    }

    /// A base no longer renewing its lease loses what it hosts to one that does.
    fn check_dead(database: &mut impl Database) {

        let dead = join(database, 1);
        let alive = join(database, 2);
        database.claim_global("queue", dead).unwrap();
        database.move_client(7, dead).unwrap();

        for _ in 0..4 {
            thread::sleep(TEST_LEASE / 3);
            assert!(database.renew(alive, &idle()).unwrap());
        }

        assert!(!database.renew(dead, &idle()).unwrap());
        assert_eq!(database.bases().unwrap().iter().map(|base| base.id).collect::<Vec<_>>(), [alive]);
        assert_eq!(database.global("queue").unwrap(), None);
        assert_eq!(database.client(7).unwrap(), None);
        assert!(database.claim_global("queue", dead).is_err());
        assert!(database.move_client(7, dead).is_err());

        assert_eq!(database.claim_global("queue", alive).unwrap(), alive);
        assert_eq!(database.move_client(7, alive).unwrap(), None);
        assert!(!database.move_global("queue", alive, dead).unwrap());
        assert_eq!(database.global("queue").unwrap(), Some(alive));

    }

}
