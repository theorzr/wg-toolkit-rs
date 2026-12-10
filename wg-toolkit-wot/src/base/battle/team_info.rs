//! Each team's info entity, see [`TeamInfos`].

use std::io;

use glam::Vec3;

use wgtk::app::entity::{Audience, ComponentKey, EntityId, EntityKey};
use wgtk::app::base::{self, ClientKey, EntityInit, SpaceKey, Visibility};

use crate::game::schema;

use super::team::Team;


/// The info entity of each team of a battle, which only its clients know, see
/// [`schema::TeamInfo`], and the markers of the enemies its laser target designators'
/// shots hit hidden, see [`schema::TargetDesignatorTeamController`].
#[derive(Debug)]
pub struct TeamInfos {
    /// Each team's, by [`Team::index`].
    teams: [TeamInfoEntity; 2],
}

/// A team's info entity, and its markers.
#[derive(Debug)]
struct TeamInfoEntity {
    /// Its entity.
    entity: EntityKey<schema::TeamInfo>,
    /// Its markers' component, for a team with a laser target designator.
    designator_markers: Option<ComponentKey<schema::TargetDesignatorTeamController>>,
    /// Its markers, each with the game time it ends at.
    markers: Vec<(schema::TargetDesignatorUnspottedMarker, f64)>,
}

impl TeamInfos {

    /// Each team's info entity, in a battle's space, created right away, with its
    /// markers for the teams `designated`, which have a laser target designator.
    pub fn new(app: &mut base::App, space: SpaceKey, designated: [bool; 2]) -> io::Result<Self> {
        Ok(Self {
            teams: [
                TeamInfoEntity::new(app, space, Team::One, designated[0])?,
                TeamInfoEntity::new(app, space, Team::Two, designated[1])?,
            ],
        })
    }

    /// Show a client its team's info entity.
    pub fn show(&self, app: &mut base::App, client: ClientKey, team: Team) -> io::Result<()> {
        app.show(client, self.teams[team.index()].entity)
    }

    /// Mark for `team` where a shot of its vehicle `creator` hit the enemy `target`
    /// hidden, at `point` in the world, until game time `until`.
    pub fn mark_unspotted(
        &mut self,
        app: &mut base::App,
        team: Team,
        creator: EntityId,
        target: EntityId,
        point: Vec3,
        until: f64,
    ) -> io::Result<()> {

        let info = &mut self.teams[team.index()];
        let Some(component) = info.designator_markers else { return Ok(()) };

        let marker = schema::TargetDesignatorUnspottedMarker {
            creatorID: creator,
            targetID: target,
            point: point.extend(until as f32),
        };
        info.markers.push((marker, until));
        app.component(component)?.set_unspottedMarkers(info.markers())

    }

    /// Remove the markers over at game time `now`.
    pub fn step(&mut self, app: &mut base::App, now: f64) -> io::Result<()> {

        for info in &mut self.teams {
            let Some(component) = info.designator_markers else { continue };
            let count = info.markers.len();
            info.markers.retain(|&(_, until)| now < until);
            if info.markers.len() != count {
                app.component(component)?.set_unspottedMarkers(info.markers())?;
            }
        }

        Ok(())

    }

}

impl TeamInfoEntity {

    /// A team's info entity, in a battle's space, with its markers if `designated`.
    fn new(app: &mut base::App, space: SpaceKey, team: Team, designated: bool) -> io::Result<Self> {

        let entity = app.create_entity::<schema::TeamInfo>(space, EntityInit {
            visibility: Visibility::Interest,
            ..EntityInit::default()
        })?;

        let mut info = app.entity(entity)?;
        info.set_teamID(team as i32)?;
        let designator_markers = if designated {
            let mut markers = info.add_component::<schema::TargetDesignatorTeamController>(Audience::AllClients)?;
            markers.set_unspottedMarkers(Vec::new())?;
            Some(markers.key())
        } else {
            None
        };

        Ok(Self {
            entity,
            designator_markers,
            markers: Vec::new(),
        })

    }

    /// Its markers as its clients see them.
    fn markers(&self) -> Vec<schema::TargetDesignatorUnspottedMarker> {
        self.markers.iter()
            .map(|(marker, _)| marker.clone())
            .collect()
    }

}
