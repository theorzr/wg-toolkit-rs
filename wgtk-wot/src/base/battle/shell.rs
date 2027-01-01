//! A battle's shells in flight, flown on each tick against its vehicles where their
//! shooters saw them, what they fly through breaking as they get there; and their
//! tracers, as the clients are shown them.

use wgtk::app::entity::{EntityId, EntityRef};
use wgtk::app::base::Ctx;

use super::ballistics::shot::{Shot, ShotLanding, ShotObstacles, ShotPiece};
use super::ballistics::history::ShotTargetHistory;
use super::vehicle::Vehicle;
use super::avatar::Avatar;
use super::Battle;


/// `INVALID_EFFECT_INDEX`: no prefab effects for a shot, the client then only playing
/// its legacy shot effects.
pub const NO_PREFAB_EFFECTS: u8 = 255;

/// The gun index of `showShooting` for all of a vehicle's barrels at once, as
/// `ShowShootingMultiGun._SHOT_ALL_GUNS`.
const ALL_GUNS: i8 = -1;

/// The shells in flight of a battle, see the module's documentation.
#[derive(Debug, Default)]
pub struct Shells {
    /// Each shell, with the game time it started flying at and who fired it.
    flying: Vec<(f64, EntityId, Shot)>,
}

impl Shells {

    /// A shell fired by `shooter_id` at game time `fired`, or ricocheting then: it flies
    /// until it lands, see [`Self::step`].
    pub fn fly(&mut self, fired: f64, shooter_id: EntityId, shot: Shot) {
        self.flying.push((fired, shooter_id, shot));
    }

    /// Fly the shells on until game time `now`, see [`Shot::fly`], against the vehicles
    /// as their shooters saw them: what they flew through since, each with the yaw its
    /// shell went, and those that landed, each with the game time it landed at, who fired
    /// it, and what it landed on.
    pub fn step(
        &mut self,
        now: f64,
        obstacles: ShotObstacles,
        history: &ShotTargetHistory,
    ) -> (Vec<(ShotPiece, f32)>, Vec<(f64, EntityId, Shot, ShotLanding)>) {

        let mut through = Vec::new();
        let mut landed = Vec::new();
        let mut index = 0;

        while index < self.flying.len() {

            let (fired, shooter_id, shot) = &mut self.flying[index];
            let crossed = shot.through.len();
            let landing = shot.fly((now - *fired) as f32, *fired, Some(obstacles), history, *shooter_id);

            let yaw = shot.start_velocity.x.atan2(shot.start_velocity.z);
            through.extend(shot.through[crossed..].iter().map(|&piece| (piece, yaw)));

            if let Some(landing) = landing {
                let (fired, shooter_id, shot) = self.flying.swap_remove(index);
                landed.push((fired + f64::from(shot.flight_time), shooter_id, shot, landing));
            } else {
                index += 1;
            }

        }

        (through, landed)

    }

}

/// Show a shot to the players of these avatars: its tracer, and the gun firing on the
/// shooter.
pub fn show_shot(ctx: &mut Ctx<Battle>, avatars: &[EntityRef<Avatar>], shooter: EntityRef<Vehicle>, shot: &Shot) {
    show_tracer(ctx, avatars, shooter.entity_id(), shot, false);
    // Its whole burst from its barrel, on its first shell, or both barrels of a volley.
    let guns = if shot.volley { ALL_GUNS } else { shot.barrel as i8 };
    match shot.burst {
        Some(burst) => ctx.call(shooter, Vehicle::SHOW_SHOOTING, (burst.min(u8::MAX.into()) as u8, guns, shot.def.kind_index)),
        None => {}
    }
}

/// Show a shell's tracer to the players of these avatars, flying from its start, off
/// what it ricocheted off for a ricochet: the client then shows it from there, not from
/// the gun.
pub fn show_tracer(ctx: &mut Ctx<Battle>, avatars: &[EntityRef<Avatar>], shooter_id: EntityId, shot: &Shot, ricochet: bool) {
    let def = &shot.def;
    for &avatar in avatars {
        ctx.call(avatar, Avatar::SHOW_TRACER, (
            shooter_id,
            shot.id,
            ricochet.into(),
            def.effects_index,
            def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS),
            def.kind_index,
            def.caliber,
            shot.start,
            shot.start_velocity,
            def.gravity,
            shot.range,
            shot.barrel,
            shot.installation as u8,
        ));
    }
}
