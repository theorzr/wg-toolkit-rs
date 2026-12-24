//! How the base app reaches players' accounts, those it hosts and those of the other
//! base apps of its cluster alike, by account id. A call of a client's method is encoded once,
//! see [`EncodedCall`], for every account it goes to. It is made right away on an account
//! here, and otherwise sent to the base app hosting the account's client, see
//! [`App::call_account`]:
//!
//! ```text
//!   base app A                                 base app B
//!   AccountCourier::call    ->    account id    ->    AccountCourier::deliver
//!                                 AccountCluster        made on the account
//!                                                       of that id, if there
//! ```
//!
//! What only the base app of the account can handle, such as a stream for its client, is
//! told it the same way, see [`schema::AccountCluster`]. A base app tells itself so too, for
//! an account here, and handles it as one from another.
//!
//! An account is found by its entity id, given by its account id, see
//! [`account_entity_id`]. A call for a client no longer on its account, in a battle say,
//! is dropped.
//!
//! [`App::call_account`]: wgtk::app::base::App::call_account

use std::io;

use tracing::{debug, warn};

use wgtk::app::entity::{EncodedCall, EntityKey};
use wgtk::db::AccountId;
use wgtk::app::base;

use crate::game::schema;

use super::account_entity_id;


/// What calls players' accounts, here and on the other base apps of the cluster, see
/// the module's documentation.
pub struct AccountCourier<'a> {
    /// This base app, hosting the accounts here.
    app: &'a mut base::App,
}

impl<'a> AccountCourier<'a> {

    /// The courier of this base app.
    pub fn new(app: &'a mut base::App) -> Self {
        Self { app }
    }

    /// The base app, for what its callers do besides calling accounts.
    pub fn app(&mut self) -> &mut base::App {
        self.app
    }

    /// Make a call on the accounts of these account ids, wherever they are, encoding it
    /// once with the given function.
    pub fn call(
        &mut self,
        account_ids: impl IntoIterator<Item = AccountId>,
        encode: impl FnOnce(&schema::AccountEncoder<'_>) -> io::Result<EncodedCall>,
    ) -> io::Result<()> {

        let call = encode(&self.app.encoder::<schema::Account>()?)?;

        for account_id in account_ids {
            if let Some(account) = self.account(account_id) {
                self.app.call_encoded(account, &call)?;
            } else {
                self.tell(account_id, schema::AccountCluster::Call { call: call.clone() });
            }
        }

        Ok(())

    }

    /// The account here of this account id, if any.
    fn account(&self, account_id: AccountId) -> Option<EntityKey<schema::Account>> {
        let entity = self.app.entity_key(account_entity_id(account_id))?;
        self.app.cast(entity)
    }

    /// Call the base app of the account of this account id, maybe this one, which handles it
    /// later then.
    pub fn tell(&mut self, account_id: AccountId, call: schema::AccountCluster) {
        if let Err(e) = self.app.call_account(account_id, &call) {
            warn!(%account_id, "Failed to call an account: {e}");
        }
    }

    /// Make a call another base app encoded, see [`Self::call`], on the account here of
    /// this account id, dropped if none.
    pub fn deliver(&mut self, account_id: AccountId, call: &EncodedCall) -> io::Result<()> {

        let Some(account) = self.account(account_id) else {
            debug!(%account_id, "Ignored a call to an account not here");
            return Ok(());
        };

        self.app.call_encoded(account, call)

    }

}
