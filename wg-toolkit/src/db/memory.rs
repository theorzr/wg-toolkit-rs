//! A database in memory, see [`MemoryDatabase`].

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};
use std::io;

use super::{
    dead_base, other_version, BaseId, BasePublication, BaseRecord, BaseStatus, Database, DEAD_BASE_WAIT, LEASE_DURATION,
};


/// A database in memory, for bases in a single process, each with a clone of it. It is the
/// reference of what a [`Database`] does.
#[derive(Debug, Clone)]
pub struct MemoryDatabase {
    /// What its clones share.
    state: Arc<Mutex<MemoryState>>,
    /// How long a base is alive once renewed.
    lease: Duration,
}

/// What a database in memory holds.
#[derive(Debug, Default)]
struct MemoryState {
    /// How many bases ever joined, the id of the last one.
    joined: u32,
    /// The bases, those dead for a while included.
    bases: BTreeMap<BaseId, MemoryBase>,
    /// The base hosting each global, maybe dead, by name.
    globals: HashMap<String, BaseId>,
    /// The base each client is on, maybe dead, by account id.
    clients: HashMap<u64, BaseId>,
}

/// A base in a database in memory.
#[derive(Debug)]
struct MemoryBase {
    /// What the others know of it.
    record: BaseRecord,
    /// The version of what it tells them.
    version: u32,
    /// Until when it is alive.
    alive_until: Instant,
}

impl MemoryDatabase {

    /// An empty database.
    pub fn new() -> Self {
        Self {
            state: Arc::default(),
            lease: LEASE_DURATION,
        }
    }

    /// What it holds, once no other clone uses it.
    fn state(&self) -> MutexGuard<'_, MemoryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

}

impl Default for MemoryDatabase {
    fn default() -> Self {
        Self::new()
    }
}

impl Database for MemoryDatabase {

    fn join(&mut self, publication: &BasePublication) -> io::Result<BaseId> {

        let now = Instant::now();
        let mut state = self.state();
        state.remove_bases(|base| base.alive_until + DEAD_BASE_WAIT > now);

        let other = state.bases.values()
            .find(|base| base.alive_until > now && base.version != publication.version);
        if let Some(other) = other {
            return Err(other_version(publication.version, other.version));
        }

        state.joined += 1;
        let id = BaseId(state.joined);
        state.bases.insert(id, MemoryBase {
            record: BaseRecord {
                id,
                publish_addrs: publication.publish_addrs.clone(),
                peer_addr: publication.peer_addr,
                status: BaseStatus::default(),
            },
            version: publication.version,
            alive_until: now + self.lease,
        });

        Ok(id)

    }

    fn renew(&mut self, base: BaseId, status: &BaseStatus) -> io::Result<bool> {

        let now = Instant::now();
        let mut state = self.state();
        let Some(base) = state.bases.get_mut(&base).filter(|base| base.alive_until > now) else {
            return Ok(false);
        };

        base.record.status = *status;
        base.alive_until = now + self.lease;
        Ok(true)

    }

    fn leave(&mut self, base: BaseId) -> io::Result<()> {
        self.state().remove_bases(|other| other.record.id != base);
        Ok(())
    }

    fn bases(&mut self) -> io::Result<Vec<BaseRecord>> {
        let now = Instant::now();
        Ok(self.state().bases.values()
            .filter(|base| base.alive_until > now)
            .map(|base| base.record.clone())
            .collect())
    }

    fn global(&mut self, name: &str) -> io::Result<Option<BaseId>> {
        let state = self.state();
        Ok(state.globals.get(name).copied().filter(|&base| state.is_alive(base)))
    }

    fn claim_global(&mut self, name: &str, base: BaseId) -> io::Result<BaseId> {

        let mut state = self.state();
        if !state.is_alive(base) {
            return Err(dead_base(base));
        }

        if let Some(&host) = state.globals.get(name) {
            if state.is_alive(host) {
                return Ok(host);
            }
        }

        state.globals.insert(name.to_string(), base);
        Ok(base)

    }

    fn move_global(&mut self, name: &str, from: BaseId, to: BaseId) -> io::Result<bool> {

        let mut state = self.state();
        let moved = state.is_alive(to) && state.globals.get(name) == Some(&from);
        if moved {
            state.globals.insert(name.to_string(), to);
        }

        Ok(moved)

    }

    fn remove_global(&mut self, name: &str, base: BaseId) -> io::Result<()> {
        self.state().globals.retain(|other, &mut host| other != name || host != base);
        Ok(())
    }

    fn client(&mut self, account_id: u64) -> io::Result<Option<BaseId>> {
        let state = self.state();
        Ok(state.clients.get(&account_id).copied().filter(|&base| state.is_alive(base)))
    }

    fn move_client(&mut self, account_id: u64, to: BaseId) -> io::Result<Option<BaseId>> {

        let mut state = self.state();
        if !state.is_alive(to) {
            return Err(dead_base(to));
        }

        let before = state.clients.insert(account_id, to);
        Ok(before.filter(|&base| state.is_alive(base)))

    }

    fn remove_client(&mut self, account_id: u64, base: BaseId) -> io::Result<()> {
        self.state().clients.retain(|&other, &mut host| other != account_id || host != base);
        Ok(())
    }

}

impl MemoryState {

    /// Whether this base is alive.
    fn is_alive(&self, base: BaseId) -> bool {
        self.bases.get(&base).is_some_and(|base| base.alive_until > Instant::now())
    }

    /// Remove the bases not to be kept, with all they host.
    fn remove_bases(&mut self, mut keep: impl FnMut(&MemoryBase) -> bool) {
        self.bases.retain(|_, base| keep(base));
        self.globals.retain(|_, base| self.bases.contains_key(base));
        self.clients.retain(|_, base| self.bases.contains_key(base));
    }

}


#[cfg(test)]
mod tests {

    use crate::db::tests::{check, TEST_LEASE};

    use super::*;

    /// It does all a database does.
    #[test]
    fn reference() {
        check(MemoryDatabase { lease: TEST_LEASE, ..MemoryDatabase::new() });
    }

}
