//! What each client knows of all the vehicles of its battle, which its players' panels and its
//! minimap show, see [`Arena`].

use wgtk::app::base::{Component, Ctx, Entity, EntityInit, Registration, SpaceKey, Visibility};
use wgtk::app::entity::{Audience, EntityId, EntityRef, Property};
use wgtk::script::{Bytes, Field, Pickle};
use wgtk::pickle::Value as PickleValue;
use wgtk::app::db::AccountId;
use wgtk::script_dict;

use crate::base::BaseState;

use super::vehicle::PublicVehicleInfo;
use super::avatar::Avatar;
use super::Battle;


/// The `position` of a `vehiclesInfo` entry its client's minimap doesn't show:
/// `ClientArena.NONE_POSITION`.
pub const NONE_POSITION: [i16; 2] = [i16::MIN; 2];


/// A client's arena info, its own only: every vehicle of its battle, in its
/// [`AvatarVehiclesInfo`].
#[derive(Debug)]
pub struct Arena;

impl Entity for Arena {

    type State = BaseState;

    const NAME: &'static str = "AvatarInfo";

    fn register(entity: &mut Registration<Self>) {
        entity
            .property(Self::AVATAR_ID)
            .component::<AvatarVehiclesInfo>();
    }

}

impl Arena {

    /// The avatar it is of.
    pub const AVATAR_ID: Property<Self, EntityId> = Property::new("avatarID");

    /// The arena info of this `avatar`'s client, in its battle's space, with these vehicles.
    pub fn create(
        ctx: &mut Ctx<Battle>,
        space: SpaceKey,
        avatar: EntityRef<Avatar>,
        vehicles: Vec<VehicleInfo>,
    ) -> EntityRef<Self> {

        let arena = ctx.create(Self);
        ctx.set(arena, Self::AVATAR_ID, avatar.entity_id());
        ctx.show_component::<AvatarVehiclesInfo>(arena, Audience::AllClients);
        ctx.set(arena, AvatarVehiclesInfo::VEHICLES_INFO, vehicles);
        ctx.enter_space(arena, space, EntityInit {
            controlled_by: Some(avatar.any()),
            visibility: Visibility::Interest,
            ..EntityInit::default()
        });

        arena

    }

}

/// The arena's vehicles, on its info entity.
#[derive(Debug)]
pub enum AvatarVehiclesInfo {}

impl Component<Arena> for AvatarVehiclesInfo {

    const NAME: &'static str = "AvatarVehiclesInfo";

    fn register(component: &mut Registration<Arena, Self>) {
        component.property(Self::VEHICLES_INFO);
    }

}

impl AvatarVehiclesInfo {
    /// Every vehicle of the arena.
    pub const VEHICLES_INFO: Property<Self, Vec<VehicleInfo>> = Property::new("vehiclesInfo");
}

script_dict! {
    /// `VEHICLES_INFO`: a vehicle of the arena, as every client lists it.
    #[derive(Debug, Clone)]
    pub struct VehicleInfo {
        /// Its entity id.
        pub vehicleID: EntityId,
        /// Whether it is alive.
        pub isAlive: bool,
        /// Its outfit's descriptor.
        pub outfitCD: Bytes,
        /// Its descriptor.
        pub compDescr: Bytes,
        /// The name its player is shown with, if anonymous.
        pub fakeName: String,
        /// Its player's name.
        pub name: String,
        /// Its team.
        pub team: i8,
        /// Whether its player is done loading.
        pub isAvatarReady: bool,
        /// Whether its player hurt its allies too much.
        pub isTeamKiller: bool,
        /// Its player's account id, 0 for a bot.
        pub accountDBID: u64,
        /// Its player's clan's tag.
        pub clanAbbrev: String,
        /// Its player's clan's id, 0 for none.
        pub clanDBID: i64,
        /// The prebattle or platoon it is of, 0 for none.
        pub prebattleID: EntityId,
        /// Whether its player created its prebattle.
        pub isPrebattleCreator: bool,
        /// Whether its player refuses invitations in battle.
        pub forbidInBattleInvitations: bool,
        /// The kind of internet café its player is in, 0 for none.
        pub igrType: i8,
        /// What its player is known by in this battle.
        pub avatarSessionID: String,
        /// The badge shown instead of its own, 0 for none.
        pub overriddenBadge: i8,
        /// The role of its customizable equipment slot, 0 for its own.
        pub customRoleSlotTypeId: i8,
        /// How a bot is shown, 0 as a player.
        pub botDisplayStatus: i8,
        /// How its team's panel shows it.
        pub teamPanelMode: u8,
        /// Its health in full.
        pub maxHealth: i16,
        /// Its elite level.
        pub prestigeLevel: i32,
        /// The mark of its elite level's grade.
        pub prestigeGradeMarkID: i32,
        /// Its field modifications.
        pub vehPostProgression: Vec<i32>,
        /// Its player's personal missions.
        pub personalMissionIDs: Vec<i32>,
        /// Where its player's personal missions are.
        pub personalMissionInfo: Pickle,
        /// What the game's events tell of it.
        pub events: Pickle,
        /// Its player's badges, and suffix badges.
        pub badges: Pickle,
        /// Its player's rank and step in ranked battles.
        pub ranked: Vec<u16>,
        /// Who destroyed it, and how, once destroyed.
        pub deathInfo: Option<DeathInfo>,
        /// Its respawn.
        pub respawnID: u32,
        /// How many it destroyed in a Steel Hunter battle.
        pub stFrags: u32,
        /// How many it destroyed.
        pub frags: i16,
        /// Its player's pet, 0 for none.
        pub activePetID: i32,
        /// How many allies it destroyed.
        pub tkills: i16,
        /// Whether it is hidden from its client.
        pub fogOfWar: u8,
        /// Where it is on the ground plane, in metres, for its client's minimap.
        pub position: [i16; 2],
        /// Changed or set again, its client applies what changed of it.
        pub __generation: u32,
    }
}

/// Its fields set alone, as they change.
impl VehicleInfo {
    /// Whether it is alive.
    pub const IS_ALIVE: Field<Self, bool> = Field::new("isAlive");
    /// Who destroyed it, and how.
    pub const DEATH_INFO: Field<Self, Option<DeathInfo>> = Field::new("deathInfo");
    /// How many it destroyed.
    pub const FRAGS: Field<Self, i16> = Field::new("frags");
    /// Where it is on the ground plane.
    pub const POSITION: Field<Self, [i16; 2]> = Field::new("position");
    /// The version of its entry, which the client shows its changes with.
    pub const GENERATION: Field<Self, u32> = Field::new("__generation");
}

impl VehicleInfo {

    /// The entry of a vehicle of the given id and public info, alive, as in a random battle:
    /// no clan, badges nor missions.
    pub fn new(id: EntityId, public: &PublicVehicleInfo, account_id: AccountId) -> Self {
        Self {
            vehicleID: id,
            isAlive: true,
            outfitCD: public.outfit.clone(),
            compDescr: public.compDescr.clone(),
            fakeName: public.name.clone(),
            name: public.name.clone(),
            team: public.team as i8,
            isAvatarReady: false,
            isTeamKiller: false,
            accountDBID: account_id.0,
            clanAbbrev: String::new(),
            clanDBID: 0,
            prebattleID: public.prebattleID,
            isPrebattleCreator: false,
            forbidInBattleInvitations: false,
            igrType: 0,
            avatarSessionID: id.0.to_string(),
            overriddenBadge: 0,
            customRoleSlotTypeId: 0,
            botDisplayStatus: 0,
            teamPanelMode: 0,
            maxHealth: public.maxHealth as i16,
            prestigeLevel: 0,
            prestigeGradeMarkID: 0,
            vehPostProgression: Vec::new(),
            personalMissionIDs: Vec::new(),
            personalMissionInfo: Pickle(wgtk::pickle!({})),
            events: Pickle(wgtk::pickle!({})),
            // Its badges, and its suffix badges.
            badges: Pickle(PickleValue::Tuple(vec![PickleValue::List(Vec::new()), PickleValue::List(Vec::new())])),
            ranked: vec![0, 0],
            deathInfo: None,
            respawnID: public.respawnID,
            stFrags: public.stFrags,
            frags: 0,
            activePetID: 0,
            tkills: 0,
            fogOfWar: 0,
            // Not on the minimap, see `Vehicle::show_on_minimap`.
            position: NONE_POSITION,
            __generation: 0,
        }
    }

}

script_dict! {
    /// `DEATH_INFO`: who destroyed a vehicle, and how.
    #[derive(Debug, Clone)]
    pub struct DeathInfo {
        /// The vehicle destroyed.
        pub victimID: EntityId,
        /// The vehicle that destroyed it.
        pub killerID: EntityId,
        /// The `ATTACK_REASON` index.
        pub reasonID: i8,
        /// The equipment that destroyed it, 0 for none.
        pub equipmentID: i16,
        /// How many vehicles that equipment destroyed.
        pub numVehiclesAffected: i16,
    }
}
