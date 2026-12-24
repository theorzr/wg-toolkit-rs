//! Login application where clients ping and initiate connection in order to be routed
//! to the base application afterward.
//!
//! It shares the database of the cluster: the accounts are there, the bases to choose from, and
//! the clients on their way to them. It tells the bases nothing itself:
//!
//! ```text
//!   client                    login app                            database       base app
//!     │ login {name, password} │                                      │              │
//!     ├───────────────────────▶│ event Login                          │              │
//!     │                        │ check_account(name, password)        │              │
//!     │                        ├╌ the account of this name? ╌╌╌╌╌╌╌╌╌▶│              │
//!     │                        │ (checks its password, on a thread)   │              │
//!     │                        │ event AccountChecked {account}       │              │
//!     │                        │ hand_over(client, data)              │              │
//!     │                        ├╌ the least loaded base? ╌╌╌╌╌╌╌╌╌╌╌╌▶│              │
//!     │                        ├╌ add the login {key, data} ╌╌╌╌╌╌╌╌╌▶│              │
//!     │◀ go to the base {key} ─┤                                      │              │
//!     ├─ login {key} ───────────────────────────────────────────────────────────────▶│
//!     │                        │                                      │◀╌ take it ╌╌╌┤
//! ```

pub mod element;
mod password;
mod event;

use std::collections::{HashMap, VecDeque};
use std::net::{SocketAddr, SocketAddrV4};
use std::time::Instant;
use std::sync::Arc;
use std::io;

use mio::{Interest, Registry, Token, Waker};
use crypto_common::KeyInit;
use tracing::{info, trace};
use mio::event::Source;
use rsa::RsaPrivateKey;
use blowfish::Blowfish;
use rand::rngs::OsRng;
use rand::RngCore;

use crate::net::bundle::{Bundle, NextElementReader, ElementReader};
use crate::db::{AccountRecord, Database, LoginRecord, PublishAddr};
use crate::util::cuckoo::CuckooContext;
use crate::net::socket::PacketSocket;
use crate::net::codec::SimpleCodec;
use crate::net::proto::Protocol;

use super::io_invalid_data;

use element::{
    Ping,
    LoginRequest,
    LoginResponse, LoginChallenge,
    LoginSuccess, LoginError,
    ChallengeResponse, CuckooCycleResponse,
};

use password::{Password, PasswordHasher, PasswordOutcome};

pub use event::{AccountCheckedEvent, AccountError, ChallengeEvent, Event, IoErrorEvent, LoginEvent, PingEvent};


/// The login application.
#[derive(Debug)]
pub struct App {
    /// The database with the accounts, saying which bases there are.
    database: Box<dyn Database>,
    /// Internal socket for this application.
    socket: PacketSocket,
    /// The packet tracker used to build bundles.
    protocol: Protocol,
    /// Queue of events that are waiting to be returned.
    events: VecDeque<Event>,
    /// A temporary bundle for sending.
    bundle: Bundle,
    /// Optional private key to set if encryption is enabled on the login app. This 
    /// implies that the client should use the matching public key when logging in in
    /// order to validate.
    encryption_key: Option<Arc<RsaPrivateKey>>,
    /// Login requests of each client in process with the login app.
    pending_requests: HashMap<SocketAddr, PendingRequest>,
    /// Responses to be sent in response to login or challenge requests.
    pending_responses: VecDeque<PendingResponse>,
    /// Issued and pending challenges.
    pending_challenges: HashMap<SocketAddr, PendingChallenge>,
    /// The clients whose account is being checked.
    account_checks: HashMap<SocketAddr, AccountCheck>,
    /// The thread hashing their passwords.
    password_hasher: PasswordHasher,
    /// Used for benchmarking performance.
    received_instant: Option<Instant>,
}

impl App {

    /// Start a login app on this bound socket, where its clients reach it, logging them in to the
    /// accounts and the bases of this database. It starts a thread, to hash the passwords.
    pub fn start(socket: PacketSocket, database: Box<dyn Database>) -> io::Result<Self> {
        Ok(Self {
            database,
            socket,
            protocol: Protocol::new(),
            events: VecDeque::new(),
            bundle: Bundle::new(),
            encryption_key: None,
            pending_requests: HashMap::new(),
            pending_responses: VecDeque::new(),
            pending_challenges: HashMap::new(),
            account_checks: HashMap::new(),
            password_hasher: PasswordHasher::start()?,
            received_instant: None,
        })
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

    /// As opposed to [`Self::set_private_key`], disable encryption on login app.
    pub fn remove_encryption(&mut self) {
        self.encryption_key = None;
    }

    /// Return true if encryption is enabled on this login app.
    pub fn has_encryption(&self) -> bool {
        self.encryption_key.is_some()
    }

    /// The next event of this login app, none once every packet received is read.
    ///
    /// The answers given since the last call are sent first.
    ///
    /// It reads and sends on the app's socket without ever blocking, only waiting for the
    /// database, see [`Database`]. It must be called until it gives none before waiting on the
    /// [`mio::Poll`] the app is registered with, which only tells of packets coming, not of those
    /// left unread.
    pub fn work(&mut self) -> Option<Event> {
        loop {

            // Empty the events before.
            while let Some(event) = self.events.pop_front() {
                return Some(event);
            }

            // Then send pending login responses.
            while let Some(res) = self.pending_responses.pop_front() {
                let addr = res.addr;
                if let Err(error) = self.send_response(res) {
                    return Some(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
                }
            }

            if let Some(answer) = self.password_hasher.answer() {
                self.password_hashed(answer.addr, answer.outcome);
                continue;
            }

            let (packet, addr) = match self.socket.recv() {
                Ok(ret) => ret,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
                Err(error) => return Some(Event::IoError(IoErrorEvent { error, addr: None })),
            };
            
            let Ok(mut channel) = self.protocol.accept(packet, addr) else {
                continue;
            };

            let Some(bundle) = channel.next_bundle() else {
                continue;
            };

            self.received_instant = Some(Instant::now());

            // Fully read the bundle to determine how to handle that client.
            let mut reader = bundle.element_reader();
            while let Some(reader) = reader.next() {
                match reader {
                    NextElementReader::Element(elt) => {
                        if let Err(error) = self.handle_element(elt, addr) {
                            return Some(Event::IoError(IoErrorEvent { error, addr: Some(addr) }));
                        }
                    }
                    NextElementReader::Reply(reply) => {
                        return Some(Event::IoError(IoErrorEvent {
                            error: io_invalid_data(format_args!("unexpected reply #{}", reply.request_id())),
                            addr: Some(addr),
                        }));
                    }
                }
            }

        }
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

        let latency = self.received_instant.unwrap().elapsed();
        self.events.push_back(Event::Ping(PingEvent { 
            addr,
            latency,
        }));

        Ok(())

    }

    /// Handle a login request to the login node.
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

        self.events.push_back(Event::Login(LoginEvent {
            addr,
            request: login.element,
        }));

        Ok(())

    }

    fn handle_challenge_response(&mut self, elt: ElementReader, addr: SocketAddr) -> io::Result<()> {

        let Some(pending_challenge) = self.pending_challenges.remove(&addr) else {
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
        
        self.events.push_back(Event::Challenge(ChallengeEvent {
            addr,
        }));

        Ok(())

    }

    /// The password of a client was hashed: its account is checked, or created now with that hash.
    fn password_hashed(&mut self, addr: SocketAddr, outcome: io::Result<PasswordOutcome>) {

        let Some(check) = self.account_checks.remove(&addr) else { return };
        let account = match (outcome, check.account) {
            (Ok(PasswordOutcome::Right), Some(account)) => Ok(account),
            (Ok(PasswordOutcome::Hashed(hash)), _) => match self.database.account_create(&check.name, &hash) {
                Ok(Some(account)) => {
                    info!(%addr, account_id = %account.id, name = account.name, "Created an account");
                    Ok(account)
                }
                // Another login app created it meanwhile, maybe with another password.
                Ok(None) => match self.start_check(addr, check.name, check.password) {
                    Ok(()) => return,
                    Err(e) => Err(e.into()),
                },
                Err(e) => Err(e.into()),
            },
            (Ok(_), _) => Err(AccountError::WrongPassword),
            (Err(e), _) => Err(e.into()),
        };

        self.events.push_back(Event::AccountChecked(AccountCheckedEvent { addr, account }));

    }

    /// Have the password that a client gives hashed, against that of the account of this name if
    /// there is one.
    fn start_check(&mut self, addr: SocketAddr, name: String, password: Password) -> io::Result<()> {
        let account = self.database.account_record(&name)?;
        let hash = account.as_ref().map(|account| account.password_hash.clone());
        self.password_hasher.ask(addr, password.clone(), hash)?;
        self.account_checks.insert(addr, AccountCheck { name, password, account });
        Ok(())
    }

    /// In response to a [`LoginEvent`], check the account of this name with this password, or
    /// create it if there is none: an [`Event::AccountChecked`] tells how it went. Whether a name
    /// or a password is allowed at all is up to the caller.
    ///
    /// False if an account is already being checked for this client, which repeats its login until
    /// answered: nothing more is done then.
    pub fn check_account(&mut self, addr: SocketAddr, name: String, password: String) -> io::Result<bool> {

        if self.account_checks.contains_key(&addr) {
            return Ok(false);
        }

        self.start_check(addr, name, Password(password))?;
        Ok(true)

    }

    /// In response to a [`LoginEvent`], have a client log in to the least loaded base, which
    /// takes it from the database with this data, see [`Database::login_take`]. The client is told
    /// the address of that base for its own, with this message.
    ///
    /// That address, or none if there is no base for it: the client is then still to be answered.
    pub fn hand_over(&mut self, addr: SocketAddr, data: &impl SimpleCodec, server_message: String) -> io::Result<Option<SocketAddrV4>> {

        let Some(request) = self.pending_requests.get(&addr) else {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the client doesn't wait for an answer"));
        };

        let base = self.database.base_least_loaded(None)?;
        let Some(base_addr) = base.and_then(|base| PublishAddr::told_addr(&base.publish_addrs, addr)) else {
            return Ok(None);
        };

        let mut login = LoginRecord {
            login_key: OsRng.next_u32(),
            client_ip: addr.ip(),
            blowfish_key: request.blowfish_key.clone(),
            data: Vec::new(),
        };
        data.write(&mut login.data)?;
        self.database.login_add(&login)?;

        self.answer_login_success(addr, base_addr, login.login_key, server_message);
        Ok(Some(base_addr))

    }

    /// In response to a [`LoginRequestEvent`], authorize a client to log into the base
    /// application, giving them its address and a login key that will be used to 
    /// register itself.
    /// 
    /// This returns the blowfish encryption instance if a client was effectively 
    /// waiting for a response.
    pub fn answer_login_success(&mut self, 
        addr: SocketAddr, 
        app_addr: SocketAddrV4, 
        login_key: u32,
        server_message: String
    ) -> Option<Arc<Blowfish>> {
        self.answer_login_response(addr, LoginResponse::Success(LoginSuccess {
            addr: app_addr.into(),
            login_key,
            server_message,
        }))
    }

    /// In response to a [`LoginRequestEvent`], authorize a client to log into the base
    /// application, giving them its address and a login key that will be used to 
    /// register itself.
    /// 
    /// This returns true if a client was effectively waiting for a response.
    pub fn answer_login_error(&mut self, 
        addr: SocketAddr, 
        error: LoginError,
        message: String,
    ) -> bool {
        self.answer_login_response(addr, LoginResponse::Error(error, message)).is_some()
    }

    /// In response to a [`LoginRequestEvent`], send a client the challenge it should
    /// complete. This implementation issue a Cuckoo Cycle challenge, but that's a detail.
    /// 
    /// This returns true if a client was effectively waiting for a response.
    pub fn answer_login_challenge(&mut self,
        addr: SocketAddr,
    ) -> bool {

        let easiness = 0.9;

        let key_prefix_value = OsRng.next_u64();
        let key_prefix = format!("{key_prefix_value:>02X}").into_bytes();
        let max_nonce = ((1 << 20) as f32 * easiness) as u32;

        let success = self.answer_login_response(addr, LoginResponse::Challenge(LoginChallenge::CuckooCycle { 
            key_prefix: key_prefix.clone(), 
            max_nonce,
        })).is_some();

        if !success {
            return false;
        }

        self.pending_challenges.insert(addr, PendingChallenge {
            key_prefix: key_prefix.clone(),
            max_nonce,
        });

        true

    }

    /// Internal wrapper for answering a login response.
    #[inline]
    fn answer_login_response(&mut self, addr: SocketAddr, response: LoginResponse) -> Option<Arc<Blowfish>> {

        let Some(request) = self.pending_requests.remove(&addr) else {
            return None;
        };

        let bf = Arc::clone(&request.blowfish);

        self.pending_responses.push_back(PendingResponse {
            request,
            addr,
            inner: response,
        });

        Some(bf)

    }

    /// Send a challenge to the given client, this only works if a tracker exists.
    fn send_response(&mut self, response: PendingResponse) -> io::Result<()> {

        self.bundle.clear();
        self.bundle.element_writer().write_reply(response.inner, response.request.request_id, &*response.request.blowfish)?;

        self.protocol.off_channel(response.addr).prepare(&mut self.bundle, false);
        self.socket.send_bundle_without_encryption(&self.bundle, response.addr)?;

        Ok(())

    }

}

/// It takes the only [`Waker`] that a poll may have, for the thread hashing the passwords.
impl Source for App {

    fn register(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.password_hasher.set_waker(Some(Waker::new(registry, token)?));
        self.socket.register(registry, token, interests)
    }

    fn reregister(&mut self, registry: &Registry, token: Token, interests: Interest) -> io::Result<()> {
        self.password_hasher.set_waker(None);
        self.password_hasher.set_waker(Some(Waker::new(registry, token)?));
        self.socket.reregister(registry, token, interests)
    }

    fn deregister(&mut self, registry: &Registry) -> io::Result<()> {
        self.password_hasher.set_waker(None);
        self.socket.deregister(registry)
    }

}

/// A client whose account is being checked.
#[derive(Debug)]
struct AccountCheck {
    /// The name it gives.
    name: String,
    /// The password it gives.
    password: Password,
    /// The account of that name, none if it is to be created.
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

/// Describe a response pending to be sent to an address.
#[derive(Debug)]
struct PendingResponse {
    /// Initial request leading to this response.
    request: PendingRequest,
    /// The address of the client.
    addr: SocketAddr,
    /// Inner login response.
    inner: LoginResponse,
}

/// Describe a challenge that have been issued, this is currently about a Cuckoo Cycle.
#[derive(Debug)]
struct PendingChallenge {
    /// The key prefix expected for the answered key.
    key_prefix: Vec<u8>,
    /// The configured max nonce.
    max_nonce: u32,
}


#[cfg(test)]
mod tests {

    use std::time::Duration;

    use mio::{Events, Poll};

    use crate::db::{AccountRole, BasePublication, MemoryDatabase};

    use super::*;

    /// An app on this database.
    fn start(database: &MemoryDatabase) -> App {
        App::start(PacketSocket::bind("127.0.0.1:0").unwrap(), Box::new(database.clone())).unwrap()
    }

    /// Check an account for a client at this address, waiting on the poll the app is on.
    fn check(app: &mut App, poll: &mut Poll, addr: SocketAddr, name: &str, password: &str) -> Result<AccountRecord, AccountError> {

        assert!(app.check_account(addr, name.to_string(), password.to_string()).unwrap());
        assert!(!app.check_account(addr, name.to_string(), password.to_string()).unwrap());

        let mut poll_events = Events::with_capacity(8);
        loop {
            if let Some(event) = app.work() {
                let Event::AccountChecked(checked) = event else { panic!("unexpected {event:?}") };
                assert_eq!(checked.addr, addr);
                return checked.account;
            }
            poll.poll(&mut poll_events, Some(Duration::from_secs(20))).unwrap();
            assert!(!poll_events.is_empty(), "not woken");
        }

    }

    /// The first login to a name creates its account, the next ones need its password.
    #[test]
    fn checked_account() {

        let mut poll = Poll::new().unwrap();
        let mut app = start(&MemoryDatabase::new());
        poll.registry().register(&mut app, Token(0), Interest::READABLE).unwrap();
        let addr = "10.0.0.7:7".parse().unwrap();

        let created = check(&mut app, &mut poll, addr, "Theo", "secret").unwrap();
        assert_eq!(created.role, AccountRole::Default);
        assert!(!created.password_hash.contains("secret"));
        assert_eq!(check(&mut app, &mut poll, addr, "theo", "secret").unwrap(), created);
        assert!(matches!(check(&mut app, &mut poll, addr, "Theo", "other"), Err(AccountError::WrongPassword)));

    }

    /// An account created by another app while its password was hashed is checked instead.
    #[test]
    fn taken_name() {

        let mut database = MemoryDatabase::new();
        let mut poll = Poll::new().unwrap();
        let mut app = start(&database);
        poll.registry().register(&mut app, Token(0), Interest::READABLE).unwrap();

        let addr = "10.0.0.7:7".parse().unwrap();
        app.start_check(addr, "Theo".to_string(), Password("secret".to_string())).unwrap();
        database.account_create("theo", "$argon2id$v=19$m=8,t=1,p=1$c29tZXNhbHQ$AAAAAAAAAAAAAAAAAAAAAA").unwrap().unwrap();

        let mut poll_events = Events::with_capacity(8);
        let account = loop {
            match app.work() {
                Some(Event::AccountChecked(checked)) => break checked.account,
                Some(event) => panic!("unexpected {event:?}"),
                None => poll.poll(&mut poll_events, Some(Duration::from_secs(20))).unwrap(),
            }
        };
        assert!(matches!(account, Err(AccountError::WrongPassword)), "{account:?}");

    }

    /// A client is handed over to a base through the database, or to none without a base.
    #[test]
    fn handed_over() {

        let mut database = MemoryDatabase::new();
        let mut app = start(&database);
        let addr = "10.0.0.7:7".parse().unwrap();
        assert!(app.hand_over(addr, &7u32, String::new()).is_err());
        app.pending_requests.insert(addr, PendingRequest {
            blowfish_key: vec![1; 16],
            blowfish: Arc::new(Blowfish::new_from_slice(&[1; 16]).unwrap()),
            request_id: 1,
        });
        assert_eq!(app.hand_over(addr, &7u32, String::new()).unwrap(), None);

        database.base_join(&BasePublication {
            publish_addrs: Box::new(["0.0.0.0/0=203.0.113.7:20017".parse().unwrap()]),
            peer_addr: "127.0.0.1:1".parse().unwrap(),
            version: 1,
        }).unwrap();
        assert_eq!(app.hand_over(addr, &7u32, String::new()).unwrap(), Some("203.0.113.7:20017".parse().unwrap()));

        let LoginResponse::Success(success) = &app.pending_responses[0].inner else { panic!("no success") };
        let login = database.login_take(success.login_key, addr.ip()).unwrap().unwrap();
        assert_eq!(login.blowfish_key, [1; 16]);
        assert_eq!(login.data, 7u32.to_le_bytes());

    }

    /// A client's ping wakes the app, which answers it, then has no event left.
    #[test]
    fn ping() {

        let mut poll = Poll::new().unwrap();
        let mut poll_events = Events::with_capacity(8);
        let mut app = start(&MemoryDatabase::new());
        poll.registry().register(&mut app, Token(0), Interest::READABLE).unwrap();
        assert!(app.work().is_none());

        let mut client = PacketSocket::bind("127.0.0.1:0").unwrap();
        poll.registry().register(&mut client, Token(1), Interest::READABLE).unwrap();
        let mut bundle = Bundle::new();
        bundle.element_writer().write_simple_request(Ping { num: 3 }, 1).unwrap();
        Protocol::new().off_channel(client.addr().unwrap()).prepare(&mut bundle, false);
        client.send_bundle(&bundle, app.addr().unwrap()).unwrap();

        poll.poll(&mut poll_events, Some(Duration::from_secs(5))).unwrap();
        assert!(poll_events.iter().any(|event| event.token() == Token(0)));

        assert!(matches!(app.work(), Some(Event::Ping(ping)) if ping.addr == client.addr().unwrap()));
        assert!(app.work().is_none());
        while !poll_events.iter().any(|event| event.token() == Token(1)) {
            poll.poll(&mut poll_events, Some(Duration::from_secs(5))).unwrap();
            assert!(!poll_events.is_empty(), "no answer");
        }
        assert_eq!(client.recv().unwrap().1, app.addr().unwrap());

    }

}
