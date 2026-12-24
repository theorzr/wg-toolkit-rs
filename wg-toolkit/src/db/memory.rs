//! A database in memory, see [`MemoryDatabase`].

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::io;

use super::{
    dead_base, other_version, AccountId, AccountRecord, AccountRole, BaseId, BasePublication, BaseRecord, BaseStatus, Database,
    GlobalId, GlobalRecord, LoginRecord, DEAD_BASE_WAIT, LEASE_DURATION, LOGIN_DURATION,
};


/// A database in memory, for apps in a single process, each with a clone of it. It is the
/// reference of what a [`Database`] does.
#[derive(Debug, Clone)]
pub struct MemoryDatabase {
    /// What its clones share.
    state: Arc<Mutex<MemoryState>>,
    /// How long a base is alive once renewed.
    lease: Duration,
    /// How long a login is kept.
    login_duration: Duration,
}

/// What a database in memory holds.
#[derive(Debug, Default)]
struct MemoryState {
    /// How many bases ever joined, the id of the last one.
    joined: u32,
    /// The bases, those dead for a while included.
    bases: BTreeMap<BaseId, MemoryBase>,
    /// How many globals were ever claimed, the id of the last one.
    claimed: u32,
    /// The globals, their base maybe dead, by id.
    globals: BTreeMap<GlobalId, GlobalRecord>,
    /// The base each client is on, maybe dead, by account id.
    clients: HashMap<AccountId, BaseId>,
    /// The accounts, that of the id 1 first, none ever removed.
    accounts: Vec<AccountRecord>,
    /// The logins, each with when it expires, by login key.
    logins: HashMap<u32, (LoginRecord, Instant)>,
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
            login_duration: LOGIN_DURATION,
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

    fn base_join(&mut self, publication: &BasePublication) -> io::Result<BaseRecord> {

        let now = Instant::now();
        let mut state = self.state();
        state.remove_bases(|base| base.alive_until + DEAD_BASE_WAIT > now);

        let other = state.bases.values()
            .find(|base| base.alive_until > now && base.version != publication.version);
        if let Some(other) = other {
            return Err(other_version(publication.version, other.version));
        }

        state.joined += 1;
        let record = BaseRecord {
            id: BaseId(state.joined),
            publish_addrs: publication.publish_addrs.clone(),
            peer_addr: publication.peer_addr,
            status: BaseStatus::default(),
        };

        state.bases.insert(record.id, MemoryBase {
            record: record.clone(),
            version: publication.version,
            alive_until: now + self.lease,
        });

        Ok(record)

    }

    fn base_renew(&mut self, base: BaseId, status: &BaseStatus) -> io::Result<bool> {

        let now = Instant::now();
        let mut state = self.state();
        let Some(base) = state.bases.get_mut(&base).filter(|base| base.alive_until > now) else {
            return Ok(false);
        };

        base.record.status = *status;
        base.alive_until = now + self.lease;
        Ok(true)

    }

    fn base_leave(&mut self, base: BaseId) -> io::Result<()> {
        self.state().remove_bases(|other| other.record.id != base);
        Ok(())
    }

    fn base_records(&mut self) -> io::Result<Vec<BaseRecord>> {
        let now = Instant::now();
        Ok(self.state().bases.values()
            .filter(|base| base.alive_until > now)
            .map(|base| base.record.clone())
            .collect())
    }

    fn base_records_of(&mut self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>> {
        let mut records = self.base_records()?;
        records.retain(|record| bases.contains(&record.id));
        Ok(records)
    }

    fn base_record_at(&mut self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>> {
        Ok(self.base_records()?.into_iter().rfind(|record| record.peer_addr == peer_addr))
    }

    fn base_least_loaded(&mut self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>> {
        Ok(self.base_records()?.into_iter()
            .filter(|record| Some(record.id) != except && !record.status.draining)
            .min_by(|a, b| a.status.load.total_cmp(&b.status.load)))
    }

    fn global_record(&mut self, name: &str) -> io::Result<Option<GlobalRecord>> {
        Ok(self.state().alive_global(name).cloned())
    }

    fn global_records(&mut self) -> io::Result<Vec<GlobalRecord>> {
        let state = self.state();
        Ok(state.globals.values()
            .filter(|global| state.is_alive(global.base))
            .cloned()
            .collect())
    }

    fn global_records_of(&mut self, globals: &[GlobalId]) -> io::Result<Vec<GlobalRecord>> {
        let mut records = self.global_records()?;
        records.retain(|record| globals.contains(&record.id));
        Ok(records)
    }

    fn global_claim(&mut self, name: &str, base: BaseId) -> io::Result<GlobalRecord> {

        let mut state = self.state();
        if !state.is_alive(base) {
            return Err(dead_base(base));
        }

        if let Some(global) = state.alive_global(name) {
            return Ok(global.clone());
        }

        state.claimed += 1;
        let global = GlobalRecord {
            id: GlobalId(state.claimed),
            name: name.to_string(),
            base,
        };
        state.globals.retain(|_, other| other.name != name);
        state.globals.insert(global.id, global.clone());
        Ok(global)

    }

    fn global_move(&mut self, name: &str, from: BaseId, to: BaseId) -> io::Result<bool> {

        let mut state = self.state();
        if !state.is_alive(to) {
            return Ok(false);
        }

        let global = state.globals.values_mut().find(|global| global.name == name && global.base == from);
        let Some(global) = global else { return Ok(false) };
        global.base = to;
        Ok(true)

    }

    fn global_remove(&mut self, name: &str, base: BaseId) -> io::Result<()> {
        self.state().globals.retain(|_, global| global.name != name || global.base != base);
        Ok(())
    }

    fn client_base(&mut self, account_id: AccountId) -> io::Result<Option<BaseId>> {
        let state = self.state();
        Ok(state.clients.get(&account_id).copied().filter(|&base| state.is_alive(base)))
    }

    fn client_move(&mut self, account_id: AccountId, to: BaseId) -> io::Result<Option<BaseId>> {

        let mut state = self.state();
        if !state.is_alive(to) {
            return Err(dead_base(to));
        }

        let before = state.clients.insert(account_id, to);
        Ok(before.filter(|&base| state.is_alive(base)))

    }

    fn client_remove(&mut self, account_id: AccountId, base: BaseId) -> io::Result<()> {
        self.state().clients.retain(|&other, &mut host| other != account_id || host != base);
        Ok(())
    }

    fn client_bases_of(&mut self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>> {
        let state = self.state();
        Ok(account_ids.iter()
            .filter_map(|account_id| state.clients.get_key_value(account_id))
            .filter(|(_, base)| state.is_alive(**base))
            .map(|(&account_id, &base)| (account_id, base))
            .collect())
    }

    fn account_record(&mut self, name: &str) -> io::Result<Option<AccountRecord>> {
        Ok(self.state().account(name).cloned())
    }

    fn account_create(&mut self, name: &str, password_hash: &str) -> io::Result<Option<AccountRecord>> {

        let mut state = self.state();
        if state.account(name).is_some() {
            return Ok(None);
        }

        let account = AccountRecord {
            id: AccountId(state.accounts.len() as u64 + 1),
            name: name.to_string(),
            password_hash: password_hash.to_string(),
            role: AccountRole::Default,
        };
        state.accounts.push(account.clone());
        Ok(Some(account))

    }

    fn account_set_role(&mut self, account_id: AccountId, role: AccountRole) -> io::Result<bool> {
        let mut state = self.state();
        let account = state.accounts.iter_mut().find(|account| account.id == account_id);
        Ok(account.map(|account| account.role = role).is_some())
    }

    fn login_add(&mut self, login: &LoginRecord) -> io::Result<()> {

        let now = Instant::now();
        let mut state = self.state();
        state.logins.retain(|_, (_, expires_at)| *expires_at > now);
        state.logins.insert(login.login_key, (login.clone(), now + self.login_duration));

        Ok(())

    }

    fn login_take(&mut self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>> {

        let now = Instant::now();
        let mut state = self.state();
        let taken = state.logins
            .get(&login_key)
            .is_some_and(|(login, expires_at)| login.client_ip == client_ip && *expires_at > now);

        Ok(if taken { state.logins.remove(&login_key).map(|(login, _)| login) } else { None })

    }

}

impl MemoryState {

    /// Whether this base is alive.
    fn is_alive(&self, base: BaseId) -> bool {
        self.bases.get(&base).is_some_and(|base| base.alive_until > Instant::now())
    }

    /// The global of this name, if its base is alive.
    fn alive_global(&self, name: &str) -> Option<&GlobalRecord> {
        self.globals.values().find(|global| global.name == name && self.is_alive(global.base))
    }

    /// The account of this name, whatever its case.
    fn account(&self, name: &str) -> Option<&AccountRecord> {
        self.accounts.iter().find(|account| account.name.eq_ignore_ascii_case(name))
    }

    /// Remove the bases not to be kept, with all they host.
    fn remove_bases(&mut self, mut keep: impl FnMut(&MemoryBase) -> bool) {
        self.bases.retain(|_, base| keep(base));
        self.globals.retain(|_, global| self.bases.contains_key(&global.base));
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
        check(MemoryDatabase {
            lease: TEST_LEASE,
            login_duration: TEST_LEASE,
            ..MemoryDatabase::new()
        });
    }

}
