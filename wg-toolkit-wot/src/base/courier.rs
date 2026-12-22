//! How the base app calls players' accounts, those it hosts and those of the other base
//! apps of its cluster alike, by account id. Each call is encoded once, see
//! [`EncodedCall`], for every account it goes to: made right away on an account here,
//! else sent to the login app, which routes it to the base app hosting the account's
//! client, see [`Message::ClientCall`]:
//!
//! ```text
//!   base app A                    login app              base app B
//!   AccountCourier::call    ->    ClientCall       ->    AccountCourier::deliver
//!                                   account id             made on the account
//!                                   call encoded           of that id, if there
//! ```
//!
//! An account is found by its entity id, given by its account id, see
//! [`account_entity_id`]. A call for a client no longer on its account, in a battle say,
//! is dropped.

use std::io;

use tracing::{debug, warn};

use wgtk::app::entity::{EncodedCall, EntityKey};
use wgtk::link::{LinkStream, Message};
use wgtk::app::base;

use crate::game::schema;

use super::account_entity_id;


/// What calls players' accounts, here and on the other base apps of the cluster, see
/// the module's documentation.
pub struct AccountCourier<'a> {
    /// This base app, hosting the accounts here.
    app: &'a mut base::App,
    /// Its link with the login app, which routes the calls to the other base apps.
    link: &'a LinkStream,
}

impl<'a> AccountCourier<'a> {

    /// The courier of this base app, linked with the login app by this link.
    pub fn new(app: &'a mut base::App, link: &'a LinkStream) -> Self {
        Self { app, link }
    }

    /// The base app, for what its callers do besides calling accounts.
    pub fn app(&mut self) -> &mut base::App {
        self.app
    }

    /// Make a call on the accounts of these account ids, wherever they are, encoding it
    /// once with the given function.
    pub fn call(
        &mut self,
        account_ids: impl IntoIterator<Item = u64>,
        encode: impl FnOnce(&schema::AccountEncoder<'_>) -> io::Result<EncodedCall>,
    ) -> io::Result<()> {

        let call = encode(&self.app.encoder::<schema::Account>()?)?;

        for account_id in account_ids {
            if let Some(account) = self.account(account_id) {
                self.app.call_encoded(account, &call)?;
            } else {
                let message = Message::ClientCall { account_id, data: call.to_bytes() };
                if let Err(e) = self.link.send(&message) {
                    warn!(account_id, "Failed to send a call to an account: {e}");
                }
            }
        }

        Ok(())

    }

    /// The account here of this account id, if any.
    fn account(&self, account_id: u64) -> Option<EntityKey<schema::Account>> {
        let entity = self.app.entity_key(account_entity_id(account_id))?;
        self.app.cast(entity)
    }

    /// Make a call another base app encoded, see [`Self::call`], on the account here of
    /// this account id, dropped if none.
    pub fn deliver(&mut self, account_id: u64, data: &[u8]) -> io::Result<()> {

        let Some(account) = self.account(account_id) else {
            debug!(account_id, "Ignored a call to an account not here");
            return Ok(());
        };

        self.app.call_encoded(account, &EncodedCall::from_bytes(data)?)

    }

}
