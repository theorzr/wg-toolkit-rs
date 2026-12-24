//! The login proxy, forwarding every client to the real login app.

use std::net::SocketAddrV4;
use std::time::Instant;
use std::sync::Arc;
use std::io;

use rsa::{RsaPrivateKey, RsaPublicKey};
use tracing::{error, info, instrument, warn};
use mio::{Events, Interest, Poll, Token};

use wgtk::hub::{ClientState, HostedState, HubLinkEvent};
use wgtk::app::login_proxy::element::LoginError;
use wgtk::net::socket::PacketSocket;
use wgtk::util::load::LoadMeter;
use wgtk::app::login_proxy;

use crate::CliResult;

use super::LoginLink;


/// The token of its app's sockets on its poll. All it waits on is looked at each time it
/// wakes, whichever woke it.
const APP_TOKEN: Token = Token(0);
/// The token of its link with the hub on its poll.
const HUB_TOKEN: Token = Token(1);
/// How many events its poll gives at most each time, the others left for the next. Our
/// choice.
const POLL_EVENTS: usize = 64;

/// The login app of the proxy, forwarding to the real login app and sending its
/// clients to the base proxy.
#[derive(Debug)]
pub struct LoginProxy {
    /// What its loop waits on.
    poll: Poll,
    /// What woke it last, which it doesn't look at.
    poll_events: Events,
    /// The app forwarding the clients.
    app: login_proxy::App,
    /// Its link with the hub, which places its clients.
    link: LoginLink,
    /// How busy it is, as the hub is told.
    load_meter: LoadMeter,
}

impl LoginProxy {

    /// The login proxy, on this socket, the clients of the real login app
    /// placed on the base proxies through this link.
    pub fn new(
        socket: PacketSocket,
        encryption_key: Option<Arc<RsaPrivateKey>>,
        real_login_app: SocketAddrV4,
        real_encryption_key: Option<Arc<RsaPublicKey>>,
        mut link: LoginLink,
    ) -> CliResult<Self> {

        let mut app = login_proxy::App::new(socket, real_login_app.into(), real_encryption_key);

        let poll = Poll::new()
            .and_then(|poll| {
                poll.registry().register(&mut app, APP_TOKEN, Interest::READABLE)?;
                poll.registry().register(&mut link, HUB_TOKEN, Interest::READABLE)?;
                Ok(poll)
            })
            .map_err(|e| format!("Failed to wait on the login proxy and its link: {e}"))?;

        if let Some(encryption_key) = encryption_key {
            app.set_encryption(encryption_key);
        }

        Ok(Self {
            poll,
            poll_events: Events::with_capacity(POLL_EVENTS),
            app,
            link,
            load_meter: LoadMeter::new(),
        })

    }

    #[instrument(name = "login", skip_all)]
    pub fn run(mut self) {

        use login_proxy::Event;

        info!("Running on: {}", self.app.addr().unwrap());

        let mut work_start = Instant::now();

        loop {

            while let Some(event) = self.link.next_event() {

                let HubLinkEvent::Placed { pending: client, base_app, .. } = event else { continue };

                let addr = client.addr;
                match base_app {
                    // Return the base proxy's address instead of the real one!
                    Some(base_app) => {
                        info!(%addr, %base_app, "Logged in, handed to a base proxy");
                        self.app.answer_login_success(addr, base_app);
                    }
                    None => {
                        warn!(%addr, "Refused a login: no base proxy to hand the client to");
                        self.app.answer_login_error(addr, LoginError::NoBaseApp, String::new());
                    }
                }

            }

            self.link.tell_status(self.link.placing_count() as u32, self.load_meter.load());

            let Some(event) = self.app.next_event() else {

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
                Event::LoginSuccess(success) => {
                    info!(addr = %success.addr, real_base_app = %success.base_app, "Logged in on the real login app, handing the client to a base proxy");
                    let client = ClientState {
                        login_key: success.login_key,
                        addr: success.addr,
                        blowfish_key: success.blowfish_key,
                        name: String::new(),
                        real_base_app: Some(success.base_app),
                        account_id: 0,
                        app_state: Vec::new(),
                    };
                    self.link.place(HostedState::Client(client.clone()), None, client);
                }
                Event::LoginError(error) => {
                    warn!(addr = %error.addr, data = ?error.data, "Failed to log in on the real login app: {:?}", error.error);
                }
            }

        }

    }

}
