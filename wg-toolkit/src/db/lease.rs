//! The lease of a base in the database, see [`BaseLease`].

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::net::SocketAddrV4;
use std::time::Instant;
use std::io;

use tracing::{debug, info, warn};

use super::{BaseId, BaseStatus, Database, RENEW_PERIOD};


/// The lease of a base in the database, renewed on a thread of its own, as a [`Database`] may
/// block. The base joins once told its first status, then renews its lease every
/// [`RENEW_PERIOD`], and joins again if it ended. Dropped, the base leaves.
#[derive(Debug)]
pub struct BaseLease {
    /// The statuses to tell, none once dropped, which ends the thread.
    statuses: Option<Sender<BaseStatus>>,
    /// The status last told, if any.
    told_status: Option<BaseStatus>,
    /// The thread, none once dropped.
    thread: Option<JoinHandle<()>>,
}

/// The base and its lease, held by the thread.
struct LeasedBase<D> {
    /// The database.
    database: D,
    /// Where the other bases reach the base.
    peer_addr: SocketAddrV4,
    /// Its id, none until it joins, and once its lease ended.
    base: Option<BaseId>,
}

impl BaseLease {

    /// Start the thread, for the base that the others reach there.
    pub fn start(database: impl Database, peer_addr: SocketAddrV4) -> io::Result<Self> {

        let (statuses, statuses_receiver) = mpsc::channel();
        let leased_base = LeasedBase { database, peer_addr, base: None };
        let thread = thread::Builder::new()
            .name("base-lease".to_string())
            .spawn(move || leased_base.run(statuses_receiver))?;

        Ok(Self {
            statuses: Some(statuses),
            told_status: None,
            thread: Some(thread),
        })

    }

    /// Tell how the base is doing, which the others know once its lease is next renewed. The
    /// first one says it is ready to host something. It never blocks.
    pub fn tell_status(&mut self, status: BaseStatus) {

        if self.told_status == Some(status) {
            return;
        }

        self.told_status = Some(status);
        if let Some(statuses) = &self.statuses {
            if statuses.send(status).is_err() {
                debug!("Failed to tell the database a status: its thread stopped");
            }
        }

    }

}

impl Drop for BaseLease {
    fn drop(&mut self) {
        self.statuses = None;
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                warn!("Failed to leave the database: its thread panicked");
            }
        }
    }
}

impl<D: Database> LeasedBase<D> {

    /// Renew the lease with the last status told, until no more can be.
    fn run(mut self, statuses: Receiver<BaseStatus>) {

        let Ok(mut status) = statuses.recv() else { return };
        self.renew(&status);
        let mut next_renewal = Instant::now() + RENEW_PERIOD;

        loop {
            match statuses.recv_timeout(next_renewal.saturating_duration_since(Instant::now())) {
                Ok(told) => {
                    status = told;
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.renew(&status);
                    next_renewal = Instant::now() + RENEW_PERIOD;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.leave();
                    return;
                }
            }
        }

    }

    /// Renew the lease with this status, or join if it has none or if it ended.
    fn renew(&mut self, status: &BaseStatus) {

        if let Some(base) = self.base {
            match self.database.renew(base, status) {
                Ok(true) => return,
                Ok(false) => {
                    warn!(%base, "Lost the lease in the database: it wasn't renewed in time");
                    self.base = None;
                }
                Err(e) => {
                    warn!(%base, "Failed to renew the lease in the database: {e}");
                    return;
                }
            }
        }

        match self.database.join(self.peer_addr, status) {
            Ok(base) => {
                info!(%base, "Joined the database, reached by the other bases on: {}", self.peer_addr);
                self.base = Some(base);
            }
            Err(e) => {
                warn!("Failed to join the database: {e}");
            }
        }

    }

    /// Leave the database, if in it.
    fn leave(&mut self) {
        if let Some(base) = self.base.take() {
            match self.database.leave(base) {
                Ok(()) => info!(%base, "Left the database"),
                Err(e) => warn!(%base, "Failed to leave the database: {e}"),
            }
        }
    }

}


#[cfg(test)]
mod tests {

    use std::time::Duration;

    use crate::db::tests::idle;
    use crate::db::MemoryDatabase;

    use super::*;

    /// How long a test waits for the thread.
    const SETTLE: Duration = Duration::from_secs(1);

    /// A base joins with its first status, and leaves once dropped.
    #[test]
    fn joins_and_leaves() {

        let mut database = MemoryDatabase::new();
        let mut member = BaseLease::start(database.clone(), "127.0.0.1:7".parse().unwrap()).unwrap();
        assert_eq!(database.bases().unwrap(), []);

        let status = BaseStatus { players: 2, ..idle() };
        member.tell_status(status);

        let start = Instant::now();
        while database.bases().unwrap().is_empty() && start.elapsed() < SETTLE {
            thread::sleep(Duration::from_millis(1));
        }

        let bases = database.bases().unwrap();
        assert_eq!(bases.len(), 1);
        assert_eq!(bases[0].status, status);
        assert_eq!(bases[0].peer_addr.port(), 7);

        drop(member);
        assert_eq!(database.bases().unwrap(), []);

    }

}
