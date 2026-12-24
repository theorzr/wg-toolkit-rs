//! The login app, logging clients in, then handing them over to the least loaded base app. Players
//! log in with their account's password, in the database that the cluster shares, a login of a new
//! name creating its account with the password it gives, see [`login::App`].

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::io;

use tracing::{debug, error, info, instrument, warn};
use serde_json::{json, Value as JsonValue};
use mio::{Events, Interest, Poll, Token};
use rsa::RsaPrivateKey;

use wgtk::app::login::{self, AccountError};
use wgtk::app::login::element::LoginError;
use wgtk::net::socket::PacketSocket;
use wgtk::db::AccountRecord;

use crate::{app_addr, bind_app, init_tracing, AppLoginArgs, CliResult};
use crate::database::WotDatabase;
use crate::base::Player;


/// What ends the login of a player logging in by name, which the client mod sends
/// as `<name>@wgtk.test`.
const NAME_LOGIN_SUFFIX: &str = "@wgtk.test";
/// How many characters an account's name has at least and at most, as the game's names.
const NAME_LEN_MIN: usize = 3;
/// See [`NAME_LEN_MIN`].
const NAME_LEN_MAX: usize = 24;
/// How many account ids there are: base apps give each account an entity id of its own
/// from it, in a range this long, see `FIRST_ACCOUNT_ENTITY_ID`.
const ACCOUNT_IDS: u64 = 0x3F00_0000;

/// The token of its app on its poll.
const APP_TOKEN: Token = Token(0);
/// How many events its poll gives at most each time, the others left for the next. Our
/// choice.
const POLL_EVENTS: usize = 64;


pub fn run(args: AppLoginArgs) -> CliResult<()> {

    let socket = bind_app(args.bind)?;
    let addr = app_addr(&socket)?;
    init_tracing("login-trace.jsonl", Some(&addr.port().to_string()))?;

    let encryption_key = args.login.encryption_key()?;
    let database = WotDatabase::open(&args.database)
        .map_err(|e| format!("Failed to open the database {}: {e}", args.database.display()))?;

    LoginServer::new(socket, encryption_key, database)?.run();

    Ok(())

}


/// The server's login app, see the module's documentation.
#[derive(Debug)]
struct LoginServer {
    /// What its loop waits on.
    poll: Poll,
    /// What woke it last, which it doesn't look at.
    poll_events: Events,
    /// The app talking with the clients.
    app: login::App,
    /// The clients sent a login challenge, each with whether it completed it.
    login_challenges: HashMap<SocketAddr, bool>,
}

impl LoginServer {

    /// The login app, on this socket, with the accounts and the base apps of this database.
    fn new(socket: PacketSocket, encryption_key: Option<Arc<RsaPrivateKey>>, database: WotDatabase) -> CliResult<Self> {

        let mut app = login::App::start(socket, Box::new(database.sqlite_database().clone()))
            .map_err(|e| format!("Failed to create the login app: {e}"))?;

        if let Some(encryption_key) = encryption_key {
            app.set_encryption(encryption_key);
        }

        let poll = Poll::new()
            .and_then(|poll| {
                poll.registry().register(&mut app, APP_TOKEN, Interest::READABLE)?;
                Ok(poll)
            })
            .map_err(|e| format!("Failed to wait on the login app: {e}"))?;

        Ok(Self {
            poll,
            poll_events: Events::with_capacity(POLL_EVENTS),
            app,
            login_challenges: HashMap::new(),
        })

    }

    #[instrument(name = "login", skip_all)]
    fn run(mut self) {

        use login::Event;

        info!("Running on: {}", self.app.addr().unwrap());

        if self.app.has_encryption() {
            info!("Enabled encryption");
        }

        loop {

            let Some(event) = self.app.work() else {
                match self.poll.poll(&mut self.poll_events, None) {
                    Err(e) if e.kind() != io::ErrorKind::Interrupted => {
                        error!("Stopped: failed to wait for packets: {e}");
                        return;
                    }
                    _ => {}
                }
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
                    if *self.login_challenges.entry(login.addr).or_default() {
                        self.check_account(login.addr, &login.request.username, &login.request.password);
                    } else {
                        info!(addr = %login.addr, "Sent a login challenge");
                        self.app.answer_login_challenge(login.addr);
                    }
                }
                Event::Challenge(challenge) => {
                    info!(addr = %challenge.addr, "Completed a login challenge");
                    if let Some(completed) = self.login_challenges.get_mut(&challenge.addr) {
                        *completed = true;
                    }
                }
                Event::AccountChecked(checked) => {
                    self.account_checked(checked.addr, checked.account);
                }
            }

        }

    }

    /// Have the account of this client logging in checked, or created, if its name and its
    /// password are allowed. Asterisks only are no password: a client remembering one shows them
    /// in its login form.
    fn check_account(&mut self, addr: SocketAddr, username: &str, password: &str) {

        let name = player_name(username);
        if password.bytes().all(|byte| byte == b'*') {
            self.refuse(addr, LoginError::InvalidPassword);
            return;
        }
        if !is_name_allowed(&name) {
            self.refuse(addr, LoginError::IllegalCharacters);
            return;
        }

        match self.app.check_account(addr, name.clone(), password.to_string()) {
            Ok(true) => info!(%addr, name, "Checking the account of a client"),
            Ok(false) => debug!(%addr, "Ignored a login: its client is already logging in"),
            Err(e) => {
                warn!(%addr, name, "Failed to check an account: {e}");
                self.refuse(addr, LoginError::DatabaseGeneralFailure);
            }
        }

    }

    /// The account of a client is checked: hand the client over to a base app, as its player, or
    /// refuse its login. The base app disconnects the client that the player already has, if any,
    /// whichever base app it is on.
    fn account_checked(&mut self, addr: SocketAddr, account: Result<AccountRecord, AccountError>) {

        let account = match account {
            Ok(account) => account,
            Err(AccountError::WrongPassword) => {
                self.refuse(addr, LoginError::InvalidPassword);
                return;
            }
            Err(AccountError::Failed(e)) => {
                warn!(%addr, "Failed to check an account: {e}");
                self.refuse(addr, LoginError::DatabaseGeneralFailure);
                return;
            }
        };

        if account.id.0 >= ACCOUNT_IDS {
            warn!(%addr, account_id = %account.id, "Refused an account: no entity id left for it");
            self.refuse(addr, LoginError::DatabaseGeneralFailure);
            return;
        }

        let player = Player::new(account.id, &account.name, account.role);
        match self.app.hand_over(addr, &player, login_reply(&account.name)) {
            Ok(Some(base_app)) => {
                info!(%addr, %base_app, name = account.name, account_id = %account.id, "Logged in, handed to a base app");
            }
            Ok(None) => self.refuse(addr, LoginError::NoBaseApp),
            Err(e) => {
                warn!(%addr, account_id = %account.id, "Failed to hand a client over: {e}");
                self.refuse(addr, LoginError::DatabaseNotReady);
            }
        }

    }

    /// Refuse the login of a client, for this reason.
    fn refuse(&mut self, addr: SocketAddr, error: LoginError) {
        info!(%addr, "Refused a login: {error:?}");
        self.app.answer_login_error(addr, error, String::new());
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

/// Whether an account may have this name: of ASCII letters, digits, `_`, `-` and `.`, neither too
/// short nor too long.
fn is_name_allowed(name: &str) -> bool {
    (NAME_LEN_MIN..=NAME_LEN_MAX).contains(&name.len())
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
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

    /// Names are as the game's.
    #[test]
    fn allowed_names() {
        assert!(is_name_allowed("Theo_Rz-2.0"));
        assert!(!is_name_allowed("Th"));
        assert!(!is_name_allowed("Theo Rz"));
        assert!(!is_name_allowed("<b>Theo"));
        assert!(!is_name_allowed(&"a".repeat(25)));
    }

}
