//! A vehicle's turret and its gun ([`Turret`]): turning toward what the client aims at,
//! and the gun's dispersion.
//!
//! [`Turret::step`] turns the turret toward the aim at its rotation speed, within its
//! yaw limits, and raises the gun within its pitch limits (which depend on the yaw). The
//! aim is either a point in the world (the gun is raised so that the shell *drops onto*
//! it, [`Turret::ballistic_direction`]) or fixed angles on the hull. It also keeps the
//! gun's dispersion: it jumps up when the hull moves or turns, the turret turns or the
//! gun fires, and shrinks back over the aiming time. Its shots gather toward the centre
//! when the hull is stopped and the gun aimed, and spread uniformly once it moves or
//! while the dispersion is wide, see [`GunDispersion`].
//!
//! A gun that barely turns on its own, a Strv 103's, has its hull aim it: standing, its
//! hull turns toward the point the gun tracks, see [`Turret::hull_aim`], its suspension
//! tilting it for the gun to pitch where it can't alone, see [`Turret::hull_tilt`], and
//! its own few degrees close onto its static yaw and pitch while its hull drives or
//! switches its siege mode, as the client's `VehicleGunRotator` closes them.
//!
//! What is around it, found once a step, and what is done to it may hold it or its gun:
//!
//! ```text
//!                                         turns    fires    drowns
//!   on its roof                            no       no        no
//!   its ring under water                   no       no        yes
//!   its gun's muzzle alone under water     yes      no        no
//!   its gun destroyed                      yes      no        no
//! ```
//!
//! The first two lock it, as the game locks a gun, see [`Turret::is_locked`]: it keeps its
//! aim for when it is back on its tracks, or out. A barrel goes far ahead of its turret,
//! and lower as it points down: its muzzle may be in the water with the ring well over it,
//! and the gun fires again once it is raised, see [`Turret::can_fire`].
//!
//! A stationary reload holds it at fixed angles on the hull, whatever it is told to aim
//! at, see [`Turret::fix`], until it lets it go.

use glam::{Quat, Vec3};

use wgtk::space::Space;

use crate::res::item_def::{AimingDef, ShotDef};

use super::{wrap_angle, Hull, HullTilt, MovementFlags};


/// How upright its hull must be for its turret and its gun to turn, as its up axis'
/// height: upside down, on its roof, it lies on its turret. Our choice.
const TURRET_UPRIGHT: f32 = 0.0;

/// The cosine of its turret's yaw under which a hull that tilts for its gun tilts less
/// and less, see [`Turret::hull_tilt`], down to none as the turret faces aside, where
/// tilting doesn't pitch the gun. Our choice, 70° off ahead or back.
const HULL_TILT_FACING: f32 = 0.34;

/// How fast a hull goes, in m/s, for its shots to spread uniformly over the dispersion's
/// disc, see [`GunDispersion::focus`]. Our choice, 20 km/h.
const UNIFORM_SPEED: f32 = 20.0 / 3.6;

/// Where a gun fires from and how, as the client's `getCurShotPosition` gives it, see
/// [`Turret::gun_aim`]: what the gun marker shows, and what its shells start with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GunAim {
    /// Where its shells start: where the gun turns on the turret.
    pub position: Vec3,
    /// Their velocity there, in m/s, before dispersion: along the gun, at its shells'
    /// speed.
    pub velocity: Vec3,
    /// How they stray from it.
    pub dispersion: GunDispersion,
}

/// How a gun's shots stray from where it points, see [`Turret::gun_aim`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GunDispersion {
    /// The angle they stay within, in radians.
    pub angle: f32,
    /// How much they gather toward the centre, from 1 (stopped and aimed, most centred)
    /// to 0 (moving, or the dispersion wide, uniform over the disc).
    pub focus: f32,
}

impl GunDispersion {

    /// None: shots go where the gun points.
    pub const NONE: Self = Self { angle: 0.0, focus: 1.0 };

}

/// A turret and its gun, turning toward what the client aims at at their top speeds,
/// the gun within its pitch limits at the turret's yaw.
#[derive(Debug, Clone)]
pub struct Turret {
    /// The turret's yaw, relative to the hull, in radians.
    pub yaw: f32,
    /// The gun's pitch on the turret, positive downward, in radians.
    pub pitch: f32,
    /// How its vehicle's turret and gun turn, aim and disperse, and where they are on
    /// the hull.
    pub aiming_def: AimingDef,
    /// The loaded shell's speed, in m/s, which it aims with, as the client aims with its
    /// current shell: the first one until it loads another, see [`Self::load`].
    shot_speed: f32,
    /// The loaded shell's gravity, in m/s², which it aims with as well.
    shot_gravity: f32,
    /// What it turns toward: a point in the world, or angles on the hull.
    target: Aim,
    /// The angles on the hull it is held at, yaw then pitch, whatever it is told to aim
    /// at, see [`Self::fix`].
    fixed: Option<(f32, f32)>,
    /// The last point in the world it tracked, kept once it holds angles instead: where a
    /// client's gun marker last was, see [`Self::marked`].
    marked: Option<Vec3>,
    /// How fast the turret turned in the last step, in rad/s.
    yaw_rate: f32,
    /// The dispersion as a factor of the gun's base one, shrinking back to its ideal
    /// over the aiming time.
    dispersion_factor: f32,
    /// What an automatic gun's shells add to its ideal dispersion all along, see
    /// [`Self::set_shot_factor`]: none for other guns, which add theirs as they fire.
    shot_factor: f32,
    /// Whether its hull was on its roof in its last step, lying on it, see
    /// [`TURRET_UPRIGHT`].
    on_roof: bool,
    /// Whether its ring, where it turns on the hull, was under water in its last step.
    ring_under_water: bool,
    /// Whether its gun's muzzle was under water in its last step, see [`Self::muzzle`].
    muzzle_under_water: bool,
    /// Whether its gun is destroyed, see [`Self::set_gun_destroyed`].
    gun_destroyed: bool,
    /// Whether its vehicle switches its siege mode: its turret and gun stay at their
    /// static yaw and pitch, if they have them.
    pub switching: bool,
    /// Whether its hull turns for it to aim, see [`Self::hull_aim`]: its client's
    /// `AUTOROTATION_ENABLED` setting, on unless its player locks the hull.
    pub hull_auto_rotate: bool,
}

/// What the turret turns toward.
#[derive(Debug, Clone, Copy)]
enum Aim {
    /// A point in the world. The client gives it relative to the vehicle, with
    /// `trackRelativePointWithGun`, and only sends it again when it changes, so it
    /// stays where it was in the world as the vehicle moves.
    Point(Vec3),
    /// Angles relative to the hull, as `stopTrackingWithGun` gives them.
    Angles(f32, f32),
}

impl Turret {

    pub fn new(aiming_def: AimingDef) -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            shot_speed: aiming_def.shot_speed,
            shot_gravity: aiming_def.shot_gravity,
            aiming_def,
            target: Aim::Angles(0.0, 0.0),
            fixed: None,
            marked: None,
            yaw_rate: 0.0,
            dispersion_factor: 1.0,
            shot_factor: 0.0,
            on_roof: false,
            ring_under_water: false,
            muzzle_under_water: false,
            gun_destroyed: false,
            switching: false,
            hull_auto_rotate: true,
        }
    }

    /// Turn toward a point in the world.
    pub fn track(&mut self, point: Vec3) {
        self.target = Aim::Point(point);
        self.marked = Some(point);
    }

    /// Turn to angles relative to the hull, and stay there.
    pub fn hold(&mut self, yaw: f32, pitch: f32) {
        self.target = Aim::Angles(yaw, pitch);
    }

    /// Hold it at these angles on the hull, yaw then pitch, in radians, whatever it is
    /// told to aim at, a stationary reload's, or let it aim again.
    pub fn fix(&mut self, angles: Option<(f32, f32)>) {
        self.fixed = angles;
    }

    /// Aim with this shell, the gun's loaded one, as the client does once told it is the
    /// current one: its gun rises for its arc.
    pub fn load(&mut self, shot_def: &ShotDef) {
        self.shot_speed = shot_def.speed;
        self.shot_gravity = shot_def.gravity;
    }

    /// The loaded shell's speed, in m/s, see [`Self::load`].
    pub fn shot_speed(&self) -> f32 {
        self.shot_speed
    }

    /// The last point in the world it tracked, see [`Self::track`], even once it holds
    /// angles: a client's, where its gun marker last was. A client holds its gun as its
    /// player opens the chat, say.
    pub fn marked(&self) -> Option<Vec3> {
        self.marked
    }

    /// Advance by `dt` seconds on the given hull, already advanced, in its space: turn
    /// toward the aim, unless what is around it locks it, then update the dispersion.
    pub fn step(&mut self, dt: f32, hull: &Hull, space: &Space) {

        // 1. What locks it: its ring is where the client's water sensor is, at the chassis'
        //    `hullPosition` plus the hull's `turretPositions`.
        let ring = hull.position + hull.rotation() * self.aiming_def.turret_position;
        self.on_roof = (hull.rotation() * Vec3::Y).y < TURRET_UPRIGHT;
        self.ring_under_water = under_surface(space, ring);

        // 2. Toward its aim.
        if self.is_locked() {
            self.yaw_rate = 0.0;
        } else {
            self.turn(dt, hull);
        }

        // 3. Its muzzle, where it turned to, and its dispersion, after how it and the hull
        //    moved.
        self.muzzle_under_water = under_surface(space, self.muzzle(hull));
        self.step_dispersion(dt, hull);

    }

    /// Turn toward the aim for `dt` seconds on the given hull: the turret toward its yaw
    /// as fast as it turns, within its limits, never round the back, then the gun toward
    /// its pitch, within its limits at the turret's new yaw.
    fn turn(&mut self, dt: f32, hull: &Hull) {

        let (yaw, pitch) = self.aimed_angles(hull);

        let max_yaw_step = self.aiming_def.turret_rotation_speed * dt;
        let yaw_step = match self.yaw_limits(hull) {
            Some((min, max)) => wrap_angle(yaw).clamp(min, max) - self.yaw,
            None => wrap_angle(yaw - self.yaw),
        }.clamp(-max_yaw_step, max_yaw_step);

        self.yaw = wrap_angle(self.yaw + yaw_step);
        self.yaw_rate = yaw_step.abs() / dt;

        let (min_pitch, max_pitch) = self.pitch_limits();
        let pitch = pitch.clamp(min_pitch, max_pitch);
        let max_pitch_step = self.aiming_def.gun_rotation_speed * dt;
        self.pitch += (pitch - self.pitch).clamp(-max_pitch_step, max_pitch_step);

    }

    /// Its turret's yaw limits on the given hull, as `VehicleGunRotator` has them: its
    /// static yaw alone while its hull drives forward or backward or it switches its
    /// siege mode, if it has one, else its definition's.
    fn yaw_limits(&self, hull: &Hull) -> Option<(f32, f32)> {

        let driving = hull.drive_flags().intersects(MovementFlags::FORWARD | MovementFlags::BACKWARD);
        if let Some(yaw) = self.aiming_def.static_yaw.filter(|_| driving || self.switching) {
            return Some((yaw, yaw));
        }

        self.aiming_def.yaw_limits

    }

    /// Its gun's pitch limits at its turret's yaw, as `VehicleGunRotator` has them: its
    /// static pitch alone while it switches its siege mode, if it has one, else its
    /// definition's.
    fn pitch_limits(&self) -> (f32, f32) {
        match self.aiming_def.static_pitch.filter(|_| self.switching) {
            Some(pitch) => (pitch, pitch),
            None => (self.aiming_def.min_pitch.at(self.yaw), self.aiming_def.max_pitch.at(self.yaw)),
        }
    }

    /// The dispersion's part of a step, as the client's `getOwnVehicleShotDispersionAngle`
    /// computes it: the ideal factor grows with the hull's speed, its turning and the
    /// turret's turning, and an automatic gun's shot factor, see
    /// [`Self::ideal_dispersion`], and the actual one jumps up to it
    /// but only shrinks back over the aiming time. No crew, equipment or shot bonuses.
    ///
    /// ```text
    ///   factor = ideal                                    if ideal ≥ factor    (jumps up)
    ///          = ideal + (factor − ideal)·e^(−dt / aiming_time)    otherwise   (settles)
    /// ```
    fn step_dispersion(&mut self, dt: f32, hull: &Hull) {
        let ideal = self.ideal_dispersion(hull, self.shot_factor);
        self.dispersion_factor = if ideal >= self.dispersion_factor {
            ideal
        } else {
            ideal + (self.dispersion_factor - ideal) * (-dt / self.aiming_def.aiming_time).exp()
        };
    }

    /// The dispersion factor the hull's and the turret's motion and the shot's factor
    /// `shot` call for, 0 between shots, as the client's `getOwnVehicleShotDispersionAngle`
    /// adds them up.
    ///
    /// ```text
    ///   ideal = √( 1 + added²·( (speed·kₘ)² + (yaw_rate·kᵣ)² + (turret_rate·kₜ)² + shot² ) )
    /// ```
    fn ideal_dispersion(&self, hull: &Hull, shot: f32) -> f32 {
        let movement = hull.speed * self.aiming_def.dispersion_movement;
        let rotation = hull.yaw_rate * self.aiming_def.dispersion_rotation;
        let turret = self.yaw_rate * self.aiming_def.dispersion_turret_rotation;
        let added = movement * movement + rotation * rotation + turret * turret + shot * shot;
        (1.0 + self.aiming_def.added_dispersion_factor.powi(2) * added).sqrt()
    }

    /// How far its hull is to turn for it to aim, in radians, positive rightward, toward
    /// the point it tracks, while its hull auto-rotates and it is not locked: a hull
    /// that aims its gun, see [`HullAimingDef::yaw`], all the way to it, the hull of a
    /// turret that turns only so far until its aim is at the edge of its yaw limits, as
    /// the real server holds it. None when it holds angles, which turn with the hull, and for a turret
    /// that turns all around.
    ///
    /// [`HullAimingDef::yaw`]: crate::res::item_def::HullAimingDef::yaw
    pub fn hull_aim(&self, hull: &Hull) -> Option<f32> {

        let tracks = matches!(self.target, Aim::Point(_)) && self.fixed.is_none();
        if !self.hull_auto_rotate || self.is_locked() || !tracks {
            return None;
        }

        let yaw = wrap_angle(self.aimed_angles(hull).0);
        if self.aiming_def.hull_aiming.as_ref().is_some_and(|hull_aiming| hull_aiming.yaw) {
            return Some(yaw);
        }

        let (min, max) = self.aiming_def.yaw_limits?;
        Some(yaw - yaw.clamp(min, max))

    }

    /// Where its hull's suspension is to tilt it, if it tilts for its gun, see
    /// [`HullPitchDef`]: for its gun to pitch toward the point it tracks within its own
    /// limits, tilting no further than its definition's, the other way as its turret
    /// faces back, less and less as it faces aside, where tilting doesn't pitch it, see
    /// [`HULL_TILT_FACING`]; holding angles, which tilt with the hull, or locked, as it
    /// is. None for a gun its hull doesn't tilt for, its suspension levelling it back.
    ///
    /// [`HullPitchDef`]: crate::res::item_def::HullPitchDef
    pub fn hull_tilt(&self, hull: &Hull) -> Option<HullTilt> {

        let pitch_def = self.aiming_def.hull_aiming.as_ref()?.pitch.as_ref()?;
        if self.is_locked() || !matches!(self.target, Aim::Point(_)) {
            return Some(HullTilt { goal: hull.tilt, speed: pitch_def.speed });
        }

        // The pitch it aims at from its hull as it would be untilted, positive downward:
        // a hull tilted nose down has a gun facing ahead pitch up as much more, one facing
        // back down, by the cosine of its turret's yaw. Past its gun's own limits, its
        // hull tilts by as much over that cosine, for the gun to make up the rest, and
        // from the sides by that cosine only, for it to level off there.
        let facing = self.yaw.cos();
        let pitch = self.aimed_angles(hull).1 + hull.tilt * facing;
        let (min, max) = self.pitch_limits();
        let excess = pitch - pitch.clamp(min, max);
        let goal = excess * facing / facing.powi(2).max(HULL_TILT_FACING.powi(2));
        let goal = goal.clamp(pitch_def.min, pitch_def.max);
        Some(HullTilt { goal, speed: pitch_def.speed })

    }

    /// Whether its ring was under water in its last step: it is locked, and its vehicle
    /// drowns.
    pub fn is_ring_under_water(&self) -> bool {
        self.ring_under_water
    }

    /// Whether it was locked in its last step, on its roof or its ring under water: neither
    /// it nor its gun turns, and none of its vehicle's guns fires. The client is told, as
    /// `isGunLocked`, which locks its gun too.
    pub fn is_locked(&self) -> bool {
        self.on_roof || self.ring_under_water
    }

    /// Have its gun be destroyed, or work again: destroyed, it still turns, but fires not.
    pub fn set_gun_destroyed(&mut self, destroyed: bool) {
        self.gun_destroyed = destroyed;
    }

    /// Whether its gun can fire, as of its last step, loaded or not: not locked, its muzzle
    /// out of the water, which the client checks by itself before it fires, in its avatar's
    /// `__isOwnBarrelUnderWater`, and not destroyed.
    pub fn can_fire(&self) -> bool {
        !self.is_locked() && !self.muzzle_under_water && !self.gun_destroyed
    }

    /// Its gun fired: its dispersion jumps up to what the gun's after-shot factor and the
    /// hull's and the turret's motion call for, as the client's does when its gun fires,
    /// then settles over the aiming time again, see [`Self::step_dispersion`].
    pub fn fired(&mut self, hull: &Hull) {
        let ideal = self.ideal_dispersion(hull, self.aiming_def.dispersion_after_shot);
        self.dispersion_factor = self.dispersion_factor.max(ideal);
    }

    /// Have an automatic gun's shells add this factor to its ideal dispersion from now
    /// on, instead of its after-shot factor as they fire, as the client's
    /// `getOwnVehicleShotDispersionAngle` takes its `AutoShootDispersionState`: its
    /// dispersion jumps up to it at once.
    pub fn set_shot_factor(&mut self, factor: f32, hull: &Hull) {
        self.shot_factor = factor;
        self.dispersion_factor = self.dispersion_factor.max(self.ideal_dispersion(hull, factor));
    }

    /// How far its gun points off where it aims, in radians, see [`Self::aimed_angles`]:
    /// the shell's drop taken in, none once it is on it.
    pub fn aim_error(&self, hull: &Hull) -> f32 {
        let (yaw, pitch) = self.aimed_angles(hull);
        let aimed = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(pitch) * Vec3::Z;
        let gun = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch) * Vec3::Z;
        gun.angle_between(aimed)
    }

    /// The yaw and pitch it aims at, on the hull: those it is fixed at, those held, or
    /// those that drop the shell onto the point it tracks, in the hull's frame as it
    /// aims, tilted, see `Hull::aiming_rotation`, which the turret and gun turn in.
    fn aimed_angles(&self, hull: &Hull) -> (f32, f32) {

        if let Some(angles) = self.fixed {
            return angles;
        }

        match self.target {
            Aim::Point(point) => {
                let direction = self.ballistic_direction(point - self.barrel_start(hull, self.aiming_def.gun_position));
                let to = hull.aiming_rotation().inverse() * direction;
                let horizontal = (to.x * to.x + to.z * to.z).sqrt();
                (to.x.atan2(to.z), -to.y.atan2(horizontal))
            }
            Aim::Angles(yaw, pitch) => (yaw, pitch),
        }

    }

    /// The direction to fire the shell in for it to reach `to`, relative to the gun:
    /// the lower of the two trajectories, or 45° up when out of reach.
    ///
    /// With the shell's speed `v`, the gravity `g`, the horizontal distance `d` and the
    /// height `h` of the target above the gun, the elevation `θ` that reaches it solves
    /// `h = d·tan θ − g·d² / (2·v²·cos² θ)`, whose lower root is
    /// `tan θ = (v² − √(v⁴ − g·(g·d² + 2·h·v²))) / (g·d)`. When the root is imaginary the
    /// target is out of reach and the gun takes the 45° that goes the farthest.
    fn ballistic_direction(&self, to: Vec3) -> Vec3 {
        let speed = self.shot_speed;
        let gravity = self.shot_gravity;
        let distance = (to.x * to.x + to.z * to.z).sqrt();
        if distance < 1e-3 || gravity <= 0.0 {
            return to.normalize_or(Vec3::Z);
        }
        let v2 = speed * speed;
        let discriminant = v2 * v2 - gravity * (gravity * distance * distance + 2.0 * to.y * v2);
        let elevation = if discriminant >= 0.0 {
            ((v2 - discriminant.sqrt()) / (gravity * distance)).atan()
        } else {
            std::f32::consts::FRAC_PI_4
        };

        let yaw = to.x.atan2(to.z);
        Vec3::new(yaw.sin() * elevation.cos(), elevation.sin(), yaw.cos() * elevation.cos())
    }

    /// Where the gun fires from and the shell's initial velocity, as the client's
    /// `getCurShotPosition` gives them, and the current dispersion: its angle, what the
    /// server's gun marker shows, and how centred its shots are. They gather by the
    /// hull's speed on the ground plane, full when stopped and none from
    /// [`UNIFORM_SPEED`], and by how far the dispersion is aimed down: at `factor` times
    /// its base one, `1 / factor²` as much (our choice), so that a gun widened by its
    /// shot, 4 times say, spreads them almost uniformly.
    pub fn gun_aim(&self, hull: &Hull) -> GunAim {

        // Turret yaw, then gun pitch (positive downward), on the hull as it aims, tilted.
        let gun = Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch);
        let direction = hull.aiming_rotation() * gun * Vec3::Z;

        let dispersion = GunDispersion {
            angle: self.aiming_def.dispersion_angle * self.dispersion_factor,
            focus: (1.0 - (hull.speed.hypot(hull.slide) / UNIFORM_SPEED).min(1.0))
                / (self.dispersion_factor * self.dispersion_factor),
        };

        GunAim {
            position: self.barrel_start(hull, self.aiming_def.gun_position),
            velocity: direction * self.shot_speed,
            dispersion,
        }

    }

    /// Where its gun's barrel ends, raised or lowered with it, as the client's
    /// `computeBarrelLocalPoint` has it.
    fn muzzle(&self, hull: &Hull) -> Vec3 {
        let barrel = Quat::from_rotation_x(self.pitch) * Vec3::Z * self.aiming_def.gun_length;
        self.barrel_start(hull, self.aiming_def.gun_position + barrel)
    }

    /// Where a barrel at `barrel`, in the turret's frame from its joint, fires from:
    /// turned with the turret, on the hull as it aims, tilted, as the client's
    /// `__getShotPosition` has it, the gun's pitch aside.
    pub fn barrel_start(&self, hull: &Hull, barrel: Vec3) -> Vec3 {
        let turret = self.aiming_def.turret_position + Quat::from_rotation_y(self.yaw) * barrel;
        hull.position + hull.aiming_rotation() * turret
    }

    /// The angles as the `gunAnglesPacked` property carries them, see `encodeGunAngles`:
    /// the yaw on 10 bits over a turn, the pitch on 6 bits over its absolute limits.
    pub fn gun_angles_packed(&self) -> u16 {
        use std::f32::consts::{PI, TAU};
        let yaw = ((1024.0 * (self.yaw + PI) / TAU).round() as u16) & 1023;
        let (min_pitch, max_pitch) = self.aiming_def.absolute_pitch_limits();
        let t = if max_pitch == min_pitch { 0.0 } else { ((self.pitch - min_pitch) / (max_pitch - min_pitch)).clamp(0.0, 1.0) };
        yaw << 6 | (63.0 * t).round() as u16
    }

}

/// Whether a point is under the surface of a space's water.
fn under_surface(space: &Space, point: Vec3) -> bool {
    space.water.level_at(point.x, point.z).is_some_and(|level| level > point.y)
}



#[cfg(test)]
mod tests {

    use crate::base::battle::ballistics::fixture::shot;
    use crate::res::item_def::ShellKind;

    use super::super::fixture::{chieftain, chieftain_aiming, pond, GUN_HEIGHT};
    use super::*;

    #[test]
    fn turret_turns_toward_point() {
        let mut hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        // Straight to the right of a hull facing +Z, level with the gun.
        turret.track(Vec3::new(100.0, GUN_HEIGHT, 0.0));
        turret.step(1.0, &hull, &Space::default());
        assert!((turret.yaw - 30f32.to_radians()).abs() < 1e-5);
        for _ in 0..10 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert!((turret.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        // Raised a little for the shell to drop onto it.
        assert!(turret.pitch < 0.0 && turret.pitch > -0.01);
        // The point stays put in the world as the vehicle drives past it.
        hull.position = Vec3::new(0.0, 0.0, 200.0);
        turret.step(1.0, &hull, &Space::default());
        assert!(turret.yaw > std::f32::consts::FRAC_PI_2);
        // Yaw 0 and the middle of the pitch range, as `encodeGunAngles` packs them.
        turret.hold(0.0, -5f32.to_radians());
        for _ in 0..10 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert_eq!(turret.gun_angles_packed(), 512 << 6 | 32);
    }

    #[test]
    fn holding_where_it_tracks_keeps_the_aim_on_a_tilted_hull() {
        let mut hull = chieftain();
        hull.set_direction(Vec3::new(0.05, 0.08, 1.2));
        let mut turret = Turret::new(chieftain_aiming());
        let point = Vec3::new(150.0, 5.0, 40.0);
        turret.track(point);
        for _ in 0..20 {
            turret.step(1.0, &hull, &Space::default());
        }
        // The shell's arc goes through the point.
        let aim = turret.gun_aim(&hull);
        let to = point - aim.position;
        let horizontal = Vec3::new(aim.velocity.x, 0.0, aim.velocity.z);
        let time = Vec3::new(to.x, 0.0, to.z).length() / horizontal.length();
        let at = aim.position + aim.velocity * time - Vec3::Y * 0.5 * turret.shot_gravity * time * time;
        assert!((at - point).length() < 0.05, "lands at {at}, not {point}");
        // Locking sends back the same hull-relative angles, which change nothing.
        turret.hold(turret.yaw, turret.pitch);
        turret.step(1.0, &hull, &Space::default());
        assert_eq!(turret.gun_aim(&hull).velocity, aim.velocity);
    }

    #[test]
    fn aims_with_the_shell_it_loaded() {
        let hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        // A slow artillery shell, as the Conqueror GC's second HE flies.
        let shell = ShotDef {
            speed: 308.0,
            gravity: 82.56,
            ..shot(ShellKind::HighExplosive, 234.0, 74.0)
        };
        turret.load(&shell);
        let point = Vec3::new(0.0, GUN_HEIGHT, 300.0);
        turret.track(point);
        for _ in 0..20 {
            turret.step(1.0, &hull, &Space::default());
        }
        // It flies the loaded shell's arc onto the point.
        let aim = turret.gun_aim(&hull);
        let velocity = aim.velocity.normalize() * shell.speed;
        let to = point - aim.position;
        let horizontal = Vec3::new(velocity.x, 0.0, velocity.z);
        let time = Vec3::new(to.x, 0.0, to.z).length() / horizontal.length();
        let at = aim.position + velocity * time - Vec3::Y * 0.5 * shell.gravity * time * time;
        assert!((at - point).length() < 0.05, "lands at {at}, not {point}");
    }

    #[test]
    fn dispersion_widens_then_shrinks_over_aiming_time() {
        let mut hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        hull.speed = 10.0;
        turret.step(0.1, &hull, &Space::default());
        let moving = turret.dispersion_factor;
        assert!(moving > 1.0);
        hull.speed = 0.0;
        // After one aiming time, the excess shrinks by e.
        for _ in 0..21 {
            turret.step(0.1, &hull, &Space::default());
        }
        assert!(((turret.dispersion_factor - 1.0) - (moving - 1.0) / std::f32::consts::E).abs() < 1e-3);
        // Aimed straight ahead, the shell leaves at the shot speed.
        let aim = turret.gun_aim(&hull);
        assert_eq!(aim.position, Vec3::new(0.0, GUN_HEIGHT, 0.0));
        assert!((aim.velocity - Vec3::new(0.0, 0.0, 716.0)).length() < 1e-3);
        assert!((aim.dispersion.angle - 0.0035 * turret.dispersion_factor).abs() < 1e-6);
    }

    #[test]
    fn a_shot_widens_the_dispersion_and_spreads_the_next_shots() {
        let hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        turret.fired(&hull);
        // Stopped, after-shot factor 4: √(1 + 4²).
        assert!((turret.dispersion_factor - 17.0f32.sqrt()).abs() < 1e-5);
        assert!((turret.gun_aim(&hull).dispersion.focus - 1.0 / 17.0).abs() < 1e-5);
        // Firing again right away widens it no further.
        turret.fired(&hull);
        assert!((turret.dispersion_factor - 17.0f32.sqrt()).abs() < 1e-5);
        // Aimed again, the shots gather again.
        for _ in 0..200 {
            turret.step(0.1, &hull, &Space::default());
        }
        assert!(turret.gun_aim(&hull).dispersion.focus > 0.99);
    }

    #[test]
    fn shots_gather_when_stopped_and_spread_when_moving() {
        let mut hull = chieftain();
        let turret = Turret::new(chieftain_aiming());
        assert_eq!(turret.gun_aim(&hull).dispersion.focus, 1.0);
        hull.speed = UNIFORM_SPEED / 2.0;
        assert!((turret.gun_aim(&hull).dispersion.focus - 0.5).abs() < 1e-6);
        // Sliding counts as moving.
        hull.speed = 0.0;
        hull.slide = UNIFORM_SPEED / 2.0;
        assert!((turret.gun_aim(&hull).dispersion.focus - 0.5).abs() < 1e-6);
        hull.speed = -2.0 * UNIFORM_SPEED;
        assert_eq!(turret.gun_aim(&hull).dispersion.focus, 0.0);
    }

    #[test]
    fn turret_stays_within_its_yaw_limits() {
        let hull = chieftain();
        let aiming = AimingDef {
            yaw_limits: Some((-10f32.to_radians(), 12f32.to_radians())),
            ..chieftain_aiming()
        };
        let mut turret = Turret::new(aiming);
        // Behind on the right: as far right as it goes.
        turret.track(Vec3::new(10.0, GUN_HEIGHT, -100.0));
        for _ in 0..10 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert!((turret.yaw - 12f32.to_radians()).abs() < 1e-5, "{}", turret.yaw);
        // Behind on the left: back across the front, not round the back.
        turret.track(Vec3::new(-10.0, GUN_HEIGHT, -100.0));
        turret.step(0.5, &hull, &Space::default());
        assert!((turret.yaw - (12.0 - 15.0f32).to_radians()).abs() < 1e-5, "{}", turret.yaw);
        for _ in 0..10 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert!((turret.yaw + 10f32.to_radians()).abs() < 1e-5, "{}", turret.yaw);
        // The client's angles too.
        turret.hold(1.0, 0.0);
        turret.step(1.0, &hull, &Space::default());
        assert!((turret.yaw - 12f32.to_radians()).abs() < 1e-5, "{}", turret.yaw);
    }

    #[test]
    fn turret_holds_on_its_roof() {
        // Upside down, it lies on its turret, which turns neither to a point nor to angles.
        let mut hull = chieftain();
        hull.set_direction(Vec3::new(std::f32::consts::PI, 0.0, 0.0));
        let mut turret = Turret::new(chieftain_aiming());
        turret.track(Vec3::new(100.0, GUN_HEIGHT, 0.0));
        turret.step(1.0, &hull, &Space::default());
        turret.hold(1.0, 0.1);
        turret.step(1.0, &hull, &Space::default());
        assert_eq!((turret.yaw, turret.pitch), (0.0, 0.0));
        assert!(turret.is_locked() && !turret.can_fire() && !turret.is_ring_under_water());
        // On its side it still turns, and back on its tracks, toward its aim.
        hull.set_direction(Vec3::new(std::f32::consts::FRAC_PI_2 - 0.1, 0.0, 0.0));
        turret.step(1.0, &hull, &Space::default());
        assert!(turret.yaw > 0.0, "{}", turret.yaw);
    }

    #[test]
    fn turret_holds_under_water() {
        // Its ring under 3 m of water, it turns to nothing; in 0.5 m, it turns.
        let hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        turret.track(Vec3::new(100.0, GUN_HEIGHT, 0.0));
        turret.step(1.0, &hull, &pond(3.0));
        assert_eq!(turret.yaw, 0.0);
        assert!(turret.is_ring_under_water() && turret.is_locked() && !turret.can_fire());
        turret.step(1.0, &hull, &pond(0.5));
        assert!(turret.yaw > 0.0, "{}", turret.yaw);
        assert!(!turret.is_ring_under_water() && !turret.is_locked() && turret.can_fire());
    }

    #[test]
    fn gun_fires_not_with_its_muzzle_under_water() {

        // Its ring 20 cm over the water, its gun lowered puts its muzzle alone in it: it
        // still turns, and fires again once raised.
        let hull = chieftain();
        let space = pond(1.2);
        let mut turret = Turret::new(chieftain_aiming());
        turret.hold(0.0, 10f32.to_radians());
        turret.step(1.0, &hull, &space);
        assert!(!turret.is_ring_under_water() && !turret.is_locked() && !turret.can_fire());

        turret.hold(0.5, 0.0);
        turret.step(1.0, &hull, &space);
        assert!(turret.yaw > 0.0 && turret.can_fire());

        // Out of the water, but destroyed.
        turret.set_gun_destroyed(true);
        assert!(!turret.is_locked() && !turret.can_fire());

    }

    #[test]
    fn gun_depression_depends_on_turret_yaw() {
        let hull = chieftain();
        let mut turret = Turret::new(chieftain_aiming());
        // Far below, in front then behind.
        turret.track(Vec3::new(0.0, -100.0, 10.0));
        for _ in 0..10 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert!((turret.pitch - 10f32.to_radians()).abs() < 1e-5);
        turret.track(Vec3::new(0.0, -100.0, -10.0));
        for _ in 0..20 {
            turret.step(1.0, &hull, &Space::default());
        }
        assert!((turret.pitch + 1f32.to_radians()).abs() < 1e-5);
    }

}
