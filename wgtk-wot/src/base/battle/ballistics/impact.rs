//! What a shell does to a vehicle it hits: whether it pierces its armour, stops on it or ricochets
//! off it, and its damage, see [`ShellImpact::new`]. AP, APCR and HEAT shells follow the client's
//! own rules, `_CrosshairShotResults` in its `gun_marker_ctrl.pyc`. HE shells follow the legacy
//! rules instead: they explode on the armour they don't pierce, and on the ground near a vehicle,
//! damaging it by the explosion's distance and the armour it goes through, see
//! [`ShellImpact::of_explosion`].
//!
//! A shell's way through a vehicle, see [`penetrate`]:
//!
//! ```text
//!   its penetration    by its speed, see `speed`, varied by its randomization
//!   each armour met    nearest first, along its way
//!     a module         damaged, not stopping it, but a track, which is a screen too
//!     too shallow      a ricochet, unless overmatched: AP and APCR, armour < caliber / 3
//!     its thickness    along its way, turned toward the normal by its normalization
//!     thicker          stopped: not pierced
//!     main armour      pierced: its damage
//!     a screen         gone through, a HEAT jet weakening as it flies on behind it
//!   only screens       through its screens, missing the main armour
//! ```

use std::f32::consts::{FRAC_PI_2, TAU};
use std::collections::HashSet;

use glam::{Affine3A, Vec3};
use rand::Rng;

use crate::res::collision::{ArmorMaterial, VehicleCollision, VehicleIntersection, VehiclePart};
use crate::res::item_def::{ShellKind, ShotDef};
use crate::res::module::VehicleModuleKind;
use crate::res::internal::InternalModule;
use crate::base::debug::{self, DebugChannel};

use super::speed;


/// How far before the point a shell first hits a vehicle its way through is followed, in
/// metres: `VEHICLE_TRACE_BACKWARD_LENGTH`.
const TRACE_BACKWARD: f32 = 0.1;
/// How far past that point it is followed, in metres: `VEHICLE_TRACE_FORWARD_LENGTH`.
const TRACE_FORWARD: f32 = 20.0;

/// `_MAX_HIT_ANGLE_BOUND`: an angle from the normal a shell meets armour at, at most.
const MAX_HIT_ANGLE: f32 = FRAC_PI_2 - 1e-5;

/// The share of a shell's damage that its legacy explosion deals at its center. From
/// `miscParams` in the game's common `vehicle.xml`, as the two after it.
const EXPLOSION_DAMAGE_FACTOR: f32 = 0.5;
/// The share of its damage at its center that an explosion still deals at its radius.
const EXPLOSION_EDGE_DAMAGE_FACTOR: f32 = 0.05;
/// The damage that each millimetre of armour an explosion goes through absorbs.
const EXPLOSION_DAMAGE_ABSORPTION_FACTOR: f32 = 1.3;

/// How far before the armour it stops on an HE shell explodes, in metres, for the
/// explosion to go through that armour.
const EXPLOSION_STANDOFF: f32 = 0.01;

/// How far behind the armour it pierced a shell still damages modules, in its calibers, as the game's rules have it.
const MODULE_REACH: f32 = 10.0;

/// The angle around its way that an explosion going through armour reaches modules in, as the game's rules have it.
const EXPLOSION_CONE_ANGLE: f32 = 45.0f32.to_radians();

/// How many steps along its way the modules in an explosion's cone are searched at, see [`internal_modules_in_cone`].
const EXPLOSION_CONE_STEPS: u32 = 10;


/// What a shell does when it hits a vehicle.
#[derive(Debug, Clone, PartialEq)]
pub struct ShellImpact {
    /// Whether it pierced, stopped, ricocheted, or went through screens only.
    pub outcome: ShellOutcome,
    /// Where the outcome happens: the armour it pierces, stops on or ricochets off.
    pub hit: VehicleIntersection,
    /// The damage it deals, before its spread: the shell's when it pierces, its
    /// explosion's for an HE shell that doesn't.
    pub damage: f32,
    /// Whether it exploded on the armour without piercing it, an HE shell's.
    pub exploded: bool,
    /// The modules it met on its way, and those its explosion reached.
    pub module_hits: Vec<ModuleHit>,
    /// How it went, line by line, to be debugged when [`DebugChannel::Shells`] is drawn,
    /// else empty: its penetration, each armour it met, and its explosion.
    pub trace: Vec<String>,
}

/// A module that a shell may damage, by its chance to be, see [`ShellImpact::new`] and [`ShellImpact::of_explosion`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModuleHit {
    /// What it is.
    pub kind: VehicleModuleKind,
    /// The damage it takes, before its spread.
    pub damage: f32,
    /// Where it is met: in its vehicle's frame for a track, whichever part has it, else in its part's.
    pub point: Vec3,
    /// Whether the shell's explosion reached it, the shell not meeting it itself.
    pub by_explosion: bool,
}

/// How a shell meets a vehicle's armour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellOutcome {
    /// Through its main armour: the vehicle takes its damage.
    Pierced,
    /// Stopped by its armour, a screen's or the main armour's.
    NotPierced,
    /// Off its armour, at too shallow an angle.
    Ricochet,
    /// Through its screens and tracks only, missing the main armour behind.
    Screens,
    /// Beside it, an HE shell's: its explosion alone reaches it.
    Beside,
}


// -- A shell's impact --

impl ShellImpact {

    /// What a shell does to a vehicle, placed in the world by `transforms`, which it first
    /// hits at `point`, flying along `direction`, after flying `distance` metres, at
    /// `speed_factor` of its speed from its gun, see [`speed::pen_at_speed`].
    pub fn new(
        shot_def: &ShotDef,
        distance: f32,
        speed_factor: f32,
        point: Vec3,
        direction: Vec3,
        collision: &VehicleCollision,
        transforms: &[Affine3A; 4],
        rng: &mut impl Rng,
    ) -> Option<Self> {

        // Its way through the vehicle, from just before where it first hits it.
        let direction = direction.normalize();
        let from = point - direction * TRACE_BACKWARD;
        let hits = collision.hits(transforms, from, point + direction * TRACE_FORWARD);

        // Its penetration, by its speed, varied as the game varies it.
        let average = speed::pen_at_speed(shot_def, speed_factor);
        let pen = randomize(average, shot_def.pen_randomization, rng);

        let debugging = debug::draws(DebugChannel::Shells);
        let mut trace = Vec::new();
        if debugging {
            trace.push(debug_pen(shot_def, distance, speed_factor, average, pen));
        }

        let (outcome, index) = penetrate(shot_def, pen, direction, &hits, debugging.then_some(&mut trace))?;
        let hit = hits[index];

        // Its damage once pierced, as much as the armour it pierced lets through.
        let damage = match outcome {
            ShellOutcome::Pierced => {
                let factor = hit.material.map_or(1.0, |material| material.vehicle_damage_factor);
                shot_def.damage_at(distance) * factor
            }
            _ => 0.0,
        };

        let module_hits = shell_module_hits(
            shot_def,
            distance,
            from,
            direction,
            collision,
            transforms,
            &hits,
            outcome,
            index,
        );

        let mut impact = Self {
            outcome,
            hit,
            damage,
            exploded: false,
            module_hits,
            trace,
        };
        if shot_def.kind() != ShellKind::HighExplosive || outcome == ShellOutcome::Pierced {
            return Some(impact);
        }

        // An HE shell explodes on the armour that stops it, just before it. Its main armour may be out of reach, on
        // the end of its gun say, but not its modules.
        let center = from + direction * (hit.distance - EXPLOSION_STANDOFF);
        let explosion = Self::of_explosion(shot_def, center, collision, transforms);
        let (damage, explosion_hits, explosion_trace) = match explosion {
            Some(explosion) => {
                (explosion.damage, explosion.module_hits, explosion.trace)
            }
            None => {
                (0.0, explosion_module_hits(shot_def, center, collision, transforms), Vec::new())
            }
        };

        // What it met itself takes its damage, not its explosion's too.
        for module_hit in explosion_hits {
            add_module_hit(&mut impact.module_hits, module_hit);
        }

        impact.damage = damage;
        impact.exploded = true;
        impact.trace.extend(explosion_trace);
        Some(impact)

    }

    /// The damage an HE shell exploding at `center` deals a vehicle, placed in the world by
    /// `transforms`, as the legacy rules had it: from half its damage where it reaches the
    /// vehicle's main armour, down to [`EXPLOSION_EDGE_DAMAGE_FACTOR`] of that at its
    /// radius, less what each armour on its way absorbs, screens included. None when its
    /// main armour is out of reach.
    pub fn of_explosion(
        shot_def: &ShotDef,
        center: Vec3,
        collision: &VehicleCollision,
        transforms: &[Affine3A; 4],
    ) -> Option<Self> {

        // The nearest of its main armour, within its radius.
        let radius = shot_def.explosion_radius;
        let (closest, distance) = collision.closest_point(transforms, center, |_, group| {
            group.material.is_some_and(|material| material.is_main_armor())
        })?;
        if distance > radius {
            return None;
        }

        let (absorbed, reached) = absorbed_damage(collision, transforms, center, closest, |hit| {
            hit.material.is_some_and(|material| material.is_main_armor())
        })?;

        // Weaker the farther away, see `explosion_damage`.
        let damage = (explosion_damage(shot_def, shot_def.damage_near, distance) - absorbed).max(0.0);

        // Inside, they take the same share of its damage to modules as the vehicle does of its damage.
        let mut module_hits = explosion_module_hits(shot_def, center, collision, transforms);
        if damage > 0.0 {
            let apex = transforms[reached.part.transform_index()].transform_point3(reached.local_point);
            let depth = MODULE_REACH * shot_def.caliber / 1000.0;
            let module_damage = shot_def.module_damage_near * damage / shot_def.damage_near;
            for (module, point) in internal_modules_in_cone(collision, transforms, apex, apex - center, depth) {
                let kind = module.kind.damaged_kind();
                add_module_hit(&mut module_hits, ModuleHit { kind, damage: module_damage, point, by_explosion: true });
            }
        }

        let mut trace = Vec::new();
        if debug::draws(DebugChannel::Shells) {
            trace.push(format!(
                "Exploded {distance:.2} m from the armour, {radius:.2} m radius: \
                {:.0}% of half its damage, {absorbed:.0} absorbed",
                explosion_falloff(distance, radius) * 100.0,
            ));
        }

        Some(Self {
            outcome: ShellOutcome::Beside,
            hit: reached,
            damage,
            exploded: true,
            module_hits,
            trace,
        })

    }

    /// Whether it pierced the vehicle's main armour.
    pub fn is_pierced(&self) -> bool {
        self.outcome == ShellOutcome::Pierced
    }

    /// Whether it exploded beside the vehicle, not on it.
    pub fn is_beside(&self) -> bool {
        self.outcome == ShellOutcome::Beside
    }

}

/// The modules that a shell damages by itself after flying `distance` metres, of a vehicle placed in the world by
/// `transforms` that it meets at `hits`, flying from `from` along `direction`, with this `outcome` at the `index`th of
/// them. Nearest first, each kind once.
///
/// The tracks up to there, which are armour, take its damage, whatever becomes of it, less off their ends. The other
/// modules that it went through take its damage to modules, as do those behind the armour it pierced, inside of the
/// vehicle too, as far as [`MODULE_REACH`].
fn shell_module_hits(
    shot_def: &ShotDef,
    distance: f32,
    from: Vec3,
    direction: Vec3,
    collision: &VehicleCollision,
    transforms: &[Affine3A; 4],
    hits: &[VehicleIntersection],
    outcome: ShellOutcome,
    index: usize,
) -> Vec<ModuleHit> {

    let pierced_distance = hits[index].distance;
    let reach = pierced_distance + MODULE_REACH * shot_def.caliber / 1000.0;
    let module_damage = shot_def.module_damage_at(distance);

    let mut met = Vec::new();
    for (hit_index, hit) in hits.iter().enumerate() {

        let Some(kind) = module_kind(collision, hit) else { continue };
        let damaged = match outcome {
            _ if kind.is_track() => hit_index <= index,
            ShellOutcome::Pierced => hit.distance <= reach,
            ShellOutcome::Screens => true,
            ShellOutcome::NotPierced |
            ShellOutcome::Ricochet |
            ShellOutcome::Beside => hit_index < index,
        };
        if !damaged {
            continue;
        }

        let point = module_point(transforms, kind, hit);
        let damage =
            if kind.is_track() {
                shot_def.damage_at(distance) * track_damage_factor(collision, kind, point)
            } else {
                module_damage
            };

        met.push((hit.distance, ModuleHit { kind, damage, point, by_explosion: false }));

    }

    if outcome == ShellOutcome::Pierced {
        let start = from + direction * pierced_distance;
        let end = from + direction * reach;
        for (module, module_distance, point) in collision.crossed_internal_modules(transforms, start, end) {
            let kind = module.kind.damaged_kind();
            met.push((
                pierced_distance + module_distance,
                ModuleHit { kind, damage: module_damage, point, by_explosion: false },
            ));
        }
    }

    met.sort_by(|(a, _), (b, _)| a.total_cmp(b));

    let mut module_hits = Vec::<ModuleHit>::new();
    for (_, module_hit) in met {
        add_module_hit(&mut module_hits, module_hit);
    }

    module_hits

}

/// Add a module that a shell meets to those that it does, if none is of its kind.
fn add_module_hit(module_hits: &mut Vec<ModuleHit>, module_hit: ModuleHit) {
    if module_hits.iter().all(|met| met.kind != module_hit.kind) {
        module_hits.push(module_hit);
    }
}

/// The modules and the crew inside of a vehicle placed in the world by `transforms` that an explosion reaches through
/// its armour at `apex`, going on along `way`: those in a cone of [`EXPLOSION_CONE_ANGLE`] around it, as deep as
/// `depth`, in metres. Each with a point of it in the cone, in its part's frame.
///
/// ```text
///            armour
///    center    |  .-'
///      *-------*apex-----> way
///              |  '-.
///                depth
/// ```
fn internal_modules_in_cone<'a>(
    collision: &'a VehicleCollision,
    transforms: &[Affine3A; 4],
    apex: Vec3,
    way: Vec3,
    depth: f32,
) -> impl Iterator<Item = (&'a InternalModule, Vec3)> {

    let way = way.normalize_or_zero();
    let cone_cos = EXPLOSION_CONE_ANGLE.cos();
    collision.internal_modules.iter().filter_map(move |module| {

        // The point of its box closest to each of a few ones along the cone's axis.
        let inverse = transforms[module.part.transform_index()].inverse();
        let local_apex = inverse.transform_point3(apex);
        let local_way = inverse.transform_vector3(way);
        let [min, max] = module.bounds;

        (0..=EXPLOSION_CONE_STEPS)
            .map(|step| local_apex + local_way * depth * step as f32 / EXPLOSION_CONE_STEPS as f32)
            .map(|on_axis| on_axis.clamp(min, max))
            .find(|&point| {
                let offset = point - local_apex;
                offset.length() <= depth && offset.dot(local_way) >= offset.length() * cone_cos
            })
            .map(|point| (module, point))

    })

}

/// The modules outside that an HE shell exploding at `center` damages, of a vehicle placed in the world by
/// `transforms`: those in its reach, each as its main armour is, see [`ShellImpact::of_explosion`], less what each armour
/// on the way absorbs, but by its damage to modules for those that aren't tracks.
fn explosion_module_hits(
    shot_def: &ShotDef,
    center: Vec3,
    collision: &VehicleCollision,
    transforms: &[Affine3A; 4],
) -> Vec<ModuleHit> {

    let mut module_hits = Vec::new();
    for kind in [
        VehicleModuleKind::LeftTrack,
        VehicleModuleKind::RightTrack,
        VehicleModuleKind::OuterLeftTrack,
        VehicleModuleKind::OuterRightTrack,
        VehicleModuleKind::Gun,
        VehicleModuleKind::Optics,
    ] {

        let closest = collision.closest_point(transforms, center, |part, group| {
            VehicleModuleKind::of_group(part, &group.name) == Some(kind)
        });
        let Some((closest, distance)) = closest.filter(|&(_, distance)| distance <= shot_def.explosion_radius) else {
            continue;
        };

        let absorbed = absorbed_damage(collision, transforms, center, closest, |hit| {
            module_kind(collision, hit) == Some(kind)
        });
        let Some((absorbed, reached)) = absorbed else { continue };

        let full_damage = if kind.is_track() { shot_def.damage_near } else { shot_def.module_damage_near };
        let point = module_point(transforms, kind, &reached);
        let damage = (explosion_damage(shot_def, full_damage, distance) - absorbed) * track_damage_factor(collision, kind, point);
        if damage > 0.0 {
            module_hits.push(ModuleHit { kind, damage, point, by_explosion: true });
        }

    }

    module_hits

}

/// What the armour on the way of an explosion at `center` to `point`, on a vehicle's armour, absorbs of its damage,
/// screens included, up to the first armour that `reaches` it, itself included, and where that is. None if it meets
/// none that does.
fn absorbed_damage(
    collision: &VehicleCollision,
    transforms: &[Affine3A; 4],
    center: Vec3,
    point: Vec3,
    reaches: impl Fn(&VehicleIntersection) -> bool,
) -> Option<(f32, VehicleIntersection)> {

    // Its way there, just past it so that the armour is crossed.
    let direction = (point - center).normalize_or_zero();
    if direction == Vec3::ZERO {
        return None;
    }
    let hits = collision.hits(transforms, center, point + direction * EXPLOSION_STANDOFF * 2.0);

    let mut seen = HashSet::new();
    let mut absorbed = 0.0;
    for hit in hits {
        if let Some(material) = hit.material {
            if material.collide_once_only && !seen.insert((hit.part, hit.group)) {
                continue;
            }
            absorbed += EXPLOSION_DAMAGE_ABSORPTION_FACTOR * collision.explosion_absorption_factor * material.armor;
        }
        if reaches(&hit) {
            return Some((absorbed, hit));
        }
    }

    None

}

/// Where this hit is on a module of this kind, see [`ModuleHit::point`], its vehicle placed in the world by
/// `transforms`: its chassis is where the vehicle is.
fn module_point(transforms: &[Affine3A; 4], kind: VehicleModuleKind, hit: &VehicleIntersection) -> Vec3 {
    if kind.is_track() {
        let point = transforms[hit.part.transform_index()].transform_point3(hit.local_point);
        transforms[VehiclePart::Chassis as usize].inverse().transform_point3(point)
    } else {
        hit.local_point
    }
}

/// The share of its damage that a module of a vehicle takes from a shell meeting it at `point`, in the vehicle's frame:
/// less for a track off its ends, see [`TrackZones`](crate::res::external::TrackZones).
fn track_damage_factor(collision: &VehicleCollision, kind: VehicleModuleKind, point: Vec3) -> f32 {
    collision.track_zones(kind).map_or(1.0, |zones| zones.damage_factor(point))
}

/// The module of a vehicle that this hit is on, if one.
fn module_kind(collision: &VehicleCollision, hit: &VehicleIntersection) -> Option<VehicleModuleKind> {
    VehicleModuleKind::of_group(hit.part, &collision.model(hit.part).groups[hit.group].name)
}

/// The damage an HE shell's explosion deals a vehicle, or a module, `distance` metres away, before
/// its armour: half of `full_damage`, the shell's to it, at its centre, down to [`EXPLOSION_EDGE_DAMAGE_FACTOR`]
/// of that at its radius, [`ShotDef::explosion_radius`]. What its main armour takes
/// less what absorbs it on the way, see [`ShellImpact::of_explosion`].
fn explosion_damage(shot_def: &ShotDef, full_damage: f32, distance: f32) -> f32 {
    EXPLOSION_DAMAGE_FACTOR * full_damage * explosion_falloff(distance, shot_def.explosion_radius)
}

/// The damage an HE shell's explosion deals a destructible `distance` metres away: as
/// a vehicle, but down to its edge's share at [`ShotDef::splash_radius`], as far as the
/// client's explosion pushes what it broke, and with no armour to absorb it.
pub fn splash_damage(shot_def: &ShotDef, distance: f32) -> f32 {
    EXPLOSION_DAMAGE_FACTOR * shot_def.damage_near * explosion_falloff(distance, shot_def.splash_radius)
}

/// The share of its damage an explosion of this radius deals `distance` metres away:
/// all of it at its centre, [`EXPLOSION_EDGE_DAMAGE_FACTOR`] at its radius.
fn explosion_falloff(distance: f32, radius: f32) -> f32 {
    1.0 - (1.0 - EXPLOSION_EDGE_DAMAGE_FACTOR) * distance / radius
}

/// Follow a shell of this penetration through the armour it meets along `direction`,
/// `hits`, nearest first, as `__shotResultDefault` does, see the module's
/// documentation: the outcome, and the index in `hits` where it happens, each armour
/// met told in `trace`, if any, see [`ShellImpact::trace`]. None when it meets no
/// armour.
fn penetrate(
    shot_def: &ShotDef,
    mut pen: f32,
    direction: Vec3,
    hits: &[VehicleIntersection],
    mut trace: Option<&mut Vec<String>>,
) -> Option<(ShellOutcome, usize)> {

    let mut seen = HashSet::<(VehiclePart, usize)>::new();
    // Where a HEAT shell's jet started, once through a screen.
    let mut jet: Option<f32> = None;
    let mut last = None;

    for (index, hit) in hits.iter().enumerate() {

        // A module the shell can only damage, or armour it already went through.
        let Some(material) = hit.material else { continue };
        if material.collide_once_only && !seen.insert((hit.part, hit.group)) {
            continue;
        }
        last = Some(index);

        // A jet loses some of its penetration for each metre it flies.
        if let Some(start) = jet {
            let flown = hit.distance - start;
            if flown > 0.0 {
                let loss = (1.0 - flown * shot_def.jet_pen_loss).max(0.0);
                pen *= loss;
                if let Some(trace) = &mut trace {
                    trace.push(format!("Jet over {flown:.2} m: {pen:.0} mm pen left ({:.0}% kept)", loss * 100.0));
                }
            }
        }

        // Off it at too shallow an angle, but a jet, which goes on whatever its way.
        let hit_angle_cos = if material.use_hit_angle {
            (-direction).dot(hit.normal).clamp(0.0, 1.0)
        } else {
            1.0
        };

        if jet.is_none() && ricochets(shot_def, &material, hit_angle_cos) {
            if let Some(trace) = &mut trace {
                trace.push(debug_ricochet(shot_def, hit, &material, hit_angle_cos));
            }
            return Some((ShellOutcome::Ricochet, index));
        }

        // Through it if it pierces its thickness along its way.
        let thickness = penetration_armor(shot_def, &material, hit_angle_cos);
        if let Some(trace) = &mut trace {
            trace.push(debug_armor(shot_def, hit, &material, hit_angle_cos, thickness, pen));
        }

        pen -= thickness;
        if pen < 0.0 {
            return Some((ShellOutcome::NotPierced, index));
        }
        if material.is_main_armor() {
            return Some((ShellOutcome::Pierced, index));
        }

        // Through a screen, a HEAT shell goes on as a jet.
        if shot_def.kind() == ShellKind::HollowCharge && jet.is_none() {
            jet = Some(hit.distance);
        }

    }

    last.map(|index| (ShellOutcome::Screens, index))

}

/// Whether a shell ricochets off armour of this material it meets at this angle, as
/// `_shouldRicochet` decides: past its ricochet angle, unless it overmatches the armour,
/// see [`overmatches`].
fn ricochets(shot_def: &ShotDef, material: &ArmorMaterial, hit_angle_cos: f32) -> bool {

    let Some(ricochet_angle_cos) = shot_def.ricochet_angle_cos else {
        return false
    };

    if !material.may_ricochet || material.armor == 0.0 || hit_angle_cos > ricochet_angle_cos {
        return false;
    }

    !overmatches(shot_def, material)

}

/// The thickness of armour of this material a shell goes through, meeting it at this
/// angle, as `_computePenetrationArmor` computes it: turned toward its normal by its
/// normalization angle first, see [`normalization`].
fn penetration_armor(shot_def: &ShotDef, material: &ArmorMaterial, hit_angle_cos: f32) -> f32 {

    if !material.use_hit_angle {
        return material.armor;
    }

    let mut cos = hit_angle_cos;
    let normalization = normalization(shot_def, material);
    if normalization > 0.0 && cos < 1.0 {
        let angle = cos.acos() - normalization;
        cos = if angle < 0.0 { 1.0 } else { angle.min(MAX_HIT_ANGLE).cos() };
    }
    material.armor / cos.max(1e-5)

}


// -- Its trace, to be debugged --

/// A line of a shell's trace, see [`ShellImpact::trace`]: its kind, the distance it
/// flew, its speed, of its speed from its gun, when it pierces by it, its penetration
/// rolled, then its average there.
fn debug_pen(shot_def: &ShotDef, distance: f32, speed_factor: f32, average: f32, pen: f32) -> String {

    let kind = match shot_def.kind() {
        ShellKind::HollowCharge => "HEAT",
        ShellKind::HighExplosive => "HE",
        ShellKind::ArmorPiercing => "AP",
        ShellKind::ArmorPiercingHe => "APHE",
        ShellKind::ArmorPiercingCr => "APCR",
        ShellKind::Smoke => "Smoke",
    };

    if speed::is_kinetic(shot_def) {
        format!(
            "{kind} from {distance:.0} m at {:.0}% speed: {pen:.0} mm pen ({average:.0} average)",
            speed_factor * 100.0,
        )
    } else {
        format!("{kind} from {distance:.0} m: {pen:.0} mm pen ({average:.0} average)")
    }

}

/// A line of a shell's trace, see [`ShellImpact::trace`]: armour it ricocheted off, at
/// this angle from its normal, over the shell's ricochet angle.
fn debug_ricochet(
    shot_def: &ShotDef,
    hit: &VehicleIntersection,
    material: &ArmorMaterial,
    hit_angle_cos: f32,
) -> String {
    let ricochet = shot_def.ricochet_angle_cos.map_or(0.0, |cos| cos.acos().to_degrees());
    format!(
        "{} at {:.1}°: ricochet (over {ricochet:.0}°)",
        debug_armor_name(hit, material),
        hit_angle_cos.acos().to_degrees(),
    )
}

/// A line of a shell's trace, see [`ShellImpact::trace`]: armour it meets, at this
/// angle from its normal, then normalized, and `thickness` that way, then the
/// penetration it has left of `pen`, or how much it fell short.
fn debug_armor(
    shot_def: &ShotDef,
    hit: &VehicleIntersection,
    material: &ArmorMaterial,
    hit_angle_cos: f32,
    thickness: f32,
    pen: f32,
) -> String {

    let name = debug_armor_name(hit, material);
    let left = pen - thickness;
    let result = if left < 0.0 {
        format!("stopped, {:.0} mm short", -left)
    } else {
        format!("{left:.0} mm pen left")
    };

    if !material.use_hit_angle {
        return format!("{name}: {result}");
    }

    let angle = hit_angle_cos.acos();
    let normalization = normalization(shot_def, material);
    let normalized = if normalization > 0.0 {
        format!(" ({:.1}° normalized)", (angle - normalization).max(0.0).to_degrees())
    } else {
        String::new()
    };

    format!(
        "{name} at {:.1}°{normalized}{}: {thickness:.0} mm effective, {result}",
        angle.to_degrees(),
        if overmatches(shot_def, material) { ", overmatched" } else { "" },
    )

}

/// The armour a shell meets, to be debugged: its part, whether a screen, and its
/// thickness.
fn debug_armor_name(hit: &VehicleIntersection, material: &ArmorMaterial) -> String {
    let screen = if material.is_main_armor() { "" } else { " screen" };
    format!("{:?}{screen} {:.0} mm", hit.part, material.armor)
}


// -- The rules shared --

/// The angle a shell turns toward the normal of armour of this material, in radians:
/// its normalization angle, an AP, APCR or APHE shell's only, as `_SHELL_EXTRA_DATA`
/// says, more for a caliber over twice the armour's thickness.
fn normalization(shot_def: &ShotDef, material: &ArmorMaterial) -> f32 {

    let normalizes = matches!(
        shot_def.kind(),
        ShellKind::ArmorPiercing | ShellKind::ArmorPiercingCr | ShellKind::ArmorPiercingHe,
    );
    if !normalizes {
        return 0.0;
    }

    // More for a caliber over twice the armour's thickness.
    let normalization = shot_def.normalization_angle;
    let armor = material.armor;
    let big_caliber = material.check_caliber_for_hit_angle_norm && armor > 0.0 && shot_def.caliber > armor * 2.0;
    if normalization > 0.0 && big_caliber {
        normalization * 1.4 * shot_def.caliber / (armor * 2.0)
    } else {
        normalization
    }

}

/// Whether a shell is too big to ricochet off armour of this material: an AP or APCR
/// shell over three times its thickness.
fn overmatches(shot_def: &ShotDef, material: &ArmorMaterial) -> bool {
    let checks_caliber = matches!(shot_def.kind(), ShellKind::ArmorPiercing | ShellKind::ArmorPiercingCr);
    checks_caliber && material.check_caliber_for_ricochet && material.armor * 3.0 < shot_def.caliber
}

/// A penetration varied by up to `randomization` of it either way, normally, most shots
/// within half of that.
fn randomize(pen: f32, randomization: f32, rng: &mut impl Rng) -> f32 {

    // A normal draw, by Box–Muller.
    let u = rng.r#gen::<f32>().max(f32::MIN_POSITIVE);
    let v = rng.r#gen::<f32>();
    let normal = (-2.0 * u.ln()).sqrt() * (TAU * v).cos();

    // Half of it to the randomization, cut at it.
    pen * (1.0 + (normal * 0.5).clamp(-1.0, 1.0) * randomization)

}


#[cfg(test)]
mod tests {

    use rand::rngs::StdRng;
    use rand::SeedableRng;

    use wgtk::res::fs::ResFilesystem;

    use crate::res::collision::ArmorGroup;
    use crate::res::item_def::VehicleDef;

    use super::super::fixture::{material, plate, shot, vehicle};
    use super::*;

    /// A shell coming down `z` at this angle from the plates' normal, at full speed,
    /// onto the origin's plate at `z`.
    fn impact(shot_def: &ShotDef, angle: f32, z: f32, plates: Vec<ArmorGroup>) -> Option<ShellImpact> {
        let (collision, transforms) = vehicle(plates);
        let direction = Vec3::new(angle.to_radians().sin(), 0.0, -angle.to_radians().cos());
        let point = Vec3::new(0.0, 0.0, z);
        ShellImpact::new(shot_def, 100.0, 1.0, point, direction, &collision, &transforms, &mut StdRng::seed_from_u64(1))
    }

    #[test]
    fn pierces_thinner_armour_and_stops_on_thicker() {
        let ap = shot(ShellKind::ArmorPiercing, 120.0, 200.0);
        let pierced = impact(&ap, 0.0, 1.0, vec![plate(1.0, material(150.0, true))]).unwrap();
        assert_eq!((pierced.outcome, pierced.damage), (ShellOutcome::Pierced, 400.0));
        let stopped = impact(&ap, 0.0, 1.0, vec![plate(1.0, material(250.0, true))]).unwrap();
        assert_eq!((stopped.outcome, stopped.damage), (ShellOutcome::NotPierced, 0.0));
    }

    #[test]
    fn pierces_less_slower_but_damages_as_much() {

        let ap = shot(ShellKind::ArmorPiercing, 120.0, 180.0);
        let (collision, transforms) = vehicle(vec![plate(1.0, material(150.0, true))]);
        let mut rng = StdRng::seed_from_u64(1);

        let fast = ShellImpact::new(&ap, 100.0, 1.0, Vec3::Z, -Vec3::Z, &collision, &transforms, &mut rng).unwrap();
        assert_eq!((fast.outcome, fast.damage), (ShellOutcome::Pierced, 400.0));

        // At 82% of its speed, 135 mm.
        let slow = ShellImpact::new(&ap, 100.0, 0.818, Vec3::Z, -Vec3::Z, &collision, &transforms, &mut rng).unwrap();
        assert_eq!(slow.outcome, ShellOutcome::NotPierced);

    }

    #[test]
    fn angled_armour_is_thicker() {
        let ap = shot(ShellKind::ArmorPiercing, 120.0, 200.0);
        // 120 mm at 60°, 55° once normalized: about 209 mm.
        let impact = impact(&ap, 60.0, 1.0, vec![plate(1.0, material(120.0, true))]).unwrap();
        assert_eq!(impact.outcome, ShellOutcome::NotPierced);
        let thickness = penetration_armor(&ap, &material(120.0, true), 60f32.to_radians().cos());
        assert!((thickness - 209.2).abs() < 0.5, "{thickness}");
    }

    #[test]
    fn ricochets_unless_it_overmatches() {

        let ap = shot(ShellKind::ArmorPiercing, 120.0, 400.0);
        let off = impact(&ap, 75.0, 1.0, vec![plate(1.0, material(50.0, true))]).unwrap();
        assert_eq!(off.outcome, ShellOutcome::Ricochet);

        // A caliber of more than 3 times the armour; exactly 3 times still ricochets.
        let thrice = impact(&ap, 75.0, 1.0, vec![plate(1.0, material(40.0, true))]).unwrap();
        assert_eq!(thrice.outcome, ShellOutcome::Ricochet);
        let overmatched = impact(&ap, 75.0, 1.0, vec![plate(1.0, material(39.0, true))]).unwrap();
        assert_eq!(overmatched.outcome, ShellOutcome::Pierced);

        // HEAT checks no caliber.
        let heat = shot(ShellKind::HollowCharge, 120.0, 400.0);
        let off = impact(&heat, 75.0, 1.0, vec![plate(1.0, material(40.0, true))]).unwrap();
        assert_eq!(off.outcome, ShellOutcome::Ricochet);

    }

    #[test]
    fn a_heat_jet_weakens_past_a_screen() {

        // A 10 mm screen, then 150 mm of main armour 1 m behind: half its penetration
        // lost.
        let heat = shot(ShellKind::HollowCharge, 120.0, 200.0);
        let plates = vec![plate(2.0, material(10.0, false)), plate(1.0, material(150.0, true))];
        assert_eq!(impact(&heat, 0.0, 2.0, plates.clone()).unwrap().outcome, ShellOutcome::NotPierced);

        // An AP shell loses nothing.
        let ap = shot(ShellKind::ArmorPiercing, 120.0, 200.0);
        assert_eq!(impact(&ap, 0.0, 2.0, plates).unwrap().outcome, ShellOutcome::Pierced);

    }

    #[test]
    fn misses_the_main_armour_through_screens() {
        let ap = shot(ShellKind::ArmorPiercing, 120.0, 200.0);
        let impact = impact(&ap, 0.0, 1.0, vec![plate(1.0, material(10.0, false))]).unwrap();
        assert_eq!((impact.outcome, impact.damage), (ShellOutcome::Screens, 0.0));
    }

    #[test]
    fn he_explodes_on_armour_it_does_not_pierce() {

        // Half its damage, less 1.3 per millimetre of the 100 mm it stops on.
        let he = shot(ShellKind::HighExplosive, 152.0, 40.0);
        let exploded = impact(&he, 0.0, 1.0, vec![plate(1.0, material(100.0, true))]).unwrap();
        assert_eq!(exploded.outcome, ShellOutcome::NotPierced);
        assert!(exploded.exploded);
        let falloff = 1.0 - 0.95 * EXPLOSION_STANDOFF / he.explosion_radius;
        assert!((exploded.damage - (200.0 * falloff - 130.0)).abs() < 0.1, "{}", exploded.damage);

        // Pierced, the whole damage.
        let pierced = impact(&he, 0.0, 1.0, vec![plate(1.0, material(30.0, true))]).unwrap();
        assert_eq!((pierced.outcome, pierced.damage), (ShellOutcome::Pierced, 400.0));

    }

    #[test]
    fn an_explosion_weakens_with_distance_and_screens() {

        // Halfway to its radius, 20 mm absorbing 26.
        let he = shot(ShellKind::HighExplosive, 152.0, 40.0);
        let radius = he.explosion_radius;
        let (collision, transforms) = vehicle(vec![plate(0.0, material(20.0, true))]);
        let half = ShellImpact::of_explosion(&he, Vec3::new(0.0, 0.0, radius / 2.0), &collision, &transforms).unwrap();
        assert!((half.damage - (200.0 * (1.0 - 0.95 * 0.5) - 26.0)).abs() < 0.1, "{half:?}");
        assert!(ShellImpact::of_explosion(&he, Vec3::new(0.0, 0.0, radius * 1.1), &collision, &transforms).is_none());

        // A 10 mm screen in between absorbs 13 more.
        let plates = vec![plate(0.0, material(20.0, true)), plate(radius / 4.0, material(10.0, false))];
        let (screened, transforms) = vehicle(plates);
        let behind = ShellImpact::of_explosion(&he, Vec3::new(0.0, 0.0, radius / 2.0), &screened, &transforms).unwrap();
        assert!((half.damage - behind.damage - 13.0).abs() < 0.1, "{behind:?}");

    }

    /// A vehicle's parts placed at the origin, as its definition puts them.
    fn placed(def: &VehicleDef) -> [Affine3A; 4] {
        [
            Vec3::ZERO,
            def.collision.hull_position,
            def.aiming_def.turret_position,
            def.aiming_def.turret_position + def.aiming_def.gun_position,
        ].map(Affine3A::from_translation)
    }

    /// A shell fired from 100 m ahead at this height onto a vehicle, at full speed.
    fn fire_at(shot_def: &ShotDef, vehicle_def: &VehicleDef, height: f32) -> ShellImpact {
        let transforms = placed(vehicle_def);
        let from = Vec3::new(0.0, height, 100.0);
        let to = Vec3::new(0.0, height, -10.0);
        let first = vehicle_def.collision.first_hit(&transforms, from, to).unwrap();
        let point = from.lerp(to, first.fraction);
        let mut rng = StdRng::seed_from_u64(1);
        ShellImpact::new(shot_def, 100.0, 1.0, point, to - from, &vehicle_def.collision, &transforms, &mut rng).unwrap()
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a Chieftain's AP shell across another's right track, low
    /// in its middle, damages it by a third of its damage, not the left one behind, and in full at its front and rear;
    /// its HE shell on the ground beside it does too, less.
    #[test]
    fn real_track_hits() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        let transforms = placed(&chieftain);
        let [ap, .., he] = &chieftain.shot_defs[..] else { panic!("one shell") };
        assert_eq!(he.kind(), ShellKind::HighExplosive);

        let [chassis_min, chassis_max] = chieftain.collision.parts[0].bounds;
        let mut track_side = 0.0;
        for (z, factor) in [(chassis_max.z - 0.4, 1.0), (chassis_min.z + 0.4, 1.0), (0.0, 1.0 / 3.0)] {

            let from = Vec3::new(50.0, 0.6, z);
            let to = Vec3::new(-50.0, 0.6, z);
            let first = chieftain.collision.first_hit(&transforms, from, to).unwrap();
            let point = from.lerp(to, first.fraction);
            let mut rng = StdRng::seed_from_u64(1);
            let impact = ShellImpact::new(ap, 50.0, 1.0, point, to - from, &chieftain.collision, &transforms, &mut rng).unwrap();

            let module_hit = impact.module_hits[0];
            assert_eq!((module_hit.kind, module_hit.damage), (VehicleModuleKind::RightTrack, ap.damage_at(50.0) * factor));
            assert!(module_hit.point.x > 1.0, "{module_hit:?}");
            if factor < 1.0 {
                assert!(!met_kinds(&impact).contains(&VehicleModuleKind::LeftTrack));
            }
            track_side = module_hit.point.x;

        }

        let beside = Vec3::new(track_side + 0.3, 0.05, 0.0);
        let explosion = ShellImpact::of_explosion(he, beside, &chieftain.collision, &transforms).unwrap();
        let tracks = explosion.module_hits.iter()
            .filter(|module_hit| module_hit.kind.is_track())
            .collect::<Vec<_>>();
        let [module_hit] = tracks[..] else { panic!("{tracks:?}") };
        assert_eq!(module_hit.kind, VehicleModuleKind::RightTrack);
        assert!((1.0..he.damage_near / 2.0).contains(&module_hit.damage), "{module_hit:?}");

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a Chieftain's AP shell across the right track of a STK-2, whose
    /// driving wheels are in its hull's model and its road wheels in its chassis', damages it in full on the former, by a
    /// third on the first and last of the latter, and on the top of the track.
    #[test]
    fn real_split_track_hits() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        let stk_2 = VehicleDef::load(&fs, "japan", "J52_STK_2").unwrap();
        let transforms = placed(&stk_2);
        let ap = &chieftain.shot_defs[0];

        for (y, z, factor) in [
            (0.9, 3.93, 1.0),
            (0.88, -3.47, 1.0),
            (0.45, 2.73, 1.0 / 3.0),
            (0.45, -2.73, 1.0 / 3.0),
            (1.2, 0.0, 1.0 / 3.0),
        ] {

            let from = Vec3::new(50.0, y, z);
            let to = Vec3::new(-50.0, y, z);
            let first = stk_2.collision.first_hit(&transforms, from, to).unwrap();
            let point = from.lerp(to, first.fraction);
            let mut rng = StdRng::seed_from_u64(1);
            let impact = ShellImpact::new(ap, 50.0, 1.0, point, to - from, &stk_2.collision, &transforms, &mut rng).unwrap();

            let module_hit = impact.module_hits[0];
            assert_eq!(module_hit.kind, VehicleModuleKind::RightTrack, "{y} {z}");
            assert_eq!(module_hit.damage, ap.damage_at(50.0) * factor, "{y} {z}");
            assert!((module_hit.point.y - y).abs() < 1e-3 && (module_hit.point.z - z).abs() < 1e-3, "{module_hit:?}");

        }

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a Chieftain's AP shell across an Ares' right tracks, low, meets
    /// its outer one at its front, where it has no other, and both at its rear, where their wheels are side by side.
    #[test]
    fn real_outer_track_hits() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        let ares = VehicleDef::load(&fs, "usa", "A191_Ares_90_C").unwrap();
        let transforms = placed(&ares);

        for (z, inner_met) in [(2.0, false), (-1.5, true)] {

            let from = Vec3::new(50.0, 0.4, z);
            let to = Vec3::new(-50.0, 0.4, z);
            let first = ares.collision.first_hit(&transforms, from, to).unwrap();
            let point = from.lerp(to, first.fraction);
            let mut rng = StdRng::seed_from_u64(1);
            let shot_def = &chieftain.shot_defs[0];
            let impact = ShellImpact::new(shot_def, 50.0, 1.0, point, to - from, &ares.collision, &transforms, &mut rng).unwrap();
            let met = impact.module_hits.iter()
                .map(|module_hit| module_hit.kind)
                .collect::<HashSet<_>>();

            assert!(met.contains(&VehicleModuleKind::OuterRightTrack), "{z}: {met:?}");
            assert_eq!(met.contains(&VehicleModuleKind::RightTrack), inner_met, "{z}: {met:?}");

        }

    }

    /// Behind a plate that it pierces, a shell damages what it goes through up to 10 calibers, nearest first, the
    /// transmission being of the engine; nothing behind a plate that stops it. An HE shell stopped by a thin plate
    /// damages what is in front of it in a cone, by the share of its damage that goes through, not what is beside.
    #[test]
    fn internal_hits() {

        let (mut collision, transforms) = vehicle(vec![plate(0.0, material(20.0, true))]);
        collision.internal_modules = vec![
            internal_module(VehicleModuleKind::AmmoBay, Vec3::new(0.0, 0.0, -1.0)),
            internal_module(VehicleModuleKind::Transmission, Vec3::new(0.0, 0.0, -0.5)),
            internal_module(VehicleModuleKind::Engine, Vec3::new(0.0, 0.0, -0.7)),
            internal_module(VehicleModuleKind::Radio, Vec3::new(1.0, 0.0, -0.3)),
            internal_module(VehicleModuleKind::FuelTank, Vec3::new(0.0, 0.0, -1.5)),
        ];

        let ap = shot(ShellKind::ArmorPiercing, 120.0, 250.0);
        let weak_ap = shot(ShellKind::ArmorPiercing, 30.0, 10.0);
        let weak_he = shot(ShellKind::HighExplosive, 120.0, 10.0);
        let mut rng = StdRng::seed_from_u64(1);
        let [ap, weak_ap, weak_he] = [ap, weak_ap, weak_he].map(|shot_def| {
            ShellImpact::new(&shot_def, 100.0, 1.0, Vec3::ZERO, -Vec3::Z, &collision, &transforms, &mut rng).unwrap()
        });

        assert_eq!(met_kinds(&ap), [VehicleModuleKind::Engine, VehicleModuleKind::AmmoBay]);
        assert_eq!(ap.module_hits[0].damage, 160.0);
        assert!(!ap.module_hits[0].by_explosion && (ap.module_hits[0].point.z + 0.4).abs() < 1e-3);
        assert_eq!(met_kinds(&weak_ap), []);

        assert_eq!(met_kinds(&weak_he), [VehicleModuleKind::AmmoBay, VehicleModuleKind::Engine]);
        let share = weak_he.damage / 400.0;
        assert!(share > 0.0 && weak_he.module_hits.iter().all(|module_hit| {
            module_hit.by_explosion && (module_hit.damage - 160.0 * share).abs() < 1e-3
        }));

    }

    /// A module of this kind in the hull, a box 20 cm wide around `center`.
    fn internal_module(kind: VehicleModuleKind, center: Vec3) -> InternalModule {
        InternalModule {
            kind,
            part: VehiclePart::Hull,
            bounds: [center - 0.1, center + 0.1],
            guessed: false,
        }
    }

    /// The modules that a shell meets, in order.
    fn met_kinds(impact: &ShellImpact) -> Vec<VehicleModuleKind> {
        impact.module_hits.iter().map(|module_hit| module_hit.kind).collect()
    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a Chieftain Mk. 6's AP shell into another's rear meets its
    /// engine, and through its turret's side its commander there, its turret turned or not.
    #[test]
    fn real_internal_hits() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB84_Chieftain_Mk6").unwrap();
        let ap = ShotDef { pen_near: 2000.0, pen_far: 2000.0, ..chieftain.shot_defs[0].clone() };

        for turret_yaw in [0.0f32, 90.0f32.to_radians()] {

            let mut transforms = placed(&chieftain);
            transforms[2] *= Affine3A::from_rotation_y(turret_yaw);
            transforms[3] = transforms[2] * Affine3A::from_translation(chieftain.aiming_def.gun_position);

            for (kind, part, way) in [
                (VehicleModuleKind::Engine, VehiclePart::Hull, Vec3::Z),
                (VehicleModuleKind::Commander, VehiclePart::Turret, -Vec3::X),
            ] {

                let module = chieftain.collision.internal_modules.iter()
                    .find(|module| module.kind.damaged_kind() == kind && module.part == part)
                    .unwrap();
                let [min, max] = module.bounds;
                let transform = &transforms[part.transform_index()];
                let to = transform.transform_point3((min + max) / 2.0);
                let from = to - transform.transform_vector3(way) * 20.0;
                let first = chieftain.collision.first_hit(&transforms, from, to).unwrap();
                let point = from.lerp(to, first.fraction);

                let mut rng = StdRng::seed_from_u64(1);
                let impact = ShellImpact::new(
                    &ap,
                    50.0,
                    1.0,
                    point,
                    to - from,
                    &chieftain.collision,
                    &transforms,
                    &mut rng,
                ).unwrap();
                assert!(met_kinds(&impact).contains(&kind), "{kind:?} at {turret_yaw}: {impact:?}");

            }

        }

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: a Chieftain's AP shell from above takes its damage to modules
    /// from another's gun and optics as it goes through them, but nothing from a gun that it doesn't pierce. An HE
    /// shell that doesn't either damages it by its explosion, less.
    #[test]
    fn real_gun_and_optics_hits() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        let [ap, .., he] = &chieftain.shot_defs[..] else { panic!("one shell") };
        let weak_ap = ShotDef { pen_near: 10.0, pen_far: 10.0, ..ap.clone() };
        let weak_he = ShotDef { pen_near: 10.0, pen_far: 10.0, ..he.clone() };

        for (shot_def, kind, by_explosion) in [
            (ap, VehicleModuleKind::Gun, Some(false)),
            (ap, VehicleModuleKind::Optics, Some(false)),
            (&weak_ap, VehicleModuleKind::Gun, None),
            (&weak_he, VehicleModuleKind::Gun, Some(true)),
        ] {

            let module_hit = fire_down_at(shot_def, &chieftain, kind).module_hits.into_iter()
                .find(|module_hit| module_hit.kind == kind);
            assert_eq!(module_hit.as_ref().map(|module_hit| module_hit.by_explosion), by_explosion, "{kind:?}");

            let Some(module_hit) = module_hit else { continue };
            if module_hit.by_explosion {
                assert!((1.0..shot_def.module_damage_near / 2.0).contains(&module_hit.damage), "{module_hit:?}");
            } else {
                assert_eq!(module_hit.damage, shot_def.module_damage_at(50.0));
            }

        }

    }

    /// A shell coming straight down onto this module of a vehicle, near the end of its gun for it, at full speed.
    fn fire_down_at(shot_def: &ShotDef, vehicle_def: &VehicleDef, kind: VehicleModuleKind) -> ShellImpact {

        let transforms = placed(vehicle_def);
        let (closest, _) = vehicle_def.collision.closest_point(&transforms, Vec3::new(0.0, 10.0, 20.0), |part, group| {
            VehicleModuleKind::of_group(part, &group.name) == Some(kind)
        }).unwrap();

        // Just inside of it, not along its edge.
        let from = Vec3::new(closest.x, 20.0, closest.z - 0.02);
        let to = from.with_y(-1.0);
        let first = vehicle_def.collision.first_hit(&transforms, from, to).unwrap();
        let point = from.lerp(to, first.fraction);

        let mut rng = StdRng::seed_from_u64(1);
        ShellImpact::new(shot_def, 50.0, 1.0, point, to - from, &vehicle_def.collision, &transforms, &mut rng).unwrap()

    }

    /// With the game's `res` directory in `WGT_RES_PATH`: the Pz. I's 20 mm against the
    /// Chieftain's front, and the Chieftain's shells against the Pz. I, from 100 m.
    #[test]
    fn real_vehicles_against_each_other() {

        let Ok(res) = std::env::var("WGT_RES_PATH") else { return };
        let fs = ResFilesystem::new(res).unwrap();
        let chieftain = VehicleDef::load(&fs, "uk", "GB98_T95_FV4201_Chieftain").unwrap();
        let pz1 = VehicleDef::load(&fs, "germany", "G53_PzI").unwrap();

        for shot in &pz1.shot_defs {
            let impact = fire_at(shot, &chieftain, 1.2);
            assert_ne!(impact.outcome, ShellOutcome::Pierced, "{shot:?}: {impact:?}");
            assert_eq!(impact.damage, 0.0, "{shot:?}: {impact:?}");
        }

        for shot in &chieftain.shot_defs {
            let impact = fire_at(shot, &pz1, 1.0);
            assert!(impact.damage > 0.0, "{:?}: {impact:?}", shot.kind());
        }

    }

}
