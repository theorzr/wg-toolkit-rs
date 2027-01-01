//! A database in memory, see [`MemoryDatabase`].

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::net::{IpAddr, SocketAddrV4};
use std::io;

use serde_json::{json, Value as JsonValue};

use crate::app::entity::EntityId;

use super::{
    dead_base, other_version, played_account, AccountEmail, AccountId, AccountPermissions, AccountRecord, BaseId, BasePublication, BaseRecord, BaseStatus,
    Database, EmailConfirmation, EntityRecord, LoadRecord, LoginRecord, EMAIL_CONFIRMATION_DURATION, LEASE_DURATION, LOADS_DURATION,
    LOGIN_DURATION,
};


/// A database in memory, for the apps of a single process. It is the reference of what a
/// [`Database`] does.
#[derive(Debug)]
pub struct MemoryDatabase {
    /// What it holds.
    state: Mutex<MemoryState>,
    /// How long a base is alive once renewed.
    lease: Duration,
    /// How long a login is kept.
    login_duration: Duration,
    /// How long an email waits to be confirmed, [`EMAIL_CONFIRMATION_DURATION`] but in the tests.
    email_confirmation_duration: Duration,
    /// How long a load is kept.
    loads_duration: Duration,
}

/// What a database in memory holds.
#[derive(Debug, Default)]
struct MemoryState {
    /// How many bases ever joined, the id of the last one.
    joined: u32,
    /// The bases, those dead that didn't leave included.
    bases: BTreeMap<BaseId, MemoryBase>,
    /// The loads the bases told, the oldest first.
    loads: VecDeque<LoadRecord>,
    /// The ids of the only entities of their types, their base maybe dead, by type.
    entities: BTreeMap<String, (BaseId, EntityId)>,
    /// The base each client is on, maybe dead, and the entity it was moved to, if any, by account id.
    clients: HashMap<AccountId, (BaseId, Option<EntityId>)>,
    /// How many accounts were ever created, the id of the last one.
    created_accounts: u64,
    /// The accounts, by id.
    accounts: Vec<AccountRecord>,
    /// The emails to be confirmed, each with when it expires, by account id.
    email_confirmations: HashMap<AccountId, (EmailConfirmation, Instant)>,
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
    /// The id of the next entity that is created on it from anywhere, or is the only one of its type.
    next_entity_id: EntityId,
    /// Until when it is alive.
    alive_until: Instant,
}

impl MemoryDatabase {

    /// An empty database.
    pub fn new() -> Self {
        Self {
            state: Mutex::default(),
            lease: LEASE_DURATION,
            login_duration: LOGIN_DURATION,
            email_confirmation_duration: EMAIL_CONFIRMATION_DURATION,
            loads_duration: LOADS_DURATION,
        }
    }

    /// End the lease of this base at once, as if it hadn't renewed it.
    #[cfg(test)]
    pub fn end_lease(&self, base: BaseId) {
        self.state().bases.get_mut(&base).unwrap().alive_until = Instant::now();
    }

    /// What it holds, once no other thread uses it.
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

    fn base_join(&self, publication: &BasePublication) -> io::Result<BaseRecord> {

        let mut state = self.state();
        state.check_version(publication.version)?;
        state.joined += 1;

        let record = BaseRecord {
            id: BaseId(state.joined),
            publish_addrs: publication.publish_addrs.clone(),
            peer_addr: publication.peer_addr,
            status: BaseStatus::default(),
            joins: 1,
        };

        state.bases.insert(record.id, MemoryBase {
            record: record.clone(),
            version: publication.version,
            next_entity_id: EntityId::FIRST_ANYWHERE,
            alive_until: Instant::now() + self.lease,
        });

        Ok(record)

    }

    fn base_renew(&self, base: BaseId, status: &BaseStatus) -> io::Result<bool> {

        let now = Instant::now();
        let mut state = self.state();
        let Some(renewing) = state.bases.get_mut(&base).filter(|renewing| renewing.alive_until > now) else {
            return Ok(false);
        };

        renewing.record.status = *status;
        renewing.alive_until = now + self.lease;

        let at = SystemTime::now();
        state.loads.retain(|record| record.at + self.loads_duration > at);
        state.loads.push_back(LoadRecord {
            at,
            base_id: base,
            load: status.load,
            players: status.players,
        });

        Ok(true)

    }

    fn base_join_again(&self, base: BaseId, publication: &BasePublication) -> io::Result<BaseRecord> {

        let mut state = self.state();
        state.check_version(publication.version)?;
        state.forget_hosted(base);

        let joining = state.bases.get_mut(&base).ok_or_else(|| dead_base(base))?;
        joining.record.publish_addrs = publication.publish_addrs.clone();
        joining.record.peer_addr = publication.peer_addr;
        joining.record.status = BaseStatus::default();
        joining.record.joins += 1;
        joining.version = publication.version;
        joining.alive_until = Instant::now() + self.lease;

        Ok(joining.record.clone())

    }

    fn base_leave(&self, base: BaseId) -> io::Result<()> {
        let mut state = self.state();
        state.bases.remove(&base);
        state.forget_hosted(base);
        Ok(())
    }

    fn base_loads(&self, during: Duration) -> io::Result<Vec<LoadRecord>> {
        let now = SystemTime::now();
        Ok(self.state().loads.iter()
            .filter(|record| record.at + during > now)
            .cloned()
            .collect())
    }

    fn base_records(&self) -> io::Result<Vec<BaseRecord>> {
        let now = Instant::now();
        Ok(self.state().bases.values()
            .filter(|base| base.alive_until > now)
            .map(|base| base.record.clone())
            .collect())
    }

    fn base_records_of(&self, bases: &[BaseId]) -> io::Result<Vec<BaseRecord>> {
        let mut records = self.base_records()?;
        records.retain(|record| bases.contains(&record.id));
        Ok(records)
    }

    fn base_record_at(&self, peer_addr: SocketAddrV4) -> io::Result<Option<BaseRecord>> {
        Ok(self.base_records()?.into_iter().rfind(|record| record.peer_addr == peer_addr))
    }

    fn base_least_loaded(&self, except: Option<BaseId>) -> io::Result<Option<BaseRecord>> {
        Ok(self.base_records()?.into_iter()
            .filter(|record| Some(record.id) != except && !record.status.draining)
            .min_by(|a, b| a.status.load.total_cmp(&b.status.load)))
    }

    fn entity_new_id(&self, base: BaseId) -> io::Result<EntityId> {
        self.state().new_entity_id(base)
    }

    fn entity_record(&self, type_name: &str) -> io::Result<Option<EntityRecord>> {
        Ok(self.entity_records()?.into_iter().find(|record| record.type_name == type_name))
    }

    fn entity_record_by_id(&self, base: BaseId, entity: EntityId) -> io::Result<Option<EntityRecord>> {
        Ok(self.entity_records()?.into_iter().find(|record| (record.base_id, record.entity_id) == (base, entity)))
    }

    fn entity_records(&self) -> io::Result<Vec<EntityRecord>> {
        let state = self.state();
        Ok(state.entities.iter()
            .filter(|(_, (base_id, _))| state.is_alive(*base_id))
            .map(|(type_name, &(base_id, entity_id))| EntityRecord { type_name: type_name.clone(), base_id, entity_id })
            .collect())
    }

    fn entity_claim(&self, type_name: &str, base: BaseId) -> io::Result<EntityRecord> {

        let mut state = self.state();
        if !state.is_alive(base) {
            return Err(dead_base(base));
        }

        let claimed = state.entities.get(type_name)
            .copied()
            .filter(|&(base_id, _)| state.is_alive(base_id));

        let (base_id, entity_id) = match claimed {
            Some(claimed) => claimed,
            None => {
                let claimed = (base, state.new_entity_id(base)?);
                state.entities.insert(type_name.to_string(), claimed);
                claimed
            }
        };

        Ok(EntityRecord { type_name: type_name.to_string(), base_id, entity_id })

    }

    fn entity_remove(&self, base: BaseId, entity: EntityId) -> io::Result<()> {
        self.state().entities.retain(|_, &mut claimed| claimed != (base, entity));
        Ok(())
    }

    fn client_base(&self, account_id: AccountId) -> io::Result<Option<BaseId>> {
        let state = self.state();
        Ok(state.clients.get(&account_id).map(|&(base, _)| base).filter(|&base| state.is_alive(base)))
    }

    fn client_moved_base(&self, account_id: AccountId) -> io::Result<Option<BaseRecord>> {
        let state = self.state();
        Ok(state.clients.get(&account_id)
            .filter(|(base, entity)| entity.is_some() && state.is_alive(*base))
            .and_then(|(base, _)| state.bases.get(base))
            .map(|base| base.record.clone()))
    }

    fn client_move(&self, account_id: AccountId, to: BaseId, entity: Option<EntityId>) -> io::Result<Option<BaseId>> {

        let mut state = self.state();
        if !state.is_alive(to) {
            return Err(dead_base(to));
        }

        state.see_account(account_id);
        let before = state.clients.insert(account_id, (to, entity));
        Ok(before.map(|(base, _)| base).filter(|&base| state.is_alive(base)))

    }

    fn client_remove(&self, account_id: AccountId, base: BaseId) -> io::Result<()> {

        let mut state = self.state();
        if state.clients.get(&account_id).is_some_and(|&(host, _)| host == base) {
            state.clients.remove(&account_id);
            state.see_account(account_id);
        }

        Ok(())

    }

    fn client_bases_of(&self, account_ids: &[AccountId]) -> io::Result<HashMap<AccountId, BaseId>> {
        let state = self.state();
        Ok(account_ids.iter()
            .filter_map(|account_id| state.clients.get_key_value(account_id))
            .filter(|(_, (base, _))| state.is_alive(*base))
            .map(|(&account_id, &(base, _))| (account_id, base))
            .collect())
    }

    fn account_record(&self, name: &str) -> io::Result<Option<AccountRecord>> {
        Ok(self.state().account(name).cloned())
    }

    fn account_record_by_email(&self, email: &str) -> io::Result<Option<AccountRecord>> {
        Ok(self.state().account_of_email(email).cloned())
    }

    fn account_record_by_id(&self, account_id: AccountId) -> io::Result<Option<AccountRecord>> {
        Ok(self.state().accounts.iter().find(|account| account.id == account_id).cloned())
    }

    fn account_records(&self) -> io::Result<Vec<AccountRecord>> {
        Ok(self.state().accounts.clone())
    }

    fn account_create(&self, name: &str, password_hash: &str, email: Option<&str>) -> io::Result<Option<AccountRecord>> {

        let mut state = self.state();
        if state.account(name).is_some() || email.is_some_and(|email| state.account_of_email(email).is_some()) {
            return Ok(None);
        }

        state.created_accounts += 1;
        let account = AccountRecord {
            id: AccountId(state.created_accounts),
            name: name.to_string(),
            password_hash: password_hash.to_string(),
            permissions: AccountPermissions::default(),
            email: email.map(|email| AccountEmail { address: email.to_string(), confirmed: false }),
            last_seen_at: None,
        };
        state.accounts.push(account.clone());
        Ok(Some(account))

    }

    fn account_add_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool> {
        let mut state = self.state();
        let account = state.accounts.iter_mut().find(|account| account.id == account_id);
        Ok(account.map(|account| account.permissions.add(permission)).is_some())
    }

    fn account_remove_permission(&self, account_id: AccountId, permission: &str) -> io::Result<bool> {
        let mut state = self.state();
        let account = state.accounts.iter_mut().find(|account| account.id == account_id);
        Ok(account.is_some_and(|account| account.permissions.remove(permission)))
    }

    fn account_set_password(&self, account_id: AccountId, password_hash: &str) -> io::Result<bool> {
        let mut state = self.state();
        let account = state.accounts.iter_mut().find(|account| account.id == account_id);
        Ok(account.map(|account| account.password_hash = password_hash.to_string()).is_some())
    }

    fn account_set_name(&self, account_id: AccountId, name: &str) -> io::Result<bool> {

        let mut state = self.state();
        if state.account(name).is_some_and(|account| account.id != account_id) {
            return Ok(false);
        }

        let account = state.accounts.iter_mut().find(|account| account.id == account_id);
        Ok(account.map(|account| account.name = name.to_string()).is_some())

    }

    fn account_set_email(&self, account_id: AccountId, email: Option<&AccountEmail>) -> io::Result<bool> {
        Ok(self.state().replace_email(account_id, email.cloned()))
    }

    fn account_delete(&self, account_id: AccountId) -> io::Result<bool> {

        let mut state = self.state();
        if state.clients.get(&account_id).is_some_and(|&(base, _)| state.is_alive(base)) {
            return Err(played_account(account_id));
        }

        let Some(index) = state.accounts.iter().position(|account| account.id == account_id) else {
            return Ok(false);
        };

        state.accounts.remove(index);
        state.clients.remove(&account_id);
        state.email_confirmations.remove(&account_id);
        Ok(true)

    }

    fn account_export(&self, account_id: AccountId) -> io::Result<Option<JsonValue>> {
        let account = self.account_record_by_id(account_id)?;
        Ok(account.map(|account| json!({
            "accounts": [{
                "id": account.id.0,
                "name": account.name,
                "email": account.email.as_ref().map(|email| &email.address),
                "email_confirmed": account.email.as_ref().is_some_and(|email| email.confirmed),
            }],
            "account_permissions": account.permissions.names()
                .map(|permission| json!({ "permission": permission }))
                .collect::<Vec<_>>(),
        })))
    }

    fn email_confirmation_add(&self, confirmation: &EmailConfirmation) -> io::Result<()> {

        let mut state = self.state();
        if !state.accounts.iter().any(|account| account.id == confirmation.account_id) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "no such account"));
        }

        let expires_at = Instant::now() + self.email_confirmation_duration;
        state.email_confirmations.insert(confirmation.account_id, (confirmation.clone(), expires_at));
        Ok(())

    }

    fn account_confirm_email(&self, account_id: AccountId, code: &str) -> io::Result<bool> {

        let now = Instant::now();
        let mut state = self.state();
        let confirmed = state.email_confirmations
            .get(&account_id)
            .is_some_and(|(confirmation, expires_at)| confirmation.code == code && *expires_at > now);

        let taken = if confirmed { state.email_confirmations.remove(&account_id) } else { None };
        Ok(taken.is_some_and(|(confirmation, _)| {
            state.replace_email(account_id, Some(AccountEmail { address: confirmation.address, confirmed: true }))
        }))

    }

    fn login_add(&self, login: &LoginRecord) -> io::Result<()> {

        let now = Instant::now();
        let mut state = self.state();
        state.logins.retain(|_, (_, expires_at)| *expires_at > now);
        state.logins.insert(login.login_key, (login.clone(), now + self.login_duration));

        Ok(())

    }

    fn login_take(&self, login_key: u32, client_ip: IpAddr) -> io::Result<Option<LoginRecord>> {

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

    /// Fail if a base alive has another version.
    fn check_version(&self, version: u32) -> io::Result<()> {

        let now = Instant::now();
        let other = self.bases.values()
            .find(|base| base.alive_until > now && base.version != version);

        match other {
            Some(other) => Err(other_version(version, other.version)),
            None => Ok(()),
        }

    }

    /// Another id for an entity of this base, failing if it is dead.
    fn new_entity_id(&mut self, base: BaseId) -> io::Result<EntityId> {

        let hosting = self.bases.get_mut(&base)
            .filter(|hosting| hosting.alive_until > Instant::now())
            .ok_or_else(|| dead_base(base))?;

        let entity_id = hosting.next_entity_id;
        hosting.next_entity_id = entity_id.next_of_anywhere();
        Ok(entity_id)

    }

    /// The account of this name, whatever its case.
    fn account(&self, name: &str) -> Option<&AccountRecord> {
        self.accounts.iter().find(|account| account.name.eq_ignore_ascii_case(name))
    }

    /// The player of this account is connected, or leaves.
    fn see_account(&mut self, account_id: AccountId) {
        if let Some(account) = self.accounts.iter_mut().find(|account| account.id == account_id) {
            account.last_seen_at = Some(SystemTime::now());
        }
    }

    /// The account of this email, whatever its case.
    fn account_of_email(&self, email: &str) -> Option<&AccountRecord> {
        self.accounts.iter().find(|account| {
            account.email.as_ref().is_some_and(|other_email| other_email.address.eq_ignore_ascii_case(email))
        })
    }

    /// Replace the email of an account, or remove it, forgetting the one to be confirmed. False if there is no
    /// such account, or if another one has this email, nothing changing then.
    fn replace_email(&mut self, account_id: AccountId, email: Option<AccountEmail>) -> bool {

        let holder = email.as_ref().and_then(|email| self.account_of_email(&email.address));
        if holder.is_some_and(|account| account.id != account_id) {
            return false;
        }

        let Some(account) = self.accounts.iter_mut().find(|account| account.id == account_id) else {
            return false;
        };

        account.email = email;
        self.email_confirmations.remove(&account_id);
        true

    }

    /// Nothing is on this base any more.
    fn forget_hosted(&mut self, base: BaseId) {
        self.entities.retain(|_, &mut (host, _)| host != base);
        self.clients.retain(|_, &mut (host, _)| host != base);
    }

}


#[cfg(test)]
mod tests {

    use crate::app::db::tests::{check, TEST_LEASE};

    use super::*;

    /// It does all a database does.
    #[test]
    fn reference() {
        check(MemoryDatabase {
            lease: TEST_LEASE,
            login_duration: TEST_LEASE,
            email_confirmation_duration: TEST_LEASE,
            loads_duration: TEST_LEASE,
            ..MemoryDatabase::new()
        });
    }

}
