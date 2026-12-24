//! The `random_queue` global: the players of the cluster waiting for a random battle,
//! whichever base app they are on. What they ask of it goes to it as a
//! [`RandomQueueCluster`], from base app to base app, the least loaded one
//! hosting it at the first call, see [`App::call_global`]. It places each battle once full,
//! or once its first player has waited long enough and enough players are there, see
//! [`RandomQueueOptions`], and each player's base app is told to switch it there, as it is
//! told the answers to its player, see [`App::call_account`]:
//!
//! ```text
//!   player's base app                              queue's base app
//!   Enqueue, Dequeue      ->    call_global  ->    RandomQueue
//!                                 "random_queue"     places a battle once due
//!   switches the player   <-    call_account  <-    AccountCluster::Fight
//!   to its battle                 account id
//! ```
//!
//! A battle's players stay in the queue until it is placed, so that they wait for the next
//! one if no base app hosts it, and that one leaving meanwhile isn't sent to it.
//!
//! A draining base app moves the global to another one with its players, whose wait then
//! starts again. If no other one takes it, it keeps it, or drops it once empty, the next
//! call then hosting it again.
//!
//! [`RandomQueueCluster`]: crate::res::schema::RandomQueueCluster
//! [`App::call_account`]: wgtk::app::base::App::call_account
//! [`App::call_global`]: wgtk::app::base::App::call_global

use std::time::{Duration, Instant};

use wgtk::pickle::Value as PickleValue;
use wgtk::app::entity::Pickle;
use wgtk::db::AccountId;

use crate::res::item_def::VehicleClass;
use crate::res::schema;

use super::pickle_dict;


/// The queue of random battles, as the client's `QUEUE_TYPE.RANDOMS`.
pub const RANDOM_QUEUE_TYPE: u8 = 1;


/// How long after no base app would host a battle the next one is launched. Our choice.
const REFUSED_BATTLE_DELAY: Duration = Duration::from_secs(5);


/// When the random queue starts battles, and how big, as the server is launched with.
#[derive(Debug)]
pub struct RandomQueueOptions {
    /// How long its first player waits for a battle to fill.
    pub wait: Duration,
    /// How many players a battle needs to start.
    pub min_players: usize,
    /// How many players a battle has at most, starting at once then.
    pub max_players: usize,
}

/// The random battle queue, on the base app hosting the global, see the module's
/// documentation.
#[derive(Debug, Default)]
pub struct RandomQueue {
    /// The players in it, the first to enter it first.
    players: Vec<QueuedPlayer>,
    /// When no base app would host its last refused battle, if any was.
    battle_refused_at: Option<Instant>,
}

/// A player in the queue.
#[derive(Debug)]
struct QueuedPlayer {
    /// The player's account id.
    account_id: AccountId,
    /// The inventory id of the vehicle it is to fight in.
    vehicle_id: i64,
    /// The class of that vehicle.
    vehicle_class: VehicleClass,
    /// Since when it waits for a battle.
    waiting_since: Instant,
    /// The id of its battle while its base app is awaited, none while it waits for one.
    battle: Option<u32>,
}

impl RandomQueue {

    /// The queue in this state, moved from the draining base app that hosted it.
    pub fn from_state(state: schema::RandomQueueState) -> Self {
        let mut queue = Self::default();
        for player in state.players {
            queue.enqueue(player.account_id, player.vehicle_id, player.vehicle_class);
        }
        queue
    }

    /// Its state, to move it to another base app.
    pub fn state(&self) -> schema::RandomQueueState {
        schema::RandomQueueState {
            players: self.players.iter()
                .map(|player| schema::QueuedPlayerState {
                    account_id: player.account_id,
                    vehicle_id: player.vehicle_id,
                    vehicle_class: player.vehicle_class,
                })
                .collect(),
        }
    }

    /// Whether no player is in it.
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// How many players are in it.
    pub fn len(&self) -> usize {
        self.players.len()
    }

    /// The account ids of the players in it.
    pub fn player_ids(&self) -> impl Iterator<Item = AccountId> {
        self.players.iter().map(|player| player.account_id)
    }

    /// Whether the player of this account id is in it.
    pub fn has_player(&self, account_id: AccountId) -> bool {
        self.players.iter().any(|player| player.account_id == account_id)
    }

    /// The player of this account id enters it, to fight in its vehicle of this inventory
    /// id and this class. In it already, it enters it again, last.
    pub fn enqueue(&mut self, account_id: AccountId, vehicle_id: i64, vehicle_class: VehicleClass) {
        self.dequeue(account_id);
        self.players.push(QueuedPlayer {
            account_id,
            vehicle_id,
            vehicle_class,
            waiting_since: Instant::now(),
            battle: None,
        });
    }

    /// The player of this account id leaves it, if in it.
    pub fn dequeue(&mut self, account_id: AccountId) {
        self.players.retain(|player| player.account_id != account_id);
    }

    /// Whether a battle is to start for its first players waiting: enough for a full one, or
    /// for one to start, the first having waited long enough. None is for a while after one
    /// was refused, see [`REFUSED_BATTLE_DELAY`].
    pub fn is_battle_due(&self, options: &RandomQueueOptions) -> bool {

        if self.battle_refused_at.is_some_and(|at| at.elapsed() < REFUSED_BATTLE_DELAY) {
            return false;
        }

        let waiting = self.players.iter()
            .filter(|player| player.battle.is_none())
            .count();
        let waited = self.players.iter()
            .find(|player| player.battle.is_none())
            .is_some_and(|first| first.waiting_since.elapsed() >= options.wait);

        waiting >= options.max_players || (waited && waiting >= options.min_players)

    }

    /// The battle of this id is launched, for its first players waiting, as
    /// many as a battle has at most. How many they are.
    pub fn launch(&mut self, battle: u32, options: &RandomQueueOptions) -> usize {
        self.players.iter_mut()
            .filter(|player| player.battle.is_none())
            .take(options.max_players)
            .map(|player| player.battle = Some(battle))
            .count()
    }

    /// The battle of this id is placed: take its players out, each as its account id and
    /// the inventory id of its vehicle.
    pub fn take_fighters(&mut self, battle: u32) -> Vec<(AccountId, i64)> {
        self.players
            .extract_if(.., |player| player.battle == Some(battle))
            .map(|player| (player.account_id, player.vehicle_id))
            .collect()
    }

    /// No base app hosts the battle of this id: its players wait again for another one.
    pub fn battle_refused(&mut self, battle: u32) {
        for player in &mut self.players {
            if player.battle == Some(battle) {
                player.battle = None;
            }
        }
        self.battle_refused_at = Some(Instant::now());
    }

    /// What a player sees of it: how many players are in it, and how many vehicles of each
    /// class, in the clients' `VEHICLE_CLASSES` order (light, medium, heavy, SPG, AT-SPG).
    /// The client's queue window shows the sum of those as its players.
    pub fn info(&self) -> Pickle {

        let mut class_counts = [0i64; 5];
        for player in &self.players {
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

    use wgtk::net::codec::SimpleCodec;

    use super::*;

    /// Battles of two to four players, started without waiting.
    const AT_ONCE: RandomQueueOptions = RandomQueueOptions {
        wait: Duration::ZERO,
        min_players: 2,
        max_players: 4,
    };
    /// Battles of two to four players, started after a minute unless full.
    const ONCE_FULL: RandomQueueOptions = RandomQueueOptions { wait: Duration::from_secs(60), ..AT_ONCE };

    /// A queue the players of these account ids entered, in this order, each in its vehicle
    /// of ten times its account id.
    fn queue(account_ids: impl IntoIterator<Item = u64>) -> RandomQueue {
        let mut queue = RandomQueue::default();
        for account_id in account_ids {
            queue.enqueue(AccountId(account_id), 10 * account_id as i64, VehicleClass::HeavyTank);
        }
        queue
    }

    /// These players of [`queue`], as given for a battle.
    fn fighters<const LEN: usize>(account_ids: [u64; LEN]) -> [(AccountId, i64); LEN] {
        account_ids.map(|account_id| (AccountId(account_id), 10 * account_id as i64))
    }

    /// A battle waits for enough players, however long, then for more unless it is full.
    #[test]
    fn due_battle() {
        assert!(!queue([]).is_battle_due(&AT_ONCE));
        assert!(!queue([1]).is_battle_due(&AT_ONCE));
        assert!(queue([1, 2]).is_battle_due(&AT_ONCE));
        assert!(!queue([1, 2, 3]).is_battle_due(&ONCE_FULL));
        assert!(queue([1, 2, 3, 4]).is_battle_due(&ONCE_FULL));
    }

    /// Too many players for a battle go into several, the first to enter first, those too
    /// few for one waiting.
    #[test]
    fn several_battles() {

        let mut queue = queue(1..=9);
        assert_eq!(queue.launch(5, &AT_ONCE), 4);
        assert!(queue.is_battle_due(&AT_ONCE));
        assert_eq!(queue.launch(6, &AT_ONCE), 4);
        assert!(!queue.is_battle_due(&AT_ONCE));

        assert_eq!(queue.take_fighters(6), fighters([5, 6, 7, 8]));
        assert_eq!(queue.take_fighters(5), fighters([1, 2, 3, 4]));
        assert_eq!(queue.len(), 1);
        assert!(queue.has_player(AccountId(9)));

    }

    /// A player leaving before its battle is placed isn't sent to it, nor one entering
    /// meanwhile, who waits for the next.
    #[test]
    fn left_before_battle() {

        let mut queue = queue([1, 2]);
        queue.launch(5, &AT_ONCE);
        queue.dequeue(AccountId(2));
        queue.enqueue(AccountId(3), 30, VehicleClass::MediumTank);

        assert_eq!(queue.take_fighters(5), fighters([1]));
        assert!(queue.has_player(AccountId(3)));

    }

    /// The players of a battle no base app hosts wait again, for a while.
    #[test]
    fn refused_battle() {

        let mut queue = queue([1, 2]);
        queue.launch(5, &AT_ONCE);
        assert!(!queue.is_battle_due(&AT_ONCE));
        queue.battle_refused(5);

        assert!(queue.take_fighters(5).is_empty());
        assert!(!queue.is_battle_due(&AT_ONCE));

        queue.battle_refused_at = Instant::now().checked_sub(REFUSED_BATTLE_DELAY);
        assert!(queue.is_battle_due(&AT_ONCE));

    }

    /// A queue moved to another base app has the same players, in the same order.
    #[test]
    fn moved_queue() {

        let mut data = Vec::new();
        queue([2, 1]).state().write(&mut data).unwrap();

        let mut moved = RandomQueue::from_state(schema::RandomQueueState::read(&mut &data[..]).unwrap());
        assert!(moved.players.iter().all(|player| player.vehicle_class == VehicleClass::HeavyTank));
        assert_eq!(moved.launch(5, &AT_ONCE), 2);
        assert_eq!(moved.take_fighters(5), fighters([2, 1]));

    }

}
