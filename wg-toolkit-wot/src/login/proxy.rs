//! The login proxy, forwarding every client to the real login app.

use std::net::SocketAddrV4;
use std::time::Instant;
use std::sync::Arc;

use rsa::{RsaPrivateKey, RsaPublicKey};
use tracing::{info, instrument, warn};

use wgtk::link::{ClientHost, LinkListener, ManagerLinkEvent, ManagerLinkListener, LINK_POLL};
use wgtk::app::login_proxy::element::LoginError;
use wgtk::app::login_proxy;

use crate::CliResult;


/// The login app of the proxy, forwarding to the real login app and sending its
/// clients to the base proxy.
#[derive(Debug)]
pub struct LoginProxy {
    app: login_proxy::App,
    link_listener: ManagerLinkListener,
}

impl LoginProxy {

    /// The login proxy at this address, sending the clients of the real login app to
    /// the base proxies among these base apps.
    pub fn new(
        addr: SocketAddrV4,
        encryption_key: Option<Arc<RsaPrivateKey>>,
        real_login_app: SocketAddrV4,
        real_encryption_key: Option<Arc<RsaPublicKey>>,
        link_listener: LinkListener,
    ) -> CliResult<Self> {

        let mut app = login_proxy::App::new(addr.into(), real_login_app.into(), real_encryption_key)
            .map_err(|e| format!("Failed to bind login app: {e}"))?;

        if let Some(encryption_key) = encryption_key {
            app.set_encryption(encryption_key);
        }

        Ok(Self {
            app,
            link_listener: ManagerLinkListener::new(link_listener),
        })

    }

    #[instrument(name = "login", skip_all)]
    pub fn run(mut self) {

        use login_proxy::Event;

        info!("Running on: {}", self.app.addr().unwrap());

        loop {

            while let Some(event) = self.link_listener.poll() {

                // A placement is answered already, to the base app placing the client.
                let ManagerLinkEvent::ClientHosted { client, base_app } = event else { continue };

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

            match self.app.poll_until(Instant::now() + LINK_POLL) {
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
                Event::LoginSuccess(success) => {
                    info!(addr = %success.addr, real_base_app = %success.base_app, "Logged in on the real login app, handing the client to a base proxy");
                    self.link_listener.host_client(ClientHost {
                        login_key: success.login_key,
                        addr: success.addr,
                        blowfish_key: success.blowfish_key,
                        name: String::new(),
                        real_base_app: Some(success.base_app),
                        account_id: 0,
                        state: Vec::new(),
                    });
                }
                Event::LoginError(error) => {
                    warn!(addr = %error.addr, data = ?error.data, "Failed to log in on the real login app: {:?}", error.error);
                }
            }

        }

    }

}
