//! The server's login app, logging every client in.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::Instant;
use std::sync::Arc;
use std::io;

use tracing::{debug, error, info, instrument, warn};
use mio::{Events, Interest, Poll, Token, Waker};
use serde_json::{json, Value as JsonValue};
use rsa::rand_core::{OsRng, RngCore};
use rsa::RsaPrivateKey;

use wgtk::hub::{ClientState, HostedId, HostedState, HubLinkEvent};
use wgtk::app::login::element::LoginError;
use wgtk::net::socket::PacketSocket;
use wgtk::net::codec::SimpleCodec;
use wgtk::util::load::LoadMeter;
use wgtk::app::login;

use crate::database::WotDatabase;
use crate::base::Player;
use crate::res::schema;
use crate::CliResult;

use super::account::{AccountChecker, AccountLogin, CheckedLogin};
use super::LoginLink;


/// What ends the login of a player logging in by name, which the client mod sends
/// as `<name>@wgtk.test`.
const NAME_LOGIN_SUFFIX: &str = "@wgtk.test";

/// The token of its app's sockets on its poll. All it waits on is looked at each time it
/// wakes, whichever woke it.
const APP_TOKEN: Token = Token(0);
/// The token of its link with the hub on its poll.
const HUB_TOKEN: Token = Token(1);
/// The token of the waker of its poll, for the thread checking the accounts.
const WAKER_TOKEN: Token = Token(2);
/// How many events its poll gives at most each time, the others left for the next. Our
/// choice.
const POLL_EVENTS: usize = 64;


/// The server's login app, see the module's documentation.
#[derive(Debug)]
pub struct LoginThread {
    /// What its loop waits on.
    poll: Poll,
    /// What woke it last, which it doesn't look at.
    poll_events: Events,
    /// The app talking with the clients.
    app: login::App,
    /// Its link with the hub, which places its clients.
    link: LoginLink,
    /// How busy it is, as the hub is told.
    load_meter: LoadMeter,
    login_challenges: HashMap<SocketAddr, bool>,
    /// The check of the clients' accounts.
    account_checker: AccountChecker,
    /// Where the clients whose accounts are being checked are.
    checking: HashSet<SocketAddr>,
}

impl LoginThread {

    /// The login app, on this socket, its clients placed through this link
    /// once their accounts are checked.
    pub fn new(
        socket: PacketSocket,
        encryption_key: Option<Arc<RsaPrivateKey>>,
        mut link: LoginLink,
        database: WotDatabase,
    ) -> CliResult<Self> {

        let mut app = login::App::start(socket)
            .map_err(|e| format!("Failed to create the login app: {e}"))?;

        let poll = Poll::new()
            .and_then(|poll| {
                poll.registry().register(&mut app, APP_TOKEN, Interest::READABLE)?;
                poll.registry().register(&mut link, HUB_TOKEN, Interest::READABLE)?;
                Ok(poll)
            })
            .map_err(|e| format!("Failed to wait on the login app and its link: {e}"))?;

        let waker = Waker::new(poll.registry(), WAKER_TOKEN)
            .map_err(|e| format!("Failed to create the waker of the login app: {e}"))?;
        let account_checker = AccountChecker::start(database, Arc::new(waker))?;

        if let Some(encryption_key) = encryption_key {
            app.set_encryption(encryption_key);
        }

        Ok(Self {
            poll,
            poll_events: Events::with_capacity(POLL_EVENTS),
            app,
            link,
            load_meter: LoadMeter::new(),
            login_challenges: HashMap::new(),
            account_checker,
            checking: HashSet::new(),
        })

    }

    #[instrument(name = "login", skip_all)]
    pub fn run(mut self) {

        use login::Event;

        info!("Running on: {}", self.app.addr().unwrap());

        if self.app.has_encryption() {
            info!("Enabled encryption");
        }

        let mut work_start = Instant::now();

        loop {

            while let Some(event) = self.link.next_event() {

                let HubLinkEvent::Placed { pending: client, base_app, .. } = event else { continue };

                let addr = client.addr;
                match base_app {
                    Some(base_app) => {
                        info!(%addr, %base_app, name = %client.name, "Logged in, handed to a base app");
                        self.app.answer_login_success(addr, base_app, client.login_key, login_reply(&client.name));
                    }
                    None => {
                        warn!(%addr, "Refused a login: no base app to hand the client to");
                        self.app.answer_login_error(addr, LoginError::NoBaseApp, String::new());
                    }
                }

            }

            while let Some(checked) = self.account_checker.poll() {
                self.account_checked(checked);
            }

            let logging_in = self.checking.len() + self.link.placing_count();
            self.link.tell_status(logging_in as u32, self.load_meter.load());

            let Some(event) = self.app.work() else {

                // The time it has is all of it: its load is how much of it it works.
                let wait_start = Instant::now();
                let timeout = self.link.next_deadline().saturating_duration_since(Instant::now());
                match self.poll.poll(&mut self.poll_events, Some(timeout)) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                        error!("Stopped: failed to wait for packets: {e}");
                        return;
                    }
                    _ => {}
                }

                let wait_end = Instant::now();
                self.load_meter.update(wait_start - work_start, wait_end - work_start);
                work_start = wait_end;
                continue;

            };

            match event {
                Event::IoError(error) => {
                    if let Some(addr) = error.addr {
                        warn!(%addr, "Failed to talk with a client: {}", error.error);
                    } else {
                        warn!("Failed to use the socket: {}", error.error);
                    }
                }
                Event::Ping(ping) => {
                    info!(addr = %ping.addr, latency = ?ping.latency, "Answered a ping");
                }
                Event::Login(login) => {

                    if !*self.login_challenges.entry(login.addr).or_default() {
                        info!(addr = %login.addr, "Sent a login challenge");
                        self.app.answer_login_challenge(login.addr);
                    } else {

                        self.check_account(AccountLogin {
                            addr: login.addr,
                            blowfish_key: login.request.blowfish_key.clone(),
                            name: player_name(&login.request.username),
                            password: login.request.password.clone(),
                        });

                        // app.answer_login_error(login.addr, LoginError::Banned, "{\"bans\":\"{\\\"expiryTime\\\":1726435530,\\\"reason\\\":\\\"It's the reason\\\"}\"}".to_string());
                        
                    }
                
                }
                Event::Challenge(challenge) => {
                    info!(addr = %challenge.addr, "Completed a login challenge");
                    if let Some(completed) = self.login_challenges.get_mut(&challenge.addr) {
                        *completed = true;
                    }
                }
            }

        }

    }

    /// Have the account of this client logging in checked, unless its login already is on its
    /// way: clients repeat their login until answered.
    fn check_account(&mut self, login: AccountLogin) {

        let addr = login.addr;
        if self.link.is_placing(|placing| placing.addr == addr) || !self.checking.insert(addr) {
            debug!(%addr, "Ignored a login: its client is already logging in");
            return;
        }

        info!(%addr, name = login.name, "Checking the account of a client");
        if !self.account_checker.check(login) {
            warn!(%addr, "Failed to check an account: the thread checking them stopped");
            self.checking.remove(&addr);
            self.app.answer_login_error(addr, LoginError::DatabaseNotReady, String::new());
        }

    }

    /// The account of a client is checked: have the hub place the client as its player, or
    /// refuse its login. The client its player already has, if any, is kicked first by its
    /// base app, whichever it is. It is answered once a base app hosts it, which so knows of the
    /// client before the client knows of it.
    fn account_checked(&mut self, checked: CheckedLogin) {

        self.checking.remove(&checked.addr);
        let (account, settings, garage) = match checked.account {
            Ok(logged_in) => logged_in,
            Err(e) => {
                self.app.answer_login_error(checked.addr, e, String::new());
                return;
            }
        };

        let mut again = Vec::new();
        let called = schema::AccountCluster::LoggedInAgain {}.write(&mut again)
            .and_then(|()| self.link.call(HostedId::Client(account.id.0), again));
        if let Err(e) = called {
            warn!(account_id = %account.id, "Failed to have the player's other client kicked: {e}");
        }

        let player = Player::new(account.id, &account.name, account.role);
        let state = schema::ClientState {
            player,
            settings,
            garage,
            globals_joined: Vec::new(),
            fighter: None,
            notice: None,
        };
        let mut app_state = Vec::new();
        if let Err(e) = state.write(&mut app_state) {
            warn!(account_id = %account.id, "Refused a login: failed to write what is handed over: {e}");
            self.app.answer_login_error(checked.addr, LoginError::DatabaseNotReady, String::new());
            return;
        }

        let client = ClientState {
            login_key: OsRng.next_u32(),
            addr: checked.addr,
            blowfish_key: checked.blowfish_key,
            account_id: account.id.0,
            name: account.name,
            real_base_app: None,
            app_state,
        };

        info!(addr = %client.addr, name = %client.name, account_id = %client.account_id, "Accepted a login, handing the client to a base app");
        self.link.place(HostedState::Client(client.clone()), None, client);

    }

}

/// The name of the player logging in with this username, empty if it gives none. The
/// client's username is its login's parameters as JSON, among them its login: a name if it
/// ends with [`NAME_LOGIN_SUFFIX`], else an e-mail, whose name is up to its `@`. A username
/// not of JSON is taken as a login.
fn player_name(username: &str) -> String {

    let login = match serde_json::from_str::<JsonValue>(username) {
        Ok(params) => params.get("login").and_then(JsonValue::as_str).unwrap_or_default().to_string(),
        Err(_) => username.to_string(),
    };

    let name = match login.strip_suffix(NAME_LOGIN_SUFFIX) {
        Some(name) => name,
        None => login.split('@').next().unwrap_or_default(),
    };

    name.trim().to_string()

}

/// What a client logged in as this player is told, as JSON: its name, and the token it
/// expects to log in again with, empty, as players log in with their password only.
fn login_reply(name: &str) -> String {
    json!({
        "name": name,
        "token2": "",
    }).to_string()
}


#[cfg(test)]
mod tests {

    use super::*;

    /// The name is the login's, by e-mail or by name.
    #[test]
    fn player_names() {
        assert_eq!(player_name(r#"{"login": "theo@example.com", "auth_method": "basic"}"#), "theo");
        assert_eq!(player_name(r#"{"login": "Theo Rz@wgtk.test"}"#), "Theo Rz");
        assert_eq!(player_name("theo@example.com"), "theo");
        assert_eq!(player_name(r#"{"token2": "518858105:299:267"}"#), "");
    }

}
