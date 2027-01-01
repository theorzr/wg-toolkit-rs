//! The random queue: the players of the cluster waiting for a random battle, whichever base app
//! they are on, see [`RandomQueue`]. It is a global entity, on the least loaded base app when it is
//! first called. It launches each battle once full, or once its first player has waited long enough
//! and enough players are there, see [`RandomQueueOptions`]:
//!
//! ```text
//!   Account                          RandomQueue                     Battle
//!   ctx.call(queue, ENTER)      ->   enter, with its vehicle
//!   shows its player in it      <-   ctx.call(account, QUEUE_JOINED)
//!                                    launch_due_battle, once due:
//!                                      ctx.create_anywhere(…)    ->  load, then from_data, with
//!   watches it                  <-     ctx.call(account, BATTLE_CREATED)   its players' vehicles
//!   its client goes to it       <-                                    AVATAR_READY
//! ```
//!
//! It watches the accounts of its players, which are out of it once gone. The players of a battle
//! it launched are out of it too: they watch that battle themselves.
//!
//! It ends as its base app drains: the players in it watch it, and enter the new one, made on another base app as the first
//! of them does. Their wait then starts again.

use std::time::{Duration, Instant};
use std::io;

use rand::seq::SliceRandom;
use tracing::info;

use wgtk::app::entity::{ClusterMethod, EntityRef, Method};
use wgtk::app::base::{Ctx, Entity, Registration};
use wgtk::pickle::Value as PickleValue;
use wgtk::script::Pickle;

use crate::res::arena_def::{ArenaGameplay, ArenaTypeDef};
use crate::res::item_def::VehicleClass;

use super::battle::lineup::{LineupData, LineupPlayerData};
use super::battle::kind::{ArenaBonusType, ArenaGuiType};
use super::battle::{Battle, BattleData, Team};
use super::garage::account::CrewedVehicle;
use super::{pickle_dict, BaseState};
use super::garage::player::Player;
use super::account::Account;


/// The queue of random battles, as the client's `QUEUE_TYPE.RANDOMS`.
pub const RANDOM_QUEUE_TYPE: u8 = 1;


/// When the random queue starts battles, how big and where, as the server is launched with.
#[derive(Debug)]
pub struct RandomQueueOptions {
    /// How long its first player waits for a battle to fill.
    pub wait: Duration,
    /// How many players a battle needs to start.
    pub min_players: usize,
    /// How many players a battle has at most, starting at once then.
    pub max_players: usize,
    /// The maps its battles are drawn among.
    pub map_defs: Vec<ArenaTypeDef>,
}

/// The random battle queue, see the module's documentation.
#[derive(Debug, Default)]
pub struct RandomQueue {
    /// The players in it, the first to enter it first.
    players: Vec<QueuedPlayer>,
}

/// A player in the queue.
#[derive(Debug)]
struct QueuedPlayer {
    /// The player's account.
    account: EntityRef<Account>,
    /// Who it is.
    player: Player,
    /// The vehicle it is to fight in.
    vehicle: CrewedVehicle,
    /// The class of that vehicle.
    vehicle_class: VehicleClass,
    /// Since when it waits for a battle.
    waiting_since: Instant,
}

impl Entity for RandomQueue {

    type State = BaseState;

    const NAME: &'static str = "RandomQueue";

    fn register(entity: &mut Registration<Self>) {
        entity
            .global(|_: &mut Ctx<Self>| Self::default())
            .on_drain(|_: &mut Self, ctx: &mut Ctx<Self>| ctx.destroy(ctx.me()))
            .on_tick(Self::launch_due_battle)
            .on_gone(Self::account_gone)
            .on(Self::ENTER, Self::enter)
            .on(Self::LEAVE, Self::leave)
            .on(Self::INFO, Self::tell_info);
    }

}

impl RandomQueue {

    /// The player of this account enters it, to fight in this vehicle of its, of this class. In it
    /// already, it enters it again, last.
    pub const ENTER: ClusterMethod<Self, (EntityRef<Account>, Player, CrewedVehicle, VehicleClass)> = Method::cluster("enter");
    /// The player of this account leaves it. It is told that it left whether it was in it or not, so
    /// that its client shows it out.
    pub const LEAVE: ClusterMethod<Self, (EntityRef<Account>,)> = Method::cluster("leave");
    /// The player of this account asks who is in it.
    pub const INFO: ClusterMethod<Self, (EntityRef<Account>,)> = Method::cluster("info");

    /// Launch the next battle due, if any, see [`Self::is_battle_due`], on the least loaded base app:
    /// one a tick, those left waiting getting theirs the next ones.
    fn launch_due_battle(&mut self, ctx: &mut Ctx<Self>) -> io::Result<()> {

        let options = &ctx.state().random_queue_options;
        if !self.is_battle_due(options) {
            return Ok(());
        }

        let map_def = options.map_defs.choose(&mut rand::thread_rng())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no map for random battles"))?;

        let players = self.take_fighters(options);
        let accounts = players.iter().map(|player| player.account).collect::<Vec<_>>();
        let battle = ctx.create_anywhere::<Battle>(BattleData {
            arena_type_id: map_def.type_id,
            gameplay: ArenaGameplay::Ctf,
            lineup: Self::lineup(players),
            bonus_type: ArenaBonusType::Regular,
            gui_type: ArenaGuiType::Random,
            prebattle: None,
        });

        info!(%battle, players = accounts.len(), "Launched a battle on {}", map_def.name);
        for account in accounts {
            ctx.unwatch(account);
            ctx.call(account, Account::BATTLE_CREATED, (battle,));
        }

        Ok(())

    }

    /// Whether a battle is to start for its first players: enough for a full one, or for one to start,
    /// the first having waited long enough.
    fn is_battle_due(&self, options: &RandomQueueOptions) -> bool {
        let waited = self.players.first().is_some_and(|first| first.waiting_since.elapsed() >= options.wait);
        self.players.len() >= options.max_players || (waited && self.players.len() >= options.min_players)
    }

    /// Take out its first players, as many as a battle has at most.
    fn take_fighters(&mut self, options: &RandomQueueOptions) -> Vec<QueuedPlayer> {
        let count = self.players.len().min(options.max_players);
        self.players.drain(..count).collect()
    }

    /// The lineup of the battle of these players: on either team in turn, with no bots.
    fn lineup(players: Vec<QueuedPlayer>) -> LineupData {

        let players = players.into_iter()
            .zip(Team::ALL.into_iter().cycle())
            .map(|(player, team)| LineupPlayerData {
                account: player.account,
                player: player.player,
                team,
                vehicle: player.vehicle,
            })
            .collect();

        LineupData { players, bots: Vec::new() }

    }

    /// The account of one of its players is gone.
    fn account_gone(&mut self, _ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        self.remove_player(account);
        info!(%account, queued = self.players.len(), "Dequeued a player gone");
    }

    fn enter(
        &mut self,
        ctx: &mut Ctx<Self>,
        account: EntityRef<Account>,
        player: Player,
        vehicle: CrewedVehicle,
        vehicle_class: VehicleClass,
    ) {
        self.add_player(account, player, vehicle, vehicle_class);
        info!(%account, ?vehicle_class, queued = self.players.len(), "Enqueued a player");
        ctx.watch(account);
        ctx.call(account, Account::QUEUE_JOINED, ());
    }

    /// This player enters it, last.
    fn add_player(&mut self, account: EntityRef<Account>, player: Player, vehicle: CrewedVehicle, vehicle_class: VehicleClass) {
        self.remove_player(account);
        self.players.push(QueuedPlayer {
            account,
            player,
            vehicle,
            vehicle_class,
            waiting_since: Instant::now(),
        });
    }

    /// This player leaves it, if in it.
    fn remove_player(&mut self, account: EntityRef<Account>) {
        self.players.retain(|player| player.account != account);
    }

    fn leave(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        self.remove_player(account);
        info!(%account, queued = self.players.len(), "Dequeued a player");
        ctx.unwatch(account);
        ctx.call(account, Account::QUEUE_LEFT, ());
    }

    fn tell_info(&mut self, ctx: &mut Ctx<Self>, account: EntityRef<Account>) {
        ctx.call(account, Account::QUEUE_INFO, (self.class_counts(),));
    }

    /// How many vehicles of each class are in it, by [`VehicleClass`].
    fn class_counts(&self) -> [u32; 5] {
        let mut class_counts = [0; 5];
        for player in &self.players {
            class_counts[player.vehicle_class as usize] += 1;
        }
        class_counts
    }

}

/// What a player's client is told of the queue holding this many vehicles of each class: how many
/// players are in it, and those counts, in the clients' `VEHICLE_CLASSES` order (light, medium,
/// heavy, SPG, AT-SPG). The client's queue window shows the sum of those as its players.
pub fn queue_info(class_counts: [u32; 5]) -> Pickle {
    let players = class_counts.iter().sum::<u32>();
    Pickle(pickle_dict([
        ("classes", PickleValue::List(class_counts.map(|count| PickleValue::I64(count.into())).to_vec())),
        ("players", PickleValue::I64(players.into())),
    ]))
}


#[cfg(test)]
mod tests {

    use wgtk::app::db::{AccountId, AccountPermissions, BaseId};
    use wgtk::app::entity::EntityId;

    use crate::base::garage::account::DeliveredVehicle;

    use super::*;

    /// Battles of two to four players, started without waiting.
    const AT_ONCE: RandomQueueOptions = RandomQueueOptions {
        wait: Duration::ZERO,
        min_players: 2,
        max_players: 4,
        map_defs: Vec::new(),
    };
    /// Battles of two to four players, started after a minute unless full.
    const ONCE_FULL: RandomQueueOptions = RandomQueueOptions {
        wait: Duration::from_secs(60),
        min_players: 2,
        max_players: 4,
        map_defs: Vec::new(),
    };

    /// The account of this entity id.
    fn account(id: u32) -> EntityRef<Account> {
        EntityRef::new(BaseId(1), EntityId(id))
    }

    /// The player of the account of this entity id enters this queue, in a vehicle of this class.
    fn add_player(queue: &mut RandomQueue, id: u32, vehicle_class: VehicleClass) {
        let vehicle = CrewedVehicle {
            vehicle_id: 1,
            vehicle: DeliveredVehicle::sample(i64::from(id)).vehicle,
            crew_descrs: Vec::new(),
        };
        let player = Player::new(AccountId(id.into()), "Player", AccountPermissions::default());
        queue.add_player(account(id), player, vehicle, vehicle_class);
    }

    /// A queue the players of the accounts of these ids entered, in this order.
    fn queue(ids: impl IntoIterator<Item = u32>) -> RandomQueue {
        let mut queue = RandomQueue::default();
        for id in ids {
            add_player(&mut queue, id, VehicleClass::HeavyTank);
        }
        queue
    }

    /// The accounts of the next fighters taken out of this queue.
    fn fighters(queue: &mut RandomQueue) -> Vec<EntityRef<Account>> {
        queue.take_fighters(&AT_ONCE).into_iter().map(|player| player.account).collect()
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
        queue.remove_player(account(2));
        add_player(&mut queue, 1, VehicleClass::MediumTank);

        assert_eq!(fighters(&mut queue), [3, 4, 5, 6].map(account));
        assert!(queue.is_battle_due(&AT_ONCE));
        assert_eq!(fighters(&mut queue), [7, 8, 9, 1].map(account));
        assert!(!queue.is_battle_due(&AT_ONCE));

    }

    /// Its players are on either team in turn, each in the vehicle it entered with.
    #[test]
    fn battle_lineup() {

        let lineup = RandomQueue::lineup(queue(1..=3).players);
        let players = lineup.players.iter()
            .map(|player| (player.account, player.team))
            .collect::<Vec<_>>();

        assert_eq!(players, [(account(1), Team::One), (account(2), Team::Two), (account(3), Team::One)]);
        assert_eq!(lineup.players[1].vehicle.vehicle, DeliveredVehicle::sample(2).vehicle);
        assert!(lineup.bots.is_empty());

    }

    /// How many vehicles of each class are in it, whoever they are of.
    #[test]
    fn counted_classes() {
        let mut queue = queue(1..=3);
        add_player(&mut queue, 3, VehicleClass::LightTank);
        let counts = queue.class_counts();
        assert_eq!(counts[VehicleClass::HeavyTank as usize], 2);
        assert_eq!(counts[VehicleClass::LightTank as usize], 1);
    }

}
