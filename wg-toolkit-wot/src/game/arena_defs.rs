//! Arena definitions, read from the game's `scripts/arena_defs`: `_list_.xml` gives each
//! map's geometry id and name, `<name>.xml` its definition. Only maps with standard
//! battles are read, see [`ArenaTypeDef::load_all`].

use std::io;

use glam::Vec2;

use wgtk::res::fs::ResFilesystem;
use wgtk::pxml::Element;

use super::item_defs::{invalid, read_xml};


/// The gameplay type of standard battles, capture the flag.
pub const STANDARD_GAMEPLAY: &str = "ctf";


/// A map, with what standard battles on it need, as the game defines it.
#[derive(Debug, Clone)]
pub struct ArenaTypeDef {
    /// Its name, `08_ruinberg` say.
    pub name: String,
    /// The arena type id of its standard battles: its geometry id, in the low 16 bits,
    /// with the `ctf` gameplay's, 0, in the high ones.
    pub type_id: i32,
    /// Its geometry's resource path, `spaces/08_ruinberg` say.
    pub geometry: String,
    /// Its playable area, on the ground plane: its bottom left and upper right corners.
    pub bounds: (Vec2, Vec2),
    /// Where each team spawns in standard battles, on the ground plane: its spawn point
    /// if the map has one, else its base.
    pub spawns: [Spawn; 2],
    /// Whether battles are on it only when asked for by name, `explicitRequestOnly`: the
    /// game's event maps, which its client doesn't offer for training rooms either.
    pub explicit_request_only: bool,
}

/// Where a team spawns.
#[derive(Debug, Clone, Copy)]
pub enum Spawn {
    Point(Vec2),
    Base(Vec2),
}

impl ArenaTypeDef {

    /// Load every map of the arena list with standard battles, in its order: those whose
    /// definition lists the [`STANDARD_GAMEPLAY`], with each team's spawn.
    pub fn load_all(fs: &ResFilesystem) -> io::Result<Vec<Self>> {

        let list = read_xml(fs, "scripts/arena_defs/_list_.xml")?;
        let mut map_defs = Vec::new();
        for map in list.iter_children("map").filter_map(|map| map.as_element()) {

            // A hangar's has no geometry id, nor any battle.
            let name = map.get_child_string("name")
                .ok_or_else(|| invalid("a map of the arena list has no name".to_string()))?;
            let Some(geometry_id) = map.get_child_integer("id") else { continue };

            if let Some(map_def) = Self::read(fs, name, geometry_id)? {
                map_defs.push(map_def);
            }

        }

        Ok(map_defs)

    }

    /// Read a map's definition, of this geometry id, if it has standard battles, with
    /// each team's spawn.
    fn read(fs: &ResFilesystem, name: &str, geometry_id: i64) -> io::Result<Option<Self>> {

        let def = read_xml(fs, &format!("scripts/arena_defs/{name}.xml"))?;
        let standard = def.get_child_element("gameplayTypes")
            .and_then(|gameplays| gameplays.get_child_element(STANDARD_GAMEPLAY));
        if standard.is_none() {
            return Ok(None);
        }

        let geometry = def.get_child_string("geometry")
            .ok_or_else(|| invalid(format!("map {name} has no geometry")))?;
        let bounds = read_bounds(&def, name)?;

        let Some(first_spawn) = read_spawn(&def, "team1") else { return Ok(None) };
        let Some(second_spawn) = read_spawn(&def, "team2") else { return Ok(None) };
        let spawns = [first_spawn, second_spawn];

        // Not set, it is false, as the game's `_default_.xml` has it.
        let explicit_request_only = def.get_child_boolean("explicitRequestOnly").unwrap_or(false);

        Ok(Some(Self {
            name: name.to_string(),
            type_id: geometry_id as i32,
            geometry: geometry.to_string(),
            bounds,
            spawns,
            explicit_request_only,
        }))

    }

}

/// A map's playable area from its definition, as [`ArenaTypeDef::bounds`] gives it:
/// every map has one, those without standard battles too, story mode's say.
pub fn read_bounds(def: &Element, name: &str) -> io::Result<(Vec2, Vec2)> {
    let corner = |key| def.get_child_value_at(&["boundingBox", key]).and_then(|value| value.as_vec2())
        .ok_or_else(|| invalid(format!("map {name} has no bounding box")));
    Ok((corner("bottomLeft")?, corner("upperRight")?))
}

/// Where a team spawns in a map's standard battles, from its definition, as
/// [`ArenaTypeDef::spawns`] gives it, `team1` or `team2`: its spawn point, else its
/// first base, `position1` or `position2` as the map numbers it; none on an event map
/// that has neither.
fn read_spawn(def: &Element, team: &str) -> Option<Spawn> {

    let point = def.get_child_value_at(&["gameplayTypes", STANDARD_GAMEPLAY, "teamSpawnPoints", team, "position"])
        .and_then(|value| value.as_vec2());
    let base = def.get_child_element("gameplayTypes")
        .and_then(|gameplays| gameplays.get_child_element(STANDARD_GAMEPLAY))
        .and_then(|standard| standard.get_child_element("teamBasePositions"))
        .and_then(|bases| bases.get_child_element(team))
        .and_then(|positions| {
            positions.iter_children_all()
                .filter(|(key, _)| key.starts_with("position"))
                .find_map(|(_, value)| value.as_vec2())
        });

    point.map(Spawn::Point).or_else(|| base.map(Spawn::Base))

}
