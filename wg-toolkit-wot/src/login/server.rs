//! The server's login app, logging every client in.

use std::net::SocketAddr;
use std::collections::HashMap;
use std::time::Instant;
use std::sync::Arc;

use serde_json::{json, Value as JsonValue};
use tracing::{debug, info, instrument, warn};
use rsa::rand_core::{OsRng, RngCore};
use rsa::RsaPrivateKey;

use wgtk::link::{AppLinkEvent, ClientState, HostedState, LINK_POLL};
use wgtk::app::login::element::LoginError;
use wgtk::net::socket::PacketSocket;
use wgtk::util::load::LoadMeter;
use wgtk::app::login;

use crate::CliResult;

use super::account::account_id;
use super::LoginLink;


/// What the tokens this server gives start with, its player's name following, see
/// [`login_reply`].
const TOKEN_PREFIX: &str = "wgtk:";
/// What a login that is a player's name, not an e-mail, ends with, the name before it:
/// the client's login form takes e-mails only, and its `wgtk` mod sends a name
/// as `<name>@wgtk.test`.
const NAME_LOGIN_SUFFIX: &str = "@wgtk.test";

#[derive(Debug)]
pub struct LoginThread {
    app: login::App,
    /// Its link with the hub, which places its clients.
    link: LoginLink,
    /// How busy it is, as the hub is told.
    load_meter: LoadMeter,
    login_challenges: HashMap<SocketAddr, bool>,
    /// The name of the players logging in without a username, by token.
    name: String,
}

impl LoginThread {

    /// The login app, on this socket, its clients placed through this link.
    pub fn new(
        socket: PacketSocket,
        encryption_key: Option<Arc<RsaPrivateKey>>,
        link: LoginLink,
        name: &str,
    ) -> CliResult<Self> {

        let mut app = login::App::new(socket)
            .map_err(|e| format!("Failed to create the login app: {e}"))?;

        if let Some(encryption_key) = encryption_key {
            app.set_encryption(encryption_key);
        }

        Ok(Self {
            app,
            link,
            load_meter: LoadMeter::new(),
            login_challenges: HashMap::new(),
            name: name.to_string(),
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

            while let Some(event) = self.link.poll() {

                let AppLinkEvent::Placed { pending: client, base_app } = event else { continue };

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

            self.link.tell_status(self.link.placing_count() as u32, self.load_meter.load());

            let wait_start = Instant::now();
            let event = self.app.poll_until(wait_start + LINK_POLL);
            // The time it has to work ends when it should next look at its links.
            let wait_end = Instant::now();
            let available = (wait_end - work_start).min(LINK_POLL);
            self.load_meter.update(wait_start - work_start, available);
            work_start = wait_end;

            match event {
                Event::Timeout => {}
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

                        // Answered once a base app hosts the client: it knows of the
                        // client before the client knows of it.
                        info!(addr = %login.addr, "Accepted a login, handing the client to a base app");
                        let name = player_name(&login.request.username, &self.name);
                        self.place_client(ClientState {
                            login_key: OsRng.next_u32(),
                            addr: login.addr,
                            blowfish_key: login.request.blowfish_key.clone(),
                            account_id: account_id(&name),
                            name,
                            real_base_app: None,
                            app_state: Vec::new(),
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

    /// Have the hub place this client logging in, unless it already is: clients repeat
    /// their login until answered.
    fn place_client(&mut self, client: ClientState) {

        if self.link.is_placing(|placing| placing.addr == client.addr) {
            debug!(addr = %client.addr, "Ignored a login: its client is being placed");
            return;
        }

        self.link.place(HostedState::Client(client.clone()), None, client);

    }

}

/// The name a client logging in with this username plays as. The client's username is
/// its login's parameters as JSON: a token this server gave says whose it is, see
/// [`login_reply`], else its login, a name if it ends with [`NAME_LOGIN_SUFFIX`], else an
/// e-mail, up to its `@`, else the given one, as a login by the Game Center's token,
/// which gives none. A username not of JSON is taken as a login.
fn player_name(username: &str, default: &str) -> String {

    let login = match serde_json::from_str::<JsonValue>(username) {
        Ok(params) => {
            let ours = params.get("token2")
                .and_then(JsonValue::as_str)
                .and_then(|token| token.strip_prefix(TOKEN_PREFIX))
                .filter(|name| !name.is_empty());
            if let Some(name) = ours {
                return name.to_string();
            }
            params.get("login").and_then(JsonValue::as_str).unwrap_or_default().to_string()
        }
        Err(_) => username.to_string(),
    };

    let name = match login.strip_suffix(NAME_LOGIN_SUFFIX) {
        Some(name) => name.trim(),
        None => login.split('@').next().unwrap_or_default().trim(),
    };
    
    if name.is_empty() {
        default.to_string()
    } else {
        name.to_string()
    }

}

/// What a client logged in as this player is told, as JSON: its name, and a token to log
/// in again with as it switches server from its garage, see [`player_name`]. It is no
/// secret: this server checks no login.
fn login_reply(name: &str) -> String {
    json!({
        "name": name,
        "token2": format!("{TOKEN_PREFIX}{name}"),
    }).to_string()
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn plays_as_its_login_or_its_token() {
        // A login by e-mail and password.
        assert_eq!(player_name(r#"{"login": "theo@example.com", "auth_method": "basic"}"#, "Player"), "theo");
        // A login by name, as the mod sends it.
        assert_eq!(player_name(r#"{"login": "Theo Rz@wgtk.test"}"#, "Player"), "Theo Rz");
        // The Game Center's token, which says no login.
        assert_eq!(player_name(r#"{"login": "", "token2": "518858105:299:267", "auth_method": "token2"}"#, "Player"), "Player");
        // Our own token, given at the last login, see `login_reply`.
        let reply = serde_json::from_str::<JsonValue>(&login_reply("theo")).unwrap();
        let token = reply["token2"].as_str().unwrap();
        assert_eq!(player_name(&json!({"login": "", "token2": token}).to_string(), "Player"), "theo");
        // Not JSON.
        assert_eq!(player_name("theo@example.com", "Player"), "theo");
    }

}
