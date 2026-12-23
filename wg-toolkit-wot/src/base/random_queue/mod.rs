//! The `random_queue` global: the players of the cluster waiting for a random battle,
//! whichever base app they are on. What they ask of it goes to it as a
//! [`RandomQueueCall`], through the hub, which hosts it on its least loaded base app at
//! the first call. Once the first player has waited long enough, everyone queued goes
//! into one battle, which the queue has the hub place, and each player's base app is told
//! to switch it there:
//!
//! ```text
//!   player's base app           hub                queue's base app
//!   Enqueue, Dequeue      ->    Call         ->    RandomQueue
//!                                 "random_queue"     places a battle once due
//!   switches the player   <-    Call         <-    AccountMail::Fight
//!   to its battle                 account id
//! ```
//!
//! A battle's players stay in the queue until it is placed, so that they wait for the next
//! one if no base app hosts it, and that one leaving meanwhile isn't sent to it.
//!
//! A draining base app moves the global to another one with its players, whose wait then
//! starts again. If no other one takes it, it keeps it, or drops it once empty, the next
//! call then hosting it again.

mod call;

use std::time::{Duration, Instant};
use std::collections::HashMap;
use std::io;

use serde::{Deserialize, Serialize};

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::Pickle;

use crate::game::item_def::VehicleClass;

use super::{invalid_data, pickle_dict};

pub use call::RandomQueueCall;


/// The queue of random battles, as the client's `QUEUE_TYPE.RANDOMS`.
pub const RANDOM_QUEUE_TYPE: u8 = 1;


/// The random battle queue, on the base app hosting the global, see the module's
/// documentation.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RandomQueue {
    /// The players in it, by account id.
    players: HashMap<u64, QueuedPlayer>,
    /// Since when the first player without a battle waits, none without any.
    #[serde(skip)]
    waiting_since: Option<Instant>,
}

/// A player in the queue.
#[derive(Debug, Serialize, Deserialize)]
struct QueuedPlayer {
    /// The inventory id of the vehicle it is to fight in.
    vehicle_id: i64,
    /// The class of that vehicle.
    vehicle_class: VehicleClass,
    /// The id of its battle while the hub places it, none while it waits for one.
    #[serde(skip)]
    battle: Option<u32>,
}

impl RandomQueue {

    /// Read the global from its state: empty when a call has it hosted, else its players,
    /// moved from the draining base app that hosted it.
    pub fn from_bytes(data: &[u8]) -> io::Result<Self> {

        if data.is_empty() {
            return Ok(Self::default());
        }

        let mut queue = serde_json::from_slice::<Self>(data)
            .map_err(|e| invalid_data(&format!("Invalid random queue state: {e}")))?;

        queue.update_waiting();
        Ok(queue)

    }

    /// Start the wait if a player waits for a battle, unless it has, or else end it.
    fn update_waiting(&mut self) {
        if self.players.values().any(|player| player.battle.is_none()) {
            self.waiting_since.get_or_insert_with(Instant::now);
        } else {
            self.waiting_since = None;
        }
    }

    /// Its bytes, as its global's state.
    pub fn to_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a random queue state is always written")
    }

    /// Whether no player is in it.
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// How many players are in it.
    pub fn len(&self) -> usize {
        self.players.len()
    }

    /// Whether the player of this account id is in it.
    pub fn has_player(&self, account_id: u64) -> bool {
        self.players.contains_key(&account_id)
    }

    /// The player of this account id enters it, to fight in its vehicle of this inventory
    /// id and this class. In it already, it only changes its vehicle.
    pub fn enqueue(&mut self, account_id: u64, vehicle_id: i64, vehicle_class: VehicleClass) {
        self.players.insert(account_id, QueuedPlayer { vehicle_id, vehicle_class, battle: None });
        self.update_waiting();
    }

    /// The player of this account id leaves it, if in it.
    pub fn dequeue(&mut self, account_id: u64) {
        self.players.remove(&account_id);
        self.update_waiting();
    }

    /// Whether its first player has waited this long for a battle.
    pub fn is_battle_due(&self, wait: Duration) -> bool {
        self.waiting_since.is_some_and(|since| since.elapsed() >= wait)
    }

    /// The hub is asked to place the battle of this id, for every player waiting. How
    /// many they are.
    pub fn launch(&mut self, battle: u32) -> usize {

        let mut fighters = 0;
        for player in self.players.values_mut() {
            if player.battle.is_none() {
                player.battle = Some(battle);
                fighters += 1;
            }
        }

        self.update_waiting();
        fighters

    }

    /// The battle of this id is placed: take its players out, each as its account id and
    /// the inventory id of its vehicle.
    pub fn take_fighters(&mut self, battle: u32) -> Vec<(u64, i64)> {
        self.players
            .extract_if(|_, player| player.battle == Some(battle))
            .map(|(account_id, player)| (account_id, player.vehicle_id))
            .collect()
    }

    /// No base app hosts the battle of this id: its players wait for another one.
    pub fn battle_refused(&mut self, battle: u32) {

        for player in self.players.values_mut() {
            if player.battle == Some(battle) {
                player.battle = None;
            }
        }

        self.update_waiting();

    }

    /// What a player sees of it: how many players are in it, and how many vehicles of each
    /// class, in the clients' `VEHICLE_CLASSES` order (light, medium, heavy, SPG, AT-SPG).
    /// The client's queue window shows the sum of those as its players.
    pub fn info(&self) -> Pickle {

        let mut class_counts = [0i64; 5];
        for player in self.players.values() {
            class_counts[player.vehicle_class as usize] += 1;
        }

        Pickle(pickle_dict([
            ("classes", PickleValue::List(class_counts.map(PickleValue::I64).to_vec())),
            ("players", PickleValue::I64(self.players.len() as i64)),
        ]))

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// Everyone waiting goes into a battle once due, but the one leaving before it is
    /// placed, and the one entering meanwhile, who waits for the next.
    #[test]
    fn launched_battle() {

        let mut queue = RandomQueue::default();
        assert!(!queue.is_battle_due(Duration::ZERO));

        queue.enqueue(1, 11, VehicleClass::HeavyTank);
        queue.enqueue(2, 12, VehicleClass::LightTank);
        assert!(queue.is_battle_due(Duration::ZERO));
        assert!(!queue.is_battle_due(Duration::from_secs(60)));

        assert_eq!(queue.launch(5), 2);
        assert!(!queue.is_battle_due(Duration::ZERO));

        queue.dequeue(2);
        queue.enqueue(3, 13, VehicleClass::MediumTank);
        assert_eq!(queue.take_fighters(5), [(1, 11)]);
        assert_eq!(queue.len(), 1);
        assert!(queue.is_battle_due(Duration::ZERO));

        queue.dequeue(3);
        assert!(queue.is_empty());
        assert!(!queue.is_battle_due(Duration::ZERO));

    }

    /// The players of a battle no base app hosts wait again.
    #[test]
    fn refused_battle() {

        let mut queue = RandomQueue::default();
        queue.enqueue(1, 11, VehicleClass::HeavyTank);
        queue.launch(5);
        queue.battle_refused(5);

        assert!(queue.is_battle_due(Duration::ZERO));
        assert!(queue.take_fighters(5).is_empty());
        assert_eq!(queue.launch(6), 1);
        assert_eq!(queue.take_fighters(6), [(1, 11)]);

    }

    /// A queue moved to another base app has the same players, waiting there.
    #[test]
    fn moved_queue() {

        let mut queue = RandomQueue::default();
        queue.enqueue(1, 11, VehicleClass::TankDestroyer);

        let mut moved = RandomQueue::from_bytes(&queue.to_bytes()).unwrap();
        assert!(moved.has_player(1));
        assert!(moved.is_battle_due(Duration::ZERO));
        assert_eq!(moved.launch(5), 1);
        assert_eq!(moved.take_fighters(5), [(1, 11)]);

        assert!(RandomQueue::from_bytes(&[]).unwrap().is_empty());
        assert!(RandomQueue::from_bytes(b"{").is_err());

    }

}
