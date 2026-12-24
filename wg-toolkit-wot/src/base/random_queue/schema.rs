//! What the base apps tell each other of the `random_queue` global, see
//! [`entity_schema!`].

use wgtk::{entity_schema, __struct_simple_codec};
use wgtk::db::AccountId;

use crate::game::item_def::VehicleClass;


entity_schema! {
    pub RandomQueue {
        cluster {
            /// A player enters the queue.
            fn enqueue(
                /// The player's account id.
                account_id: AccountId,
                /// The inventory id of the vehicle it is to fight in.
                vehicle_id: i64,
                /// The class of that vehicle.
                vehicle_class: VehicleClass,
            );
            /// A player leaves the queue. It is told that it left whether it was in it or not,
            /// so that its client shows it out.
            fn dequeue(
                /// The player's account id.
                account_id: AccountId,
            );
            /// A player asks who is in the queue.
            fn info(
                /// The player's account id.
                account_id: AccountId,
            );
            /// The client of a player is gone, and is told nothing.
            fn gone(
                /// The player's account id.
                account_id: AccountId,
            );
            /// The players in it, the first to enter it first.
            players: Vec<QueuedPlayerState>,
        }
    }
}

__struct_simple_codec! {
    /// A player in the queue, moved with it: it then waits as if it just entered it.
    #[derive(Debug)]
    pub struct QueuedPlayerState {
        /// The player's account id.
        pub account_id: AccountId,
        /// The inventory id of the vehicle it is to fight in.
        pub vehicle_id: i64,
        /// The class of that vehicle.
        pub vehicle_class: VehicleClass,
    }
}
