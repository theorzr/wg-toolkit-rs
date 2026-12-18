//! A hull's rigid body and its tracks: how gravity, its suspension and its tracks move
//! it in 3D ([`Hull::begin_step`], [`Hull::solve_pass`], [`Hull::end_step`]).
//!
//! A hull is a rigid body: a position and an orientation, the velocity of its centre of
//! mass and its spin about each axis of the world, its weight as its mass and a box's
//! inertia. Its two tracks each have their own speed, their belt's, and a little mass,
//! which the client animates. Each tick moves them in [`SUBSTEPS`] steps of 10 ms, more
//! and shorter ones when it goes fast, see [`Hull::substeps`]:
//!
//! ```text
//!   for each step:
//!     1. its weight, at its centre of mass
//!     2. where its contacts touch the space, its terrain and its static models alike
//!          (see the contacts module), and its springs other vehicles' boxes: its
//!          springs and its tracks' ends push it up, those past their travel are
//!          stopped; its boxes are held off what they touch
//!     3. gravity and the springs accelerate it, against its mass and inertia
//!     4. its contacts touching the space are held, as impulses (solve): no deeper,
//!          its tracks hold it across and pass its drive's push and turning on to the
//!          ground (see the drive module), the rest scrapes
//!     5. it moves
//!   then its speeds on the ground plane are read back from it
//! ```
//!
//! In a world, its vehicles' steps go together, see `World::step`: in the same passes
//! as each is held off the space, they are held apart where they touch, see the
//! `collision` module.
//!
//! # In water
//!
//! Water doesn't touch it: it drives on the bottom as on dry ground, nothing holding it
//! up nor dragging it, as the real server drives vehicles through fords at their speed
//! on land. Drowning is the battle's, see `BattleVehicle::drowns`.
//!
//! # Its suspension
//!
//! Its suspension pushes it up under each of its road wheels, or its general wheels: a
//! spring and a damper at each, sharing its weight, sinking `SAG` at rest so that its
//! origin is on the ground. Each road wheel's spring finds what is under it by a ray
//! down its hull from its wheel's centre, the space's terrain and static models alike;
//! each general wheel's tyre, by where it touches them, see below. Its tracks' ends,
//! around its idlers and sprockets, touch it too: spheres down to the nearest road
//! wheel, which meet a rock or a step before its first road wheel does. Each pushes as
//! a spring from where it is deepest in what it touches, along its normal, and gives up
//! its hull as the track there does: the wheel at its end is on the hull, and gives
//! nothing; toward the road wheel, as much of its travel as it is of the way to it, and
//! as what it touches faces up its hull. A step the track's front meets lifts its nose
//! as the track rides onto it, rather than the hull sinking into it until its belly
//! meets it; a wall, facing across its hull, gets no give and stops it at once. The
//! rest of it is rigid: its hull's boxes and its turret's, which stop it on what is
//! higher than its tracks, and on the ground when it rolls over. See the `contacts`
//! module for their shapes. The pushes' torques roll and pitch it, and its spin carries
//! on from a step to the next: it bounces, rocks, and tips.
//!
//! ```text
//!   back                                           front
//!           _______________________________________
//!          |                   x                   |           x   centre of mass
//!          |_______________________________________|           |   a spring, from the hull
//!       (O)     |     |     |     |     |     |     (O)            down to its road wheel
//!        #\     o     o     o     o     o     o     /#         o   road wheels
//!          #\___*_____*_____*_____*_____*_____*___/#           *   where it pushes: the track
//!     ===================================================          on the ground under it
//!                          ground                             (O)  sprocket, idler
//!                                                              #   the track around them,
//!                                                                  sprung up the hull
//!
//!   for a spring, its ray down from its wheel's centre, h above *, hitting at distance r:
//!                 depth = h + SAG - r                    (no hit: it is in the air)
//!                 push  = k * depth + d * (how fast depth grows), up, at the hit,
//!                         that speed no more than DAMPER_MOST_SPEED either way
//!                 SAG   = g / w^2,  w = 2 pi * SUSPENSION_FREQUENCY
//!
//!   what a tyre or a track's end touches, of normal n, the hull's up u, lifts it by
//!                 lift   = (n . u) / max(n . u, GIVE_LEAST_FACING_UP)^2
//!
//!   for a tyre, hanging SAG lower than at rest, d_i deep in each of what it touches:
//!                 depth  = max d_i * lift_i                how far its wheel rises
//!                 c      = min(depth, SAG + SUSPENSION_TRAVEL), on another vehicle
//!                          min(depth, SAG + SUSPENSION_TRAVEL + BUMP_STOP_TRAVEL)
//!                 b      = max(c - SAG - SUSPENSION_TRAVEL, 0)   how deep in its bump stop
//!                 push   = (k * c + d * (how fast depth grows)
//!                           + BUMP_STOP_STIFFNESS * k * b
//!                           + BUMP_STOP_DAMPING * d * b / BUMP_STOP_TRAVEL
//!                             * max(how fast depth grows, 0)) * lift, along n,
//!                          that of the one it rises most for
//!
//!   for a track's end, s of the way from its end's wheel to its nearest road wheel,
//!   deepest d in what it touches:
//!                 travel = SUSPENSION_TRAVEL * s
//!                 push   = (k * min(d * lift, travel)
//!                           + d * (how fast it sinks along n) * lift) * lift, along n
//!   and, that road wheel's spring as deep as depth, it is risen up its hull by
//!                 rise   = s * clamp(depth - SAG, 0, SUSPENSION_TRAVEL)
//! ```
//!
//! A wheeled hull has no rays: each of its wheels is its tyre, on a spring of its own,
//! and what the tyre touches, the ground under it, a step's edge ahead of it, another
//! vehicle's box under it, its spring holds it off. What a tyre or a track's end gives
//! is its wheel rising up its hull: to clear what it touches by d along n, it rises
//! d / (n . u), its spring pushing as much harder, and what it touches pushes it back
//! along n as hard again over n . u. A step's edge low on a tyre, which it clears rising
//! a little, lifts it gently; one high on it, which it must rise far to clear, pushes it
//! hard, and it rises onto the step rather than sinking into its edge, its hull lifted
//! over it as it goes. A face nearly a wall lifts it less and less, none at all a wall,
//! which only stops it: a tyre scraping a wall doesn't rise up it off the ground. A
//! wheel risen off the ground in its vehicle's speed mode, see `Hull::wheels_risen`,
//! rests as much higher, and its spring's share of the weight goes to those still down,
//! as much as it is up: they sink as far as all of them did, and it touches only what is
//! higher than the ground under them. On another vehicle, past its travel, a tyre's
//! spring meets its bump stop, [`BUMP_STOP_TRAVEL`] long, stiffer and more damped the
//! deeper it sinks into it, as a real one crushes.
//!
//! In the space, a tyre's spring ends with its travel, pushing no harder past it, and
//! [`BUMP_STOP_TRAVEL`] further the tyre sinks into what it meets, as the live server's
//! do: only its sinking into it is stopped, as much as what it meets faces up, never its
//! driving into it, and it is moved back out along what it meets' normal, the less of its
//! part up the hull the steeper it is past [`ROLLER_FLAT`], no faster than
//! [`STOP_SPEED`], the hull keeping no speed from it. Driven fast into a step's edge, it
//! sinks into it and climbs out over a few tenths of a second, its hull losing a little
//! ground as it is moved back, rather than being thrown up. A hull's boxes sink so too
//! into the terrain and into what is driven up, a house's floor or a crushed car, up to
//! [`BOX_SINK_MOST`]: one driving up onto a house's floor slides over its edge, one
//! landing hard keeps its speed rather than catching the ground. Anything else stops
//! them hard: sinking, a box would keep its speed into a wall, its tracks grinding at
//! it. A tyre sunk as deep as its radius, or a box as deep as [`BOX_SINK_MOST`], is
//! stopped there along its normal as hard as anything, closing no faster than it may in
//! a step: no speed drives a hull through a wall.
//!
//! A track's end rises with its nearest road wheel so, as the track between them does:
//! on flat ground, its front springs giving as it brakes or dips, it stays as high over
//! the ground as at rest, rather than meeting it as a wheel without a spring and
//! bouncing the hull off it, as it did a light tank with its idler low by its first road
//! wheel.
//!
//! A spring gives [`SUSPENSION_TRAVEL`] past where it rests, a tyre's on another vehicle
//! its bump stop more, then stops hard: its contact sinks no deeper, an impulse stopping
//! it as the ground does, and a hull landing from a ledge stops on its tracks rather
//! than going into the ground. A track's end stops hard past its travel too, along its
//! normal. What sank past is moved back out without the hull keeping any speed from it
//! (a split impulse, see `Hull::solve_pass`), or it would be thrown up.
//!
//! # Its tracks
//!
//! Its tracks pass its drive on to the ground, see the `drive` module: a push along its
//! heading toward a target speed, within a range of force, and a torque toward a turning
//! speed, `steer`. Across, they hold it from sliding sideways. All of it is solved in
//! each step, after gravity and the springs, as impulses over its contacts touching the
//! ground ([`Hull::solve_pass`]), [`CONTACT_PASSES`] passes of them, sequential impulses:
//! each is held in turn, those held moving the others, and each's sum over the passes
//! is bounded, not each pass's. A step:
//!
//! ```text
//!   before the passes   rolling friction at each contact of its tracks: against its
//!                       motion along them, within rolling friction · its load
//!                       its drive's target and force range, at its speed at p,
//!                       see DriveForces::along
//!   each pass:        its tracks together, first:
//!                       1. along: pushed at p toward the target, within the force
//!                          range · h and what of their grip turning leaves
//!                       2. turning: about n toward steer, within what of their grip
//!                          pushing along leaves
//!                     then at each contact, back and forth, so that nothing pushes it
//!                     into what it touches last:
//!                       3. held off: a spring past its travel sinks no further, up; a
//!                          tyre or a box sinking into the space sinks no further, up,
//!                          as much as what it meets faces up; a tyre or a box sunk as
//!                          deep as it may, or a track's end, gets no deeper along its
//!                          normal
//!                       4. a track's: held across, at under, within its side grip;
//!                          its end or a tyre, climbing what it meets, see below
//!                          any other: scrapes, within SCRAPE_FRICTION · how hard pressed
//!                          · (1 − how much it is under its belly), up or down no more
//!                          than its weight would
//!                       5. in what it touches: moved back out, split
//!   after the passes    its belts (see the end of this section)
//! ```
//!
//! where, for its tracks' contacts touching the ground, each pressed with `Nᵢ` in the
//! step (its spring's push, and how hard it is held off so far), at `armᵢ` from the
//! centre of mass, `xᵢ` of it across its tracks, `h` the step:
//!
//! ```text
//!   n      their ground's normal, all their contacts' together; along, across: its axes
//!   N      = Σ Nᵢ                                     how hard they are pressed in all
//!   p      = Σ Nᵢ · armᵢ / N, its part across taken out, raised    where they push it
//!                                                                     along
//!   under  = armᵢ − along · (armᵢ · along), raised    where a contact holds it across
//!   raised r = r − n · (r · n) · FRICTION_HEIGHT      toward its centre of mass
//!   μ      = TRACK_GRIP, or WHEEL_ROLLING_GRIP on wheels
//!   G      = μ · grip(slope along) · N                their grip along
//!   C      = μ · grip(slope along) · Σ Nᵢ · |xᵢ|      their grip turning it,
//!            TURNING_GRIP_IN_CONTACT times that while its body touches something
//!
//!   along     Δ = (target − (v + ω × p) · along) / k(p, along)
//!   turning   Δ = (steer − ω · n) / (n · I⁻¹ n)
//!   across    Δ = −((v + ω × under) · across) / k(under, across)
//!             k(r, a) = 1/m + (r × a) · I⁻¹ (r × a), how much an impulse moves r along a
//!
//!   shared    |along| / G + |turning| / C ≤ 1
//!   across    within side grip · grip(slope across) · Nᵢ, on wheels Nᵢ its spring's
//!             push alone, · √(1 − used²), used = along · rolling / G within 0 and 1,
//!             rolling its speed along within ±1 m/s
//! ```
//!
//! The grips are shared as two tracks would: each carries half the push along, and the
//! torque as opposite pushes, `along / 2 ± turning / (2x)`, so the most both can take
//! together is a diamond. Across, a track's contact holds as hard whatever they push
//! along, as the game's tracks' flat side friction does (`flatSideFriction`): pushing
//! flat out against a wall or another vehicle, the hull isn't slid sideways by what
//! rubs on its nose. While its body touches something, a box or a track's end held off
//! the space, or another vehicle, their grip turning it is [`TURNING_GRIP_IN_CONTACT`]
//! times harder, as the game's `gimlet` is: the diamond leaves them little of it pushing
//! flat out, and pressed against a rock or another vehicle the hull would be swung
//! round it. A wheel holds across what grip their push the way it rolls leaves it, an
//! ellipse: speeding up hard, it slides out of turns; braking, it keeps its line. What
//! holds its heading takes none of it, as the game's wheels hold it with their grip
//! across at each axle: pushed at its nose, a wheeled hull swings, rather than sliding
//! away sideways. A tyre grips as hard as its spring presses it, not as hard as what
//! stops it sinking further: landing on one tyre first, the hull isn't swung round it.
//! Grip falls with the ground's
//! slope as the game's slope grip says ([`SLOPE_GRIP_ALONG`], [`SLOPE_GRIP_ACROSS`]):
//! on a slope too steep, gravity, which the springs and the body bear, takes the hull
//! back down it, its tracks spinning.
//!
//! Each push is where it moves only what it is for. Along, at `p`, its part across
//! taken out: it doesn't turn the hull, even pressed harder on one track on a slope
//! across. Across, at `under`, a contact's arm without its part along: it holds what
//! slides the hull, not what turns it, so the hull turns only as its steering says,
//! as the game's do. Both are under the centre of mass, raised from the ground toward
//! it as the game's are, [`FRICTION_HEIGHT`]: the hull squats a little as it speeds up
//! and leans a little out of turns, and pushing another vehicle it doesn't rear up.
//!
//! A contact's side grip is [`TRACK_GRIP`], and [`SIDE_GRIP`], less, on its handbrake:
//! a turning hull holds its line, and a drifting one slides on, its velocity kept as
//! its hull swings round it, as the real ones did. Blocked, its tracks hold it the less
//! across the slower it slides across, down to [`SIDE_GRIP_LEAST`] of it, see
//! [`SIDE_GRIP_SPEED`]: its drift builds up as it swings. Let off, its tracks grip
//! again at once, its swing easing off as slowly as it drifts (see the drive module's
//! `DRIFT_ROTATION_FALL`). On its handbrake, its blocked tracks slide along the ground rather than roll:
//! the force range along is their sliding grip, [`SLIDE_GRIP`] of how hard they press,
//! and the grips aren't shared, its steering swinging it as it slides.
//!
//! On wheels, it keeps to its wheels' line as on rails, as the game's does: they hold
//! it across with their tyres' grip, [`WHEEL_TYRE_GRIP`], and what its own turning
//! asks of them, its speed along times how fast it turns, up to [`WHEEL_SIDE_GRIP`],
//! level with its centre of mass, so that it doesn't lean out of its turns, however
//! tight. Pushed from outside, parked or going straight, only its tyres hold it, and
//! it slides away before it tips over. Each wheel holds where it is, against what
//! slides it across but as its steering turns the hull: so it turns the hull toward
//! its steering, rather than its drive's turning, and pushed off its middle, the hull
//! pivots on the wheels that hold, the more the further off. Blocked, on its
//! handbrake, they slide, holding it across with [`WHEEL_LOCKED_GRIP`] of how hard they
//! press and along with [`WHEEL_SLIDE_GRIP`], less: its velocity follows its hull
//! round as it swings, a slide's width behind, as the real EBR 105's drifts do.
//!
//! After the passes, each belt's speed is set: blocked, 0; gripping, if the grip didn't
//! cut the push along, the ground's speed under it, the middle of its contacts'; else
//! it spins, from the ground's speed if it touches it, toward what its drive asks of it
//! ([`DriveForces::track_goal`]), as hard as half the engine's torque, or of its brakes, can
//! spin [`TRACK_MASS`] of the vehicle's weight.
//!
//! A track's end meeting a step or a rock face head on climbs it, its belt gripping
//! the face: pushed up it, along the hull's heading, toward the belt's speed, within
//! [`CLIMB_GRIP`] of how hard it is held off it, the more the more the face faces up:
//! a step's edge it climbs, a wall hardly. Only held off, the hull would lose its
//! speed to every step its tracks' fronts meet, where the game's ride up. A tyre
//! climbs what it meets so too, with its grip, [`WHEEL_TYRE_GRIP`], of how hard its
//! spring presses it on it, the more the more what it meets turns from the ground under
//! its wheels: past its travel, a step's edge stops its wheel, and it would push the
//! hull back off it rather than up.
//!
//! Its tracks lie on the ground under all of their contacts: their normal `n`, which
//! their springs push along too, is theirs together, so that a bump shorter than they
//! are lifts them but doesn't throw them back.
//!
//! A contact in the air, or barely touching, holds nothing: over a crest its front
//! tracks unload, and over a ledge the hull tips off it rather than being held on. With
//! no contact of its tracks on the ground, or tilted past [`TRACKS_UPRIGHT`], it is
//! `airborne`: its tracks push nothing and run free, and it keeps going, turning and
//! tumbling as it went, until it lands.
//!
//! Its speeds, `speed` and `slide`, are then read back from its body, at its origin:
//! rolling about its tracks, its centre of mass swings, but its tracks don't slide.
//! Off a ledge it falls; with its centre of mass past an edge, its last contacts on it
//! tip it over, nose first. On its side or its roof, its rigid contacts scrape on the
//! ground, held back by [`SCRAPE_FRICTION`] of how hard they press on it, and it slides
//! to a stop there; its belly, flat under it, slides over what it rests on, the less
//! the more it is tilted off it. Up or down, each holds it back no harder than its weight pulls it
//! down: a hull rammed into a wall, stopped by a push many times its weight, isn't
//! dragged into the ground by its scraping, nor lifted up the wall. Its tracks' contacts
//! touching a wall grip it only along the wall: pressed into it, they don't pull the
//! hull further in. Where nothing is under it at all, off the terrain, its tracks drive
//! it as if they gripped without slipping.

use std::f32::consts::{SQRT_2, TAU};
use std::iter;

use glam::{Mat3, Quat, Vec3, Vec4};
use smallvec::SmallVec;

use wgtk::space::contact::{SpaceContact, SpaceCuboid, SpaceSurface};
use wgtk::space::statics::{StaticBodyKind, StaticTriangle};
use wgtk::space::Space;

use crate::base::debug::{self, DebugChannel};
use crate::game::item_defs::MobilityDef;

use super::contacts::{tyre_reach_toward, tyre_reach, tyre_edge, HullContact, HullContactShape, MAX_CONTACTS};
use super::{approach, Hull, Rubble, GRAVITY};
use super::drive::{DriveForces, TrackSide};
use super::collision::HullSolid;


/// How many steps a tick's motion of a hull's body is integrated in: 10 ms each, short
/// enough for its suspension's springs. More when it goes fast, see [`Hull::substeps`].
pub const SUBSTEPS: usize = 10;
/// The farthest a point of a hull's body moves in one of its steps, in metres: one going
/// faster moves in more steps than [`SUBSTEPS`], so that it doesn't drive through a rock
/// or a wall in one, as a dev's `/boost` lets it. Our choice: at up to 30 m/s, faster
/// than any vehicle's own top speed on flat ground, it still moves in [`SUBSTEPS`].
const MAX_STEP_TRAVEL: f32 = 0.3;
/// The fastest a hull's body moves, in m/s, and spins, in rad/s, see [`Hull::end_step`].
/// Our choice, well above any vehicle's own: a body thrown faster by its solver, or
/// driven faster by a dev's `/speed`, stops there, and so does how far the others look
/// for it.
const MAX_BODY_SPEED: f32 = 300.0;
const MAX_BODY_SPIN: f32 = 30.0;
/// How fast a hull's pitching, its spin about its own axis across, slows in the air, in
/// rad/s each second, down to none: less the more of its weight its springs carry, none
/// on the ground. Fitted: the live server's EBR 105, thrown nose up or down off a jump,
/// pitches 10 to 60°/s more slowly each second in its longest flights.
const PITCH_BRAKE: f32 = 40.0f32.to_radians();
/// How fast a hull bounces on its suspension, in Hz, and how much of the damping that
/// would stop the bounce at once (critical) it has. Our choice, by feel: at 1.5 Hz the
/// hull sinks 14 cm into its springs at rest.
const SUSPENSION_FREQUENCY: f32 = 1.5;
const SUSPENSION_DAMPING: f32 = 0.7;
/// How fast a spring may sink or rise, in m/s, before its damper resists no harder: a
/// real damper's valves open past such a speed. A tyre meeting an edge at speed must
/// rise far faster than its wheel's weight would let it, which would otherwise throw
/// the hull; yet a spring unloading over a crest is damped up to it, which keeps the
/// hull from being thrown off the crest. Fitted on the live server's EBR 105's jumps.
const DAMPER_MOST_SPEED: f32 = 2.0;
/// How much further than at rest a contact's spring gives, in metres, before it stops
/// hard, and a track's end from where it touches, by its share of the way to its
/// nearest road wheel, on what faces up its hull: past it,
/// the contact sinks no deeper, the hull's body stopped there as if rigid. Our choice:
/// the game's client springs give about as much before they harden, half their length
/// (`hardRatio`), and less, 15 cm, felt stiff, small bumps throwing a light tank up.
pub const SUSPENSION_TRAVEL: f32 = 0.25;
/// How much further than [`SUSPENSION_TRAVEL`] a tyre's spring gives on another vehicle,
/// in metres, into its bump stop, before it stops hard: a tyre driven fast onto a
/// vehicle, faster than its wheel rises, is slowed over it rather than stopped at once,
/// which would throw its hull up. Our choice.
const BUMP_STOP_TRAVEL: f32 = 0.10;
/// How much stiffer than its spring a tyre's bump stop is, as a multiple of the
/// spring's stiffness, over each metre it sinks into it. Our choice, fitted as
/// [`BUMP_STOP_TRAVEL`] was.
const BUMP_STOP_STIFFNESS: f32 = 10.0;
/// How much more a tyre's bump stop damps its spring's sinking than its damper does, as
/// a multiple of the damper's, at its end, and as much less as it is less deep in it:
/// it damps the tyre sinking into it, not rising out of it, and without
/// [`DAMPER_MOST_SPEED`]'s bound. Our choice, fitted as [`BUMP_STOP_TRAVEL`] was.
const BUMP_STOP_DAMPING: f32 = 3.0;
/// How deep a hull's box may sink into the terrain or into what is driven up, a house's
/// floor or a crushed car, in metres, before it is stopped hard: within it, it sinks as a
/// tyre does, see "Its suspension" in the module's documentation. Fitted: the live server's EBR 105's
/// box sits about 25 cm into a house's floor's edge as it drives up onto it.
const BOX_SINK_MOST: f32 = 0.25;
/// How far up its hull, as the share of its normal up the hull, what a tyre or a
/// track's end touches must face to lift it as a slope does, see `lift`: steeper, it
/// lifts it less and less, none at all a wall, so that a face nearly a wall, which it
/// would rise without bound to clear, neither pushes it back without bound nor lifts
/// its wheel off the ground. Our choice.
const GIVE_LEAST_FACING_UP: f32 = 0.1;
/// How far, in metres, a contact's depth in the ground may change in a step of a hull's
/// body for its damper to take it as the contact sinking: more is the ground jumping
/// under it, off an edge or onto a step. 5 m/s.
const DEPTH_JUMP: f32 = 0.05;
/// How near the space, in metres, a hull's tyres, tracks' ends and boxes touch it
/// already, at a negative depth: they close no more than the gap in a step, so they stop
/// on what they meet rather than in it. Our choice.
pub const CONTACT_MARGIN: f32 = 0.05;
/// How far off a static triangle the edge of a tyre reaching into it may be, in metres,
/// along the triangle, for the triangle to be under it, see [`tyre_depth`]. Our choice.
const TYRE_UNDER_MARGIN: f32 = 0.05;
/// How far below its centre of mass the space is looked for, in metres, when none of
/// its contacts touches anything: none at all, it is off the terrain.
const GROUND_SEARCH: f32 = 1000.0;
/// How much of how far a contact is past its travel it is pushed back out by in a step.
/// A contact is past it on landing, or meeting a step: pushed out at once, the hull
/// would be thrown off it. Our choice.
pub const STOP_RECOVERY: f32 = 0.2;
/// The fastest a contact past its travel is pushed back out, in m/s, see
/// [`STOP_RECOVERY`], and the fastest its ground's rise under it counts: a tyre sunk
/// into a step's edge climbs out of it no faster. Fitted: the live server's EBR 105
/// rises onto a house's floor no faster than 1.7 to 2.5 m/s.
pub const STOP_SPEED: f32 = 2.0;
/// How many times its tracks and its contacts touching the ground are each held in a
/// step, those held moving the others, see `Hull::solve_pass`: a hull landing on its nose
/// stops on its front contacts, and turns onto its back ones.
pub const CONTACT_PASSES: usize = 4;
/// How high its centre of mass is, as a share of its collision box's height. Our choice:
/// a hull's mass is low, its turret's higher.
const CENTER_OF_MASS_HEIGHT: f32 = 0.35;
/// How high, in m, the box a wheeled hull turns as is. From the game: `bodyHeight` in
/// `physics_shared.py`'s chassis defaults, the height of its physics hull's box.
const WHEELED_BODY_HEIGHT: f32 = 2.5;
/// How much harder a wheeled hull turns than its box, about its own axes (right, up,
/// heading). From the game: `hullInertiaFactors` of wheeled chassis in
/// `physics_shared.py`, (1, 1, 1.8); that its 1.8 is about the up axis is our choice.
const WHEELED_INERTIA_FACTORS: Vec3 = Vec3::new(1.0, 1.8, 1.0);
/// How much each of its tracks weighs, with what turns with it, its sprocket and its
/// wheels, as a share of the vehicle's weight: how fast its engine spins it off the
/// ground, and how hard landing pulls it to the ground's speed. Our choice.
const TRACK_MASS: f32 = 0.05;
/// How upright a hull must be for its tracks to grip, as its up axis' height: past 60°
/// of tilt, on its side or its roof, they hold nothing. Our choice.
const TRACKS_UPRIGHT: f32 = 0.5;
/// How much its tracks hold the ground where they touch it, rolling, along them and
/// across, as a share of how hard each contact presses on it: what passes its engine's
/// and brakes' push on to the hull, and holds it in its turns. Fitted: the real ones ask
/// at least 1.2 of them, braking at 14 m/s² and the Type 64 turning at 20 m/s, 14.6 m/s²
/// across; at 1.6, landing across a 24° slope, the Type 64 slides on as the real one,
/// the game's slope grip taking most of it.
const TRACK_GRIP: f32 = 1.6;
/// How much its wheels hold the ground along them, rolling, a wheeled hull's, as a share
/// of how hard each presses on it: what passes its engine's and brakes' push on to the
/// hull. Fitted loosely: the drive model asks up to 1.4 g of them.
const WHEEL_ROLLING_GRIP: f32 = 2.5;
/// How many times harder a tracked hull's tracks hold its turning while its body touches
/// something, a wall, a rock or another vehicle: pressed against it, the hull keeps its
/// heading, or turns as its steering says, rather than being swung round it. From the
/// game: the `gimlet` `pushInContact` in `physics_shared.py`.
const TURNING_GRIP_IN_CONTACT: f32 = 2.5;
/// How much its tracks hold the ground across them on its handbrake, sliding on it, as a
/// share of how hard each contact presses on it: 11 m/s². Fitted, as `SIDE_FRICTION` was
/// before its tracks were driven: on the Type 64's two drifts at 20 and 16.7 m/s, its
/// slide across its tracks slowed by 9.5 to 12 m/s². Off it, they hold it as much as
/// along them, [`TRACK_GRIP`]: turning at 20 m/s, the Type 64 holds 14.6 m/s² across,
/// and let off its handbrake mid-drift, about 17 m/s², its slide gone in 0.4 s.
const SIDE_GRIP: f32 = 11.0 / GRAVITY;
/// How fast its hull must slide across, in m/s, for its tracks on its handbrake to hold
/// it across as hard as they may, [`SIDE_GRIP`]; sliding slower, they hold it as much
/// less. Fitted: the real Type 64, on its handbrake at 16 m/s, is held across at 3 m/s²
/// sliding across at 2 m/s, and at 10 m/s² from 5 m/s.
const SIDE_GRIP_SPEED: f32 = 4.0;
/// The least share of [`SIDE_GRIP`] its tracks on its handbrake hold it across with,
/// however slowly it slides across, so that it doesn't creep down a slope. Fitted with
/// [`SIDE_GRIP_SPEED`].
const SIDE_GRIP_LEAST: f32 = 0.3;
/// How much its wheels hold the ground across them, a wheeled hull's, as a share of how
/// hard each presses on it, by their tyres alone, before what its own turning asks of
/// them: what holds it against a push from outside. Our choice, as [`WHEEL_LOCKED_GRIP`].
const WHEEL_TYRE_GRIP: f32 = WHEEL_LOCKED_GRIP;
/// How much its wheels hold the ground across them at most, turning, a wheeled hull's,
/// as a share of how hard each presses on it: as the real EBR 105's, which keeps to its
/// line at 25 m/s turning at 120°/s, 5 g across, as if on rails.
const WHEEL_SIDE_GRIP: f32 = 8.0;
/// How much its wheels hold the ground blocked, on its handbrake, across them, sliding on
/// it, as a share of how hard each presses on it: 12.75 m/s². Fitted with
/// [`WHEEL_SLIDE_GRIP`]: the real EBR 105 drifts to a stop from 19.5 m/s in 1.8 s, its
/// velocity swinging behind its hull.
const WHEEL_LOCKED_GRIP: f32 = 12.75 / GRAVITY;
/// How much its wheels hold the ground blocked, on its handbrake, along them, sliding on
/// it, as a share of how hard each presses on it: 6.87 m/s², less than across, so that
/// its velocity swings behind its hull. Fitted with [`WHEEL_LOCKED_GRIP`].
const WHEEL_SLIDE_GRIP: f32 = 6.87 / GRAVITY;
/// How fast, in m/s, a wheeled hull rolls for its push the way it rolls to take its full
/// share of its wheels' grip across, less the slower, none at a standstill: so that the
/// share doesn't jump as it starts off. Our choice.
const WHEEL_ROLLING_SPEED: f32 = 1.0;
/// How much a blocked track holds the ground along it, sliding on it, as a share of how
/// hard each contact presses on it: 3 m/s². Fitted, as `HANDBRAKE_FRICTION` was: on the
/// same drifts, its slide along its tracks slowed by 2 to 3.5 m/s².
const SLIDE_GRIP: f32 = 3.0 / GRAVITY;
/// How its tracks grip the terrain the steeper it is, along them and across: fully up to
/// the first angle, in degrees, least, the share given, from the second, in between as the
/// cosines go. From the game: `slopeGripLngTerrain` and `slopeGripSdwTerrain`, the
/// defaults of `physics_shared.py`, which the server's vehicle sections may override.
/// Each contact's slope is the ground's under it, along its track and across it.
const SLOPE_GRIP_ALONG: (f32, f32, f32) = (27.5, 32.0, 0.1);
const SLOPE_GRIP_ACROSS: (f32, f32, f32) = (24.5, 29.0, 0.1);
/// How much a contact sliding on the ground is held back, as a share of how hard it
/// presses on it: a hull on its side or its roof scrapes to a stop. A box's contact
/// gets as much less of it as what it touches is under its belly, none flat under it.
/// Our choice, its belly's share fitted: the live server's EBR 105 keeps its speed
/// landing on its belly.
const SCRAPE_FRICTION: f32 = 0.6;
/// How a box's lower edge's cut holds what it meets, see `chamfer_hold`: up its slope
/// what is under its top, straight off what rises past it by this much, in metres, and
/// in between, the more straight off the higher. What it meets rises as high as the
/// face it touches does, what it touches within this cosine of its normal. Our choice:
/// a hull rides up a kerb or a rubble pile, but not up a wall.
const CHAMFER_FADE: f32 = 0.1;
const CHAMFER_SAME_FACE: f32 = 0.95;
/// How high its tracks' grip acts, pushing it along and holding it across, as a share of
/// how high its centre of mass is over the ground: not at the ground, which would rear a
/// hull pushing another, its nose up, and lean it out of turns as much as they hold.
/// From the game: `comFrictionYOffs` of the tanks' defaults in `physics_shared.py`, read
/// as this share. At the ground, two tanks driving into each other reared up to 42°, and
/// one pushing a parked one tipped both, pushing high on each other.
const FRICTION_HEIGHT: f32 = 0.7;
/// How steep, in radians, what a track's end touches may be for it to take it as flat,
/// and be lifted up it rather than held back, and what a tyre touches for it to be
/// stopped along its whole normal, see [`tyre_stop_normal`]: 35°. From the game:
/// `ROLLER_HORIZONTAL_SURFACE_ANGLE` in `physics_shared.py`, which its native physics
/// takes; that it means this is our reading. A debris pile's ramp on Ruinberg, its foot
/// 26 to 32° steep, stopped the T110E4 dead from 8 m/s, where the real one climbed it.
const ROLLER_FLAT: f32 = 35.0f32.to_radians();

/// How much a track's end climbs what it meets head on, as a share of how hard it is
/// held off it: its belt, gripping the face, pulls it up. The least, against what faces
/// up by the first angle at most, in radians, the most, against what faces up by the
/// second at least, in between as the angles go: a step's edge, or a ramp, it climbs,
/// a wall, hardly. From the game: `ROLLER_FRICTION_GAIN_MIN` and `_MAX`, and
/// `ROLLER_FRICTION_ANGLE_MIN` and `_MAX`, in `physics_shared.py`, read as these shares
/// and as how far above the horizontal the face's normal is. At 1, a Type 64 meeting a
/// house's step on Live Oaks at 15 m/s rolled over; at 0.25, the T110E4 climbs the
/// Ruinberg debris it lost a third of its speed to.
const CLIMB_GRIP: (f32, f32) = (0.05, 0.25);
const CLIMB_GRIP_ANGLES: (f32, f32) = (20.0f32.to_radians(), 45.0f32.to_radians());
/// How far, in radians, what a tyre meets must turn from the ground under its wheels for
/// it to climb it with all its grip, see `Hull::climb`: less, the less, none on the
/// ground itself, a slope its drive climbs. Our choice.
const TYRE_CLIMB_TURN: f32 = 20.0f32.to_radians();
/// How a hull's contacts are drawn to be debugged, in [`DebugChannel::Contacts`], see
/// [`debug_spring`], [`debug_touch`], [`debug_box`] and [`debug_wheels`]: a spring from
/// its wheel's centre down to where it touches what it rests on, green, cyan past its
/// travel; a track's end, or a tyre where it touches more than what it rests on, or a
/// box, as a line along its normal, this long, in metres, yellow or red, darker by this
/// shade where it doesn't push; its boxes' outlines, grey; and its wheels, blue, each a
/// circle of this many lines. Of 255.
pub const DEBUG_NORMAL_LENGTH: f32 = 0.5;
pub const DEBUG_IDLE_SHADE: f32 = 0.4;
const DEBUG_SPRING: Vec4 = Vec4::new(90.0, 230.0, 90.0, 255.0);
const DEBUG_SPRING_STOPPED: Vec4 = Vec4::new(60.0, 220.0, 255.0, 255.0);
const DEBUG_TRACK: Vec4 = Vec4::new(250.0, 220.0, 60.0, 255.0);
const DEBUG_BOX: Vec4 = Vec4::new(255.0, 70.0, 70.0, 255.0);
const DEBUG_BOX_OUTLINE: Vec4 = Vec4::new(170.0, 170.0, 170.0, 255.0);
const DEBUG_WHEEL: Vec4 = Vec4::new(110.0, 160.0, 255.0, 255.0);
const DEBUG_WHEEL_LINES: usize = 12;

impl Hull {

    /// Give its body the speeds and turning on the ground plane its hull has, which hits
    /// and walls change between its ticks: the start of a tick. Its origin's velocity on
    /// the ground plane becomes `speed` and `slide`, its spin about the vertical
    /// `yaw_rate`; its vertical velocity and its roll and pitch spin are its body's own.
    pub fn speeds_to_body(&mut self) {
        self.angular_velocity.y = self.yaw_rate;
        // Its centre of mass moves as its origin does, less what turning adds there.
        let turning = self.origin_velocity() - self.linear_velocity;
        let velocity = self.velocity() - turning;
        self.linear_velocity.x = velocity.x;
        self.linear_velocity.z = velocity.z;
    }

    /// How fast its origin moves, in m/s, on the ground under its tracks: its centre of
    /// mass's velocity, and how it turns about it. Its speeds are its origin's: rolling
    /// over, its centre of mass swings over its tracks, but they don't slide.
    fn origin_velocity(&self) -> Vec3 {
        let origin = -(self.orientation * self.center_of_mass());
        self.linear_velocity + self.angular_velocity.cross(origin)
    }

    /// Its centre of mass, in its own frame: over its origin, the middle of what its
    /// tracks carry it on, at [`CENTER_OF_MASS_HEIGHT`] of its collision box's height. Over
    /// its tracks' middle, it rests level on flat ground, as the real ones do, rather than
    /// tilted toward its box's middle.
    fn center_of_mass(&self) -> Vec3 {
        let [min, max] = self.mobility_def.bounds;
        Vec3::new(0.0, min.y + (max.y - min.y) * CENTER_OF_MASS_HEIGHT, 0.0)
    }

    /// How many steps its body is to move in over a tick of `dt` seconds: [`SUBSTEPS`],
    /// more if a point of it would otherwise move further than [`MAX_STEP_TRAVEL`] in
    /// one, its spin counted as far from its centre of mass as its collision box's
    /// corners can be.
    pub fn substeps(&self, dt: f32) -> usize {
        let [min, max] = self.mobility_def.bounds;
        let reach = (max - min).length() / 2.0;
        let travel = (self.linear_velocity.length() + self.angular_velocity.length() * reach) * dt;
        SUBSTEPS.max((travel / MAX_STEP_TRAVEL).ceil() as usize)
    }

    /// What holds of its body over a tick of `dt` seconds, moved in `substeps` steps,
    /// its tracks pushed by `drive`, see [`HullTick`].
    pub fn tick(&self, dt: f32, substeps: usize, drive: DriveForces) -> HullTick {
        HullTick {
            mass: self.mobility_def.weight,
            center: self.center_of_mass(),
            inertia: self.inertia(),
            suspension: Suspension::of(self.mobility_def.weight, &self.contacts, self.wheels_up()),
            drive,
            step: dt / substeps as f32,
        }
    }

    /// Its inertia about its centre of mass, along its own axes (right, up, heading), in
    /// kg·m²: a box's of its weight, `m (b² + c²) / 12` for each axis and the box's two
    /// other sides. A tracked hull's box is its collision box; a wheeled hull's is as wide
    /// and as long, [`WHEELED_BODY_HEIGHT`] high, and it turns
    /// [`WHEELED_INERTIA_FACTORS`] times harder than it.
    fn inertia(&self) -> Vec3 {

        let [min, max] = self.mobility_def.bounds;
        let wheeled = self.mobility_def.general_wheels.is_some();
        let height = if wheeled { WHEELED_BODY_HEIGHT } else { max.y - min.y };
        let size = Vec3::new(max.x - min.x, height, max.z - min.z);
        let share = self.mobility_def.weight / 12.0;
        let inertia = Vec3::new(
            share * (size.y * size.y + size.z * size.z),
            share * (size.x * size.x + size.z * size.z),
            share * (size.x * size.x + size.y * size.y),
        );

        if wheeled { inertia * WHEELED_INERTIA_FACTORS } else { inertia }

    }

    /// Begin a step of its body, one of a tick's, see `World::step`: where
    /// it touches the space and the `others`' bodies, but its `own` among them, its weight
    /// and its springs accelerating it, and how its contacts are to be held, into `step`,
    /// see [`HullStep`], then [`Self::solve_pass`] and [`Self::end_step`]. Its body is
    /// under its weight at its centre of mass and its suspension at its contacts, see the
    /// `contacts` module: a spring and a damper under each road wheel, pushing it up from
    /// what its ray down finds, as far as it sinks, or at each general wheel, from what
    /// its tyre touches, as far as its wheel rises. Its velocity and its spin carry on
    /// from a step to the next, changed only by those forces and their torques, against
    /// its mass and its inertia (with the gyroscopic term, `ω × Iω`), and by its tracks'
    /// grip on the ground, see [`Self::solve_pass`]; its pitching slows by
    /// [`PITCH_BRAKE`] as much as its springs don't carry its weight, as the live
    /// server's does in the air.
    ///
    /// ```text
    ///   each spring, its ray from h above its contact, hitting at distance r, at p:
    ///     depth  = h + SAG − r                 > 0: it touches, and pushes
    ///     push   = k · depth + d · (how fast depth grows),   along n, never pulling
    ///   force    = Σ push − m · g              torque = Σ (p − centre of mass) × push
    ///   n        the normal of what its springs touch, all of theirs together
    ///   v += force / m · h                     ω += I⁻¹ (torque − ω × Iω) · h
    ///   pitching ω · x, x across the hull,     toward 0 by PITCH_BRAKE · (1 − carried) · h
    ///   carried  Σ push / (m · g), within 0 to 1
    /// ```
    ///
    /// The springs share its weight, so at rest each sinks `SAG = g / ω²` and its origin
    /// is on the ground; `ω` is [`SUSPENSION_FREQUENCY`]'s. A spring gives
    /// [`SUSPENSION_TRAVEL`] more at most, a tyre's on another vehicle [`BUMP_STOP_TRAVEL`]
    /// more again: past it, its contact is stopped, or a tyre in the space sinks, see
    /// [`Self::solve_pass`]. Its tracks' ends and its boxes are held off what they touch,
    /// the terrain and the static models alike, its tracks' ends giving as its springs
    /// do, up its hull: a step met by its tracks' front lifts its nose, and it climbs it.
    /// Its boxes sink into the terrain and into what is driven up, a house's floor or a
    /// crushed car, up to [`BOX_SINK_MOST`] first.
    ///
    /// Upright, on the ground, its tracks grip; with its tracks off the ground, or on its
    /// side or its roof ([`TRACKS_UPRIGHT`]), it is `airborne`, its tracks run free, and
    /// it keeps going, turning and tumbling as it went, until it lands. Where no contact
    /// finds any ground at all, off the terrain, nothing holds it up and it doesn't fall
    /// either: its tracks drive it as if they gripped, see [`Self::drive_unheld`]. What it
    /// touches is the space's, but for the destructibles: only those standing that
    /// block it, see `Rubble::blocks`. After a tick's steps, its speeds are its body's,
    /// read back, see [`Self::speeds_from_body`].
    pub fn begin_step(
        &mut self,
        tick: &HullTick,
        space: &Space,
        keep: &impl Fn(&StaticTriangle) -> bool,
        others: &[HullSolid],
        own: Option<usize>,
        step: &mut HullStep,
    ) {

        // 1. Where its centre of mass is as the step starts.
        let rotation = self.orientation;
        let mass_center = self.position + rotation * tick.center;

        // 2. Its weight, and where its contacts touch the space and the others: its
        //    springs' and its tracks' ends' pushes, and how they and its boxes are held
        //    off it.
        let mut touches = std::mem::take(&mut step.touches);
        let mut reactions = std::mem::take(&mut step.reactions);
        let loads = self.loads(
            space,
            keep,
            &tick.suspension,
            mass_center,
            tick.step,
            others,
            own,
            &mut touches,
            &mut reactions,
        );
        let world_inertia = Mat3::from_quat(rotation) * Mat3::from_diagonal(tick.inertia) * Mat3::from_quat(rotation.inverse());
        let inverse_inertia = world_inertia.inverse();
        let body = HullMass {
            mass: tick.mass,
            inverse_inertia,
        };

        // Off the terrain, nothing under it at all: held as its tracks drive it,
        // neither falling nor tilting.
        let unheld = touches.is_empty()
            && space.ray(mass_center, Vec3::NEG_Y, GROUND_SEARCH, keep).is_none();
        let gripping = loads.tracks_touching && (rotation * Vec3::Y).y > TRACKS_UPRIGHT;
        let traction = self.traction(&tick.drive, gripping, loads.tracks_normal);
        let in_contact = touches.iter().any(|touch| matches!(touch.hold, Hold::Out { .. } | Hold::Sink { .. }));
        *step = HullStep {
            length: tick.step,
            mass_center,
            rotation,
            body,
            unheld,
            touches,
            axes: ground_axes(traction.heading, traction.normal),
            traction,
            driving: false,
            in_contact,
            push: (0.0, 0.0, 0.0),
            pushed: Pushed::default(),
            push_velocity: Vec3::ZERO,
            push_spin: Vec3::ZERO,
            reactions,
        };

        if unheld {
            self.drive_unheld(&tick.drive, mass_center, tick.step);
            self.airborne = false;
            self.touching = true;
            return;
        }

        // 3. Gravity and its springs accelerate it.
        let gyroscopic = self.angular_velocity.cross(world_inertia * self.angular_velocity);
        self.linear_velocity += loads.force / tick.mass * tick.step;
        self.angular_velocity += inverse_inertia * (loads.torque - gyroscopic) * tick.step;
        let carried = step.touches.iter().map(|touch| touch.load).sum::<f32>() / (tick.mass * GRAVITY * tick.step);
        let brake = PITCH_BRAKE * (1.0 - carried.clamp(0.0, 1.0));
        let across = self.orientation * Vec3::X;
        let pitching = self.angular_velocity.dot(across);
        let braked = pitching.signum() * (pitching.abs() - brake * tick.step).max(0.0);
        self.angular_velocity += across * (braked - pitching);
        self.airborne = !gripping;
        self.touching = !step.touches.is_empty();

        // 4. The ground's rolling friction holds back what its tracks press on it; then
        //    how its engine and brakes push it, at the speed it goes as the step starts,
        //    its tracks blocked sliding as hard as they are pressed. Upright only: on its
        //    side or its roof it scrapes, its tracks free.
        step.driving = gripping && step.touches.iter().any(|touch| touch.side.is_some());
        if step.driving {
            for touch in step.touches.iter_mut().filter(|touch| touch.side.is_some() && touch.load > 0.0) {
                self.roll_on(touch, traction.heading, tick.drive.rolling, &body);
            }
            let (along, across) = step.axes;
            let (point, load, _) = track_point(&step.touches, (along, across));
            let speed = self.velocity_at(point).dot(along);
            let sliding = self.slide_grip() * grip(along.y.asin(), SLOPE_GRIP_ALONG) * load / tick.step;
            step.push = tick.drive.along(speed, sliding);
        }

    }

    /// The forces on its body in a step, and where its contacts touch the space, see
    /// [`Loads`]: its weight, at its centre of mass; its thrust, if anything pushes it,
    /// see [`Hull::thrust`]; its springs' rays down to what `keep` keeps of the space, or
    /// to the `others`' boxes, but its `own`, and its tyres' contacts with them, and the
    /// pushes of those in them, those on the others pushing them back; and its tracks'
    /// ends' and its boxes' contacts with the space, its tracks' ends pushing as springs
    /// as far as they give, into `touches`, and its springs' pushes on the others into
    /// `reactions`, both cleared first. Each spring's depth, and how far each tyre's
    /// wheel rose, is kept for the next step, its damper resisting how fast it sinks.
    fn loads(
        &mut self,
        space: &Space,
        keep: &impl Fn(&StaticTriangle) -> bool,
        suspension: &Suspension,
        mass_center: Vec3,
        step: f32,
        others: &[HullSolid],
        own: Option<usize>,
        touches: &mut Vec<Touch>,
        reactions: &mut Vec<HullReaction>,
    ) -> Loads {

        touches.clear();
        reactions.clear();
        let mut loads = Loads {
            force: Vec3::NEG_Y * GRAVITY * self.mobility_def.weight,
            torque: Vec3::ZERO,
            tracks_touching: false,
            tracks_normal: Vec3::Y,
        };
        if let Some(thrust) = &self.thrust {
            loads.push(self.orientation * thrust.point, self.orientation * thrust.force);
        }
        let down = self.orientation * Vec3::NEG_Y;
        let up = -down;

        // 1. Its springs' rays, down its hull from each road wheel's centre, to what is
        //    under it, no further than its spring would reach: the space, or another
        //    vehicle, whichever is nearer.
        let hits = self.contacts.iter()
            .map(|contact| match contact.shape {
                HullContactShape::Spring { point, height } => {
                    let from = self.position + self.orientation * (point + Vec3::Y * height);
                    let length = height + suspension.sag;
                    let ground = space.ray(from, down, length, keep).map(|hit| SpringHit {
                        point: hit.point,
                        normal: hit.normal,
                        distance: hit.distance,
                        on: None,
                    });
                    let vehicle = vehicle_hit(others, own, from, down, length);
                    let nearest = [ground, vehicle].into_iter()
                        .flatten()
                        .min_by(|a, b| a.distance.total_cmp(&b.distance));
                    nearest.map(|ground| (ground, height))
                }
                _ => None,
            })
            .collect::<SmallVec<[_; MAX_CONTACTS]>>();

        // 2. Its tyres, each hanging on its spring, SAG lower than where it rests: what it
        //    touches, the space, or another vehicle's box under it, as its spring's ray
        //    would find it; its wheel rises to clear what it touches, each as much as it
        //    lifts it, see `lift`, as far as the one it must rise most for, which takes
        //    its spring's push, along its own normal, as much as it lifts it.
        let mut tyres_normal = Vec3::ZERO;
        for (contact_index, contact) in self.contacts.iter().enumerate() {

            let HullContactShape::Tyre { center, radius, half_width, rises } = contact.shape else { continue };
            let center = if rises { center + Vec3::Y * self.wheels_risen } else { center };
            let rest = self.position + self.orientation * center;
            let hanging = rest + down * suspension.sag;
            let mut touched = space.sphere(hanging, radius, CONTACT_MARGIN, keep).iter()
                .map(|touch| TyreTouch {
                    point: touch.point,
                    normal: touch.normal,
                    depth: tyre_depth(touch, hanging, radius, half_width, self.orientation),
                    on: None,
                })
                .collect::<SmallVec<[TyreTouch; 8]>>();
            let vehicle = vehicle_hit(others, own, rest, down, radius + suspension.sag);
            touched.extend(vehicle.map(|hit| TyreTouch {
                point: hit.point,
                normal: hit.normal,
                depth: (radius + suspension.sag - hit.distance) * hit.normal.dot(up),
                on: hit.on,
            }));

            let deepest = touched.iter()
                .enumerate()
                .map(|(index, touch)| (index, touch.depth * lift(touch.normal.dot(up))))
                .max_by(|(_, a), (_, b)| a.total_cmp(b));
            let depth = deepest.map_or(f32::NAN, |(_, depth)| depth);
            let previous = std::mem::replace(&mut self.depths[contact_index], depth);

            for (index, touch) in touched.iter().enumerate() {

                // Past its bump stop's end, each sinks into the space, only its sinking
                // stopped, as far as rising clears it, and is stopped hard as deep as its
                // radius; on another vehicle, its boxes stop it, see the `collision`
                // module.
                let arm = touch.point - mass_center;
                let facing_up = touch.normal.dot(up);
                let past = touch.depth - suspension.tyre_stop * facing_up.max(0.0);
                let hold = if touch.on.is_some() {
                    Hold::Free
                } else if past > radius {
                    Hold::Out { depth: past - radius }
                } else {
                    Hold::Sink {
                        depth: past,
                        facing_up: facing_up.max(0.0),
                        room: radius - past,
                    }
                };
                let pushes = deepest.is_some_and(|(deepest, _)| deepest == index) && depth > 0.0;
                let mut load = 0.0;
                if pushes {
                    let lifting = lift(facing_up);
                    let closing = -self.velocity_at(arm).dot(touch.normal) * lifting;
                    let sinking = sinking_speed(depth, previous, step, closing);
                    let end = if touch.on.is_some() { suspension.tyre_stop } else { suspension.stop };
                    let compressed = depth.min(end);
                    let push = (suspension.tyre_push(compressed, sinking) * lifting).max(0.0);
                    loads.push(arm, touch.normal * push);
                    loads.tracks_touching = true;
                    tyres_normal += touch.normal;
                    load = push * step;
                    if let Some(other) = touch.on {
                        reactions.push(HullReaction {
                            other,
                            impulse: -touch.normal * load,
                            point: touch.point,
                        });
                    }
                    debug_spring(hanging + up * compressed, touch.point, depth > suspension.stop);
                } else {
                    debug_touch(touch.point, touch.normal, true, past > 0.0);
                }
                let stop_normal = tyre_stop_normal(touch.normal, up);
                touches.push(Touch::new(
                    arm,
                    stop_normal,
                    contact.side,
                    touch.normal,
                    load,
                    hold,
                ));

            }

        }

        // Its tracks lie on the ground under all of them, its slope theirs: a bump shorter
        // than they are lifts them, but doesn't throw them back.
        loads.tracks_normal = hits.iter()
            .flatten()
            .map(|(hit, _)| hit.normal)
            .fold(tyres_normal, |sum, normal| sum + normal)
            .normalize_or(Vec3::Y);
        let normal = loads.tracks_normal;

        for ((contact, previous), hit) in self.contacts.iter().zip(&mut self.depths).zip(&hits) {

            if !matches!(contact.shape, HullContactShape::Spring { .. }) {
                continue;
            }
            let Some((hit, height)) = hit else {
                *previous = f32::NAN;
                continue;
            };

            // 3. How deep it is, sinking into the ground at rest, and how fast it sinks:
            //    into the ground as it follows it, not down; but off an edge the ground
            //    jumps, and only the contact's own speed counts.
            let depth = height + suspension.sag - hit.distance;
            let previous = std::mem::replace(previous, depth);
            if depth <= 0.0 {
                continue;
            }
            let arm = hit.point - mass_center;
            let velocity = self.linear_velocity + self.angular_velocity.cross(arm);
            let sinking = sinking_speed(depth, previous, step, -velocity.dot(normal));

            // 4. Past its travel, it is stopped: it sinks no further, rising as fast as the
            //    ground rises under it, no faster than STOP_SPEED. Up, not along the
            //    ground's normal: meeting a rise, it climbs it rather than being thrown
            //    back. The ground rises as its slope under the contact and the contact's
            //    speed across it say: from how its depth changed instead, a hull rocking
            //    over the terrain's triangles was kicked up, and never rested. On another
            //    vehicle, its boxes stop it, see the `collision` module.
            let past = depth - suspension.stop;
            let slope = hit.normal;
            let rising = -(slope.x * velocity.x + slope.z * velocity.z) / slope.y.max(0.1);
            let hold = if past > 0.0 && hit.on.is_none() {
                Hold::Up {
                    rising: rising.min(STOP_SPEED),
                    past,
                }
            } else {
                Hold::Free
            };

            // 5. It pushes, as far as it sank and as fast as it sinks, never pulling, out
            //    of the ground: on a slope, gravity takes the hull down it unless its
            //    tracks hold it. On another vehicle, it pushes it back as much.
            let push = suspension.push(depth.min(suspension.stop), sinking).max(0.0);
            loads.push(arm, normal * push);
            loads.tracks_touching = true;
            touches.push(Touch::new(
                arm,
                normal,
                contact.side,
                normal,
                push * step,
                hold,
            ));

            debug_spring(hit.point - down * (hit.distance + suspension.wheel_rise(depth)), hit.point, past > 0.0);

            if let Some(other) = hit.on {
                reactions.push(HullReaction {
                    other,
                    impulse: -normal * push * step,
                    point: hit.point,
                });
            }

        }

        debug_wheels(
            self.position,
            self.orientation,
            &self.mobility_def,
            &self.depths,
            self.wheels_risen,
            suspension,
        );

        // 6. Its tracks' ends and its boxes: held off what they touch of the space along
        //    its normal, its tracks' gripping it too. Other vehicles are the world's to
        //    hold them off, see the `collision` module.
        for contact in &self.contacts {

            let touched = match contact.shape {
                HullContactShape::Spring { .. } |
                HullContactShape::Tyre { .. } => continue,
                HullContactShape::Sphere { center, radius, follows } => {
                    let center = center + Vec3::Y * risen(follows, &self.depths, suspension);
                    space.sphere(self.position + self.orientation * center, radius, CONTACT_MARGIN, keep)
                }
                HullContactShape::Box { center, half, chamfers } => {
                    debug_box(self.position, self.orientation, center, half, chamfers);
                    let cuboid = SpaceCuboid {
                        center: self.position + self.orientation * center,
                        rotation: self.orientation,
                        half,
                    };
                    space.cuboid(&cuboid, CONTACT_MARGIN, keep)
                }
            };

            let deepest = touched.iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.depth.total_cmp(&b.depth))
                .map(|(index, _)| index);

            for (index, touch) in touched.iter().enumerate() {

                // A track's end on what is flat enough takes it as flat, as the game's
                // rollers do: it is lifted up it, not held back, as deep as it is in it
                // straight down. A box's lower front or rear edge is cut: what is under
                // the cut is held off it, up its slope, unless its face rises past the
                // cut, see `chamfer_hold`: as high as its static models' triangles
                // reach, or on the terrain, as high as the box touches it.
                let arm = touch.point - mass_center;
                let (normal, depth) = match contact.shape {
                    HullContactShape::Sphere { .. } if touch.normal.y >= ROLLER_FLAT.cos() => (Vec3::Y, touch.depth / touch.normal.y),
                    HullContactShape::Box { center, half, chamfers } => {
                        let inverse = self.orientation.inverse();
                        let top = touched.iter()
                            .filter(|other| other.normal.dot(touch.normal) >= CHAMFER_SAME_FACE)
                            .flat_map(|other| match other.surface {
                                SpaceSurface::Static(triangle) => triangle.vertices,
                                SpaceSurface::Terrain => [other.point; 3],
                            })
                            .map(|point| (inverse * (point - self.position) - center).y + half.y)
                            .fold(f32::NEG_INFINITY, f32::max);
                        let (way, depth) = chamfer_hold(
                            inverse * (touch.point - self.position) - center,
                            inverse * touch.normal,
                            touch.depth,
                            top,
                            half,
                            chamfers,
                        );
                        (self.orientation * way, depth)
                    }
                    _ => (touch.normal, touch.depth),
                };

                // It gives up its hull as much of its road wheel's travel as it is of the
                // way to it, none at its end's wheel, rising as what it touches lifts
                // it, see `lift`: none against a wall or with the hull on its side. Its
                // deepest touch pushes as its wheel's spring, as far as it gives; each is
                // stopped past it. Its boxes don't give, but sink into the terrain and
                // into what is driven up, and are stopped hard past BOX_SINK_MOST.
                let facing_up = normal.dot(up);
                let travel = match contact.shape {
                    HullContactShape::Sphere { follows, .. } => {
                        let share = follows.map_or(0.0, |(_, share)| share);
                        SUSPENSION_TRAVEL * share
                    }
                    _ => 0.0,
                };

                let give = travel * facing_up.max(0.0);
                let mut load = 0.0;
                if Some(index) == deepest && depth > 0.0 && give > 0.0 {
                    let lifting = lift(facing_up);
                    let sinking = -self.velocity_at(arm).dot(normal) * lifting;
                    let push = (suspension.push((depth * lifting).min(travel), sinking) * lifting).max(0.0);
                    loads.push(arm, normal * push);
                    load = push * step;
                }

                loads.tracks_touching |= contact.side.is_some() && depth > 0.0;
                let yielding = match touch.surface {
                    SpaceSurface::Static(triangle) => matches!(
                        triangle.kind,
                        StaticBodyKind::Ramp |
                        StaticBodyKind::Remains
                    ),
                    SpaceSurface::Terrain => true,
                };

                let sinks = matches!(contact.shape, HullContactShape::Box { .. }) && yielding;
                let hold =
                    if sinks && depth <= BOX_SINK_MOST {
                        Hold::Sink {
                            depth,
                            facing_up: facing_up.max(normal.y).max(0.0),
                            room: BOX_SINK_MOST - depth,
                        }
                    } else if sinks {
                        Hold::Out { depth: depth - BOX_SINK_MOST }
                    } else {
                        Hold::Out { depth: depth - give }
                    };

                touches.push(Touch::new(
                    arm,
                    normal,
                    contact.side,
                    normal,
                    load,
                    hold,
                ));

                debug_touch(touch.point, normal, contact.side.is_some(), load > 0.0 || depth > give);

            }
        }

        loads

    }

    /// How its tracks hold the ground in a step, see [`Traction`]: as `drive` pushes
    /// them, if `gripping` at all, on the ground's plane under them, its `normal`.
    fn traction(&self, drive: &DriveForces, gripping: bool, normal: Vec3) -> Traction {
        Traction {
            drive: *drive,
            gripping,
            heading: self.orientation * Vec3::Z,
            normal,
            track_mass: TRACK_MASS * self.mobility_def.weight,
        }
    }

    /// Its tracks driving it with nothing under it, off the terrain, for a step: as if
    /// they gripped without slipping, on its ground's rolling friction, its body following
    /// them on the ground plane, turning as its steering says. Gripping so, they take its
    /// motion first: what hits and walls gave it.
    fn drive_unheld(&mut self, drive: &DriveForces, mass_center: Vec3, step: f32) {

        let mass = self.mobility_def.weight;
        let (heading, _) = self.axes();
        let origin = self.position - mass_center;
        let speed = (self.linear_velocity + self.angular_velocity.cross(origin)).dot(heading);
        let speed = approach(speed, 0.0, drive.rolling * GRAVITY * step);

        let (target, low, high) = drive.along(speed, self.slide_grip() * GRAVITY * mass);
        let speed = speed + ((target - speed) * mass).clamp(low * step, high * step) / mass;
        self.angular_velocity = Vec3::Y * drive.steer;
        self.linear_velocity = heading * speed - self.angular_velocity.cross(origin);
        self.tracks = TrackSide::BOTH.map(|side| {
            if drive.blocked[side.index()] { 0.0 } else { speed - side.way() * drive.steer * drive.half_gauge }
        });

    }

    /// The ground's rolling friction at a contact of a track, for a step: against the
    /// hull's motion along the track there, as much as `rolling` of how hard the contact
    /// is pressed, never past stopping it.
    fn roll_on(&mut self, touch: &mut Touch, heading: Vec3, rolling: f32, body: &HullMass) {
        let (along, _) = ground_axes(heading, touch.normal);
        let rolled = (self.linear_velocity + self.angular_velocity.cross(touch.arm)).dot(along);
        let stopping = rolled / body.per_impulse(touch.arm, along);
        let impulse = along * -stopping.clamp(-rolling * touch.load, rolling * touch.load);
        self.linear_velocity += impulse / body.mass;
        self.angular_velocity += body.inverse_inertia * touch.arm.cross(impulse);
        touch.rubbed += impulse;
    }

    /// How fast the point at `arm` from its centre of mass moves, in m/s.
    pub fn velocity_at(&self, arm: Vec3) -> Vec3 {
        self.linear_velocity + self.angular_velocity.cross(arm)
    }

    /// End a step of its body: its belts' speeds set, see [`Self::spin_tracks`], it moves
    /// at its velocity, and by what pushed its contacts out.
    pub fn end_step(&mut self, tick: &HullTick, step: &HullStep) {
        if !step.unheld {
            self.spin_tracks(&step.touches, &step.traction, &step.pushed, tick.step);
        }
        self.linear_velocity = self.linear_velocity.clamp_length_max(MAX_BODY_SPEED);
        self.angular_velocity = self.angular_velocity.clamp_length_max(MAX_BODY_SPIN);
        let mass_center = step.mass_center + (self.linear_velocity + step.push_velocity) * tick.step;
        self.orientation = (Quat::from_scaled_axis((self.angular_velocity + step.push_spin) * tick.step) * step.rotation).normalize();
        self.position = mass_center - self.orientation * tick.center;
    }

    /// Its tracks' speeds after a step: rolling at the ground's speed where they touch it
    /// and grip, blocked at rest, and where they slipped or touch nothing, spinning toward
    /// what their drive asks, as hard as their engine or their brakes do, against their
    /// own mass.
    fn spin_tracks(&mut self, touches: &[Touch], traction: &Traction, pushed: &Pushed, step: f32) {

        let Traction { drive, gripping, heading, track_mass, .. } = *traction;

        for side in TrackSide::BOTH {
            let index = side.index();
            let ground = self.ground_speed(touches, side, heading).filter(|_| gripping);
            if drive.blocked[index] {
                self.tracks[index] = 0.0;
            } else if let Some(ground) = ground.filter(|_| !pushed.slipping) {
                self.tracks[index] = ground;
            } else {
                // Spinning, from the ground's speed if it touches it.
                let from = ground.unwrap_or(self.tracks[index]);
                let goal = drive.track_goal(side);
                let speeding = goal.abs() > from.abs() && goal * from >= 0.0;
                let force = if speeding { drive.torque } else { drive.braking } / 2.0;
                self.tracks[index] = approach(from, goal, force / track_mass * step);
            }
        }

    }

    /// The ground's speed under a track, along it, the middle of its contacts' touching
    /// it: none if none does.
    fn ground_speed(&self, touches: &[Touch], side: TrackSide, heading: Vec3) -> Option<f32> {
        let (count, sum) = touches.iter()
            .filter(|touch| touch.side == Some(side))
            .fold((0, 0.0), |(count, sum), touch| {
                let (along, _) = ground_axes(heading, touch.normal);
                let velocity = self.linear_velocity + self.angular_velocity.cross(touch.arm);
                (count + 1, sum + velocity.dot(along))
            });
        if count > 0 { Some(sum / count as f32) } else { None }
    }

    /// One pass of holding its tracks and its contacts touching the space in a step, see
    /// [`Self::begin_step`]: [`CONTACT_PASSES`] of them, those held moving the others, as
    /// impulses, each's sum over the passes bounded, not each pass's.
    ///
    /// At each contact, an impulse holding it off what it touches, up for a spring past
    /// its travel or a tyre or a box sinking into the space, along the normal for a track's
    /// end past its own, or a tyre or a box sunk as deep as it may; one along
    /// what it touches; and where it is in it, one moving it out, split. Never a pull: a
    /// contact leaving goes. The first stops it; the last only moves it back out, as fast
    /// as [`STOP_RECOVERY`] says, for this step: pushed out, the hull keeps no speed from
    /// it, which would throw it up. That last is kept in the step, as a velocity and a
    /// spin to move by.
    ///
    /// Along the ground, a contact of its tracks, as they grip, holds the hull from
    /// sliding across them, see [`Self::hold_across`]; any other scrapes, held back to a
    /// stop by [`SCRAPE_FRICTION`] of how hard it is pressed, the less the more what it
    /// touches is under the hull's belly, up or down no harder than its weight in the step. Its tracks together push it along and turn it first, see
    /// [`Self::drive_tracks`]; its belts are set as the step ends, see
    /// [`Self::spin_tracks`]: the order, the formulas and the grips are in "Its tracks",
    /// in the module's documentation.
    ///
    /// ```text
    ///   up      short   = rising − (v + ω × arm).y         > 0: it sinks too fast
    ///           impulse = short / (1/m + (arm × Y) · I⁻¹ (arm × Y))
    ///           rising  = min(how fast its ground rises under it, STOP_SPEED)
    ///   off     impulse = −(max(−d, 0) / h + (v + ω × arm) · n) / k(arm, n), its sum ≥ 0
    ///           d its depth past its give, negative short of it: it closes no more
    ///           than its gap
    ///   sink    impulse = facing up · max(−(v + ω × arm).y, 0) / k(arm, Y), its sum ≥ 0
    ///           hard    = −(max(r, 0) / h + (v + ω × arm) · n) / k(arm, n), its sum ≥ 0
    ///           r how much deeper it may sink: it closes no more than that
    ///   out     wanted  = min(STOP_RECOVERY · past / step, STOP_SPEED), along n for a
    ///           tyre or a box sinking
    /// ```
    pub fn solve_pass(&mut self, tick: &HullTick, step: &mut HullStep, pass: usize) {

        let HullStep {
            body,
            touches,
            traction,
            axes,
            driving,
            in_contact,
            push,
            pushed,
            push_velocity,
            push_spin,
            ..
        } = step;
        let body = *body;
        let Traction { drive, gripping, heading, normal, .. } = *traction;
        let length = tick.step;
        let wheeled = self.mobility_def.general_wheels.is_some();

        // Its tracks push it along and turn it, as its drive says, first: what it
        // touches holds it after, so that nothing pushes it into a wall last.
        if *driving {
            self.drive_tracks(
                touches,
                *push,
                &drive,
                *axes,
                normal,
                &body,
                length,
                *in_contact,
                pushed,
            );
        }

        // Back and forth, so that neither of its sides is held first every time: what
        // is held last takes the rest, and it would lean that way.
        for index in 0..touches.len() {
            let index = if pass % 2 == 0 { index } else { touches.len() - 1 - index };
            let mut touch = touches[index];

            let arm = touch.arm;
            let out = touch.hold.way(touch.normal);
            let lever = arm.cross(out);
            let effective = body.per_impulse(arm, out);

            // 1. Held off: a spring past its travel sinks no further, rising with its
            //    ground; a tyre or a box sinking into the space sinks no further, as much
            //    as what it touches faces up, driving into it as fast as it likes; any
            //    other gets no deeper past what it gives, closing no more than its gap.
            let velocity = self.velocity_at(arm);
            let held = match touch.hold {
                Hold::Free => 0.0,
                Hold::Up { rising, .. } => touch.stop + (rising - velocity.y).max(0.0) / effective,
                Hold::Out { depth } => {
                    let closing = (-depth).max(0.0) / length;
                    (touch.stop - (closing + velocity.dot(out)) / effective).max(0.0)
                }
                Hold::Sink { depth, facing_up, .. } => {
                    let sinking = (-velocity.y).max(0.0);
                    if depth > 0.0 { touch.stop + facing_up * sinking / effective } else { touch.stop }
                }
            };
            let impulse = held - touch.stop;
            touch.stop = held;
            self.linear_velocity += out * (impulse / body.mass);
            self.angular_velocity += body.inverse_inertia * lever * impulse;

            //    Sinking, it gets no deeper than it may, along its normal, closing no
            //    more than its room left in the step: no speed drives it through.
            if let Hold::Sink { room, .. } = touch.hold {
                let effective = body.per_impulse(arm, touch.normal);
                let closing = room.max(0.0) / length;
                let velocity = self.velocity_at(arm);
                let held = (touch.hard - (closing + velocity.dot(touch.normal)) / effective).max(0.0);
                self.take(touch.normal * (held - touch.hard), arm, &body);
                touch.hard = held;
            }
            let pressed = touch.load + touch.stop + touch.hard;
            let gripped = if wheeled { touch.load } else { pressed };

            // 2. Along the ground, in its plane: its tracks hold it from sliding
            //    across, its wheels as much as their spring presses them and their push
            //    the way they roll leaves them, braking taking none, else it scrapes.
            if touch.side.is_some() && gripping {
                let shared = wheeled && !drive.handbrake();
                let rolling = self.linear_velocity.dot(heading) / WHEEL_ROLLING_SPEED;
                let used = if shared { pushed.used_along(rolling.clamp(-1.0, 1.0)) } else { 0.0 };
                let left = gripped * (1.0 - used * used).max(0.0).sqrt();
                self.hold_across(
                    &mut touch,
                    drive.handbrake(),
                    *axes,
                    &body,
                    left,
                    normal * drive.steer,
                );
                if let Hold::Out { .. } = touch.hold {
                    self.climb(&mut touch, heading, &body, normal);
                }
            } else {
                let (along, across) = ground_axes(heading, touch.normal);
                let velocity = self.velocity_at(arm);
                let mut impulse = Vec3::ZERO;
                for axis in [along, across] {
                    impulse -= axis * (velocity.dot(axis) / body.per_impulse(arm, axis));
                }
                let hull_up = self.orientation * Vec3::Y;
                let under_belly = if touch.side.is_none() { touch.normal.dot(hull_up).max(0.0) } else { 0.0 };
                let scrape_most = SCRAPE_FRICTION * (1.0 - under_belly) * pressed;
                let mut friction = (touch.scrape + impulse).clamp_length_max(scrape_most);
                let weight = body.mass * GRAVITY * length;
                friction.y = friction.y.clamp(-weight, weight);
                let change = friction - touch.scrape;
                touch.scrape = friction;
                touch.rubbed += change;
                self.take(change, arm, &body);
            }

            // 3. In what it touches: moved back out, without keeping the speed it took.
            let past = touch.hold.past();
            if past > 0.0 {
                let push_out = touch.hold.push_way(touch.normal);
                let push_lever = arm.cross(push_out);
                let push_effective = body.per_impulse(arm, push_out);
                let moved = (*push_velocity + push_spin.cross(arm)).dot(push_out);
                let short = (STOP_RECOVERY * past / length).min(STOP_SPEED) - moved;
                if short > 0.0 {
                    let impulse = short / push_effective;
                    *push_velocity += push_out * (impulse / body.mass);
                    *push_spin += body.inverse_inertia * push_lever * impulse;
                }
            }

            touches[index] = touch;

        }

    }

    /// One pass of its tracks pushing it along and turning it, as its drive says: along
    /// its heading toward `target` within the force `low` to `high`, see [`DriveForces::along`],
    /// under its centre of mass where they touch the ground, so that it squats as it
    /// speeds up; and about the ground's `normal` toward its steering, as a torque, as the
    /// game's "gimlet" does. Their pushes so far are `pushed`.
    ///
    /// Both are bounded by their grip, [`TRACK_GRIP`] of how hard they are pressed, on
    /// wheels [`WHEEL_ROLLING_GRIP`], falling with the ground's slope along, as the game's
    /// slope grip says, which they share as a diamond: pushing as hard as they grip
    /// along, they turn nothing. A tracked hull's body `in_contact` with something, they
    /// hold its turning [`TURNING_GRIP_IN_CONTACT`] times harder. A wheeled hull's rolling wheels don't
    /// turn it here: each holds it toward its steering where it is, see
    /// [`Self::hold_across`]. Blocked, they slide, as hard as their drive says, and turn
    /// as their steering says.
    /// These are steps 4 and 5 of "Its tracks", in the module's documentation, with the
    /// formulas.
    fn drive_tracks(
        &mut self,
        touches: &[Touch],
        (target, low, high): (f32, f32, f32),
        drive: &DriveForces,
        (along, across): (Vec3, Vec3),
        normal: Vec3,
        body: &HullMass,
        step: f32,
        in_contact: bool,
        pushed: &mut Pushed,
    ) {

        // How hard they are pressed, where, and how far from their middle.
        let (point, pressed, couple) = track_point(touches, (along, across));
        if pressed <= 0.0 {
            return;
        }
        let wheeled = self.mobility_def.general_wheels.is_some();
        let rolling_grip = if wheeled { WHEEL_ROLLING_GRIP } else { TRACK_GRIP };
        let slope_grip = grip(along.y.asin(), SLOPE_GRIP_ALONG);
        pushed.grip = rolling_grip * slope_grip * pressed;
        let handbrake = drive.handbrake();
        let turning_grip = if wheeled && handbrake {
            WHEEL_ROLLING_GRIP
        } else if wheeled {
            0.0
        } else if in_contact {
            TURNING_GRIP_IN_CONTACT * TRACK_GRIP
        } else {
            TRACK_GRIP
        };
        pushed.couple = turning_grip * slope_grip * couple;

        // 1. Along: toward its target, within its drive's force, and what of their grip
        //    turning it leaves.
        let speed = (self.linear_velocity + self.angular_velocity.cross(point)).dot(along);
        let wanted = pushed.along + (target - speed) / body.per_impulse(point, along);
        let driven = wanted.clamp(low * step, high * step);
        let room = if handbrake {
            f32::INFINITY
        } else {
            (pushed.grip * (1.0 - pushed.turned.abs() / pushed.couple.max(1e-6))).max(0.0)
        };
        let held = driven.clamp(-room, room);
        pushed.slipping |= held.abs() < driven.abs() * 0.999;
        let impulse = along * (held - pushed.along);
        pushed.along = held;
        self.linear_velocity += impulse / body.mass;
        self.angular_velocity += body.inverse_inertia * point.cross(impulse);

        // 2. Turning: toward its steering, within what of their grip pushing it along
        //    leaves.
        let turning = self.angular_velocity.dot(normal);
        let per_impulse = normal.dot(body.inverse_inertia * normal);
        let wanted = pushed.turned + (drive.steer - turning) / per_impulse;
        let room = if handbrake {
            pushed.couple
        } else {
            (pushed.couple * (1.0 - pushed.along.abs() / pushed.grip)).max(0.0)
        };
        let held = wanted.clamp(-room, room);
        let impulse = held - pushed.turned;
        pushed.turned = held;
        self.angular_velocity += body.inverse_inertia * normal * impulse;

    }

    /// How much its wheels hold the ground across them, rolling, as a share of how hard
    /// each presses on it: their tyres' grip, [`WHEEL_TYRE_GRIP`], and what its own
    /// turning asks of them, its speed `along` its heading times how fast it turns about
    /// the ground's `normal`, within [`WHEEL_SIDE_GRIP`].
    fn wheel_side_grip(&self, along: Vec3, normal: Vec3) -> f32 {
        let turning = self.linear_velocity.dot(along) * self.angular_velocity.dot(normal);
        (WHEEL_TYRE_GRIP + turning.abs() / GRAVITY).min(WHEEL_SIDE_GRIP)
    }

    /// One pass of a contact of a track holding the ground across it, on the ground's
    /// plane `axes`, along the track then across it, pressed on it with `pressed`, on
    /// wheels less what pushing along takes of their grip. A track holds it where it
    /// passes under the centre of mass, so that it holds what slides the hull, not what
    /// turns it, which its steering does. A rolling wheel holds it where it is, level
    /// with the centre of mass, from sliding across but as its `steering` turns the hull,
    /// a spin: it holds the hull's turning too, toward its steering, as hard as it grips,
    /// and pushed off its middle, the hull pivots on the wheels that hold. Its impulse so
    /// far is the touch's own. It holds as much as its tracks grip along, [`TRACK_GRIP`];
    /// `blocked`, on its handbrake, sliding, [`SIDE_GRIP`], as much less as it slides
    /// slower across than [`SIDE_GRIP_SPEED`], down to [`SIDE_GRIP_LEAST`]; on wheels, [`WHEEL_TYRE_GRIP`]
    /// and what its own turning asks, its speed along times how fast it turns, within
    /// [`WHEEL_SIDE_GRIP`], and blocked, [`WHEEL_LOCKED_GRIP`], level with its centre of
    /// mass under it; all falling with the ground's slope across, as the game's slope
    /// grip says. It holds only along what it touches, the less the more across goes
    /// into it: however hard a tyre is pressed against a wall, it holds nothing into it.
    fn hold_across(
        &mut self,
        touch: &mut Touch,
        blocked: bool,
        (along, across): (Vec3, Vec3),
        body: &HullMass,
        pressed: f32,
        steering: Vec3,
    ) {

        let wheeled = self.mobility_def.general_wheels.is_some();
        let rolling = wheeled && !blocked;
        let flat = touch.arm - along * touch.arm.dot(along);
        let normal = along.cross(across);

        // Only along what it touches: against a wall, across is into the wall, which
        // holds the hull itself, see step 1 of `Self::solve_pass`.
        let slope = across.y.asin();
        let across = across - touch.normal * across.dot(touch.normal);
        let along_surface = across.length();
        let across = across.normalize_or_zero();

        let under = if rolling {
            touch.arm - normal * touch.arm.dot(normal)
        } else if wheeled {
            flat - normal * flat.dot(normal)
        } else {
            raised(flat, normal)
        };
        let steered = if rolling { steering.cross(under).dot(across) } else { 0.0 };
        let slip = (self.linear_velocity + self.angular_velocity.cross(under)).dot(across) - steered;

        let side_grip = if wheeled && blocked {
            WHEEL_LOCKED_GRIP
        } else if wheeled {
            self.wheel_side_grip(along, normal)
        } else if blocked {
            SIDE_GRIP * (self.slide.abs() / SIDE_GRIP_SPEED).clamp(SIDE_GRIP_LEAST, 1.0)
        } else {
            TRACK_GRIP
        };

        let limit = side_grip * grip(slope, SLOPE_GRIP_ACROSS) * pressed * along_surface;
        let held = if along_surface > 0.0 {
            (touch.across - slip / body.per_impulse(under, across)).clamp(-limit, limit)
        } else {
            0.0
        };
        let impulse = across * (held - touch.across);
        touch.across = held;
        touch.rubbed += impulse;

        self.linear_velocity += impulse / body.mass;
        self.angular_velocity += body.inverse_inertia * under.cross(impulse);

    }

    /// How much its blocked tracks hold the ground along them, sliding on it, as a share
    /// of how hard they press: [`SLIDE_GRIP`], on wheels [`WHEEL_SLIDE_GRIP`].
    fn slide_grip(&self) -> f32 {
        if self.mobility_def.general_wheels.is_some() { WHEEL_SLIDE_GRIP } else { SLIDE_GRIP }
    }

    /// One pass of a track's end or a tyre climbing what it meets head on, its belt or its
    /// tyre gripping it: up what it touches, along its `heading`, toward its belt's speed.
    /// A track's end, within [`CLIMB_GRIP`] of how hard it is held off it so far, by how
    /// much what it meets faces up, see [`CLIMB_GRIP_ANGLES`]; a tyre, within its grip,
    /// [`WHEEL_TYRE_GRIP`], of how hard its spring presses it on it, by how much what it
    /// meets turns from the `ground` under its wheels, see [`TYRE_CLIMB_TURN`]: not up a
    /// slope it is on, which its drive climbs. Its impulse so far is the touch's own.
    /// Without, a track's end or a tyre meeting a step would only be held back off it.
    fn climb(&mut self, touch: &mut Touch, heading: Vec3, body: &HullMass, ground: Vec3) {

        let Some(side) = touch.side else { return };
        let up = (heading - touch.normal * heading.dot(touch.normal)).normalize_or_zero();
        if heading.dot(touch.normal) >= 0.0 || up.y <= 0.0 {
            return;
        }

        let limit = if self.mobility_def.general_wheels.is_some() {
            let turned = (1.0 - touch.normal.dot(ground)) / (1.0 - TYRE_CLIMB_TURN.cos());
            WHEEL_TYRE_GRIP * turned.clamp(0.0, 1.0) * touch.load
        } else {
            let (least, most) = CLIMB_GRIP;
            let (from, to) = CLIMB_GRIP_ANGLES;
            let facing_up = touch.normal.y.clamp(-1.0, 1.0).asin();
            let share = ((facing_up - from) / (to - from)).clamp(0.0, 1.0);
            (least + (most - least) * share) * touch.stop
        };

        let belt = self.tracks[side.index()].max(0.0);
        let short = belt - self.velocity_at(touch.arm).dot(up);
        let climbed = (touch.climb + short / body.per_impulse(touch.arm, up)).clamp(-limit, limit);
        let impulse = up * (climbed - touch.climb);
        self.take(impulse, touch.arm, body);
        touch.climb = climbed;
        touch.rubbed += impulse;

    }

    /// Take an impulse, in kg·m/s, at `arm` from its centre of mass: its velocity and its
    /// spin change, as its `body` says.
    pub fn take(&mut self, impulse: Vec3, arm: Vec3, body: &HullMass) {
        self.linear_velocity += impulse / body.mass;
        self.angular_velocity += body.inverse_inertia * arm.cross(impulse);
    }

    /// Read its speeds on the ground plane back from its body, at its origin, see
    /// [`Self::origin_velocity`]: the end of a tick.
    pub fn speeds_from_body(&mut self) {
        let (heading, right) = self.axes();
        let velocity = self.origin_velocity();
        self.speed = velocity.dot(heading);
        self.slide = velocity.dot(right);
        self.yaw_rate = self.angular_velocity.y;
    }

    // -- Its shapes --

    /// Its boxes, as its body collides: each its centre in its own frame, half as large
    /// as its size, and its lower front and rear edges' cuts, see
    /// [`HullContactShape::Box`].
    pub fn boxes(&self) -> impl Iterator<Item = (Vec3, Vec3, [f32; 2])> + '_ {
        self.contacts.iter().filter_map(|contact| match contact.shape {
            HullContactShape::Box { center, half, chamfers } => Some((center, half, chamfers)),
            _ => None,
        })
    }

    /// Its wheels as they are now, each given to `wheel` as its middle in its own frame
    /// and its radius, see [`wheel_circles`].
    pub fn each_wheel(&self, wheel: impl FnMut(Vec3, f32)) {
        let suspension = Suspension::of(self.mobility_def.weight, &self.contacts, self.wheels_up());
        wheel_circles(&self.mobility_def, &self.depths, self.wheels_risen, &suspension, wheel);
    }

    /// How much of the way up its general wheels that rise are, from 0, down, to 1, as
    /// high as they rise, see `Hull::wheels_risen`: 0 if none does.
    fn wheels_up(&self) -> f32 {
        let rise_height = self.mobility_def.general_wheels.as_ref().map_or(0.0, |wheels| wheels.rise_height);
        if rise_height > 0.0 { (self.wheels_risen / rise_height).clamp(0.0, 1.0) } else { 0.0 }
    }

}

/// What of a space stops a vehicle: all but what vehicles drive through, as what broke
/// left it, see `Rubble::blocks`.
pub fn blocking<'a>(space: &'a Space, rubble: &'a Rubble) -> impl Fn(&StaticTriangle) -> bool + 'a {
    |triangle: &StaticTriangle| {
        !triangle.vehicles_pass && rubble.blocks(&space.statics, triangle)
    }
}

/// What holds of a hull's body over a tick, see [`Hull::tick`].
#[derive(Debug, Clone, Copy)]
pub struct HullTick {
    /// Its mass, in kg.
    mass: f32,
    /// Its centre of mass, in its own frame.
    center: Vec3,
    /// Its inertia about its centre of mass, along its own axes, in kg·m².
    inertia: Vec3,
    /// Its springs.
    suspension: Suspension,
    /// How its drive pushes its tracks.
    drive: DriveForces,
    /// How long each of its steps is, in seconds, see [`Hull::substeps`].
    pub step: f32,
}

/// A step of a hull's body under way, from [`Hull::begin_step`] to [`Hull::end_step`]:
/// where its centre of mass and its orientation were as it began, its mass, whether
/// nothing at all is under it, its contacts touching the space, how its tracks hold the
/// ground and push it, the impulses held at each contact so far, what moves it out of
/// what it is in, and its springs' pushes on other vehicles, for the world to give them.
/// Its hull keeps it from a step to the next, see `World::step`, its lists' room reused:
/// a step allocates nothing once they have grown.
#[derive(Debug, Default)]
pub struct HullStep {
    /// How long it is, in seconds.
    pub length: f32,
    /// Where its centre of mass was as it began.
    pub mass_center: Vec3,
    /// Its hull's orientation as it began.
    rotation: Quat,
    /// Its hull's mass and inertia.
    pub body: HullMass,
    /// Whether nothing at all is under it, off the terrain, see [`Hull::drive_unheld`].
    unheld: bool,
    /// Its contacts touching the space, and the impulses held at each so far.
    touches: Vec<Touch>,
    /// How its tracks hold the ground.
    traction: Traction,
    /// The ground's plane under its tracks, along its heading and across it.
    axes: (Vec3, Vec3),
    /// Whether its tracks push it, upright and touching the ground.
    driving: bool,
    /// Whether its body touches something in the step, a box or a track's end held off
    /// the space, or another vehicle: its tracks hold its turning harder, see
    /// [`TURNING_GRIP_IN_CONTACT`].
    pub in_contact: bool,
    /// Its drive's target speed along and its range of force, see [`DriveForces::along`].
    push: (f32, f32, f32),
    /// Its tracks' pushes on the ground so far.
    pushed: Pushed,
    /// The velocity moving it out of what it is in, kept from no speed.
    pub push_velocity: Vec3,
    /// The spin moving it out of what it is in, kept from no speed.
    pub push_spin: Vec3,
    /// Its springs' pushes on other vehicles, for the world to give them.
    pub reactions: Vec<HullReaction>,
}

impl HullStep {

    /// The forces on its hull's body over it, each its impulse over its length: its
    /// weight; at each contact, its spring's push, what holds it off what it touches and
    /// what it holds along it; and its tracks' push along its heading, where they push
    /// it. Not its tracks' turning, a torque, nor its thrust, nor what other vehicles do,
    /// which is the world's, see `World::forces`.
    pub fn forces(&self) -> impl Iterator<Item = HullForce> + '_ {

        let length = self.length.max(f32::MIN_POSITIVE);
        let weight = HullForce {
            kind: HullForceKind::Weight,
            point: self.mass_center,
            force: Vec3::NEG_Y * GRAVITY * self.body.mass,
        };

        let contacts = self.touches.iter().flat_map(move |touch| {
            let point = self.mass_center + touch.arm;
            let impulses = [
                (HullForceKind::Spring, touch.push_way * touch.load),
                (HullForceKind::Stop, touch.hold.way(touch.normal) * touch.stop + touch.normal * touch.hard),
                (HullForceKind::Grip, touch.rubbed),
            ];
            impulses.map(|(kind, impulse)| HullForce { kind, point, force: impulse / length })
        });

        let (along, across) = self.axes;
        let (arm, _, _) = track_point(&self.touches, (along, across));
        let drive = HullForce {
            kind: HullForceKind::Drive,
            point: self.mass_center + arm,
            force: along * self.pushed.along / length,
        };

        iter::once(weight)
            .chain(contacts)
            .chain(iter::once(drive))
            .filter(|force| force.force != Vec3::ZERO)

    }

}

/// A force on a hull's body over a step, see [`HullStep::forces`].
#[derive(Debug, Clone, Copy)]
pub struct HullForce {
    /// What pushes.
    pub kind: HullForceKind,
    /// Where it pushes, in the world.
    pub point: Vec3,
    /// How hard and which way, in N, its step's impulse over its length.
    pub force: Vec3,
}

/// What pushes a hull's body, see [`HullForce`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HullForceKind {
    /// Its weight, at its centre of mass.
    Weight,
    /// A spring and its damper, a tyre's, a road wheel's or a track's end's, see
    /// [`Hull::begin_step`].
    Spring,
    /// What holds a contact off what it touches: a spring past its travel, a track's
    /// end past what it gives, or a box.
    Stop,
    /// What a contact holds along what it touches: a track or a tyre holding it across,
    /// climbing what it meets, the ground's rolling friction, or scraping.
    Grip,
    /// Its tracks or its wheels pushing it along its heading, where they push it.
    Drive,
    /// Another vehicle holding it off, and rubbing on it, see the `collision` module.
    Vehicle,
}

impl HullForceKind {

    /// Every kind, in order.
    pub const ALL: [Self; 6] = [
        Self::Weight,
        Self::Spring,
        Self::Stop,
        Self::Grip,
        Self::Drive,
        Self::Vehicle,
    ];

}

/// A spring's push on another vehicle in a step, which pushes it back: the other, by
/// its place among the bodies the step was given, the impulse, and where.
#[derive(Debug, Clone, Copy)]
pub struct HullReaction {
    pub other: usize,
    pub impulse: Vec3,
    pub point: Vec3,
}

/// What a spring's ray hits: the space, or another vehicle, by its place among the
/// bodies its step was given.
#[derive(Debug, Clone, Copy)]
struct SpringHit {
    point: Vec3,
    normal: Vec3,
    distance: f32,
    on: Option<usize>,
}

/// What a tyre touches in a step, see [`Hull::loads`].
#[derive(Debug, Clone, Copy)]
struct TyreTouch {
    /// Where.
    point: Vec3,
    /// The way out of it.
    normal: Vec3,
    /// How deep its tyre is in it that way, hanging, negative short of it.
    depth: f32,
    /// The other vehicle it is, if it is one, by its place among the bodies its step was
    /// given.
    on: Option<usize>,
}

/// A hull's springs, for a tick: shared by its springs, its weight sinks each `sag` at
/// rest, and one stops `stop` deep, past its travel, a tyre's on another vehicle
/// `tyre_stop` deep, past its bump stop, where a tyre in the space starts sinking. A tyre whose wheel rises in speed mode takes as
/// much less of its share as its wheel is up, the others' carrying it.
#[derive(Debug, Clone, Copy)]
struct Suspension {
    /// How hard one of its springs pushes, in N per metre it is compressed.
    stiffness: f32,
    /// How hard one of its dampers resists, in N per m/s its spring sinks or rises.
    damping: f32,
    /// How far one of its springs is compressed at rest, in metres.
    sag: f32,
    /// How far one of its springs is compressed at the end of its travel, in metres,
    /// where it stops hard, a tyre's in the space ends, or a tyre's on another vehicle
    /// meets its bump stop.
    stop: f32,
    /// How far one of its tyres' springs is compressed on another vehicle at the end of
    /// its bump stop, in metres, where it stops hard, or in the space, where it starts
    /// sinking.
    tyre_stop: f32,
}

impl Suspension {

    /// The springs of a hull of this mass, on these contacts, at [`SUSPENSION_FREQUENCY`]
    /// and [`SUSPENSION_DAMPING`], its wheels that rise `up` of the way up, see
    /// `Hull::wheels_up`.
    fn of(mass: f32, contacts: &[HullContact], up: f32) -> Self {
        let springs = contacts.iter()
            .filter(|contact| contact.shape.is_sprung())
            .map(|contact| if matches!(contact.shape, HullContactShape::Tyre { rises: true, .. }) { 1.0 - up } else { 1.0 })
            .sum::<f32>()
            .max(1.0);
        let omega = std::f32::consts::TAU * SUSPENSION_FREQUENCY;
        let sag = GRAVITY / (omega * omega);
        Self {
            stiffness: mass * omega * omega / springs,
            damping: 2.0 * SUSPENSION_DAMPING * mass * omega / springs,
            sag,
            stop: sag + SUSPENSION_TRAVEL,
            tyre_stop: sag + SUSPENSION_TRAVEL + BUMP_STOP_TRAVEL,
        }
    }

    /// How far up its hull a road wheel has risen on its spring, in metres, the spring
    /// `depth` metres deep: as far as it is past its sag, no further than its travel.
    fn wheel_rise(&self, depth: f32) -> f32 {
        (depth - self.sag).clamp(0.0, self.stop - self.sag)
    }

    /// How hard one of its springs pushes, in N, `compressed` metres, sinking at
    /// `sinking` m/s: its damper's push with it, pulling as it rises, no harder than at
    /// [`DAMPER_MOST_SPEED`].
    fn push(&self, compressed: f32, sinking: f32) -> f32 {
        self.stiffness * compressed + self.damping * sinking.clamp(-DAMPER_MOST_SPEED, DAMPER_MOST_SPEED)
    }

    /// How hard one of its tyres' springs pushes, in N, `compressed` metres, sinking at
    /// `sinking` m/s: as one of its springs does, see [`Self::push`], and past its travel,
    /// its bump stop too, stiffer and more damped the deeper it is in it.
    fn tyre_push(&self, compressed: f32, sinking: f32) -> f32 {

        let bumped = (compressed - self.stop).max(0.0);
        let bumped_share = (bumped / BUMP_STOP_TRAVEL).min(1.0);

        self.push(compressed, sinking)
            + self.stiffness * BUMP_STOP_STIFFNESS * bumped
            + self.damping * BUMP_STOP_DAMPING * bumped_share * sinking.max(0.0)

    }

}

/// The forces on a hull's body in a step, its weight and its springs' pushes, their
/// torque about its centre of mass, and its contacts touching the space: whether any of
/// its tracks' or its tyres' does, and the ground's normal under its springs, or its
/// tyres, all of theirs together.
#[derive(Debug)]
struct Loads {
    force: Vec3,
    torque: Vec3,
    tracks_touching: bool,
    tracks_normal: Vec3,
}

impl Loads {

    /// Push its body with `force`, in N, at `arm` from its centre of mass.
    fn push(&mut self, arm: Vec3, force: Vec3) {
        self.force += force;
        self.torque += arm.cross(force);
    }

}

/// A [`HullContact`] touching the space in a step, see [`Hull::solve_pass`], and the
/// impulses held at it so far in the step's passes.
#[derive(Debug, Clone, Copy)]
struct Touch {
    /// Where it is, from the hull's centre of mass.
    arm: Vec3,
    /// The normal of what it touches, its springs' together for a spring.
    normal: Vec3,
    /// Which track it is of, if any.
    side: Option<TrackSide>,
    /// How hard its spring pushed it out in the step, as an impulse.
    load: f32,
    /// The way its spring pushed it out.
    push_way: Vec3,
    /// How it is held off what it touches.
    hold: Hold,
    /// The impulse holding it off what it touches.
    stop: f32,
    /// The impulse holding it short of how deep it may sink, along its normal.
    hard: f32,
    /// The impulse scraping it along what it touches.
    scrape: Vec3,
    /// The impulse holding it across its track.
    across: f32,
    /// The impulse climbing it up what it meets.
    climb: f32,
    /// The impulses along what it touches so far, across its track, climbing and
    /// scraping, together, see [`HullStep::forces`].
    rubbed: Vec3,
}

impl Touch {

    /// A contact touching the space, its spring pushing it out `load` along `push_way`,
    /// none of its impulses held yet.
    fn new(
        arm: Vec3,
        normal: Vec3,
        side: Option<TrackSide>,
        push_way: Vec3,
        load: f32,
        hold: Hold,
    ) -> Self {
        Self {
            arm,
            normal,
            side,
            load,
            push_way,
            hold,
            stop: 0.0,
            hard: 0.0,
            scrape: Vec3::ZERO,
            across: 0.0,
            climb: 0.0,
            rubbed: Vec3::ZERO,
        }
    }

}

/// How a [`Touch`] is held off what it touches.
#[derive(Debug, Clone, Copy)]
enum Hold {
    /// A spring within its travel: its push is all.
    Free,
    /// A spring past its travel: it sinks no further, rising as fast as its ground rises
    /// under it, up.
    Up {
        /// How fast its ground rises under it, in m/s.
        rising: f32,
        /// How far past its travel it is, in metres.
        past: f32,
    },
    /// A track's end past what it gives, or a tyre or a box sunk as deep into the space as
    /// it may: it gets no deeper, along its normal.
    Out {
        /// How deep it is past that, in metres, negative short of it.
        depth: f32,
    },
    /// A tyre past its bump stop's end or a box, sinking into the space: only its sinking
    /// into it is stopped, as much as it faces up, and it is moved back out along its
    /// normal.
    Sink {
        /// How deep it is in it, in metres, past its bump stop's end for a tyre.
        depth: f32,
        /// How much what it touches faces up its hull, from 0, a wall, to 1, for a box
        /// as much as it faces up the world if more: a hull on its side or its roof sinks
        /// no faster into the slope it lies on than into flat ground under its belly.
        facing_up: f32,
        /// How much deeper it may sink, in metres, before it is stopped hard.
        room: f32,
    },
}

impl Hold {

    /// The way it is held off, for a touch of this normal.
    fn way(self, normal: Vec3) -> Vec3 {
        match self {
            Self::Out { .. } => normal,
            _ => Vec3::Y,
        }
    }

    /// How far into what it touches it is, to be moved back out of.
    fn past(self) -> f32 {
        match self {
            Self::Free => 0.0,
            Self::Up { past, .. } => past,
            Self::Out { depth } => depth,
            Self::Sink { depth, .. } => depth,
        }
    }

    /// The way it is moved back out of what it touches, for a touch of this normal: along
    /// it sinking, else the way it is held off, see [`Self::way`].
    fn push_way(self, normal: Vec3) -> Vec3 {
        match self {
            Self::Sink { .. } => normal,
            _ => self.way(normal),
        }
    }

}

/// How a hull's tracks hold the ground in a step, see [`Hull::solve_pass`]: how its drive
/// pushes them, whether they grip at all, the hull's heading, which they run along, the
/// ground's normal under them, and each track's mass.
#[derive(Debug, Clone, Copy, Default)]
struct Traction {
    drive: DriveForces,
    gripping: bool,
    heading: Vec3,
    normal: Vec3,
    track_mass: f32,
}

/// Its tracks' pushes on the ground in a step, see [`Hull::drive_tracks`]: along its
/// heading and turning it, as impulses so far, how much they grip along and about their
/// middle over the step, and whether they slipped, their grip short of their drive.
#[derive(Debug, Clone, Copy, Default)]
struct Pushed {
    /// Their push along its heading so far, as an impulse.
    along: f32,
    /// Their torque turning it so far, as an angular impulse about the ground's normal.
    turned: f32,
    /// How much they grip along over the step, as an impulse.
    grip: f32,
    /// How much they grip turning it over the step, as an angular impulse.
    couple: f32,
    /// Whether they slipped, their grip short of their drive.
    slipping: bool,
}

impl Pushed {

    /// The share of their grip along their push the way they roll takes, from 0 to 1,
    /// as much as they roll, `rolling`, from −1 backward to 1 forward: pushing against
    /// it, braking, takes none.
    fn used_along(&self, rolling: f32) -> f32 {
        if self.grip <= 0.0 {
            return 0.0;
        }
        (self.along * rolling / self.grip).clamp(0.0, 1.0)
    }

}

/// A hull's body against impulses, in a step: its mass, and its inertia's inverse in the
/// world.
#[derive(Debug, Clone, Copy, Default)]
pub struct HullMass {
    pub mass: f32,
    pub inverse_inertia: Mat3,
}

impl HullMass {

    /// How much an impulse along `axis` at `arm` from its centre of mass changes the
    /// velocity there along it, per unit: the inverse of its effective mass there.
    pub fn per_impulse(&self, arm: Vec3, axis: Vec3) -> f32 {
        let lever = arm.cross(axis);
        1.0 / self.mass + lever.dot(self.inverse_inertia * lever)
    }

}

/// Where a hull's tracks push it, from its centre of mass, with its contacts `stops` so
/// far, on the ground's plane `along` and `across`: under it, the middle of their
/// contacts as hard as each is pressed, its offset across taken out, so that pushing
/// there doesn't turn it, raised toward it, see [`raised`]; how hard they are pressed,
/// as an impulse; and that each times how far it is from their middle.
fn track_point(touches: &[Touch], (along, across): (Vec3, Vec3)) -> (Vec3, f32, f32) {
    let mut point = Vec3::ZERO;
    let mut pressed = 0.0;
    let mut couple = 0.0;
    for touch in touches.iter().filter(|touch| touch.side.is_some()) {
        let load = touch.load + touch.stop;
        point += touch.arm * load;
        pressed += load;
        couple += touch.arm.dot(across).abs() * load;
    }
    if pressed <= 0.0 {
        return (Vec3::ZERO, 0.0, 0.0);
    }
    let point = point / pressed;
    (raised(point - across * point.dot(across), along.cross(across)), pressed, couple)
}

/// A point under a hull's centre of mass, `arm` from it, raised toward it along the
/// ground's `normal` as its tracks' grip acts, see [`FRICTION_HEIGHT`].
fn raised(arm: Vec3, normal: Vec3) -> Vec3 {
    arm - normal * (arm.dot(normal) * FRICTION_HEIGHT)
}

/// Where a ray from `from` along `down` first hits one of the `others`' boxes, but its
/// `own`, within `length`.
fn vehicle_hit(
    others: &[HullSolid],
    own: Option<usize>,
    from: Vec3,
    down: Vec3,
    length: f32,
) -> Option<SpringHit> {
    others.iter()
        .enumerate()
        .filter(|&(index, _)| Some(index) != own)
        .filter_map(|(index, solid)| solid.ray(from, down, length).map(|(distance, normal)| SpringHit {
            point: from + down * distance,
            normal,
            distance,
            on: Some(index),
        }))
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
}

/// How much what a tyre or a track's end touches lifts its wheel, facing up its hull
/// by `facing_up`, the share of its normal up the hull: how far up its hull the wheel
/// rises to clear it, per metre it is in it along its normal, and how hard it pushes
/// back along its normal, per newton the wheel's spring pushes up. `1 / facing_up`, but
/// steeper than [`GIVE_LEAST_FACING_UP`], less and less, none against a wall.
fn lift(facing_up: f32) -> f32 {
    let least = facing_up.max(GIVE_LEAST_FACING_UP);
    facing_up / (least * least)
}

/// The way a tyre is held off what it touches, of normal `normal`, its hull's up `up`:
/// along its normal on what faces up by [`ROLLER_FLAT`] or less, less and less of its
/// part up its hull the steeper it is past, none of it against a wall. Driven fast into
/// a steep face, a tyre is stopped by it, rather than thrown up it with its hull's
/// corner.
fn tyre_stop_normal(normal: Vec3, up: Vec3) -> Vec3 {
    let facing_up = normal.dot(up);
    let kept = (facing_up.max(0.0) / ROLLER_FLAT.cos()).min(1.0);
    (normal - up * facing_up * (1.0 - kept)).normalize_or(normal)
}

/// How fast a spring sinks, in m/s, `depth` deep, `previous` a step of `step` seconds
/// before: as fast as its depth grows, unless it jumped more than [`DEPTH_JUMP`] or
/// wasn't found, off an edge or onto a step, then as fast as what it rests on comes
/// into it, `closing`.
fn sinking_speed(depth: f32, previous: f32, step: f32, closing: f32) -> f32 {
    let sank = depth - previous;
    if sank.abs() <= DEPTH_JUMP { sank / step } else { closing }
}

/// How deep a tyre of `radius` and `half_width` hanging about `center`, its hull turned
/// by `orientation`, is in what a sphere of its radius there touches, `touch`: as far as
/// its outline reaches along the touch's normal, see [`tyre_reach`], where what it
/// touches is under its edge reaching furthest that way, see [`tyre_edge`], the ground
/// or a face wider than it; else only as far as it reaches toward the point touched, see
/// [`tyre_reach_toward`], a trunk's face beside it, which it doesn't catch with the
/// outline of its tread out past its side.
fn tyre_depth(touch: &SpaceContact, center: Vec3, radius: f32, half_width: f32, orientation: Quat) -> f32 {

    let way = orientation.inverse() * touch.normal;
    let under = match touch.surface {
        SpaceSurface::Terrain => true,
        SpaceSurface::Static(triangle) => {
            let edge = center - orientation * tyre_edge(radius, half_width, way);
            let off = triangle.nearest(edge) - edge;
            (off - triangle.normal * off.dot(triangle.normal)).length() <= TYRE_UNDER_MARGIN
        }
    };

    let reach = if under { tyre_reach(radius, half_width, way.x) } else { tyre_reach_toward(radius, half_width, way.x) };
    touch.depth - radius + reach

}

/// How far up its hull a track's end has risen with the road wheel it `follows`, if
/// any, its spring's place among the contacts and the end's share of the way to it, the
/// springs as deep as `depths` say, see the module's documentation: none for a spring
/// in the air.
fn risen(follows: Option<(usize, f32)>, depths: &[f32], suspension: &Suspension) -> f32 {
    let Some((spring, share)) = follows else { return 0.0 };
    let depth = depths.get(spring).copied().unwrap_or(f32::NAN);
    if !depth.is_finite() {
        return 0.0;
    }
    share * suspension.wheel_rise(depth)
}

/// How a box's touch at this `point`, of this `normal` and `depth`, all in the box's
/// frame from its centre, is held off, the box cut along its lower front and rear edges,
/// see [`HullContactShape::Box`]: the way, and how deep it is that way, negative short
/// of it. Off its face, `normal`, unless it is under a cut: there, up the cut's slope,
/// up and back off the front's, up and forward off the rear's, as long as what it meets
/// rises no higher than the cut, `top` being as high as the box touches it from its
/// bottom; rising past it, less and less, straight off its face [`CHAMFER_FADE`] higher.
fn chamfer_hold(
    point: Vec3,
    normal: Vec3,
    depth: f32,
    top: f32,
    half: Vec3,
    chamfers: [f32; 2],
) -> (Vec3, f32) {

    let above = point.y + half.y;
    let front = (half.z - point.z, -1.0, chamfers[0]);
    let rear = (point.z + half.z, 1.0, chamfers[1]);
    let (from_end, back, cut) = if front.0 < rear.0 { front } else { rear };
    if from_end >= cut || above >= cut {
        return (normal, depth);
    }

    let slope = Vec3::new(0.0, 1.0, back) / SQRT_2;
    let slope_depth = (from_end + above - cut) / SQRT_2;
    let lift = (1.0 - (top - cut) / CHAMFER_FADE).clamp(0.0, 1.0);
    let way = normal.lerp(slope, lift).normalize_or(slope);
    (way, depth + (slope_depth - depth) * lift)

}

/// The axes of the ground's plane, its `normal`'s, along a track running `heading` and
/// across it, to its right.
fn ground_axes(heading: Vec3, normal: Vec3) -> (Vec3, Vec3) {
    let along = (heading - normal * heading.dot(normal)).normalize_or(heading);
    (along, normal.cross(along))
}

/// How much the tracks grip on a slope of this angle, in radians, by one of the curves
/// [`SLOPE_GRIP_ALONG`] and [`SLOPE_GRIP_ACROSS`].
fn grip(angle: f32, (full, least, least_grip): (f32, f32, f32)) -> f32 {
    let (full, least) = (full.to_radians().cos(), least.to_radians().cos());
    let cos = angle.cos();
    if cos >= full {
        1.0
    } else if cos <= least {
        least_grip
    } else {
        least_grip + (1.0 - least_grip) * (cos - least) / (full - least)
    }
}

/// Draw a spring pushing to be debugged, see [`DEBUG_SPRING`]: from its top, its wheel's
/// centre, down to where it touches, and whether it is past its travel.
fn debug_spring(top: Vec3, point: Vec3, stopped: bool) {
    let color = if stopped { DEBUG_SPRING_STOPPED } else { DEBUG_SPRING };
    debug::line(DebugChannel::Contacts, top, point, color);
}

/// Draw where a tyre, a track's end or a box touches the space to be debugged, see
/// [`DEBUG_TRACK`]: the normal of what it touches, whether it is a track's or a tyre's,
/// and whether it pushes, rather than only being within [`CONTACT_MARGIN`] of it.
fn debug_touch(point: Vec3, normal: Vec3, track: bool, pushed: bool) {
    let color = if track { DEBUG_TRACK } else { DEBUG_BOX };
    let shade = if pushed { 1.0 } else { DEBUG_IDLE_SHADE };
    debug::line(DebugChannel::Contacts, point + normal * DEBUG_NORMAL_LENGTH, point, color * shade);
}

/// Draw the outline of a hull's box to be debugged, see [`DEBUG_BOX_OUTLINE`], its hull
/// at `position`, turned by `orientation`: its box at `center` in its hull's frame, half
/// as large as `half`, its lower front and rear edges cut by `chamfers`, see
/// [`HullContactShape::Box`]. Its side, seen across, then the edges across.
fn debug_box(position: Vec3, orientation: Quat, center: Vec3, half: Vec3, chamfers: [f32; 2]) {

    let [front, rear] = chamfers;
    let side = [
        (-half.z + rear, -half.y),
        (-half.z, -half.y + rear),
        (-half.z, half.y),
        (half.z, half.y),
        (half.z, -half.y + front),
        (half.z - front, -half.y),
    ];
    let corners = side.map(|(z, y)| {
        [-half.x, half.x].map(|x| position + orientation * (center + Vec3::new(x, y, z)))
    });

    for (index, &[left, right]) in corners.iter().enumerate() {
        let [next_left, next_right] = corners[(index + 1) % corners.len()];
        debug::line(DebugChannel::Contacts, left, next_left, DEBUG_BOX_OUTLINE);
        debug::line(DebugChannel::Contacts, right, next_right, DEBUG_BOX_OUTLINE);
        debug::line(DebugChannel::Contacts, left, right, DEBUG_BOX_OUTLINE);
    }

}


/// Draw a hull's wheels to be debugged, see [`DEBUG_WHEEL`], its hull at `position`,
/// turned by `orientation`, on the chassis of `mobility_def`, its springs as deep as
/// `depths`, see [`wheel_circles`].
fn debug_wheels(
    position: Vec3,
    orientation: Quat,
    mobility_def: &MobilityDef,
    depths: &[f32],
    wheels_risen: f32,
    suspension: &Suspension,
) {
    if debug::draws(DebugChannel::Contacts) {
        wheel_circles(mobility_def, depths, wheels_risen, suspension, |center, radius| {
            debug_circle(position, orientation, center, radius);
        });
    }
}

/// The wheels of a hull on the chassis of `mobility_def`, each given to `wheel` as its
/// middle in its hull's frame and its radius: its general wheels, each its tyre's two
/// sides; else its road wheels and the wheels at its tracks' ends, each its middle. Each
/// wheel on a spring, a general or a road wheel, is lifted as much as its spring has
/// sunk past its sag, its `depths`; one in the air hangs where it is at rest. A general
/// wheel that rises is `wheels_risen` higher, see `Hull::wheels_risen`.
fn wheel_circles(
    mobility_def: &MobilityDef,
    depths: &[f32],
    wheels_risen: f32,
    suspension: &Suspension,
    mut wheel: impl FnMut(Vec3, f32),
) {

    // Each wheel's spring is its place among the springs, which come first, in order.
    if let Some(wheels) = &mobility_def.general_wheels {
        for (spring, general) in wheels.all().iter().enumerate() {
            let rise = if general.rises { wheels_risen } else { 0.0 };
            let center = general.center + Vec3::Y * (rise + risen(Some((spring, 1.0)), depths, suspension));
            for side in [-general.width / 2.0, general.width / 2.0] {
                wheel(center + Vec3::X * side, general.radius);
            }
        }
    } else if let Some(wheels) = &mobility_def.wheels {
        for (spring, road) in wheels.road().iter().enumerate() {
            let center = road.center + Vec3::Y * risen(Some((spring, 1.0)), depths, suspension);
            wheel(center, road.radius);
        }
        for end in wheels.ends() {
            wheel(end.center, end.radius);
        }
    }

}

/// Draw a wheel to be debugged, see [`debug_wheels`]: a circle of `radius` about its
/// `center`, in its hull's frame, across its hull's x axis, its axle.
fn debug_circle(position: Vec3, orientation: Quat, center: Vec3, radius: f32) {
    let points = (0..=DEBUG_WHEEL_LINES)
        .map(|index| index as f32 / DEBUG_WHEEL_LINES as f32 * TAU)
        .map(|angle| position + orientation * (center + Vec3::new(0.0, angle.cos(), angle.sin()) * radius))
        .collect::<SmallVec<[Vec3; DEBUG_WHEEL_LINES + 1]>>();
    for pair in points.windows(2) {
        debug::line(DebugChannel::Contacts, pair[0], pair[1], DEBUG_WHEEL);
    }
}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use wgtk::space::statics::Statics;
    use wgtk::space::Space;

    use super::super::fixtures::{blocks, chieftain, ebr, ground_under, maus_mobility, quad};
    use super::super::{MovementFlags, Rubble};
    use super::*;

    #[test]
    fn drives_onto_decks_within_a_step() {
        // A step up, 0.5 m, its tracks' front meets it, and it climbs onto it, nose first,
        // and rests on it.
        let step = 0.5;
        let space = ground_under(Some(step), 0.0);
        let mut hull = chieftain();
        hull.position.z = -6.0;
        hull.flags = MovementFlags::FORWARD;
        let mut steepest: f32 = 0.0;
        for _ in 0..40 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            steepest = steepest.min(hull.direction().y);
        }
        assert!(hull.position.z > 10.0 && (hull.position.y - step).abs() < 0.05, "{}", hull.position);
        assert!(steepest < -3f32.to_radians(), "{}°", steepest.to_degrees());
        // Higher, a bridge it drives under, it stays below.
        let space = ground_under(Some(3.8), 0.0);
        let mut hull = chieftain();
        hull.position.z = -6.0;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..40 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        assert!(hull.position.z > 10.0 && hull.position.y.abs() < 0.01, "{}", hull.position);
    }

    #[test]
    fn meets_steps_with_its_tracks_front() {
        // Driven at a step 0.5 m high, its track's front, rising to its idler, meets it
        // before its front road wheel does, and lifts its nose.
        let mut triangles = Vec::new();
        quad(&mut triangles, -50.0, 100.0, 0.0, 0.0);
        quad(&mut triangles, 4.0, 60.0, 0.5, 0.5);
        let space = Space {
            statics: Statics::from_triangles(triangles),
            ..Space::default()
        };
        let mut hull = chieftain();
        hull.flags = MovementFlags::FORWARD;
        let mut pitch_before_wheels = None;
        for _ in 0..60 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            if hull.position.z > 1.3 && pitch_before_wheels.is_none() {
                pitch_before_wheels = Some(hull.direction().y);
            }
        }
        let pitch = pitch_before_wheels.expect("got to the step");
        assert!(pitch < -1f32.to_radians(), "{}°", pitch.to_degrees());
        // And climbs onto it.
        assert!(hull.position.z > 10.0 && (hull.position.y - 0.5).abs() < 0.05, "{}", hull.position);
    }

    #[test]
    fn climbs_steps_up_to_its_idlers() {
        // A heavy tank on low idlers climbs a step 0.45 or 0.6 m high, from a standstill
        // or driving, square on or at an angle, its tracks' fronts lifting it; one higher
        // than its idlers' centres, 1 m, stops it.
        for (height, climbs) in [(0.45, true), (0.6, true), (1.0, false)] {
            let space = blocks(&[(Vec3::new(-30.0, 0.0, 8.0), Vec3::new(30.0, height, 60.0))]);
            for (yaw, speed) in [(0.0, 0.0), (50f32.to_radians(), 0.0), (50f32.to_radians(), 3.0)] {
                let mut hull = Hull::new(Vec3::new(0.0, 0.0, 2.0), Vec3::new(0.0, 0.0, yaw), maus_mobility());
                hull.speed = speed;
                hull.match_tracks();
                hull.flags = MovementFlags::FORWARD;
                let mut on_top = false;
                for _ in 0..100 {
                    hull.advance(0.1, &space, None, &mut Rubble::default());
                    on_top |= hull.position.z > 12.0 && (hull.position.y - height).abs() < 0.05;
                }
                assert_eq!(on_top, climbs, "{height} m at {}° from {speed} m/s: {}", yaw.to_degrees(), hull.position);
            }
        }
    }

    #[test]
    fn rests_and_climbs_on_its_wheels() {
        // On flat ground, it rests level on its six wheels' springs, its hull and its
        // wheels' spheres off the ground.
        let mut triangles = Vec::new();
        quad(&mut triangles, -50.0, 100.0, 0.0, 0.0);
        quad(&mut triangles, 6.0, 60.0, 0.3, 0.3);
        let space = Space {
            statics: Statics::from_triangles(triangles),
            ..Space::default()
        };
        let mut hull = ebr();
        hull.position.z = -10.0;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        let direction = hull.direction();
        assert!(!hull.airborne && hull.position.y.abs() < 0.05, "{}", hull.position);
        assert!(direction.y.abs() < 0.5f32.to_radians() && direction.z.abs() < 0.5f32.to_radians(), "{direction}");
        assert!(lowest_contact(&hull) > -0.05, "{}", lowest_contact(&hull));
        // Driven at a kerb 0.3 m high, its front wheels meet it and climb it, then the
        // others, and it rests on it.
        hull.flags = MovementFlags::FORWARD;
        let mut steepest: f32 = 0.0;
        for _ in 0..60 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            steepest = steepest.min(hull.direction().y);
        }
        assert!(steepest < -2f32.to_radians(), "{}°", steepest.to_degrees());
        assert!(hull.position.z > 15.0 && (hull.position.y - 0.3).abs() < 0.05, "{}", hull.position);
    }

    #[test]
    fn lands_on_its_roof_or_its_side() {
        let mut triangles = Vec::new();
        quad(&mut triangles, -50.0, 50.0, 0.0, 0.0);
        let space = Space {
            statics: Statics::from_triangles(triangles),
            ..Space::default()
        };
        // Dropped on its roof from 2 m, spinning, it lands on its turret and its hull's
        // top, and scrapes to a stop there, never in the ground, its tracks up and
        // holding nothing.
        let mut hull = chieftain();
        hull.position.y = 5.0;
        hull.set_direction(Vec3::new(std::f32::consts::PI, 0.0, 0.0));
        hull.slide = 3.0;
        hull.yaw_rate = 0.5;
        hull.flags = MovementFlags::FORWARD;
        for _ in 0..60 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            let deepest = -lowest_contact(&hull);
            assert!(deepest < 0.15, "a contact {deepest} m deep at {}", hull.position);
        }
        assert!(hull.airborne && (hull.orientation * Vec3::Y).y < -0.9, "{}", hull.direction());
        assert!(hull.linear_velocity.length() < 0.1, "{}", hull.linear_velocity);
        // Laid on its side, it rests there, its tracks holding nothing either. Dropped onto
        // it, or rolled past it, it rolls on over the edge of its tracks, back onto them: a
        // box this wide, its centre of mass this low, barely rests on its side.
        let mut hull = chieftain();
        hull.set_direction(Vec3::new(90f32.to_radians(), 0.0, 0.0));
        hull.position.y = -lowest_contact(&hull) + 0.05;
        for _ in 0..60 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            let deepest = -lowest_contact(&hull);
            assert!(deepest < 0.15, "a contact {deepest} m deep at {}", hull.position);
        }
        let up = hull.orientation * Vec3::Y;
        assert!(hull.airborne && up.y.abs() < TRACKS_UPRIGHT, "up {up}");
    }

    #[test]
    fn falls_off_ledges() {
        // Off a deck 5 m high at full speed, it falls, gravity taking it no faster than
        // `g · t`, for most of a second in the air, keeping its speed, and lands where it
        // went on, sinking into the ground no deeper than its box may, see
        // `BOX_SINK_MOST`.
        let space = ground_under(Some(5.0), 0.0);
        let mut hull = chieftain();
        hull.position = Vec3::new(0.0, 5.0, 14.0);
        hull.speed = hull.mobility_def.speed_forward;
        hull.flags = MovementFlags::FORWARD;
        let mut ticks_in_air = 0;
        let mut height = hull.position.y;
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            assert!(height - hull.position.y < 1.5, "dropped from {height} to {}", hull.position.y);
            height = hull.position.y;
            let lowest = lowest_contact(&hull);
            assert!(lowest > -(SUSPENSION_TRAVEL + 0.1), "a contact {lowest} m deep, at {}", hull.position);
            assert!(hull.position.y > -BOX_SINK_MOST, "{}", hull.position);
            if hull.airborne {
                ticks_in_air += 1;
            }
        }
        assert!((6..=11).contains(&ticks_in_air), "{ticks_in_air} ticks");
        assert!(!hull.airborne && hull.position.y.abs() < 0.1, "{}", hull.position);
        assert!(hull.position.z > 40.0, "{}", hull.position);
        // Its nose over the edge, its centre of mass on the deck, it stays on it, all but
        // level.
        let mut hull = chieftain();
        hull.position = Vec3::new(0.0, 5.0, 18.5);
        for _ in 0..30 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        let direction = hull.direction();
        assert!(!hull.airborne && (hull.position.y - 5.0).abs() < 0.1, "{}", hull.position);
        assert!(direction.y.abs() < 3f32.to_radians(), "{direction}");
        // Its centre of mass past the edge, it tips over it nose first, down onto the
        // ground, its rear track sliding off the edge, which holds it only as much as it
        // presses on it, and it stands on its nose, leaning on the deck's face.
        let mut hull = chieftain();
        hull.position = Vec3::new(0.0, 5.0, 21.0);
        for _ in 0..40 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
        }
        let pitch = hull.direction().y;
        assert!(pitch > 60f32.to_radians(), "{}°", pitch.to_degrees());
        let lowest = lowest_contact(&hull);
        assert!(lowest < 0.2, "its nose {lowest} m up, at {}", hull.position);
        let mass_center = hull.position + hull.orientation * hull.center_of_mass();
        assert!(mass_center.z > 20.5 && mass_center.y < 5.0, "{mass_center}");
    }

    #[test]
    fn follows_slopes_down() {
        // Over the crest of a 10° slope down at full speed, it is light for a moment,
        // then its tracks keep to the slope, its nose down with it.
        let space = ground_under(None, 40.0 * 10f32.to_radians().tan());
        let mut hull = chieftain();
        hull.position.z = -10.0;
        hull.speed = hull.mobility_def.speed_forward;
        hull.flags = MovementFlags::FORWARD;
        let mut ticks_in_air = 0;
        for _ in 0..50 {
            hull.advance(0.1, &space, None, &mut Rubble::default());
            if hull.airborne {
                ticks_in_air += 1;
                assert!(hull.position.z < 10.0, "{}", hull.position);
            }
            if (12.0..28.0).contains(&hull.position.z) {
                let pitch = hull.direction().y.to_degrees();
                assert!((pitch - 10.0).abs() < 2.0, "{pitch}° at {}", hull.position);
            }
        }
        assert!(ticks_in_air <= 3, "{ticks_in_air} ticks");
        assert!(hull.position.z > 40.0, "{}", hull.position);
    }

    /// How high its lowest contact is, over a flat ground at 0.
    fn lowest_contact(hull: &Hull) -> f32 {
        let axes = Mat3::from_quat(hull.orientation);
        hull.contacts
            .iter()
            .map(|contact| match contact.shape {
                HullContactShape::Spring { point, .. } => (point, 0.0),
                HullContactShape::Tyre { center, radius, .. } |
                HullContactShape::Sphere { center, radius, .. } => (center, radius),
                HullContactShape::Box { center, half, .. } => {
                    let reach = half.x * axes.x_axis.y.abs() + half.y * axes.y_axis.y.abs() + half.z * axes.z_axis.y.abs();
                    (center, reach)
                }
            })
            .map(|(point, reach)| (hull.position + hull.orientation * point).y - reach)
            .fold(f32::INFINITY, f32::min)
    }

}
