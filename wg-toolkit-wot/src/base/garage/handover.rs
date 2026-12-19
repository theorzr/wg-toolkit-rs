//! What a base app hands over of an account it places on another base app, so that the
//! other takes the account over without the client creating it again: the client,
//! switched without resetting its entities, keeps its account and its garage's screens.

use std::io;

use wgtk::util::io::{WgReadExt, WgWriteExt};
use wgtk::app::entity::EntityId;


/// An account handed over to another base app, see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountHandover {
    /// The account's entity id, which the client keeps.
    entity_id: EntityId,
    /// The revision of the account's data the client has.
    revision: i64,
}

impl AccountHandover {

    pub fn new(entity_id: EntityId, revision: i64) -> Self {
        Self { entity_id, revision }
    }

    /// Read a handover from its bytes, see [`Self::encode`].
    pub fn decode(mut bytes: &[u8]) -> io::Result<Self> {

        let handover = Self {
            entity_id: EntityId(bytes.read_u32()?),
            revision: bytes.read_i64()?,
        };

        if !bytes.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "trailing bytes"));
        }

        Ok(handover)

    }

    /// The handover's bytes, the account's entity id then its revision.
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.write_u32(self.entity_id.0).expect("writing to a vec");
        bytes.write_i64(self.revision).expect("writing to a vec");
        bytes
    }

    /// The account's entity id, which the client keeps.
    pub fn entity_id(&self) -> EntityId {
        self.entity_id
    }

    /// The revision of the account's data the client has.
    pub fn revision(&self) -> i64 {
        self.revision
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn handover_round_trip() {
        let handover = AccountHandover::new(EntityId(0x4000_0007), 12);
        assert_eq!(AccountHandover::decode(&handover.encode()).unwrap(), handover);
        assert!(AccountHandover::decode(&[1, 2, 3]).is_err());
    }

}
