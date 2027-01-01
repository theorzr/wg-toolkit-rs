//! Login application where clients ping and initiate connection in order to be routed
//! to the base application afterward.
//!
//! It runs by itself, see [`App::run`], logging what it does. A client first solves a challenge,
//! which costs it some computing. It then gives the name or the email of its account, and its
//! password. A login of a new name creates its account, and so does one of a new email, the name
//! being what is before its `@`.
//!
//! It shares the database of the cluster: the accounts are there, the bases to choose from, and
//! the clients on their way to them. It tells the bases nothing itself:
//!
//! ```text
//!   client                    login app                            database       base app
//!     │ login {name, password} │                                      │              │
//!     ├───────────────────────▶│                                      │              │
//!     │◀ challenge ────────────┤                                      │              │
//!     ├─ its solution ────────▶│                                      │              │
//!     │ login {name, password} │                                      │              │
//!     ├───────────────────────▶│                                      │              │
//!     │                        ├╌ the account of this name? ╌╌╌╌╌╌╌╌╌▶│              │
//!     │                        │ (checks its password, on a thread)   │              │
//!     │                        ├╌ the least loaded base? ╌╌╌╌╌╌╌╌╌╌╌╌▶│              │
//!     │                        ├╌ add the login {key, account id} ╌╌╌▶│              │
//!     │◀ go to the base {key} ─┤                                      │              │
//!     ├─ login {key} ───────────────────────────────────────────────────────────────▶│
//!     │                        │                                      │◀╌ take it ╌╌╌┤
//! ```
//!
//! A login that fails is answered with why.

pub mod element;
mod password;

use std::net::{SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::sync::Arc;
use std::io;

use mio::{Events, Interest, Poll, Token, Waker};
use serde_json::{json, Value as JsonValue};
use tracing::{debug, info, trace, warn};
use crypto_common::KeyInit;
use rsa::RsaPrivateKey;
use blowfish::Blowfish;
use rand::rngs::OsRng;
use rand::RngCore;

use crate::net::bundle::{Bundle, NextElementReader, ElementReader};
use crate::util::cuckoo::CuckooContext;
use crate::net::socket::PacketSocket;
use crate::net::codec::SimpleCodec;
use crate::net::proto::Protocol;

use element::{
    Ping,
    LoginRequest,
    LoginResponse, LoginChallenge,
    LoginSuccess, LoginError,
    ChallengeResponse, CuckooCycleResponse,
};
use super::db::{AccountEmail, AccountRecord, BaseId, Database, LoginRecord, PublishAddr};
use password::{PasswordHasher, PasswordOutcome};
use super::io_invalid_data;

pub use password::Password;


/// How many characters the password of a new account has at least, unless set otherwise by
/// [`App::set_password_len_min`]. Our choice.
pub const DEFAULT_PASSWORD_LEN_MIN: usize = 12;
/// How many of the nonces a challenge's solution may use, over 2^20: the fewer, the harder it
/// is. Our choice.
const CHALLENGE_EASINESS: f32 = 0.9;
/// How long a client may take to solve its challenge and log in, as many times as it wants,
/// before it gets another challenge. Our choice.
const CHALLENGE_DURATION: Duration = Duration::from_secs(300);
/// How often the challenges older than [`CHALLENGE_DURATION`] are forgotten. Our choice.
const CHALLENGE_CLEAN_PERIOD: Duration = Duration::from_secs(60);

/// The token of its socket on its poll.
const SOCKET_TOKEN: Token = Token(0);
/// The token of what wakes it on its poll, see [`PasswordHasher`].
const WAKER_TOKEN: Token = Token(1);
/// How many events its poll gives at most each time, the others left for the next. Our choice.
const POLL_EVENTS: usize = 64;


/// The login application.
#[derive(Debug)]
pub struct App {
    /// What it waits on.
    poll: Poll,
    /// The database with the accounts, saying which bases there are.
    database: Arc<dyn Database>,
    /// Internal socket for this application.
    socket: PacketSocket,
    /// The packet tracker used to build bundles.
    protocol: Protocol,
    /// A temporary bundle for sending.
    bundle: Bundle,
    /// Optional private key to set if encryption is enabled on the login app. This 
    /// implies that the client should use the matching public key when logging in in
    /// order to validate.
    encryption_key: Option<Arc<RsaPrivateKey>>,
    /// The login request of each client still to be answered.
    pending_requests: HashMap<SocketAddr, PendingRequest>,
    /// The challenges of the clients, solved or not.
    challenges: HashMap<SocketAddr, Challenge>,
    /// When the old challenges were last forgotten.
    challenges_cleaned_at: Instant,
    /// The clients whose account is being checked.
    account_checks: HashMap<SocketAddr, AccountCheck>,
    /// How many characters the password of a new account has at least.
    password_len_min: usize,
    /// The thread hashing their passwords.
    password_hasher: PasswordHasher,
    /// Used for benchmarking performance.
    received_instant: Option<Instant>,
}

impl App {

    /// Start a login app on this bound socket, where its clients reach it, logging them in to the
    /// accounts and the bases of this database. It starts a thread, to hash the passwords.
    pub fn start(mut socket: PacketSocket, database: Arc<dyn Database>) -> io::Result<Self> {

        let poll = Poll::new()?;
        poll.registry().register(&mut socket, SOCKET_TOKEN, Interest::READABLE)?;
        let waker = Waker::new(poll.registry(), WAKER_TOKEN)?;

        Ok(Self {
            poll,
            database,
            socket,
            protocol: Protocol::new(),
            bundle: Bundle::new(),
            encryption_key: None,
            pending_requests: HashMap::new(),
            challenges: HashMap::new(),
            challenges_cleaned_at: Instant::now(),
            account_checks: HashMap::new(),
            password_len_min: DEFAULT_PASSWORD_LEN_MIN,
            password_hasher: PasswordHasher::start(waker)?,
            received_instant: None,
        })

    }

    /// Require the password of a new account to have this many characters at least, by default
    /// [`DEFAULT_PASSWORD_LEN_MIN`]. The accounts already there keep theirs.
    pub fn set_password_len_min(&mut self, password_len_min: usize) {
        self.password_len_min = password_len_min;
    }

    /// Get the address this app is bound to.
    pub fn addr(&self) -> io::Result<SocketAddr> {
        self.socket.addr()
    }

    /// Enable encryption on login app, given a RSA private key, the client should use 
    /// the matching public key in order to validate this server.
    pub fn set_encryption(&mut self, key: Arc<RsaPrivateKey>) {
        self.encryption_key = Some(key);
    }

    /// As opposed to [`Self::set_encryption`], disable encryption on login app.
    pub fn remove_encryption(&mut self) {
        self.encryption_key = None;
    }

    /// Return true if encryption is enabled on this login app.
    pub fn has_encryption(&self) -> bool {
        self.encryption_key.is_some()
    }

    /// Run it: log the clients in as they come. It only returns if it can no longer wait for
    /// them.
    pub fn run(mut self) -> io::Result<()> {
        let mut poll_events = Events::with_capacity(POLL_EVENTS);
        loop {
            self.work();
            match self.poll.poll(&mut poll_events, None) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }
        }
    }

    /// Do all there is to do, until every packet received is read, as its poll only tells of
    /// packets coming, not of those left unread. It never waits but for the database, see
    /// [`Database`].
    fn work(&mut self) {
        loop {

            if let Some(answer) = self.password_hasher.answer() {
                self.password_hashed(answer.addr, answer.outcome);
                continue;
            }

            let (packet, addr) = match self.socket.recv() {
                Ok(ret) => ret,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) => {
                    warn!("Failed to use the socket: {e}");
                    return;
                }
            };

            let Ok(mut channel) = self.protocol.accept(packet, addr) else {
                continue;
            };

            let Some(bundle) = channel.next_bundle() else {
                continue;
            };

            self.received_instant = Some(Instant::now());
            if let Err(e) = self.handle_bundle(&bundle, addr) {
                warn!(%addr, "Failed to talk with a client: {e}");
            }

        }
    }

    /// Handle a bundle received from the given address, up to its first element failing to be
    /// read.
    fn handle_bundle(&mut self, bundle: &Bundle, addr: SocketAddr) -> io::Result<()> {

        let mut reader = bundle.element_reader();
        while let Some(reader) = reader.next() {
            match reader {
                NextElementReader::Element(elt) => {
                    self.handle_element(elt, addr)?;
                }
                NextElementReader::Reply(reply) => {
                    return Err(io_invalid_data(format_args!("unexpected reply #{}", reply.request_id())));
                }
            }
        }

        Ok(())

    }

    /// Handle an element read from the given address.
    fn handle_element(&mut self, elt: ElementReader, addr: SocketAddr) -> io::Result<()> {
        match elt.id() {
            element::id::PING => self.handle_ping(elt, addr),
            element::id::LOGIN_REQUEST => self.handle_login_request(elt, addr),
            element::id::CHALLENGE_RESPONSE => self.handle_challenge_response(elt, addr),
            id => Err(io_invalid_data(format_args!("unexpected element #{id}"))),
        }
    }

    /// Handle a ping request to the login node, we answer as fast as possible.
    fn handle_ping(&mut self, elt: ElementReader, addr: SocketAddr) -> io::Result<()> {

        let ping = elt.read_simple::<Ping>()?;
        let request_id = ping.request_id
            .ok_or_else(|| io_invalid_data(format_args!("ping should be a request")))?;

        self.bundle.clear();
        self.bundle.element_writer().write_simple_reply(ping.element, request_id)?;
        self.protocol.off_channel(addr).prepare(&mut self.bundle, false);
        self.socket.send_bundle_without_encryption(&self.bundle, addr)?;

        let latency = self.received_instant.map(|received| received.elapsed());
        info!(%addr, ?latency, "Answered a ping");

        Ok(())

    }

    /// Handle a login request to the login node: a client is challenged first, then has its
    /// account checked. It repeats its request until answered.
    fn handle_login_request(&mut self, elt: ElementReader, addr: SocketAddr) -> io::Result<()> {

        let login;
        if let Some(encryption_key) = self.encryption_key.as_deref() {
            login = elt.read::<LoginRequest, _>(encryption_key)?;
        } else {
            login = elt.read_simple::<LoginRequest>()?;
        }
        
        let request_id = login.request_id
            .ok_or_else(|| io_invalid_data(format_args!("login should be a request")))?;

        let blowfish = Arc::new(Blowfish::new_from_slice(&login.element.blowfish_key)
            .map_err(|_| io_invalid_data(format_args!("login has invalid blowfish key: {:?}", login.element.blowfish_key)))?);

        // Update or insert the login tracker... 
        self.pending_requests.insert(addr, PendingRequest {
            blowfish_key: login.element.blowfish_key.clone(),
            blowfish,
            request_id,
        });

        let username = login.element.username;
        let password = login.element.password;

        if self.account_checks.contains_key(&addr) {
            debug!(%addr, "Ignored a login: its client is already logging in");
        } else if self.challenges.get(&addr).is_some_and(Challenge::is_solved) {
            self.log_in(addr, PlayerLogin::read(&username), password);
        } else {
            self.challenge(addr);
        }

        Ok(())

    }

    /// Have a client complete a challenge before it logs in, the same if it already has one. This
    /// issues a Cuckoo Cycle.
    fn challenge(&mut self, addr: SocketAddr) {

        if self.challenges_cleaned_at.elapsed() >= CHALLENGE_CLEAN_PERIOD {
            self.challenges.retain(|_, challenge| !challenge.is_over());
            self.challenges_cleaned_at = Instant::now();
        }

        let challenge = self.challenges.entry(addr).or_insert_with(Challenge::new);
        if challenge.is_over() {
            *challenge = Challenge::new();
        }

        let response = LoginResponse::Challenge(LoginChallenge::CuckooCycle {
            key_prefix: challenge.key_prefix.clone(),
            max_nonce: challenge.max_nonce,
        });

        self.answer(addr, response);
        info!(%addr, "Sent a login challenge");

    }

    /// Check the account of this login with this password, or create it if there is none, if both
    /// are allowed. Asterisks only are no password: a client remembering one shows them in its
    /// login form.
    fn log_in(&mut self, addr: SocketAddr, login: PlayerLogin, password: Password) {
        if password.as_str().bytes().all(|byte| byte == b'*') {
            self.refuse(addr, LoginError::InvalidPassword, None);
        } else {
            self.check_account(addr, login, password);
        }
    }

    /// Have the password that a client gives hashed, against that of the account of this login if
    /// there is one, see [`Self::password_hashed`].
    ///
    /// A new account must have a name allowed and a password long enough. One found by its name can't have
    /// another email than the one given.
    fn check_account(&mut self, addr: SocketAddr, login: PlayerLogin, password: Password) {

        let account = match self.account_of(&login) {
            Ok(account) => account,
            Err(e) => return self.refuse(addr, LoginError::DatabaseGeneralFailure, Some(e)),
        };

        if let Some(account) = &account {
            if !login.is_email_of(account) {
                return self.refuse(addr, LoginError::InvalidPassword, None);
            }
        } else if !AccountRecord::is_name_allowed(&login.name) {
            return self.refuse(addr, LoginError::IllegalCharacters, None);
        } else if password.as_str().chars().count() < self.password_len_min {
            let reason = format!("A new account needs a password of at least {} characters.", self.password_len_min);
            return self.refuse_because(addr, &reason);
        }

        let hash = account.as_ref().map(|account| account.password_hash.clone());
        if let Err(e) = self.password_hasher.ask(addr, password.clone(), hash) {
            return self.refuse(addr, LoginError::DatabaseGeneralFailure, Some(e));
        }

        debug!(%addr, name = login.name, "Checking the account of a client");
        self.account_checks.insert(addr, AccountCheck { login, password, account });

    }

    /// The account of this login, by its email if it gives one, else by its name.
    fn account_of(&self, login: &PlayerLogin) -> io::Result<Option<AccountRecord>> {

        if let Some(email) = &login.email {
            if let Some(account) = self.database.account_record_by_email(email)? {
                return Ok(Some(account));
            }
        }

        self.database.account_record(&login.name)

    }

    /// Handle the solution of a client to its challenge, which it sends right before it logs in
    /// again.
    fn handle_challenge_response(&mut self, elt: ElementReader, addr: SocketAddr) -> io::Result<()> {

        let Some(pending_challenge) = self.challenges.get_mut(&addr).filter(|challenge| !challenge.is_solved()) else {
            return Err(io_invalid_data(format_args!("unexpected challenge")));
        };

        let challenge = elt.read_simple::<ChallengeResponse<CuckooCycleResponse>>()?;

        trace!("Received key: {:?}, sent prefix: {:?}", 
            crate::util::AsciiFmt(&challenge.element.data.key),
            crate::util::AsciiFmt(&pending_challenge.key_prefix));

        // Start by checking coherency.
        if !challenge.element.data.key.starts_with(&pending_challenge.key_prefix) {
            return Err(io_invalid_data(format_args!("challenge has invalid key prefix")));
        }

        trace!("Received solution: {:?}, sent max nonce: {}", 
            challenge.element.data.solution, 
            pending_challenge.max_nonce);

        let cuckoo = CuckooContext::new(pending_challenge.max_nonce, &challenge.element.data.key);
        if !cuckoo.verify_bw(&challenge.element.data.solution) {
            return Err(io_invalid_data(format_args!("challenge has invalid solution")));
        }
        
        pending_challenge.solved = true;
        debug!(%addr, "Completed a login challenge");

        Ok(())

    }

    /// The password of a client was hashed: its account is checked, or created now with that hash.
    fn password_hashed(&mut self, addr: SocketAddr, outcome: io::Result<PasswordOutcome>) {

        let Some(check) = self.account_checks.remove(&addr) else { return };

        let account = match (outcome, check.account) {
            (Ok(PasswordOutcome::Right), Some(account)) => {
                self.keep_email(&account, &check.login);
                account
            }
            (Ok(PasswordOutcome::Hashed(hash)), _) => {
                match self.database.account_create(&check.login.name, &hash, check.login.email.as_deref()) {
                    Ok(Some(account)) => {
                        info!(%addr, account_id = %account.id, name = account.name, "Created an account");
                        account
                    }
                    // Another login app created it meanwhile, maybe with another password.
                    Ok(None) => {
                        return self.check_account(addr, check.login, check.password);
                    }
                    Err(e) => {
                        return self.refuse(addr, LoginError::DatabaseGeneralFailure, Some(e));
                    }
                }
            }
            (Ok(_), _) => {
                return self.refuse(addr, LoginError::InvalidPassword, None);
            }
            (Err(e), _) => {
                return self.refuse(addr, LoginError::DatabaseGeneralFailure, Some(e));
            }
        };

        match self.hand_over(addr, &account) {
            Ok(Some((base, base_addr))) => {
                info!(%addr, name = account.name, account_id = %account.id, %base, %base_addr, "Accepted a login");
            }
            Ok(None) => self.refuse(addr, LoginError::NoBaseApp, None),
            Err(e) => self.refuse(addr, LoginError::DatabaseNotReady, Some(e)),
        }

    }

    /// Keep the email of this login, whose password is right, if its account has none yet. The client logs
    /// in even if that fails.
    fn keep_email(&self, account: &AccountRecord, login: &PlayerLogin) {

        let (None, Some(email)) = (&account.email, &login.email) else { return };

        let email = AccountEmail { address: email.clone(), confirmed: false };
        match self.database.account_set_email(account.id, Some(&email)) {
            Ok(true) => info!(account_id = %account.id, "Added the email of an account"),
            Ok(false) => info!(account_id = %account.id, "Refused the email of an account: another one has it"),
            Err(e) => warn!(account_id = %account.id, "Failed to add the email of an account: {e}"),
        }

    }

    /// Have the client of this account log in to the base where it was moved to an entity, which it goes
    /// back to, else to the least loaded one. That base takes it from the database with the account's id,
    /// see [`Database::login_take`].
    ///
    /// That base, and its address told to the client, or none if there is no base for it: the
    /// client is then still to be answered.
    fn hand_over(&mut self, addr: SocketAddr, account: &AccountRecord) -> io::Result<Option<(BaseId, SocketAddrV4)>> {

        let Some(request) = self.pending_requests.get(&addr) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the client doesn't wait for an answer"));
        };

        let base = match self.database.client_moved_base(account.id)? {
            Some(base) => Some(base),
            None => self.database.base_least_loaded(None)?,
        };
        let Some(base) = base else {
            return Ok(None);
        };
        let Some(base_addr) = PublishAddr::told_addr(&base.publish_addrs, addr) else {
            return Ok(None);
        };

        let mut login = LoginRecord {
            login_key: OsRng.next_u32(),
            client_ip: addr.ip(),
            blowfish_key: request.blowfish_key.clone(),
            data: Vec::new(),
        };
        account.id.write(&mut login.data)?;
        self.database.login_add(&login)?;

        self.answer(addr, LoginResponse::Success(LoginSuccess {
            addr: base_addr.into(),
            login_key: login.login_key,
            server_message: login_message(&account.name),
        }));

        Ok(Some((base.id, base_addr)))

    }

    /// Refuse the login of a client with this error, because of this failure if any.
    fn refuse(&mut self, addr: SocketAddr, error: LoginError, cause: Option<io::Error>) {
        self.answer(addr, LoginResponse::Error(error, String::new()));
        if let Some(cause) = cause {
            warn!(%addr, "Refused a login: {error:?}: {cause}");
        } else {
            info!(%addr, "Refused a login: {error:?}");
        }
    }

    /// Refuse the login of a client, which shows its player this reason as it is.
    fn refuse_because(&mut self, addr: SocketAddr, reason: &str) {
        self.answer(addr, LoginResponse::Error(LoginError::Banned, reason_message(reason)));
        info!(%addr, "Refused a login: {reason}");
    }

    /// Answer the login request of a client, if it waits for an answer.
    fn answer(&mut self, addr: SocketAddr, response: LoginResponse) {
        if let Some(request) = self.pending_requests.remove(&addr) {
            if let Err(e) = self.send_response(addr, request, response) {
                warn!(%addr, "Failed to talk with a client: {e}");
            }
        }
    }

    /// Send the answer to this request of a client.
    fn send_response(&mut self, addr: SocketAddr, request: PendingRequest, response: LoginResponse) -> io::Result<()> {

        self.bundle.clear();
        self.bundle.element_writer().write_reply(response, request.request_id, &*request.blowfish)?;

        self.protocol.off_channel(addr).prepare(&mut self.bundle, false);
        self.socket.send_bundle_without_encryption(&self.bundle, addr)?;

        Ok(())

    }

}

/// The account that a client asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlayerLogin {
    /// Its name, up to the `@` of its email if it gives one, empty if it gives none.
    name: String,
    /// Its email, none if it only gives a name.
    email: Option<String>,
}

/// A client whose account is being checked.
#[derive(Debug)]
struct AccountCheck {
    /// The account it asks for.
    login: PlayerLogin,
    /// The password it gives.
    password: Password,
    /// That account, none if it is to be created.
    account: Option<AccountRecord>,
}

/// Describe a client trying to log into the server.
#[derive(Debug)]
struct PendingRequest {
    /// The same key, as its bytes, for the base it is handed over to.
    blowfish_key: Vec<u8>,
    /// This is the blowfish key as sent by the client when requesting login.
    blowfish: Arc<Blowfish>,
    /// Id of the last request the client sent and where replies should be sent.
    request_id: u32,
}

/// Describe a challenge that have been issued, this is currently about a Cuckoo Cycle.
#[derive(Debug)]
struct Challenge {
    /// The key prefix expected for the answered key.
    key_prefix: Vec<u8>,
    /// The configured max nonce.
    max_nonce: u32,
    /// When it was issued.
    issued_at: Instant,
    /// Whether the client solved it.
    solved: bool,
}

impl Challenge {

    /// A new challenge, to be solved.
    fn new() -> Self {
        Self {
            key_prefix: format!("{:>02X}", OsRng.next_u64()).into_bytes(),
            max_nonce: ((1 << 20) as f32 * CHALLENGE_EASINESS) as u32,
            issued_at: Instant::now(),
            solved: false,
        }
    }

    /// Whether it is too old to count, solved or not.
    fn is_over(&self) -> bool {
        self.issued_at.elapsed() >= CHALLENGE_DURATION
    }

    /// Whether the client solved it, and may log in.
    fn is_solved(&self) -> bool {
        self.solved && !self.is_over()
    }

}

impl PlayerLogin {

    /// Read the client's username: its login's parameters as JSON, among them its login, an email. One
    /// not of JSON is taken as a login. A `+` and what follows, which mail servers leave out, aren't in
    /// the name of an email.
    fn read(username: &str) -> Self {

        let login = match serde_json::from_str::<JsonValue>(username) {
            Ok(params) => params.get("login").and_then(JsonValue::as_str).unwrap_or_default().to_string(),
            Err(_) => username.to_string(),
        };

        let login = login.trim();
        let Some((name, _)) = login.split_once('@') else {
            return Self { name: login.to_string(), email: None };
        };

        if AccountEmail::is_real(login) {
            let name = name.split('+').next().unwrap_or_default();
            Self { name: name.to_string(), email: Some(login.to_string()) }
        } else {
            Self { name: name.trim().to_string(), email: None }
        }

    }

    /// Whether this account may be the one asked for, by its email: it can't have another one than the one
    /// given.
    fn is_email_of(&self, account: &AccountRecord) -> bool {
        match (&self.email, &account.email) {
            (Some(email), Some(account_email)) => email.eq_ignore_ascii_case(&account_email.address),
            _ => true,
        }
    }

}

/// What a client refused for this reason is told, as JSON: a ban, the only refusal with a text of the
/// server's. That of a curfew, with an end, is shown without anything around it.
fn reason_message(reason: &str) -> String {
    let ban = json!({
        "expiryTime": "1",
        "curfew": true,
        "reason": reason,
    });
    json!({ "bans": ban.to_string() }).to_string()
}

/// What a client logged in as this player is told, as JSON: its name, and the token it
/// expects to log in again with, empty, as players log in with their password only.
fn login_message(name: &str) -> String {
    json!({
        "name": name,
        "token2": "",
    }).to_string()
}


#[cfg(test)]
mod tests {

    use crate::app::db::{AccountId, AccountPermissions, BasePublication, MemoryDatabase};
    use crate::net::packet::Packet;

    use super::*;

    /// The blowfish key of the clients.
    const BLOWFISH_KEY: [u8; 16] = [1; 16];

    /// An app on this database, taking new accounts with any password.
    fn start(database: &Arc<MemoryDatabase>) -> App {
        let mut app = App::start(PacketSocket::bind("127.0.0.1:0").unwrap(), database.clone()).unwrap();
        app.set_password_len_min(0);
        app
    }

    /// Have a base in this database.
    fn join_base(database: &MemoryDatabase) -> BaseId {
        database.base_join(&BasePublication {
            publish_addrs: Box::new(["0.0.0.0/0=203.0.113.7:20017".parse().unwrap()]),
            peer_addr: "127.0.0.1:1".parse().unwrap(),
            version: 1,
        }).unwrap().id
    }

    /// A client of the app, on its poll too, for a test to wait on both.
    fn client(app: &App) -> PacketSocket {
        let mut client = PacketSocket::bind("127.0.0.1:0").unwrap();
        app.poll.registry().register(&mut client, Token(2), Interest::READABLE).unwrap();
        client
    }

    /// Log in a client that solved its challenge: the account it logs in to, as the base it is
    /// told to go to finds it, or the error it is refused with.
    fn log_in(app: &mut App, login: &str, password: &str) -> Result<AccountRecord, LoginError> {

        let mut client = client(app);
        let addr = client.addr().unwrap();
        app.pending_requests.insert(addr, pending_request());
        app.log_in(addr, PlayerLogin::read(login), Password::new(password.to_string()));

        match receive(&mut client, &mut Protocol::new(), app) {
            LoginResponse::Success(success) => Ok(taken_account(app, success.login_key, addr)),
            LoginResponse::Error(error, _) => Err(error),
            response => panic!("unexpected {response:?}"),
        }

    }

    /// The login request of a client.
    fn pending_request() -> PendingRequest {
        PendingRequest {
            blowfish_key: BLOWFISH_KEY.to_vec(),
            blowfish: Arc::new(Blowfish::new_from_slice(&BLOWFISH_KEY).unwrap()),
            request_id: 1,
        }
    }

    /// The account of the client at this address, taken from the database as a base does.
    fn taken_account(app: &App, login_key: u32, addr: SocketAddr) -> AccountRecord {
        let login = app.database.login_take(login_key, addr.ip()).unwrap().unwrap();
        assert_eq!(login.blowfish_key, BLOWFISH_KEY);
        let account_id = AccountId::read(&mut &login.data[..]).unwrap();
        app.database.account_record_by_id(account_id).unwrap().unwrap()
    }

    /// The first login to a name creates its account, the next ones need its password.
    #[test]
    fn accounts() {

        let database = Arc::new(MemoryDatabase::new());
        let mut app = start(&database);
        join_base(&database);

        let created = log_in(&mut app, "Theo", "secret").unwrap();
        assert_eq!(created.permissions, AccountPermissions::default());
        assert!(!created.password_hash.contains("secret"));
        assert_eq!(log_in(&mut app, "theo", "secret").unwrap(), created);
        assert_eq!(log_in(&mut app, "Theo", "other"), Err(LoginError::InvalidPassword));
        assert_eq!(log_in(&mut app, "Theo", "****"), Err(LoginError::InvalidPassword));
        assert_eq!(log_in(&mut app, "Theo Rz", "secret"), Err(LoginError::IllegalCharacters));

    }

    /// An account created with an email is logged in to with it or with its name, not with another email
    /// giving the same name. One without gets the first email given with its password.
    #[test]
    fn emails() {

        let database = Arc::new(MemoryDatabase::new());
        let mut app = start(&database);
        join_base(&database);

        let created = log_in(&mut app, "theo@example.com", "secret").unwrap();
        assert_eq!(created.name, "theo");
        assert_eq!(created.email, Some(AccountEmail { address: "theo@example.com".to_string(), confirmed: false }));
        assert_eq!(log_in(&mut app, "THEO@example.com", "secret").unwrap(), created);
        assert_eq!(log_in(&mut app, "theo@noemail.invalid", "secret").unwrap(), created);
        assert_eq!(log_in(&mut app, "theo@example.org", "secret"), Err(LoginError::InvalidPassword));

        let other = log_in(&mut app, "Other", "secret").unwrap();
        assert_eq!(other.email, None);
        assert_eq!(log_in(&mut app, "other@example.com", "wrong"), Err(LoginError::InvalidPassword));
        assert_eq!(database.account_record("Other").unwrap(), Some(other.clone()));
        let with_email = log_in(&mut app, "other@example.com", "secret").unwrap();
        let email = AccountEmail { address: "other@example.com".to_string(), confirmed: false };
        assert_eq!(with_email, AccountRecord { email: Some(email), ..other });

    }

    /// The password of a new account must be long enough, in characters, that of an older one not.
    #[test]
    fn short_passwords() {

        let database = Arc::new(MemoryDatabase::new());
        let mut app = start(&database);
        join_base(&database);
        log_in(&mut app, "Theo", "secret").unwrap();

        app.set_password_len_min(DEFAULT_PASSWORD_LEN_MIN);
        assert_eq!(log_in(&mut app, "Other", "ééééééééééé"), Err(LoginError::Banned));
        assert_eq!(database.account_record("Other").unwrap(), None);
        assert!(log_in(&mut app, "Other", "éééééééééééé").is_ok());
        assert!(log_in(&mut app, "Theo", "secret").is_ok());

        assert_eq!(
            reason_message("Too \"short\""),
            r#"{"bans":"{\"curfew\":true,\"expiryTime\":\"1\",\"reason\":\"Too \\\"short\\\"\"}"}"#,
        );

    }

    /// Without a base, a client is refused.
    #[test]
    fn no_base() {
        let mut app = start(&Arc::default());
        assert_eq!(log_in(&mut app, "Theo", "secret"), Err(LoginError::NoBaseApp));
    }

    /// An account created by another app while its password was hashed is checked instead.
    #[test]
    fn taken_name() {

        let database = Arc::new(MemoryDatabase::new());
        let mut app = start(&database);
        let mut client = client(&app);
        let addr = client.addr().unwrap();

        app.pending_requests.insert(addr, pending_request());
        app.check_account(addr, PlayerLogin::read("Theo"), Password::new("secret".to_string()));
        database.account_create("theo", "$argon2id$v=19$m=8,t=1,p=1$c29tZXNhbHQ$AAAAAAAAAAAAAAAAAAAAAA", None).unwrap().unwrap();

        let response = receive(&mut client, &mut Protocol::new(), &mut app);
        assert!(matches!(response, LoginResponse::Error(LoginError::InvalidPassword, _)), "{response:?}");

    }

    /// A client is challenged, then logs in, and a base finds it in the database.
    #[test]
    fn whole_login() {

        let database = Arc::new(MemoryDatabase::new());
        let mut app = start(&database);
        join_base(&database);
        let app_addr = app.addr().unwrap();

        let mut client = client(&app);
        let addr = client.addr().unwrap();
        let mut protocol = Protocol::new();
        let request = LoginRequest {
            username: r#"{"login": "Theo@example.com"}"#.to_string(),
            password: Password::new("secret".to_string()),
            blowfish_key: BLOWFISH_KEY.to_vec(),
            ..LoginRequest::default()
        };

        // Repeated before it is solved, the challenge stays the same.
        let mut challenges = Vec::new();
        for request_id in 1..=2 {
            send(&mut client, &mut protocol, app_addr, |bundle| {
                bundle.element_writer().write_simple_request(request.clone(), request_id)
            });
            match receive(&mut client, &mut protocol, &mut app) {
                LoginResponse::Challenge(LoginChallenge::CuckooCycle { key_prefix, max_nonce }) => challenges.push((key_prefix, max_nonce)),
                response => panic!("unexpected {response:?}"),
            }
        }
        assert_eq!(challenges[0], challenges[1]);

        let (key_prefix, max_nonce) = &challenges[0];
        let data = (0..200)
            .find_map(|suffix| {
                let key = [&key_prefix[..], format!("{suffix}").as_bytes()].concat();
                let solution = CuckooContext::new(*max_nonce, &key).work_bw()?;
                Some(CuckooCycleResponse { key, solution })
            })
            .unwrap();

        send(&mut client, &mut protocol, app_addr, |bundle| {
            let mut writer = bundle.element_writer();
            writer.write_simple(ChallengeResponse { duration: Duration::from_secs(1), data })?;
            writer.write_simple_request(request.clone(), 3)
        });

        let response = receive(&mut client, &mut protocol, &mut app);
        let LoginResponse::Success(success) = response else { panic!("unexpected {response:?}") };
        assert_eq!(success.addr.addr, "203.0.113.7:20017".parse().unwrap());
        assert_eq!(success.server_message, r#"{"name":"Theo","token2":""}"#);
        assert_eq!(taken_account(&app, success.login_key, addr).name, "Theo");

    }

    /// Send what this writes to the app.
    fn send(client: &mut PacketSocket, protocol: &mut Protocol, app_addr: SocketAddr, write: impl FnOnce(&mut Bundle) -> io::Result<()>) {
        let mut bundle = Bundle::new();
        write(&mut bundle).unwrap();
        protocol.off_channel(app_addr).prepare(&mut bundle, false);
        client.send_bundle_without_encryption(&bundle, app_addr).unwrap();
    }

    /// The next answer that the client gets to its login.
    fn receive(client: &mut PacketSocket, protocol: &mut Protocol, app: &mut App) -> LoginResponse {

        let (packet, addr) = next_packet(client, app);
        let mut channel = protocol.accept(packet, addr).unwrap();
        let bundle = channel.next_bundle().unwrap();
        let mut reader = bundle.element_reader();

        let Some(NextElementReader::Reply(reply)) = reader.next() else { panic!("no reply") };
        reply.read(&Blowfish::new_from_slice(&BLOWFISH_KEY).unwrap()).unwrap()

    }

    /// The next packet that the client gets, the app working each time its poll wakes.
    fn next_packet(client: &mut PacketSocket, app: &mut App) -> (Packet, SocketAddr) {
        let mut poll_events = Events::with_capacity(8);
        loop {

            app.work();
            if let Ok(received) = client.recv() {
                return received;
            }

            app.poll.poll(&mut poll_events, Some(Duration::from_secs(5))).unwrap();
            assert!(!poll_events.is_empty(), "not woken");

        }
    }

    /// Old challenges are to be solved again, and forgotten.
    #[test]
    fn old_challenge() {

        let Some(before) = Instant::now().checked_sub(CHALLENGE_DURATION) else { return };
        let old = Challenge { issued_at: before, solved: true, ..Challenge::new() };
        assert!(!old.is_solved());

        let mut app = start(&Arc::default());
        let addr = "127.0.0.1:9".parse().unwrap();
        app.challenges.insert("127.0.0.1:10".parse().unwrap(), old);
        app.challenges_cleaned_at = before;
        app.challenge(addr);
        assert!(app.challenges.keys().eq([&addr]));

    }

    /// The name is the login's, up to its `@`, and what our mod adds to a name isn't an email.
    #[test]
    fn player_logins() {

        for (username, name, email) in [
            (r#"{"login": "theo@example.com", "auth_method": "basic"}"#, "theo", Some("theo@example.com")),
            (r#"{"login": "Theo Rz@noemail.invalid"}"#, "Theo Rz", None),
            ("Theo@wgtk.test", "Theo", None),
            ("Theo", "Theo", None),
            ("theo.rz+wot@example.com", "theo.rz", Some("theo.rz+wot@example.com")),
            ("theo@example", "theo", None),
            ("@example.com", "", None),
            ("theo@", "theo", None),
            (r#"{"token2": "123456789:299:267"}"#, "", None),
        ] {
            let login = PlayerLogin { name: name.to_string(), email: email.map(str::to_string) };
            assert_eq!(PlayerLogin::read(username), login, "{username}");
        }

    }

    /// A client's ping wakes the app, which answers it.
    #[test]
    fn ping() {

        let mut app = start(&Arc::default());
        let app_addr = app.addr().unwrap();
        let mut client = client(&app);

        send(&mut client, &mut Protocol::new(), app_addr, |bundle| {
            bundle.element_writer().write_simple_request(Ping { num: 3 }, 1)
        });
        assert_eq!(next_packet(&mut client, &mut app).1, app_addr);

    }

}
