//! What a base app hands over of a client it moves to another, or to itself, see
//! [`ClientHandover`]: its player, its settings, its garage, the globals it is in, and the
//! battle it goes to fight, if any. The login app hands over a client logging in the same
//! way, in its `ClientState`, only its player, its settings and its garage.

use wgtk::struct_codec;

use super::garage::setting::ClientSettings;
use super::garage::account::Garage;
use super::garage::player::Player;
use super::global::GlobalName;


struct_codec! {
    /// A client handed over by its base app, the state it is moved with, see [`App::move_client`].
    ///
    /// [`App::move_client`]: wgtk::app::base::App::move_client
    #[derive(Debug)]
    pub struct ClientHandover {
        /// Its player.
        player: Player,
        /// Its settings.
        settings: ClientSettings,
        /// Its garage.
        garage: Garage,
        /// The globals it is in, as its base app knew them.
        globals_joined: Vec<GlobalName>,
        /// The battle it fights, none for one going to its account.
        fighter: Option<BattleFighter>,
        /// What it is told once on its account, why it is back there say.
        notice: Option<String>,
    }
}

struct_codec! {
    /// A client fighting a battle, on the base app hosting it.
    #[derive(Debug, Clone, Copy)]
    pub struct BattleFighter {
        /// The battle's id, see [`GlobalName::Battle`].
        battle: u32,
        /// The inventory id of the vehicle it fights in, on every base app the same.
        vehicle_id: i64,
    }
}

impl ClientHandover {

    /// A client of this player, with these settings and this garage, in these globals, fighting this battle if any, told this
    /// notice if any once on its account.
    pub fn new(
        player: Player,
        settings: ClientSettings,
        garage: Garage,
        globals_joined: Vec<GlobalName>,
        fighter: Option<BattleFighter>,
        notice: Option<String>,
    ) -> Self {
        Self {
            player,
            settings,
            garage,
            globals_joined,
            fighter,
            notice,
        }
    }

    /// A client of this player, with these settings and this garage, just logged in.
    pub fn logged_in(player: Player, settings: ClientSettings, garage: Garage) -> Self {
        Self::new(player, settings, garage, Vec::new(), None, None)
    }

    /// Its player.
    pub fn player(&self) -> &Player {
        &self.player
    }

    /// Its settings.
    pub fn settings(&self) -> &ClientSettings {
        &self.settings
    }

    /// Its garage.
    pub fn garage(&self) -> &Garage {
        &self.garage
    }

    /// The globals it is in.
    pub fn globals_joined(&self) -> &[GlobalName] {
        &self.globals_joined
    }

    /// The battle it fights, if any.
    pub fn fighter(&self) -> Option<BattleFighter> {
        self.fighter
    }

    /// What it is told once on its account, if anything.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

}

impl BattleFighter {

    /// A fighter of the battle of this id, in its vehicle of this inventory id.
    pub fn new(battle: u32, vehicle_id: i64) -> Self {
        Self { battle, vehicle_id }
    }

    /// The battle's id.
    pub fn battle(&self) -> u32 {
        self.battle
    }

    /// The inventory id of its vehicle.
    pub fn vehicle_id(&self) -> i64 {
        self.vehicle_id
    }

}


#[cfg(test)]
mod tests {

    use std::collections::BTreeMap;

    use wgtk::net::codec::SimpleCodec;
    use wgtk::db::AccountId;

    use crate::base::garage::account::{DeliveredVehicle, Money};
    use crate::base::garage::role::PlayerRole;

    use super::*;

    /// A hand-over reads back as it was written.
    #[test]
    fn handovers_round_trip() {

        let mut garage = Garage::default();
        let delivered = DeliveredVehicle::sample(4);
        garage.depot_shells.insert(delivered.vehicle.shells[0].0, 30);
        garage.buy(delivered, Money::default());

        let handover = ClientHandover::new(
            Player::new(AccountId(7), "Player", PlayerRole::Dev),
            ClientSettings::new(BTreeMap::from([(59, -7)])),
            garage,
            vec![GlobalName::Battle(3)],
            Some(BattleFighter::new(3, 12)),
            Some("Back".to_string()),
        );

        let mut data = Vec::new();
        handover.write(&mut data).unwrap();
        let read = ClientHandover::read(&mut &data[..]).unwrap();
        assert_eq!(read.player().id, AccountId(7));
        assert_eq!(read.player().role, PlayerRole::Dev);
        assert_eq!(read.settings(), handover.settings());
        assert_eq!(read.garage(), handover.garage());
        assert_eq!(read.globals_joined(), [GlobalName::Battle(3)]);
        assert_eq!(read.fighter().map(|fighter| fighter.vehicle_id()), Some(12));
        assert_eq!(read.notice(), Some("Back"));

    }

}
