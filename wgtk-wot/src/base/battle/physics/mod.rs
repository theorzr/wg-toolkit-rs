//! The physics of a battle: how its vehicles drive, push each other and stop against the
//! map. The real server runs each vehicle as a rigid body on springs (`WGTankPhysics`),
//! with server-only tuning; the client doesn't predict anything and only shows what the
//! server sends. This module is a simpler model, fitted on drives captured from the real
//! server (see "Where the numbers come from" below), so that driving feels the same.
//!
//! # The big picture
//!
//! A [`World`] holds the [`Vehicle`]s of one battle, on its map's [`Space`]: terrain,
//! static models and bounds, and the [`Rubble`] of what they broke in it. A vehicle is a
//! [`Hull`] (where it is, how fast it goes and turns) and a [`Turret`] (where its gun
//! points). Whoever drives a vehicle, a client or a bot, only sets its `hull.flags` (the
//! `vehicle_moveWith` flags) and its turret's aim before a tick, then [`World::step`]
//! does everything else, each part in its own module:
//!
//! ```text
//!   controllers set flags and aim
//!                │
//!                ▼
//!   World::step(dt)                                   dt = one tick, 0.1 s    (here)
//!   │
//!   ├─ 1. remember()           pose ← where each vehicle is, to tell jumps
//!   │
//!   ├─ 2. for every vehicle, on its own                                      (here)
//!   │     ├─ start: drive      the drive model: how hard its engine,          drive
//!   │     │                    brakes and steering push it                    ground
//!   │     ├─ rests?            still for long enough: it rests, unless one
//!   │     │                    moving may reach it, and the rest is skipped
//!   │     └─ set_off: ram      damage and break the destructibles it is       rubble
//!   │                          about to get into; its body takes what         body
//!   │                          hits and rams left it
//!   │
//!   ├─ 3. their bodies together, 10 steps of each                     (here), body
//!   │     ├─ each one's boxes and its tracks' ends' spheres, where       collision
//!   │     │  they touch each other's
//!   │     ├─ each one's gravity, its suspension and its tracks           contacts
//!   │     │  driven, all it touches of the terrain and static models     (wgtk::space)
//!   │     │  holding it off; its springs on another, pushing it back
//!   │     ├─ 4 passes: each one held off the space, then the vehicles
//!   │     │  held apart where they touch, sharing their impulses
//!   │     └─ each moves
//!   │
//!   ├─ 4. for every vehicle: finish, its speeds read back, stopped at        walls
//!   │     the map's edge; Turret::step, turn toward the aim, update the     turret
//!   │     dispersion
//!   │
//!   └─ then the battle tells its clients what moved (client: engine and aux data)
//!      and what broke, World::take_breakages
//! ```
//!
//! A vehicle alone, the drive harness's or a test's, moves through a world of it alone,
//! `Hull::advance`.
//!
//! Bots find their way over the world's map with [`World::path`], outside of its tick:
//! where a tank can drive, asked of its space as their ways look at it, and forgotten
//! once something breaks, see the `nav` module.
//!
//! The modules, in the order a tick uses them:
//!
//! ```text
//!   (here)      the world: the vehicles of a battle, its tick, the passes of
//!               collisions between them, what breaks; a vehicle; its hull's state,
//!               the steps of its tick, its motion on the ground plane
//!   drive       the drive model: how hard its engine, brakes and steering push it
//!   body        its rigid body: gravity, suspension, its tracks gripping the ground
//!   ground      the kind of ground under it, firm, medium or soft
//!   rubble      destructibles: what it rams and breaks, what shells break
//!   contact     where its body touches the space: its springs, its tracks' ends,
//!               or its tyres, its hull's boxes and its turret's
//!   collision   vehicles' bodies against each other: where they touch, and the
//!               impulses holding them apart
//!   wall        the map's edge, what it rams
//!   turret      the turret and its gun: turning, aiming, dispersion
//!   client      what the client is told beyond positions: engine and tracks
//!
//!   nav         where tanks can drive on the map, and bots' ways over it
//!   captured    drives captured from the real server, replayed through the
//!               rest to compare
//! ```
//!
//! Nothing in a tick allocates, once the world's lists of bodies and of where they touch
//! have grown: boxes, outlines and polygons live on the stack ([`SmallVec`]), and
//! vehicles are in a slab ([`Slots`]).
//!
//! # Conventions
//!
//! Everything is in metres, seconds, radians and kilograms. The world is Y up. Seen from
//! above with +Z up the page, a vehicle at yaw 0 faces +Z, and turning right *increases*
//! its yaw:
//!
//! ```text
//!                 +Z  (yaw 0)
//!                  ▲
//!                  │      heading = (sin ψ, cos ψ)
//!                  │    ╱
//!                  │  ╱  ψ = yaw, grows clockwise
//!                  │╱
//!      ────────────┼────────────▶ +X   right = (cos ψ, −sin ψ)
//!                  │
//! ```
//!
//! A hull's `direction` is `(roll, pitch, yaw)`, in radians, all 0 for a vehicle standing
//! level and facing +Z. What the signs mean ([`Hull::rotation`] composes them as the
//! client's matrices do):
//!
//! ```text
//!   angle   sign   it means                                       when it happens
//!   ─────   ────   ─────────────────────────────────────────────  ───────────────────────
//!   pitch    +     nose DOWN: the front is lower than the back    driving down a slope
//!            −     nose UP: the front is higher than the back     driving up a slope
//!   roll     +     right side UP: the right track is higher       the right track is on
//!                  than the left one                              a bump or a slope
//!            −     right side DOWN: the right track is lower
//!   yaw      +     turned to the right (clockwise from above)     pressing "turn right"
//! ```
//!
//! For example, a vehicle whose front tracks stand 0.5 m lower than its back tracks,
//! 4 m apart, has `pitch = atan(0.5 / 4) ≈ +7°`; with its right track 0.3 m higher than
//! its left one, 3 m apart, `roll = atan(0.3 / 3) ≈ +6°`, about where its suspension
//! settles it. The hull's truth is its `orientation`, a quaternion; these angles are read
//! from it, [`Hull::direction`].
//!
//! # Two views of the same motion
//!
//! A hull's motion is kept twice, and each tick goes from one to the other:
//!
//! ```text
//!   on the ground plane          speed, slide, yaw_rate             what walls and hits
//!   (the hull's fields)                                             change
//!            │  speeds_to_body, as a tick starts          ▲
//!            ▼                                            │  speeds_from_body, as
//!   in 3D (its body)             linear_velocity,                   its steps end
//!                                angular_velocity                   what gravity, its
//!                                                                   springs and tracks move
//! ```
//!
//! The ground plane's speeds are its origin's (the middle of its tracks, on the ground),
//! along its heading (`speed`) and across it (`slide`), and its turning about the
//! vertical (`yaw_rate`). Its body's are its centre of mass's, and its spin about each
//! axis of the world. Its tracks have their own speeds besides, `tracks`, its belts',
//! which the client animates: on the ground they roll with it, off it they run free.
//!
//! # Where the numbers come from
//!
//! Each constant says whether it comes from the game's sources, was fitted on drives
//! captured from the real server (a T110E4 on Ruinberg, a stock Type 64 on Live Oaks,
//! and a story-mode Pershing on Graf Zeppelin, see the `captured` module), or is our
//! own choice until a capture can fit it. The drive harness, `wgtk-wot drive harness`,
//! replays those captures through this module in windows, each starting from the real state, and reports the errors:
//! about 0.25 m median over 1 s windows. Collisions between vehicles were checked on the
//! Pershing's pushes of its allies, where the harness puts them as the real server had
//! them each tick; how high its tracks grip is the game's own (`comFrictionYOffs`), but
//! the rest of their model is ours: a vehicle not driven holds against a push with its
//! brakes, so that one pushes another as heavy at a crawl, and two not at all.
//!
//! # What isn't modelled
//!
//! Its collision shapes are boxes, as the game's are, but without their chamfered edges.
//! Its gun touches nothing, as in the game; only its turret holds it up on its roof. Its
//! tracks on another vehicle drive it, but don't push that one back. It takes no damage
//! from a fall, and doesn't float or sink in water. Its tracks don't scrub sideways as it
//! turns: its steering turns it as the game's turning speeds say, and holds back a hull
//! spun by a push off its middle only as fast as it would stop turning. Vehicles take no
//! damage from ramming, each other or destructibles. A tree's trunk is its speed tree's,
//! a prism of our own for one without. Shells are flown in the battle's `ballistics` module,
//! against the same statics and rubble.

mod drive;
mod body;
mod contact;
mod ground;
mod rubble;
mod fall;
mod wall;
mod collision;
mod nav;
mod turret;
mod client;
mod captured;
#[cfg(test)]
pub mod fixture;

use std::collections::HashMap;
use std::vec::Drain;
use std::ops::Deref;
use std::sync::Arc;

use glam::{Affine3A, EulerRot, Quat, Vec2, Vec3, Vec3Swizzles, Vec4};
use tracing::{info, warn};
use bitflags::bitflags;
use smallvec::SmallVec;

use wgtk::space::foliage::{FoliageCrossing, FoliagePlant};
use wgtk::space::destructible::DestructibleKind;
use wgtk::space::statics::StaticTriangle;
use wgtk::app::slot::{SlotKey, Slots};
use wgtk::space::terrain::GroundKind;
use wgtk::space::Space;

use crate::base::debug::{self, DebugChannel, DebugPlace};
use crate::res::item_def::{AimingDef, MobilityDef};

use self::body::{blocking, HullStep, HullTick, CONTACT_MARGIN, CONTACT_PASSES, SUBSTEPS};
use self::collision::{hold_apart, touching, HullPose, HullSolid, HullTouching};
use self::contact::{contacts_of, HullContacts, MAX_CONTACTS};
use self::nav::NavGrid;

pub use self::rubble::{DestructibleBreakage, DestructiblePiece, Rubble};
pub use self::captured::{CapturedDrive, CapturedPose, CapturedReplay, VEHICLE_CONTACT_NEAR};
pub use self::turret::{GunAim, GunDispersion, Turret};
pub use self::body::{HullForce, HullForceKind};
pub use self::fall::DestructibleFall;
pub use self::ground::ground_at;



/// Gravity on the vehicles, in m/s². From the game: `G` in `physics_shared.pyc`, times
/// `GRAVITY_FACTOR` there, 1.25, the vehicles' `gravityFactor`: the live server's EBR 105
/// falls at 12.2 to 12.5 m/s² in its clean flights, its Type 64 at 12.0. The client's
/// definitions leave `gravityFactor` out.
pub const GRAVITY: f32 = 9.81 * 1.25;
/// How many ticks in a row a hull is still on the ground before it rests, its body no
/// longer moved, and what still is: under this speed, in m/s, and this turning speed, in
/// rad/s. Resting, it sends no position updates for nothing. Our choice.
const REST_TICKS: u8 = 5;
const REST_SPEED: f32 = 0.02;
const REST_SPIN: f32 = 0.01;
/// How high above its origin a hull is put back on its tracks, in metres, see
/// [`Hull::set_upright`]: clear of what it lay on, it drops onto them. The user's
/// choice.
const UPRIGHT_LIFT: f32 = 2.0;
/// How long each ray a sight line is cast in is, in metres, see [`World::sees`]: one
/// long ray would take in every terrain cell and model of its box. Our choice, the
/// length found fast on Malinovka, about 12 µs a sight line.
const SIGHT_PIECE: f32 = 8.0;
/// How near a vehicle the water's shoreline is drawn, in metres, see
/// [`World::debug_draw_water`]: the whole map's would overflow the client. Our choice.
const DEBUG_WATER_RANGE: f32 = 80.0;
/// The colour of the water's shoreline, and of the text over a vehicle in water.
const DEBUG_SHORELINE: Vec4 = Vec4::new(60.0, 140.0, 255.0, 255.0);
const DEBUG_WATER_TEXT: Vec4 = Vec4::new(120.0, 190.0, 255.0, 255.0);
/// How high over a vehicle's hull the text of its water is, in metres.
const DEBUG_WATER_TEXT_HEIGHT: f32 = 4.0;
/// How many plants around a player's vehicle are drawn, the nearest, see
/// [`World::debug_draw_foliage`]. The user's choice.
const DEBUG_FOLIAGE_PLANTS: usize = 15;
/// The density at which a plant's hull is drawn green, see [`debug_foliage_color`]: a
/// tree's in leaf, as `destructibles.xml` gives it.
const DEBUG_FOLIAGE_DENSE: f32 = 0.5;
/// How bright the hull of a tree knocked down is, of a standing one's.
const DEBUG_FALLEN_SHADE: f32 = 0.5;

/// A vehicle of a [`World`]. It is stale once the vehicle is removed, even if another one
/// takes its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VehicleId(SlotKey);

/// A vehicle in a [`World`], where it was when last remembered, see
/// [`World::remember`], and in a tick, what holds of its body over it, whether it moves,
/// and its step, kept from a step to the next, and whether it is under way.
#[derive(Debug)]
struct Placed {
    vehicle: Vehicle,
    pose: HullPose,
    tick: Option<HullTick>,
    moving: bool,
    step: HullStep,
    stepping: bool,
}

impl Placed {

    /// Its hull and its step under way, if it moves.
    fn body(&mut self) -> Option<(&mut Hull, &mut HullStep)> {
        if self.stepping { Some((&mut self.vehicle.hull, &mut self.step)) } else { None }
    }

}

/// The vehicles of a battle on its map, which the map's statics and bounds hold in and
/// which push each other. See the module's documentation for what a step does, in
/// order. A step allocates nothing, once its lists of bodies and of where they touch
/// have grown.
///
/// Vehicles are in a slab with generational keys ([`Slots`]): a [`VehicleId`] never
/// reaches the vehicle that took the place of a removed one. Its space is shared with
/// the battle, an `Arc`, or borrowed, for a test's vehicle alone, see `Hull::advance`.
#[derive(Debug)]
pub struct World<S = Arc<Space>> {
    space: S,
    bounds: Option<(Vec2, Vec2)>,
    vehicles: Slots<Placed>,
    rubble: Rubble,
    /// Its space's destructible trees, their indexes in its statics' by their chunk's
    /// id and their index there, and those that fell, by piece, as the clients show
    /// them falling, see [`DestructibleFall`].
    trees: HashMap<(u16, u16), usize>,
    falls: HashMap<DestructiblePiece, DestructibleFall>,
    /// The bodies of the vehicles moving, in a step, for each other to touch.
    solids: Vec<HullSolid>,
    /// Where they touch, in a step.
    touching: Vec<HullTouching>,
    /// Where tanks drive within its bounds, see [`Self::path`]; none without bounds.
    nav: Option<NavGrid>,
    /// How many pieces its rubble had broken when its way grid last looked: once more
    /// broke, it forgets what it learnt.
    nav_broken: usize,
}

impl<S: Deref<Target = Space>> World<S> {

    pub fn new(space: S, bounds: Option<(Vec2, Vec2)>) -> Self {
        let trees = space.statics.trees().iter()
            .enumerate()
            .map(|(at, tree)| ((tree.chunk_id, tree.index), at))
            .collect();

        Self {
            space,
            bounds,
            vehicles: Slots::default(),
            rubble: Rubble::default(),
            trees,
            falls: HashMap::new(),
            solids: Vec::new(),
            touching: Vec::new(),
            nav: bounds.map(NavGrid::new),
            nav_broken: 0,
        }
    }

    /// The map's space.
    pub fn space(&self) -> &Space {
        &self.space
    }

    /// What its vehicles and shells broke of the map, see [`Rubble`].
    pub fn rubble(&self) -> &Rubble {
        &self.rubble
    }

    /// What its vehicles and shells broke, to change: the drive harness keeps it from a
    /// window to the next.
    #[allow(dead_code)]
    pub fn rubble_mut(&mut self) -> &mut Rubble {
        &mut self.rubble
    }

    /// A way for a tank `radius` wide from one point to another over its map, or to as
    /// near it as it can get: the points it turns at, then its end. None without bounds,
    /// or starting out of them, kept off what stands `around`, each its centre and
    /// radius, as off walls. See the `nav` module.
    pub fn path(&mut self, from: Vec3, to: Vec3, radius: f32, around: &[(Vec3, f32)]) -> Option<Vec<Vec3>> {
        self.refresh_nav();
        let nav = self.nav.as_mut()?;
        nav.path(from, to, radius, around, &self.space, &blocking(&self.space, &self.rubble))
    }

    /// Make its way grid forget what it learnt once more of its rubble broke.
    fn refresh_nav(&mut self) {
        let broken = self.rubble.broken_count();
        if let Some(nav) = self.nav.as_mut().filter(|_| broken != self.nav_broken) {
            nav.forget();
            self.nav_broken = broken;
        }
    }

    /// Whether nothing of its map stands between two points: the terrain and static
    /// models stop the line, but what shells or vehicles pass (light fences, camera-only
    /// walls), and of the destructibles only what of a structure still stands (a house's
    /// walls), and what broken ones left (a crushed car), as a vehicle is stopped by, see
    /// `Rubble::blocks`; not fences nor posts, nor vehicles. Our choice. The line is cast as rays [`SIGHT_PIECE`] long, end to
    /// end.
    pub fn sees(&self, from: Vec3, to: Vec3) -> bool {

        let offset = to - from;
        let length = offset.length();
        if length <= f32::EPSILON {
            return true;
        }
        let direction = offset / length;

        let mut along = 0.0;
        while along < length {
            let piece = SIGHT_PIECE.min(length - along);
            let hit = self.space.ray(from + direction * along, direction, piece, &|triangle: &StaticTriangle| {
                !triangle.shells_pass
                    && !triangle.vehicles_pass
                    && self.rubble.blocks(&self.space.statics, triangle)
            });
            if hit.is_some() {
                return false;
            }
            along += piece;
        }
        true

    }

    /// Where the line between two points crosses the map's foliage as it is now, as the
    /// players see it, see `wgtk::space::foliage`: its plants standing, but the trees
    /// knocked down, which hide where they fall, as far as they fell yet, see
    /// [`DestructibleFall::transform`]. In no order.
    pub fn foliage(&self, from: Vec3, to: Vec3) -> Vec<FoliageCrossing> {

        let foliage = &self.space.foliage;
        let mut crossings = foliage.crossings(from, to);
        crossings.retain(|crossing| !self.falls.values().any(|fall| fall.tree == crossing.tree));

        for fall in self.falls.values() {
            let Some(plant) = foliage.plant(fall.tree) else { continue };
            crossings.extend(plant.crossing_at(&fall.transform(), from, to));
        }
        crossings

    }

    // -- Its vehicles --

    /// Put a vehicle in the world.
    pub fn add(&mut self, vehicle: Vehicle) -> VehicleId {
        VehicleId(self.vehicles.insert(Placed {
            pose: HullPose::of(&vehicle.hull),
            vehicle,
            tick: None,
            moving: false,
            step: HullStep::default(),
            stepping: false,
        }))
    }

    /// Take a vehicle out of the world: the drive harness's other vehicles come and go.
    #[allow(dead_code)]
    pub fn remove(&mut self, id: VehicleId) -> Option<Vehicle> {
        self.vehicles.remove(id.0).map(|placed| placed.vehicle)
    }

    /// A vehicle of the world. Panics if it was removed: whoever removes a vehicle
    /// drops its id.
    pub fn vehicle(&self, id: VehicleId) -> &Vehicle {
        &self.vehicles.get(id.0).expect("a vehicle of the world").vehicle
    }

    pub fn vehicle_mut(&mut self, id: VehicleId) -> &mut Vehicle {
        &mut self.vehicles.get_mut(id.0).expect("a vehicle of the world").vehicle
    }

    /// The forces on a vehicle's body in the last step of its last tick, see
    /// `HullStep::forces`, and the other vehicles' holding it off: none if it rested.
    pub fn forces(&self, id: VehicleId) -> impl Iterator<Item = HullForce> + '_ {
        let placed = self.vehicles.get(id.0).expect("a vehicle of the world");
        let length = placed.step.length;
        let moving = placed.moving.then_some(placed);
        let own = moving.into_iter().flat_map(|placed| placed.step.forces());
        let others = moving.into_iter().flat_map(move |_| {
            self.touching.iter().filter_map(move |touching| touching.force_on(id.0, length))
        });
        own.chain(others)
    }

    // -- Its tick --

    /// Advance every vehicle by `dt` seconds on its controls, their bodies together, so
    /// that they push each other.
    pub fn step(&mut self, dt: f32) {
        self.step_on(dt, None);
    }

    /// Advance every vehicle by `dt` seconds, see [`Self::step`], on this `ground` if any,
    /// whatever the terrain's: the tests'.
    fn step_on(&mut self, dt: f32, ground: Option<GroundKind>) {

        // 1. Where each vehicle starts the tick, to tell jumps, and how many steps their
        //    bodies move in, as many as the fastest needs.
        self.remember();
        let substeps = self.substeps(dt);

        // 2. Each on its own: where its turret has its hull turn and tilt, if it does, its
        //    drive model, on the ground under it, then it rests or sets off.
        for (_, placed) in self.vehicles.iter_mut() {
            let hull = &mut placed.vehicle.hull;
            hull.aim = placed.vehicle.turret.hull_aim(hull);
            hull.aim_tilt(placed.vehicle.turret.hull_tilt(hull));
            if hull.noclip {
                placed.moving = false;
                continue;
            }
            let under = ground.unwrap_or_else(|| ground_at(&self.space, hull.position));
            placed.tick = Some(hull.start(dt, substeps, under));
            placed.moving = !hull.rests();
            if placed.moving {
                hull.set_off(dt, &self.space, &mut self.rubble);
            }
        }
        self.wake(dt);

        // 3. Their bodies, together, drawn to be debugged in the last step only.
        let step = dt / substeps as f32;
        for _ in 1..substeps {
            debug::muted(|| self.step_bodies(step));
        }
        self.step_bodies(step);

        // 4. Each: its speeds read back from its body, or flown through everything, held
        //    within the map, its turret turned on it.
        for (_, placed) in self.vehicles.iter_mut() {
            if placed.vehicle.hull.noclip {
                placed.vehicle.fly(dt, self.bounds);
            } else if placed.moving {
                placed.vehicle.hull.finish(self.bounds);
            }
            placed.vehicle.turret.step(dt, &placed.vehicle.hull, &self.space);
            placed.tick = None;
        }

        // 5. A vehicle its step threw off, its body's state no longer finite numbers,
        //    back where it started the step, still.
        for (_, placed) in self.vehicles.iter_mut() {
            let hull = &mut placed.vehicle.hull;
            if !hull.is_finite() {
                warn!(from = ?placed.pose.position, to = ?hull.position, "Reset a vehicle its step threw off");
                hull.reset_to(placed.pose);
            }
        }

        self.report_jumps(dt);

        // 6. The trees knocked down falling, as the clients show them.
        self.fell_trees();
        for (piece, fall) in self.falls.iter_mut() {
            if fall.step(dt) {
                let top = fall.transform().transform_point3(Vec3::Y * fall.height());
                info!(chunk_id = piece.chunk_id, index = piece.index, limit = fall.limit, pitch = fall.pitch(), ?top, "Laid a tree down");
            }
        }

    }

    /// How many steps its bodies move in over a tick of `dt` seconds, all together: as
    /// many as the fastest needs, see [`Hull::substeps`], but those flying through
    /// everything.
    fn substeps(&self, dt: f32) -> usize {
        self.vehicles.iter()
            .filter(|(_, placed)| !placed.vehicle.hull.noclip)
            .map(|(_, placed)| placed.vehicle.hull.substeps(dt))
            .max()
            .unwrap_or(SUBSTEPS)
    }

    /// Start the fall of each tree broken since the clients were last told, see
    /// [`DestructibleFall::new`], the way and as fast as its breaker went.
    fn fell_trees(&mut self) {

        let statics = &self.space.statics;
        for breakage in self.rubble.fresh() {

            if breakage.kind != DestructibleKind::Tree || self.falls.contains_key(&breakage.piece) {
                continue;
            }

            let Some(&at) = self.trees.get(&(breakage.piece.chunk_id, breakage.piece.index)) else { continue };
            let Some(fall) = DestructibleFall::new(&statics.trees()[at], &self.space, &self.rubble, breakage.yaw, breakage.speed) else { continue };
            self.falls.insert(breakage.piece, fall);

        }

    }

    /// The fall of a tree knocked down, see [`DestructibleFall`].
    pub fn tree_fall(&self, piece: DestructiblePiece) -> Option<&DestructibleFall> {
        self.falls.get(&piece)
    }

    /// Remember where every vehicle is, as a step starts, to tell jumps after.
    pub fn remember(&mut self) {
        for (_, placed) in self.vehicles.iter_mut() {
            placed.pose = HullPose::of(&placed.vehicle.hull);
        }
    }

    /// Wake the vehicles at rest that one moving may reach in a tick of `dt` seconds:
    /// they move with it, pushed.
    fn wake(&mut self, dt: f32) {

        let space = &*self.space;
        let rubble = &mut self.rubble;

        self.vehicles.for_each_pair_mut(|placed, other| {
            if placed.moving == other.moving || placed.vehicle.hull.noclip || other.vehicle.hull.noclip {
                return;
            }
            let (moving, resting) = if placed.moving { (placed, other) } else { (other, placed) };
            let (center, radius) = moving.vehicle.hull.reach();
            let (other_center, other_radius) = resting.vehicle.hull.reach();
            let speed = moving.vehicle.hull.linear_velocity.length() + moving.vehicle.hull.angular_velocity.length() * radius;
            if center.distance(other_center) < radius + other_radius + speed * dt + CONTACT_MARGIN {
                resting.moving = true;
                resting.vehicle.hull.wake();
                resting.vehicle.hull.set_off(dt, space, rubble);
            }
        });

    }

    /// A step of the moving vehicles' bodies, `step` seconds long, see the `body` and
    /// `collision` modules:
    ///
    /// ```text
    ///   1. each one's body where it starts, for the others to touch
    ///   2. where they touch each other
    ///   3. each begins its step: where it touches the space and its springs the others,
    ///      its weight and its springs accelerating it
    ///   4. its springs on the others push them back
    ///   5. CONTACT_PASSES passes: each one's contacts with the space held, then where
    ///      they touch each other, held apart; those drawn to be debugged
    ///   6. each moves
    /// ```
    fn step_bodies(&mut self, step: f32) {

        let space = &*self.space;
        let keep = blocking(space, &self.rubble);

        // 1. Their bodies.
        self.solids.clear();
        for (key, placed) in self.vehicles.iter() {
            if placed.moving {
                self.solids.push(HullSolid::of(key, &placed.vehicle.hull));
            }
        }

        // 2. Where they touch each other.
        self.touching.clear();
        for (index, solid) in self.solids.iter().enumerate() {
            for other in &self.solids[index + 1..] {
                touching(solid, other, step, &mut self.touching);
            }
        }

        // 3. Each begins its step, drawing in its own frame, driving out through the walls
        //    of the wrecks it broke around.
        for (index, solid) in self.solids.iter().enumerate() {
            let placed = self.vehicles.get_mut(solid.key).expect("a vehicle of the world");
            let tick = placed.tick.as_ref().expect("a tick under way");
            let hull = &mut placed.vehicle.hull;
            hull.find_wrecks(space, &self.rubble);
            let wrecks = hull.wrecks.clone();
            let place = DebugPlace::on(VehicleId(solid.key), hull.position, hull.orientation);
            debug::at(place, || hull.begin_step(
                tick,
                space,
                &|triangle: &StaticTriangle| {
                    keep(triangle)
                        && !DestructiblePiece::wreck_wall_of(&space.statics, triangle).is_some_and(|piece| wrecks.contains(&piece))
                },
                &self.solids,
                Some(index),
                &mut placed.step,
            ));
            placed.stepping = true;
        }
        // Touching each other, their tracks hold their turning harder.
        for touching in &self.touching {
            for key in [touching.first, touching.second] {
                let placed = self.vehicles.get_mut(key).expect("a vehicle of the world");
                placed.step.in_contact = true;
            }
        }

        // 4. Its springs on the others push them back.
        for solid in &self.solids {
            let placed = self.vehicles.get_mut(solid.key).expect("a vehicle of the world");
            let Some((_, step)) = placed.body() else { continue };
            let reactions = std::mem::take(&mut step.reactions);
            for reaction in &reactions {
                let other = self.vehicles.get_mut(self.solids[reaction.other].key).expect("a vehicle of the world");
                let Some((hull, step)) = other.body() else { continue };
                hull.take(reaction.impulse, reaction.point - step.mass_center, &step.body);
            }
            // Its room kept for its next step.
            let placed = self.vehicles.get_mut(solid.key).expect("a vehicle of the world");
            placed.step.reactions = reactions;
        }

        // 5. Held off the space, and apart.
        for pass in 0..CONTACT_PASSES {
            for (_, placed) in self.vehicles.iter_mut() {
                if !placed.stepping {
                    continue;
                }
                let tick = placed.tick.as_ref().expect("a tick under way");
                placed.vehicle.hull.solve_pass(tick, &mut placed.step, pass);
            }
            for touching in &mut self.touching {
                let Some((placed, other)) = self.vehicles.get_pair_mut(touching.first, touching.second) else { continue };
                let (Some(body), Some(other_body)) = (placed.body(), other.body()) else { continue };
                hold_apart(touching, body, other_body, step);
            }
        }
        for touching in &self.touching {
            touching.debug_draw();
        }

        // 6. Each moves.
        for (_, placed) in self.vehicles.iter_mut() {
            if !placed.stepping {
                continue;
            }
            placed.stepping = false;
            placed.vehicle.hull.end_step(placed.tick.as_ref().expect("a tick under way"), &placed.step);
        }

    }

    /// Warn about the vehicles that moved further in a step than their speed allows, or
    /// that turned or rose abruptly: what the client sees as a jump. And about those still
    /// in each other after the step.
    fn report_jumps(&self, dt: f32) {

        for solid in &self.solids {
            for other in self.solids.iter().skip_while(|other| other.key != solid.key).skip(1) {
                let Some(depth) = solid.depth_in(other) else { continue };
                let first = &self.vehicles.get(solid.key).expect("a vehicle of the world").vehicle.hull;
                let second = &self.vehicles.get(other.key).expect("a vehicle of the world").vehicle.hull;
                if depth > 0.1 {
                    warn!(
                        first = ?first.position,
                        second = ?second.position,
                        depth,
                        "Left two vehicles in each other after a step",
                    );
                }
            }
        }

        for (_, placed) in self.vehicles.iter() {
            let hull = &placed.vehicle.hull;
            let moved = hull.position - placed.pose.position;
            let allowed = (hull.speed.abs() + hull.slide.abs()) * dt * 1.5 + 0.5;
            // Its yaw only: on its suspension, it pitches and rolls fast over bumps.
            let yaw_from = placed.pose.orientation.to_euler(EulerRot::YXZ).0;
            let turned = wrap_angle(hull.yaw() - yaw_from).abs();
            let rose = moved.y.abs() - moved.xz().length();
            if moved.length() > allowed || rose > 0.4 || turned > 0.25 {
                warn!(
                    from = ?placed.pose.position,
                    to = ?hull.position,
                    yaw_from,
                    yaw_to = hull.yaw(),
                    speed = hull.speed,
                    "Jumped a vehicle in a step",
                );
            }
        }

    }

    // -- What breaks --

    /// Break a piece a shell flew through, see [`Rubble::break_shot`].
    pub fn break_shot(&mut self, instance: u32, piece: DestructiblePiece, yaw: f32) {
        self.rubble.break_shot(&self.space.statics, instance, piece, yaw);
    }

    /// Damage a piece a shell hit and stopped on, see [`Rubble::shoot`]. What broke.
    pub fn shoot(&mut self, instance: u32, piece: DestructiblePiece, damage: f32, yaw: f32) -> &[DestructibleBreakage] {
        self.rubble.shoot(&self.space.statics, instance, piece, damage, yaw)
    }

    /// The pieces still standing within an explosion's reach, see
    /// [`Rubble::standing_within`].
    pub fn standing_within(&self, center: Vec3, radius: f32) -> SmallVec<[(u32, DestructiblePiece, Vec3); 8]> {
        self.rubble.standing_within(&self.space.statics, center, radius)
    }

    /// The destructibles broken since last taken, for the battle to tell its clients,
    /// the trees among them falling, see [`Self::fell_trees`]: those shells broke after
    /// the step as well.
    pub fn take_breakages(&mut self) -> Drain<'_, DestructibleBreakage> {
        self.fell_trees();
        self.rubble.take_breakages()
    }

    // -- Its debugging --

    /// Draw its space's water to be debugged: its shoreline within [`DEBUG_WATER_RANGE`]
    /// of a vehicle, and over each vehicle in water, how deep it is under the hull and how
    /// far up the hull it reaches, from its bottom.
    pub fn debug_draw_water(&self) {

        if !debug::draws(DebugChannel::Water) {
            return;
        }

        let positions: Vec<Vec3> = self.vehicles.iter()
            .map(|(_, placed)| placed.vehicle.hull.position)
            .collect();

        for &[from, to] in self.space.water.shoreline() {
            let near = positions.iter().any(|position| position.xz().distance(from.xz()) < DEBUG_WATER_RANGE);
            if near {
                debug::line(DebugChannel::Water, from, to, DEBUG_SHORELINE);
            }
        }

        for &position in &positions {
            let Some(level) = self.space.water_level(position.x, position.z) else { continue };
            let ground = self.space.terrain.height_at(position.x, position.z).unwrap_or(level);
            let text = format!("Water: {:.1} m deep, {:.1} m up the hull", level - ground, level - position.y);
            debug::text(DebugChannel::Water, position + Vec3::Y * DEBUG_WATER_TEXT_HEIGHT, text, DEBUG_WATER_TEXT);
        }

    }

    /// Draw its space's foliage to be debugged, as [`Self::foliage`] sees it: the hull of
    /// each plant around these points, the nearest [`DEBUG_FOLIAGE_PLANTS`] to each on the
    /// ground plane, standing or knocked down, as far as it fell yet.
    pub fn debug_draw_foliage(&self, around: impl Iterator<Item = Vec3>) {

        if !debug::draws(DebugChannel::Foliage) {
            return;
        }

        // The plants around each point, the nearest first, each drawn once.
        let mut drawn = Vec::new();
        for point in around {

            let mut near = self.space.foliage.plants().iter()
                .map(|plant| (Vec3::from(plant.transform.translation).xz().distance(point.xz()), plant))
                .collect::<Vec<_>>();

            near.sort_by(|(a, _), (b, _)| a.total_cmp(b));

            for (_, plant) in near.into_iter().take(DEBUG_FOLIAGE_PLANTS) {
                if !drawn.iter().any(|drawn: &&FoliagePlant| drawn.tree == plant.tree) {
                    drawn.push(plant);
                }
            }

        }

        for plant in drawn {
            match self.falls.values().find(|fall| fall.tree == plant.tree) {
                Some(fall) => {
                    let color = debug_foliage_color(plant.density, DEBUG_FALLEN_SHADE);
                    debug::mesh(DebugChannel::Foliage, &fall.transform(), &plant.hull.triangles, color);
                }
                None => {
                    let color = debug_foliage_color(plant.density, 1.0);
                    debug::mesh(DebugChannel::Foliage, &plant.transform, &plant.hull.triangles, color);
                }
            }
        }

    }

}

/// A live vehicle: its hull and its turret.
#[derive(Debug, Clone)]
pub struct Vehicle {
    pub hull: Hull,
    pub turret: Turret,
}

impl Vehicle {

    pub fn new(position: Vec3, direction: Vec3, mobility_def: MobilityDef, aiming_def: AimingDef) -> Self {
        Self {
            hull: Hull::new(position, direction, mobility_def),
            turret: Turret::new(aiming_def),
        }
    }

    /// Fly for `dt` seconds through everything, as its hull's `noclip` has it, on its
    /// movement flags: forward or back along where its gun points, at its top speeds,
    /// turning as fast as it does on firm ground, its hull level, within the map's
    /// `bounds` if any.
    pub fn fly(&mut self, dt: f32, bounds: Option<(Vec2, Vec2)>) {

        let hull = &mut self.hull;
        let flags = hull.flags;
        let mobility = &hull.mobility_def;

        // Its controls: which way it goes along its aim, which way it turns.
        let speed = if flags.contains(MovementFlags::FORWARD) {
            mobility.speed_forward
        } else if flags.contains(MovementFlags::BACKWARD) {
            -mobility.speed_backward
        } else {
            0.0
        };

        let turn = if flags.contains(MovementFlags::ROTATE_RIGHT) {
            1.0
        } else if flags.contains(MovementFlags::ROTATE_LEFT) {
            -1.0
        } else {
            0.0
        };

        let yaw_rate = turn * mobility.rotation_speed[0];

        // Level, turned, then along its gun's aim on it.
        hull.orientation = Quat::from_rotation_y(hull.yaw() + yaw_rate * dt);
        let aim = hull.orientation
            * Quat::from_rotation_y(self.turret.yaw)
            * Quat::from_rotation_x(self.turret.pitch)
            * Vec3::Z;
        let velocity = aim * speed;
        hull.position += velocity * dt;
        if let Some(bounds) = bounds {
            hull.keep_within(bounds);
        }

        hull.linear_velocity = velocity;
        hull.angular_velocity = Vec3::Y * yaw_rate;
        hull.speed = speed;
        hull.slide = 0.0;
        hull.yaw_rate = yaw_rate;

    }

    /// Where its chassis, hull, turret and gun are in the world, as transforms from
    /// each part's frame, the hull sitting at `hull_position` on the chassis.
    pub fn part_transforms(&self, hull_position: Vec3) -> [Affine3A; 4] {
        let aiming = &self.turret.aiming_def;
        let turret_rotation = Quat::from_rotation_y(self.turret.yaw);
        let gun_rotation = Quat::from_rotation_x(self.turret.pitch);
        let chassis = Affine3A::from_rotation_translation(self.hull.rotation(), self.hull.position);
        let hull = chassis * Affine3A::from_translation(hull_position);
        let turret = chassis * Affine3A::from_rotation_translation(turret_rotation, aiming.turret_position);
        let gun = turret * Affine3A::from_rotation_translation(gun_rotation, aiming.gun_position);
        [chassis, hull, turret, gun]
    }

}

/// Where a hull's suspension is to tilt it for its gun to pitch, see
/// `Turret::hull_tilt`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HullTilt {
    /// The tilt it moves toward, in radians, positive nose down.
    pub goal: f32,
    /// How fast it moves toward it, in rad/s.
    pub speed: f32,
}

/// A force pushing a hull, a rocket booster's as it lights, see [`Hull::thrust`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HullThrust {
    /// The force, in newtons, in the hull's frame (x right, y up, z forward).
    pub force: Vec3,
    /// Where it pushes, from the hull's centre of mass, in the hull's frame: off it, it
    /// turns the hull too.
    pub point: Vec3,
}

bitflags! {

    /// The controls a hull is driven by, as a client sends them in `vehicle_moveWith`,
    /// numbered as `MOVEMENT_FLAGS` in its `Avatar.pyc`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct MovementFlags: u8 {
        /// Forward.
        const FORWARD = 1;
        /// Backward.
        const BACKWARD = 2;
        /// Turning left.
        const ROTATE_LEFT = 4;
        /// Turning right.
        const ROTATE_RIGHT = 8;
        /// At half its top speed, its cruise control's first step.
        const CRUISE_CONTROL50 = 16;
        /// At a quarter of its top speed, its cruise control's second step.
        const CRUISE_CONTROL25 = 32;
        /// The handbrake.
        const BLOCK_TRACKS = 64;
    }

}

/// A vehicle's hull, moving as the client drives it: a rigid body, held up by its
/// suspension, see [`Self::begin_step`]. Its motion is kept both on the ground plane and
/// in 3D, see "Two views of the same motion" in the module's documentation.
#[derive(Debug, Clone)]
pub struct Hull {
    /// Its origin: the middle of its tracks' footprint, on the ground at rest.
    pub position: Vec3,
    /// How it is turned in the world, see [`Self::direction`].
    pub orientation: Quat,
    /// Signed speed of its origin along the vehicle's heading, in m/s: its body's, read
    /// back as its tick ends, and between its ticks, what hits and walls leave it, for
    /// its body to take as the next starts, see [`Self::speeds_to_body`].
    pub speed: f32,
    /// Signed speed of its origin across its heading, positive to the right, in m/s, as
    /// `speed` is: it slides with its tracks blocked, then its tracks hold it again.
    pub slide: f32,
    /// Turning speed about the vertical, in rad/s, positive to the right, as `speed` is.
    pub yaw_rate: f32,
    /// Each of its tracks' speed, a pair by `drive::TrackSide`, in m/s, positive
    /// forward: its belts', rolling with the ground under them, or spinning where they
    /// slip or touch nothing, see [`Self::solve_pass`].
    pub tracks: [f32; 2],
    /// The turning speed its steering pushes it toward, in rad/s, positive to the right,
    /// see [`Self::drive`].
    steer: f32,
    /// How far its general wheels steer, if it has any, by the angle of the one that
    /// turns it the tightest, in radians, positive to the right, see "On wheels" in the
    /// `drive` module.
    pub wheels_steer: f32,
    /// How high its general wheels that rise are up, if it has any, in metres: toward
    /// their `GeneralWheels::rise_goal`, see "On wheels" in the `drive` module.
    pub wheels_risen: f32,
    /// The velocity of its centre of mass, in m/s: its body's, see [`Self::begin_step`].
    pub linear_velocity: Vec3,
    /// How fast it turns, about each axis of the world, in rad/s: its body's.
    pub angular_velocity: Vec3,
    /// Whether its tracks don't grip the ground: none of their contacts touches it, or
    /// it is on its side or its roof, see `body::TRACKS_UPRIGHT`. They run free then.
    pub airborne: bool,
    /// Whether any of its contacts touches the ground, its body's too: it can rest.
    touching: bool,
    /// How many ticks in a row it has been still on the ground, see [`REST_TICKS`].
    still: u8,
    /// How deep each of its springs was in the ground at the end of the last step of its
    /// body, a tyre's as far as its wheel rose, NaN where none was found: their dampers
    /// resist how fast they sink, see [`Self::begin_step`].
    depths: [f32; MAX_CONTACTS],
    /// Where its suspension and its body touch the ground, in its own frame, made once
    /// from its mobility, see [`contact::contacts_of`].
    contacts: HullContacts,
    /// The wrecks it drives out of, which stop the others: those of the pieces that
    /// broke around it, see [`Self::find_wrecks`].
    wrecks: Vec<DestructiblePiece>,
    /// The latest `vehicle_moveWith` flags, which it drives by unless it is held, see
    /// [`Self::drive_flags`].
    pub flags: MovementFlags,
    /// Whether its engine is stopped, as while it switches its siege mode: its flags
    /// ask nothing of it, and it stops.
    pub engine_stopped: bool,
    /// Whether one of its tracks or its engine is destroyed: as with its engine stopped, it
    /// stops, and can't turn either.
    pub immobilized: bool,
    /// How far it is to turn for its turret to aim, if it turns for it, in radians,
    /// positive rightward, see `Turret::hull_aim`: standing, it turns toward it, see
    /// [`Self::aim_turn`].
    pub aim: Option<f32>,
    /// How far its suspension tilts it, for its gun to pitch, in radians, positive nose
    /// down, about its origin, its middle: the game tilts a Type 71 about a point 0.35 m
    /// ahead (`hull_aiming/pitch/wheelCorrectionCenterZ`), which moves its gun 3 cm at
    /// most. Its body stays on its tracks, its turret and gun aiming from it tilted, see
    /// [`Self::aiming_rotation`], and its clients shown it tilted, see
    /// [`Self::shown_direction`], their suspension keeping its tracks on the ground, as
    /// the game's `forceGroundPlacingMatrix` has it, its own client told the tilt too,
    /// see [`Self::hull_aiming_pitch`].
    pub tilt: f32,
    /// The tilt its suspension moves toward, see [`Self::aim_tilt`].
    tilt_goal: f32,
    /// How fast its suspension tilts, in rad/s: the last it was given, which it levels
    /// back at too.
    tilt_speed: f32,
    /// What pushes it besides its tracks and the ground, if anything: its rocket
    /// boosters, as they light. It keeps it awake, see [`Self::is_still`].
    pub thrust: Option<HullThrust>,
    /// How it moves.
    pub mobility_def: MobilityDef,
    /// Whether it flies through everything, held by nothing and weighing nothing, a dev's
    /// `/noclip`: its body left out of the world's steps, see [`Vehicle::fly`].
    pub noclip: bool,
}

impl Hull {

    pub fn new(position: Vec3, direction: Vec3, mobility_def: MobilityDef) -> Self {
        Self {
            position,
            orientation: rotation_of(direction),
            speed: 0.0,
            slide: 0.0,
            yaw_rate: 0.0,
            tracks: [0.0; 2],
            steer: 0.0,
            wheels_steer: 0.0,
            wheels_risen: mobility_def.general_wheels.as_ref().map_or(0.0, |wheels| wheels.rise_goal()),
            linear_velocity: Vec3::ZERO,
            angular_velocity: Vec3::ZERO,
            airborne: false,
            touching: true,
            still: 0,
            depths: [f32::NAN; MAX_CONTACTS],
            contacts: contacts_of(&mobility_def),
            wrecks: Vec::new(),
            flags: MovementFlags::empty(),
            engine_stopped: false,
            immobilized: false,
            aim: None,
            tilt: 0.0,
            tilt_goal: 0.0,
            tilt_speed: 0.0,
            thrust: None,
            mobility_def,
            noclip: false,
        }
    }

    // -- Its tick --

    /// Advance by `dt` seconds in its space alone, within the map's `bounds` if any, as a
    /// world of it alone does, see [`World::step`], what it breaks in `rubble`: the tests'
    /// and the drive harness's way to move one. Returns whether it moved, not resting.
    #[cfg(test)]
    pub fn advance(&mut self, dt: f32, space: &Space, bounds: Option<(Vec2, Vec2)>, rubble: &mut Rubble) -> bool {
        self.advance_on(dt, space, bounds, rubble, None)
    }

    /// Advance by `dt` seconds alone, see [`Self::advance`], on this `ground` if any,
    /// whatever the terrain's. Its turret, which it doesn't have, is a Chieftain's.
    #[cfg(test)]
    pub fn advance_on(
        &mut self,
        dt: f32,
        space: &Space,
        bounds: Option<(Vec2, Vec2)>,
        rubble: &mut Rubble,
        ground: Option<GroundKind>,
    ) -> bool {
        let mut world = World::new(space, bounds);
        std::mem::swap(&mut world.rubble, rubble);
        let id = world.add(Vehicle {
            hull: self.clone(),
            turret: Turret::new(fixture::chieftain_aiming()),
        });
        world.step_on(dt, ground);
        std::mem::swap(&mut world.rubble, rubble);
        *self = world.remove(id).expect("a vehicle of the world").hull;
        self.still <= REST_TICKS
    }

    /// The start of a tick of `dt` seconds, its body moved in `substeps` steps, on this
    /// `ground`: its suspension tilts on toward its goal, see [`Self::aim_tilt`], the
    /// drive model says how hard its engine, its brakes and its steering push it, for its
    /// tracks to pass on where they grip, and what holds of its body over the tick.
    pub fn start(&mut self, dt: f32, substeps: usize, ground: GroundKind) -> HullTick {
        self.tilt = approach(self.tilt, self.tilt_goal, self.tilt_speed * dt);
        let drive = self.drive(dt, ground);
        self.tick(dt, substeps, drive)
    }

    /// Where its suspension is to tilt it, and how fast, see `Turret::hull_tilt`: none
    /// levels it back, as fast as it last tilted.
    pub fn aim_tilt(&mut self, tilt: Option<HullTilt>) {
        self.tilt_goal = tilt.map_or(0.0, |tilt| tilt.goal);
        if let Some(tilt) = tilt {
            self.tilt_speed = tilt.speed;
        }
    }

    /// Whether it rests this tick, still on the ground long enough: nothing to move,
    /// nothing to send.
    pub fn rests(&mut self) -> bool {
        self.still = if self.is_still() { self.still.saturating_add(1) } else { 0 };
        self.still > REST_TICKS
    }

    /// Whether it is still on the ground, its controls released: no speed or turning
    /// to speak of, on the ground plane or in 3D, see [`REST_SPEED`] and [`REST_SPIN`].
    fn is_still(&self) -> bool {
        self.touching
            && self.drive_flags().is_empty()
            && self.aim_turn().is_none()
            && self.thrust.is_none()
            && self.speed.abs() < REST_SPEED
            && self.slide.abs() < REST_SPEED
            && self.yaw_rate.abs() < REST_SPIN
            && self.steer.abs() < REST_SPIN
            && self.tracks.iter().all(|track| track.abs() < REST_SPEED)
            && self.linear_velocity.length() < REST_SPEED
            && self.angular_velocity.length() < REST_SPIN
    }

    /// Wake it from rest: another vehicle may push it.
    pub fn wake(&mut self) {
        self.still = 0;
    }

    /// Set off for a tick of `dt` seconds: what it is about to ram damaged, and broken out
    /// of its way before it moves, or stopping it as walls do; then its body takes what
    /// hits and rams left on the ground plane since its last tick.
    pub fn set_off(&mut self, dt: f32, space: &Space, rubble: &mut Rubble) {
        self.ram(dt, space, rubble);
        self.speeds_to_body();
    }

    /// The end of a tick: its speeds on the ground plane read back from its body, and
    /// the map's edge.
    pub fn finish(&mut self, bounds: Option<(Vec2, Vec2)>) {
        self.speeds_from_body();
        if let Some(bounds) = bounds {
            self.keep_within(bounds);
        }
    }

    // -- Its orientation --

    /// Its roll, pitch and yaw, in radians, the order position updates carry them: rolled
    /// positively right side up, pitched positively nose down. A yaw of 0 faces +Z, and
    /// turning right increases it.
    pub fn direction(&self) -> Vec3 {
        let (yaw, pitch, roll) = self.orientation.to_euler(EulerRot::YXZ);
        Vec3::new(roll, pitch, yaw)
    }

    /// Its roll, pitch and yaw as its clients are shown them, see [`Self::direction`]:
    /// tilted by its suspension about its middle, see [`Self::tilt`], which they draw
    /// its hull and its suspension from.
    pub fn shown_direction(&self) -> Vec3 {
        let (yaw, pitch, roll) = self.aiming_rotation().to_euler(EulerRot::YXZ);
        Vec3::new(roll, pitch, yaw)
    }

    /// Turn it to a roll, pitch and yaw, see [`Self::direction`].
    #[cfg(test)]
    pub fn set_direction(&mut self, direction: Vec3) {
        self.orientation = rotation_of(direction);
    }

    /// Its yaw, see [`Self::direction`].
    pub fn yaw(&self) -> f32 {
        self.orientation.to_euler(EulerRot::YXZ).0
    }

    /// The hull's orientation: yaw about Y, then pitch about X (nose down), then roll
    /// about Z (right side up), as the client's matrices compose them.
    pub fn rotation(&self) -> Quat {
        self.orientation
    }

    /// The orientation its turret and gun aim from: the hull's, pitched by its
    /// suspension's tilt about its middle, see [`Self::tilt`].
    pub fn aiming_rotation(&self) -> Quat {
        self.orientation * Quat::from_rotation_x(self.tilt)
    }

    /// Whether its place, its orientation and its speeds are all finite numbers, as a
    /// step should leave them.
    pub fn is_finite(&self) -> bool {
        self.position.is_finite()
            && self.orientation.is_finite()
            && self.linear_velocity.is_finite()
            && self.angular_velocity.is_finite()
            && self.speed.is_finite()
            && self.slide.is_finite()
            && self.yaw_rate.is_finite()
    }

    /// Put it back at this pose, still, and awake.
    pub fn reset_to(&mut self, pose: HullPose) {
        self.position = pose.position;
        self.orientation = pose.orientation;
        self.stop();
    }

    /// Have it fly through everything, see [`Vehicle::fly`], or fall under its weight
    /// again from where it is: still, either way.
    pub fn set_noclip(&mut self, noclip: bool) {
        self.noclip = noclip;
        self.stop();
    }

    /// Put it back on its tracks, on its roof or its side say: level at the heading its
    /// nose has, [`UPRIGHT_LIFT`] above its origin, still, and awake for its body to drop
    /// onto them. Its origin is under its tracks, which lay above or beside the rest of
    /// it, so the rest of it starts above that, clear of what it lay on.
    pub fn set_upright(&mut self) {

        let nose = self.orientation * Vec3::Z;
        let yaw = nose.x.atan2(nose.z);

        self.orientation = Quat::from_rotation_y(yaw);
        self.position.y += UPRIGHT_LIFT;
        self.stop();

    }

    /// Stop it still, and wake it for its body to settle.
    fn stop(&mut self) {
        self.linear_velocity = Vec3::ZERO;
        self.angular_velocity = Vec3::ZERO;
        self.speed = 0.0;
        self.slide = 0.0;
        self.yaw_rate = 0.0;
        self.wake();
    }

    // -- Its motion on the ground plane --

    /// Set its speeds along and across its heading from a velocity on the ground plane.
    fn set_velocity(&mut self, velocity: Vec3) {
        let (heading, right) = self.axes();
        self.speed = velocity.dot(heading);
        self.slide = velocity.dot(right);
    }

    /// Its heading and its right on the ground plane.
    fn axes(&self) -> (Vec3, Vec3) {
        let yaw = self.yaw();
        let heading = Vec3::new(yaw.sin(), 0.0, yaw.cos());
        let right = Vec3::new(yaw.cos(), 0.0, -yaw.sin());
        (heading, right)
    }

    /// How fast the point at `arm` from its middle moves on the ground plane, in m/s: its
    /// velocity and its yaw rate's.
    fn point_velocity(&self, arm: Vec2) -> Vec2 {
        self.velocity().xz() + Vec2::new(arm.y, -arm.x) * self.yaw_rate
    }

    /// Its velocity on the ground plane, in m/s.
    pub fn velocity(&self) -> Vec3 {
        let (heading, right) = self.axes();
        heading * self.speed + right * self.slide
    }

    /// Its collision box on the ground plane, upright: where it touches destructibles.
    fn footprint(&self) -> Footprint {
        let (sin, cos) = self.yaw().sin_cos();
        let heading = Vec2::new(sin, cos);
        let right = Vec2::new(cos, -sin);
        let [min, max] = self.mobility_def.bounds;
        let center = (min + max) / 2.0;
        let half = (max - min) / 2.0;
        Footprint {
            middle: self.position.xz() + heading * center.z + right * center.x,
            heading,
            right,
            half: Vec2::new(half.x, half.z),
        }
    }

}

/// A hull's collision box on the ground plane, upright: its middle, its heading and right
/// axes, and its half sizes across then along.
#[derive(Debug, Clone, Copy)]
struct Footprint {
    middle: Vec2,
    heading: Vec2,
    right: Vec2,
    half: Vec2,
}

impl Footprint {

    /// Its corners.
    fn corners(&self) -> [Vec2; 4] {
        [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)]
            .map(|(along, across)| self.middle + self.heading * along * self.half.y + self.right * across * self.half.x)
    }

}

/// The colour of a plant's hull drawn to be debugged, by how much it hides, its
/// `density`: red for none, yellow for half of [`DEBUG_FOLIAGE_DENSE`], a dry tree's,
/// green from it on, as bright as `shade`, of 1.
fn debug_foliage_color(density: f32, shade: f32) -> Vec4 {
    let share = (density / DEBUG_FOLIAGE_DENSE).clamp(0.0, 1.0);
    let red = (2.0 * (1.0 - share)).min(1.0);
    let green = (2.0 * share).min(1.0);
    Vec4::new(red * 255.0 * shade, green * 255.0 * shade, 0.0, 255.0)
}

/// A value moved toward a goal by at most `step`, without going past it.
fn approach(value: f32, goal: f32, step: f32) -> f32 {
    value + (goal - value).clamp(-step, step)
}

/// The orientation of a roll, pitch and yaw, see [`Hull::rotation`].
fn rotation_of(direction: Vec3) -> Quat {
    Quat::from_rotation_y(direction.z) * Quat::from_rotation_x(direction.y) * Quat::from_rotation_z(direction.x)
}

/// An angle in `(-π, π]`.
pub fn wrap_angle(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let wrapped = angle.rem_euclid(TAU);
    if wrapped > PI { wrapped - TAU } else { wrapped }
}


#[cfg(test)]
mod tests {

    use wgtk::space::statics::{StaticBodyKind, Statics};

    use crate::res::item_def::{HullAimingDef, HullPitchDef, PitchCurve};

    use super::fixture::{blocks, chieftain, chieftain_aiming, chieftain_mobility, slope, GUN_HEIGHT};
    use super::*;

    /// A wall 40 m wide and 3 m high across +Z at 40 m, shells passing it if
    /// `shells_pass`, a light fence say.
    fn fence(shells_pass: bool) -> Space {
        let [a, b, c, d] = [
            Vec3::new(-20.0, 0.0, 40.0),
            Vec3::new(20.0, 0.0, 40.0),
            Vec3::new(20.0, 3.0, 40.0),
            Vec3::new(-20.0, 3.0, 40.0),
        ];
        let triangles = [[a, b, c], [a, c, d]].map(|points| StaticTriangle {
            shells_pass,
            ..StaticTriangle::new(points, 1, 0, StaticBodyKind::Solid)
        });
        Space {
            statics: Statics::from_triangles(triangles.to_vec()),
            ..Space::default()
        }
    }

    #[test]
    fn sees_over_and_round_walls_not_through() {

        // A wall 40 m off, so that a 100 m line meets it in its fifth piece.
        let space = blocks(&[(Vec3::new(-20.0, 0.0, 39.0), Vec3::new(20.0, 3.0, 41.0))]);
        let world = World::new(&space, None);
        let from = Vec3::new(0.0, 2.0, 0.0);
        assert!(!world.sees(from, Vec3::new(0.0, 2.0, 100.0)));
        // Over it, round it, short of it.
        assert!(world.sees(Vec3::new(0.0, 5.0, 0.0), Vec3::new(0.0, 5.0, 100.0)));
        assert!(world.sees(from, Vec3::new(-60.0, 2.0, 100.0)));
        assert!(world.sees(from, Vec3::new(0.0, 2.0, 35.0)));
        // Nor into the ground.
        assert!(!world.sees(from, Vec3::new(0.0, -1.0, 30.0)));

        // A wall shells fly through hides nothing.
        let space = fence(false);
        assert!(!World::new(&space, None).sees(from, Vec3::new(0.0, 2.0, 100.0)));
        let space = fence(true);
        assert!(World::new(&space, None).sees(from, Vec3::new(0.0, 2.0, 100.0)));

    }


    #[test]
    fn sets_upright_at_its_heading() {

        // On its roof, its nose 30° right of +Z.
        let mut hull = chieftain();
        hull.set_direction(Vec3::new(std::f32::consts::PI, 0.0, 30f32.to_radians()));
        hull.linear_velocity = Vec3::new(0.0, -2.0, 1.0);
        let height = hull.position.y;

        hull.set_upright();
        assert!((hull.rotation() * Vec3::Y).y > 0.9999);
        assert!((hull.yaw() - 30f32.to_radians()).abs() < 1e-4);
        assert_eq!(hull.linear_velocity, Vec3::ZERO);
        assert!((hull.position.y - height - UPRIGHT_LIFT).abs() < 1e-5);

    }

    #[test]
    fn flies_where_its_gun_aims() {

        // Its gun 30° up, facing +Z, full forward.
        let mut vehicle = Vehicle::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility(), chieftain_aiming());
        vehicle.hull.set_noclip(true);
        vehicle.turret.pitch = -30f32.to_radians();
        vehicle.hull.flags = MovementFlags::FORWARD;

        vehicle.fly(1.0, None);
        let top = vehicle.hull.mobility_def.speed_forward;
        let expected = Vec3::new(0.0, 0.5, 30f32.to_radians().cos()) * top;
        assert!(vehicle.hull.position.distance(expected) < 1e-3, "{:?} for {expected:?}", vehicle.hull.position);
        assert!((vehicle.hull.rotation() * Vec3::Y).y > 0.9999);

    }

    #[test]
    fn its_hull_aims_a_gun_that_barely_turns() {

        // A gun turning 3° either way, a point 30° right of +Z.
        let aiming = AimingDef {
            yaw_limits: Some((-3f32.to_radians(), 3f32.to_radians())),
            hull_aiming: Some(HullAimingDef { yaw: true, pitch: None }),
            ..chieftain_aiming()
        };
        let mut world = World::new(Arc::new(slope(0.0)), None);
        let id = world.add(Vehicle::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility(), aiming));
        let right = 30f32.to_radians();
        world.vehicle_mut(id).turret.track(Vec3::new(right.sin(), 0.0, right.cos()) * 100.0);

        // Its hull turns to it, its gun doing the rest.
        for _ in 0..50 {
            world.step(0.1);
        }
        let vehicle = world.vehicle(id);
        let hull_yaw = vehicle.hull.yaw();
        assert!((hull_yaw - right).abs() < 0.001, "{}", hull_yaw.to_degrees());
        assert!((hull_yaw + vehicle.turret.yaw - right).abs() < 0.5f32.to_radians(), "{}", vehicle.turret.yaw.to_degrees());

        // Its hull locked, it stays.
        world.vehicle_mut(id).turret.hull_auto_rotate = false;
        world.vehicle_mut(id).turret.track(Vec3::new(-100.0, 0.0, 0.0));
        world.step(0.1);
        assert_eq!(world.vehicle(id).hull.aim, None);
        world.vehicle_mut(id).turret.hull_auto_rotate = true;

        // Driven, its hull is the driver's, its gun straight.
        let vehicle = world.vehicle_mut(id);
        vehicle.turret.aiming_def.static_yaw = Some(0.0);
        vehicle.hull.flags = MovementFlags::FORWARD;
        world.step(0.1);
        assert_eq!(world.vehicle(id).turret.yaw, 0.0);

    }


    #[test]
    fn a_thrust_pushes_it_ahead_and_lifts_its_nose() {

        // Two Chieftains driving ahead from a standstill, one pushed 70 kN for half a
        // second from below and behind its centre of mass, as a BZ-75's boosters push.
        let mut world = World::new(Arc::new(slope(0.0)), None);
        let pushed = world.add(Vehicle::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility(), chieftain_aiming()));
        let other = world.add(Vehicle::new(Vec3::X * 20.0, Vec3::ZERO, chieftain_mobility(), chieftain_aiming()));
        for id in [pushed, other] {
            world.vehicle_mut(id).hull.flags = MovementFlags::FORWARD;
        }
        world.vehicle_mut(pushed).hull.thrust = Some(HullThrust {
            force: Vec3::Z * 70_000.0,
            point: Vec3::new(0.0, -1.7, -2.1),
        });

        let mut lift: f32 = 0.0;
        for _ in 0..5 {
            world.step(0.1);
            lift = lift.max((world.vehicle(pushed).hull.rotation() * Vec3::Z).y.asin());
        }

        // It went faster, its nose up a little while pushed.
        let speeds = [pushed, other].map(|id| world.vehicle(id).hull.speed);
        assert!(speeds[0] > speeds[1] + 0.3, "{speeds:?}");
        assert!(lift > 0.0, "{}", lift.to_degrees());

    }

    #[test]
    fn its_hull_turns_for_a_turret_that_turns_only_so_far() {

        // A turret turning 10° either way, a point 40° left of +Z: the hull turns until
        // the point is at their edge, 30° left, at full speed, a Chieftain's 28°/s, give
        // or take what it carries on once there.
        let aiming = AimingDef {
            yaw_limits: Some((-10f32.to_radians(), 10f32.to_radians())),
            ..chieftain_aiming()
        };
        let mut world = World::new(Arc::new(slope(0.0)), None);
        let id = world.add(Vehicle::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility(), aiming));
        let left = -40f32.to_radians();
        world.vehicle_mut(id).turret.track(Vec3::new(left.sin(), 0.0, left.cos()) * 100.0);

        for _ in 0..12 {
            world.step(0.1);
        }
        let vehicle = world.vehicle(id);
        let hull_yaw = vehicle.hull.yaw();
        assert!((hull_yaw + 30f32.to_radians()).abs() < 0.3f32.to_radians(), "{}", hull_yaw.to_degrees());
        assert!((hull_yaw + vehicle.turret.yaw - left).abs() < 0.5f32.to_radians(), "{}", vehicle.turret.yaw.to_degrees());

    }


    #[test]
    fn its_suspension_tilts_it_for_a_gun_that_barely_pitches() {

        // A turret's gun pitching 2° either way, its hull tilting 11° either way at
        // 7.5°/s, not turning to aim, a point 10° up ahead.
        let aiming = AimingDef {
            min_pitch: pitch_all_around(-2.0),
            max_pitch: pitch_all_around(2.0),
            hull_aiming: Some(HullAimingDef {
                yaw: false,
                pitch: Some(HullPitchDef {
                    speed: 7.5f32.to_radians(),
                    min: -11f32.to_radians(),
                    max: 11f32.to_radians(),
                }),
            }),
            ..chieftain_aiming()
        };
        let mut world = World::new(Arc::new(slope(0.0)), None);
        let id = world.add(Vehicle::new(Vec3::ZERO, Vec3::ZERO, chieftain_mobility(), aiming));
        let up = 10f32.to_radians();
        world.vehicle_mut(id).turret.track(Vec3::new(0.0, up.sin(), up.cos()) * 100.0 + Vec3::Y * GUN_HEIGHT);

        // Its hull tilts nose up as it aims, its body on its tracks, its gun doing the
        // rest.
        for _ in 0..40 {
            world.step(0.1);
        }
        let vehicle = world.vehicle(id);
        let body = (vehicle.hull.rotation() * Vec3::Z).y.asin();
        let gun = vehicle.turret.gun_aim(&vehicle.hull).velocity.normalize();
        assert!((vehicle.hull.tilt + 8f32.to_radians()).abs() < 1e-3, "{}", vehicle.hull.tilt.to_degrees());
        assert!(body.abs() < 0.5f32.to_radians(), "{}", body.to_degrees());
        assert!((gun.y.asin() - up).abs() < 0.5f32.to_radians(), "{}", gun.y.asin().to_degrees());

        // Behind, its turret turned back, it tilts nose down.
        world.vehicle_mut(id).turret.track(Vec3::new(0.0, up.sin(), -up.cos()) * 100.0 + Vec3::Y * GUN_HEIGHT);
        for _ in 0..80 {
            world.step(0.1);
        }
        let tilt = world.vehicle(id).hull.tilt;
        assert!((tilt - 8f32.to_radians()).abs() < 1f32.to_radians(), "{}", tilt.to_degrees());

        // Back and to the right, at a point 5° up, it tilts nose down enough for its
        // gun to reach it, though tilting pitches the gun less there.
        let up = 5f32.to_radians();
        let back_right = Vec3::new(1.0, 0.0, -1.0).normalize() * up.cos() + Vec3::Y * up.sin();
        world.vehicle_mut(id).turret.track(back_right * 100.0 + Vec3::Y * GUN_HEIGHT);
        for _ in 0..80 {
            world.step(0.1);
        }
        let vehicle = world.vehicle(id);
        let gun = vehicle.turret.gun_aim(&vehicle.hull).velocity.normalize();
        assert!(vehicle.hull.tilt > 3f32.to_radians(), "{}", vehicle.hull.tilt.to_degrees());
        assert!((gun.y.asin() - up).abs() < 0.5f32.to_radians(), "{}", gun.y.asin().to_degrees());

        // Aside, it doesn't tilt at all.
        let up = 10f32.to_radians();
        world.vehicle_mut(id).turret.track(Vec3::new(up.cos(), up.sin(), 0.0) * 100.0 + Vec3::Y * GUN_HEIGHT);
        for _ in 0..80 {
            world.step(0.1);
        }
        let tilt = world.vehicle(id).hull.tilt;
        assert!(tilt.abs() < 0.5f32.to_radians(), "{}", tilt.to_degrees());

    }


    /// A pitch limit of `degrees` whatever the turret's yaw.
    fn pitch_all_around(degrees: f32) -> PitchCurve {
        let pitch = degrees.to_radians();
        PitchCurve(vec![(0.0, pitch), (std::f32::consts::TAU, pitch)])
    }

}
