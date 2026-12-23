//! What the `random_queue` global is sent, as JSON: the calls of the players' base apps,
//! see [`RandomQueueCall`].

use std::io;

use serde::{Deserialize, Serialize};

use crate::game::item_def::VehicleClass;
use crate::base::invalid_data;


/// A call to the `random_queue` global, written as JSON in a `Call`.
#[derive(Debug, Serialize, Deserialize)]
pub enum RandomQueueCall {
    /// The player of this account id enters the queue.
    Enqueue {
        /// The player's account id.
        account_id: u64,
        /// The inventory id of the vehicle it is to fight in.
        vehicle_id: i64,
        /// The class of that vehicle.
        vehicle_class: VehicleClass,
    },
    /// The player of this account id leaves the queue. It is told that it left whether it
    /// was in it or not, so that its client shows it out.
    Dequeue {
        /// The player's account id.
        account_id: u64,
    },
    /// The player of this account id asks who is in the queue.
    Info {
        /// The player's account id.
        account_id: u64,
    },
    /// The client of the player of this account id is gone, and is told nothing.
    Gone {
        /// The player's account id.
        account_id: u64,
    },
}

impl RandomQueueCall {

    /// Read a call from the data of a `Call`.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {
        serde_json::from_slice(data).map_err(|e| invalid_data(&format!("Invalid call to the random queue: {e}")))
    }

    /// Its bytes, as a `Call` carries them.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a random queue call is always written")
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A call reads back as it was written.
    #[test]
    fn calls_round_trip() {
        let call = RandomQueueCall::Enqueue {
            account_id: 7,
            vehicle_id: 12,
            vehicle_class: VehicleClass::Artillery,
        };
        let read = RandomQueueCall::from_bytes(&call.to_bytes()).unwrap();
        assert!(matches!(read, RandomQueueCall::Enqueue {
            account_id: 7,
            vehicle_id: 12,
            vehicle_class: VehicleClass::Artillery,
        }));
    }

}
