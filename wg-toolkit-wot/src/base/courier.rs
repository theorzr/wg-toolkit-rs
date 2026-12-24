//! How the base app reaches players' accounts, those it hosts and those of the other
//! base apps of its cluster alike, by account id. A call is encoded once, see
//! [`EncodedCall`], for every account it goes to. It is made right away on an account
//! here, and otherwise sent to the hub, which routes it to the base app hosting
//! the account's client, see [`HubLink::call`]:
//!
//! ```text
//!   base app A                    hub                    base app B
//!   AccountCourier::call    ->    Call             ->    AccountCourier::deliver
//!                                   account id             made on the account
//!                                   mail                   of that id, if there
//! ```
//!
//! What a `Call` carries is an [`AccountMail`]: a call, or what only the base app
//! of the account can handle, such as a stream for its client. Those always go through
//! the hub, even to an account here, and come back to the base app as calls do.
//!
//! An account is found by its entity id, given by its account id, see
//! [`account_entity_id`]. A call for a client no longer on its account, in a battle say,
//! is dropped.

use std::io;

use tracing::{debug, warn};

use wgtk::app::entity::{EncodedCall, EntityKey};
use wgtk::hub::{HostedId, HubLink};
use wgtk::app::base;

use crate::game::schema;

use super::{account_entity_id, invalid_data, PendingPlacement};
use super::global::GlobalName;


/// The first byte of an [`AccountMail::Call`]. Our choice.
const MAIL_CALL: u8 = 0;
/// The first byte of an [`AccountMail::Stream`]. Our choice.
const MAIL_STREAM: u8 = 1;
/// The first byte of an [`AccountMail::Joined`]. Our choice.
const MAIL_JOINED: u8 = 2;
/// The first byte of an [`AccountMail::Left`]. Our choice.
const MAIL_LEFT: u8 = 3;
/// The first byte of an [`AccountMail::Fight`]. Our choice.
const MAIL_FIGHT: u8 = 4;
/// The first byte of an [`AccountMail::LoggedInAgain`]. Our choice.
const MAIL_LOGGED_IN_AGAIN: u8 = 5;


/// What calls players' accounts, here and on the other base apps of the cluster, see
/// the module's documentation.
pub struct AccountCourier<'a> {
    /// This base app, hosting the accounts here.
    app: &'a mut base::App,
    /// Its link with the hub, which routes the calls to the other base apps.
    link: &'a mut HubLink<PendingPlacement>,
}

/// What reaches an account of the cluster, as the data of a `Call`: its kind in
/// its first byte, then what it holds.
#[derive(Debug)]
pub enum AccountMail {
    /// A call of one of its methods.
    Call(EncodedCall),
    /// The data answering the account's command request of this id, streamed to its
    /// client.
    Stream {
        /// The request's id.
        request_id: i16,
        /// The data, compressed as the client reads it.
        data: Vec<u8>,
    },
    /// Its player joined the global of this name, see the `global` module.
    Joined(GlobalName),
    /// Its player left the global of this name.
    Left(GlobalName),
    /// Its player fights the battle of this id, placed on a base app, in its vehicle of
    /// this inventory id: the base app of the account switches it there.
    Fight {
        /// The battle's id, see [`GlobalName::Battle`].
        battle: u32,
        /// The inventory id of the vehicle it fights in.
        vehicle_id: i64,
    },
    /// Its player logs in again, from another client, as the login app tells once it checked
    /// its account: the base app of the account kicks the client it has.
    LoggedInAgain,
}

impl<'a> AccountCourier<'a> {

    /// The courier of this base app, linked with the hub by this link.
    pub fn new(app: &'a mut base::App, link: &'a mut HubLink<PendingPlacement>) -> Self {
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
                self.send(account_id, AccountMail::call_bytes(&call));
            }
        }

        Ok(())

    }

    /// The account here of this account id, if any.
    fn account(&self, account_id: u64) -> Option<EntityKey<schema::Account>> {
        let entity = self.app.entity_key(account_entity_id(account_id))?;
        self.app.cast(entity)
    }

    /// Send this mail's bytes to the account of this account id, through the hub.
    fn send(&mut self, account_id: u64, data: Vec<u8>) {
        if let Err(e) = self.link.call(HostedId::Client(account_id), data) {
            warn!(account_id, "Failed to send a mail to an account: {e}");
        }
    }

    /// Send a mail to the account of this account id through the hub, even if
    /// the account is here: the base app hosting it handles it, see the module's
    /// documentation.
    pub fn mail(&mut self, account_id: u64, mail: &AccountMail) {
        self.send(account_id, mail.to_bytes());
    }

    /// Make a call another base app encoded, see [`Self::call`], on the account here of
    /// this account id, dropped if none.
    pub fn deliver(&mut self, account_id: u64, call: &EncodedCall) -> io::Result<()> {

        let Some(account) = self.account(account_id) else {
            debug!(account_id, "Ignored a call to an account not here");
            return Ok(());
        };

        self.app.call_encoded(account, call)

    }

}

impl AccountMail {

    /// Read a mail from the data of a `Call`.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {

        let Some((&kind, rest)) = data.split_first() else {
            return Err(invalid_data("Empty mail to an account"));
        };

        match kind {
            MAIL_CALL => Ok(Self::Call(EncodedCall::from_bytes(rest)?)),
            MAIL_STREAM => {
                let Some((request_id, data)) = rest.split_first_chunk::<2>() else {
                    return Err(invalid_data("Stream mail without its request id"));
                };
                Ok(Self::Stream {
                    request_id: i16::from_le_bytes(*request_id),
                    data: data.to_vec(),
                })
            }
            MAIL_JOINED => Ok(Self::Joined(Self::global_name(rest)?)),
            MAIL_LEFT => Ok(Self::Left(Self::global_name(rest)?)),
            MAIL_FIGHT => {
                let Some((battle, vehicle_id)) = rest.split_first_chunk::<4>() else {
                    return Err(invalid_data("Fight mail without its battle"));
                };
                let Ok(vehicle_id) = <[u8; 8]>::try_from(vehicle_id) else {
                    return Err(invalid_data("Fight mail without its vehicle"));
                };
                Ok(Self::Fight {
                    battle: u32::from_le_bytes(*battle),
                    vehicle_id: i64::from_le_bytes(vehicle_id),
                })
            }
            MAIL_LOGGED_IN_AGAIN => Ok(Self::LoggedInAgain),
            _ => Err(invalid_data("Mail of an unknown kind to an account")),
        }

    }

    /// The global named by a mail, as the hub knows it.
    fn global_name(data: &[u8]) -> io::Result<GlobalName> {
        str::from_utf8(data).ok()
            .and_then(GlobalName::from_hub_name)
            .ok_or_else(|| invalid_data("Mail naming no global of ours"))
    }

    /// Its bytes, as a `Call` carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Call(call) => Self::call_bytes(call),
            Self::Stream { request_id, data } => {
                let mut bytes = vec![MAIL_STREAM];
                bytes.extend_from_slice(&request_id.to_le_bytes());
                bytes.extend_from_slice(data);
                bytes
            }
            Self::Joined(name) => {
                let mut bytes = vec![MAIL_JOINED];
                bytes.extend_from_slice(name.hub_name().as_bytes());
                bytes
            }
            Self::Left(name) => {
                let mut bytes = vec![MAIL_LEFT];
                bytes.extend_from_slice(name.hub_name().as_bytes());
                bytes
            }
            Self::Fight { battle, vehicle_id } => {
                let mut bytes = vec![MAIL_FIGHT];
                bytes.extend_from_slice(&battle.to_le_bytes());
                bytes.extend_from_slice(&vehicle_id.to_le_bytes());
                bytes
            }
            Self::LoggedInAgain => vec![MAIL_LOGGED_IN_AGAIN],
        }
    }

    /// The bytes of a mail of this call, see [`Self::Call`].
    fn call_bytes(call: &EncodedCall) -> Vec<u8> {
        let mut bytes = vec![MAIL_CALL];
        bytes.extend_from_slice(&call.to_bytes());
        bytes
    }

}


#[cfg(test)]
mod tests {

    use wgtk::app::entity::EntityId;

    use super::*;

    /// Each kind of mail reads back as it was written.
    #[test]
    fn mails_round_trip() {

        let stream = AccountMail::Stream { request_id: -3, data: vec![1, 2, 3] };
        let read = AccountMail::from_bytes(&stream.to_bytes()).unwrap();
        assert!(matches!(read, AccountMail::Stream { request_id: -3, data } if data == [1, 2, 3]));

        let joined = AccountMail::Joined(GlobalName::Prebattle(EntityId(7)));
        let read = AccountMail::from_bytes(&joined.to_bytes()).unwrap();
        assert!(matches!(read, AccountMail::Joined(GlobalName::Prebattle(EntityId(7)))));

        let left = AccountMail::from_bytes(&AccountMail::Left(GlobalName::Training).to_bytes()).unwrap();
        assert!(matches!(left, AccountMail::Left(GlobalName::Training)));

        let fight = AccountMail::Fight { battle: 3, vehicle_id: -2 };
        let read = AccountMail::from_bytes(&fight.to_bytes()).unwrap();
        assert!(matches!(read, AccountMail::Fight { battle: 3, vehicle_id: -2 }));
        assert!(AccountMail::from_bytes(&[MAIL_FIGHT, 3, 0, 0, 0]).is_err());

        let again = AccountMail::from_bytes(&AccountMail::LoggedInAgain.to_bytes()).unwrap();
        assert!(matches!(again, AccountMail::LoggedInAgain));

        assert!(AccountMail::from_bytes(&[]).is_err());
        assert!(AccountMail::from_bytes(&[9]).is_err());

    }

}
