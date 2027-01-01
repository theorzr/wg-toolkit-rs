//! Each team's info entity, see [`TeamInfos`].

use glam::{Vec3, Vec4};

use wgtk::app::base::{Component, Ctx, Entity, EntityInit, Registration, SpaceKey, Visibility};
use wgtk::app::entity::{Audience, EntityId, EntityRef, Property};
use wgtk::script_dict;

use crate::base::BaseState;

use super::avatar::Avatar;
use super::team::Team;
use super::Battle;


/// The info entity of each team of a battle, which only its clients know, see
/// [`TeamInfo`], and the markers of the enemies its laser target designators'
/// shots hit hidden, see [`TargetDesignatorTeamController`].
#[derive(Debug)]
pub struct TeamInfos {
    /// Each team's, by [`Team::index`].
    teams: [TeamInfoEntity; 2],
}

/// A team's info entity, and its markers.
#[derive(Debug)]
struct TeamInfoEntity {
    /// Its entity.
    entity: EntityRef<TeamInfo>,
    /// Whether it has a laser target designator, whose markers its entity then shows.
    designated: bool,
    /// Its markers, each with the game time it ends at.
    markers: Vec<(TargetDesignatorUnspottedMarker, f64)>,
}

impl TeamInfos {

    /// Each team's info entity, in a battle's space, created right away, with its
    /// markers for the teams `designated`, which have a laser target designator.
    pub fn new(ctx: &mut Ctx<Battle>, space: SpaceKey, designated: [bool; 2]) -> Self {
        Self {
            teams: [
                TeamInfoEntity::new(ctx, space, Team::One, designated[0]),
                TeamInfoEntity::new(ctx, space, Team::Two, designated[1]),
            ],
        }
    }

    /// Show a client its team's info entity.
    pub fn show(&self, ctx: &mut Ctx<Battle>, client: EntityRef<Avatar>, team: Team) {
        ctx.show(client, self.teams[team.index()].entity);
    }

    /// Mark for `team` where a shot of its vehicle `creator_id` hit the enemy `target_id`
    /// hidden, at `point` in the world, until game time `until`.
    pub fn mark_unspotted(
        &mut self,
        ctx: &mut Ctx<Battle>,
        team: Team,
        creator_id: EntityId,
        target_id: EntityId,
        point: Vec3,
        until: f64,
    ) {

        let info = &mut self.teams[team.index()];
        if !info.designated {
            return;
        }

        let marker = TargetDesignatorUnspottedMarker {
            creatorID: creator_id,
            targetID: target_id,
            point: point.extend(until as f32),
        };
        info.markers.push((marker, until));
        ctx.set(info.entity, TargetDesignatorTeamController::UNSPOTTED_MARKERS, info.markers());

    }

    /// Remove the markers over at game time `now`.
    pub fn step(&mut self, ctx: &mut Ctx<Battle>, now: f64) {

        for info in &mut self.teams {
            let count = info.markers.len();
            info.markers.retain(|&(_, until)| now < until);
            if info.markers.len() != count {
                ctx.set(info.entity, TargetDesignatorTeamController::UNSPOTTED_MARKERS, info.markers());
            }
        }

    }

}

impl TeamInfoEntity {

    /// A team's info entity, in a battle's space, with its markers if `designated`.
    fn new(ctx: &mut Ctx<Battle>, space: SpaceKey, team: Team, designated: bool) -> Self {

        let entity = ctx.create(TeamInfo);
        ctx.set(entity, TeamInfo::TEAM_ID, team as i32);
        if designated {
            ctx.show_component::<TargetDesignatorTeamController>(entity, Audience::AllClients);
            ctx.set(entity, TargetDesignatorTeamController::UNSPOTTED_MARKERS, Vec::new());
        }
        ctx.enter_space(entity, space, EntityInit { visibility: Visibility::Interest, ..EntityInit::default() });

        Self {
            entity,
            designated,
            markers: Vec::new(),
        }

    }

    /// Its markers as its clients see them.
    fn markers(&self) -> Vec<TargetDesignatorUnspottedMarker> {
        self.markers.iter()
            .map(|(marker, _)| marker.clone())
            .collect()
    }

}

/// A team's info entity, which only its clients know: the client keeps it as its
/// arena's team info, see `ClientArena.registerTeamInfo`.
#[derive(Debug)]
pub struct TeamInfo;

impl Entity for TeamInfo {

    type State = BaseState;

    const NAME: &'static str = "TeamInfo";

    fn register(entity: &mut Registration<Self>) {
        entity
            .property(Self::TEAM_ID)
            .component::<TargetDesignatorTeamController>();
    }

}

impl TeamInfo {
    /// Its team, numbered as `Team` is.
    pub const TEAM_ID: Property<Self, i32> = Property::new("teamID");
}

/// A team's markers of the enemies its laser target designators' shots hit hidden,
/// on its [`TeamInfo`]: its clients show them where they were hit.
#[derive(Debug)]
pub enum TargetDesignatorTeamController {}

impl Component<TeamInfo> for TargetDesignatorTeamController {

    const NAME: &'static str = "TargetDesignatorTeamController";

    fn register(component: &mut Registration<TeamInfo, Self>) {
        component.property(Self::UNSPOTTED_MARKERS);
    }

}

impl TargetDesignatorTeamController {
    /// Its markers, see [`TargetDesignatorUnspottedMarker`].
    pub const UNSPOTTED_MARKERS: Property<Self, Vec<TargetDesignatorUnspottedMarker>> = Property::new("unspottedMarkers");
}

script_dict! {
    /// `TARGET_DESIGNATOR_UNSPOTTED_MARKER`: where a designator's shot hit an enemy
    /// hidden.
    #[derive(Debug, Clone, PartialEq)]
    pub struct TargetDesignatorUnspottedMarker {
        /// The vehicle whose shot hit it.
        pub creatorID: EntityId,
        /// The enemy it hit.
        pub targetID: EntityId,
        /// Where it hit, in the world, then the game time its marker ends at, which the
        /// client doesn't read.
        pub point: Vec4,
    }
}
