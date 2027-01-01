//! What each vehicle of a battle spots of its enemies, and its team with it, which its clients see, by
//! the game's rules as the community documents them (the wiki's "Battle Mechanics",
//! `Spotting Mechanics`): the client doesn't have them.
//!
//! # Ports and checkpoints
//!
//! A vehicle looks from its view range ports, in turns: its static one, the middle of
//! its top, its turret's roof as it faces ahead, else its hull's, and its dynamic one,
//! where its gun is mounted, turning with its turret. One looks each tick, the other
//! the next, each vehicle from a random one first; the wiki has them take turns every
//! 2 s, our choice is every tick. It is looked at by six
//! checkpoints: its two ports, the middles of its hull's front and rear, and of its
//! turret's left and right sides, halfway up what of the turret rises over its hull,
//! its box reaching down into it, all [`POINT_INSET`] inside its boxes, see [`Viewed`].
//! An observer spots a vehicle once it spots one of its checkpoints: a turret over a
//! hedge is spotted, the hull behind it hidden, and the foliage hides a vehicle only if
//! it covers all its checkpoints.
//!
//! ```text
//!        static port, top ─▶ ●  ● ◀─ dynamic port, gun mount
//!                       left ● ┌┴──┴┐ ● right          ● its checkpoints, its two
//!                        ┌─────┴────┴─────┐             ports among them
//!                 rear ● │      hull      │ ● front
//!                        └────────────────┘
//! ```
//!
//! # Near, else a checkpoint spotted
//!
//! An enemy within MIN_RADIUS of a vehicle, on the ground plane, the middle of its
//! hull's box to the middle of the vehicle's, spots it, whatever is in the way: once for
//! both, rather than from each port to each checkpoint, see [`near_look`] (Near). Else:
//!
//! ```text
//!   distance d, on the ground plane, from the observer's port to the checkpoint:
//!     d > spotting_range(camouflage)       not spotted, nothing looked at    (Far)
//!     the map in the way, World::sees      not spotted                       (Blocked)
//!     else the foliage on the line hides it (Clear):
//!       hidden = camouflage + min(VEGETATION_CAP, Σ density of each plant crossed),
//!         at most 1, but the plants standing within FOLIAGE_RADIUS of the observer,
//!         which it sees through; and, the target fired within SHOT_REVEAL_TIME, of
//!         those standing within FOLIAGE_RADIUS of it, only the densest counts, by
//!         FIRED_FOLIAGE;
//!       spotted if d ≤ spotting_range(hidden)
//!
//!   spotting_range(c) = MIN_RADIUS + (view range − MIN_RADIUS) · (1 − c), at most VIEW_RANGE
//! ```
//!
//! The camouflage is the target's own, still or moving, times its
//! `camouflage_at_shot` for SHOT_REVEAL_TIME after it fired, see
//! `Vehicle::camouflage`: the wiki's
//! `baseCamo · camoAtShot + environmentCamo`, its crew's skill and camouflage pattern
//! and net aside. A plant's density is 0.5 in leaf, 0.25 bare. How near a vehicle a
//! plant stands is measured in 3D, from where its gun pitches, its dynamic port, to
//! where the plant stands, its origin: as the client fades the plants around its sniper
//! camera, which sits there, opaque at FOLIAGE_RADIUS, 0.4 at 12 m and nearer. The gun
//! is where its client shows it, as late as it shows its vehicle, see [`Viewed::sight`].
//! The foliage is as it stands or lies now, the trees knocked down where they fell,
//! see `World::foliage`.
//!
//! # Infrared scanners
//!
//! Within the sector of a vehicle's infrared scanner, while it scans, see
//! [`ScanSector`], it sees as far as the sector reaches, the foliage hides its enemies
//! by its foliage factor, and those moving their camouflage by its moving factor. An
//! enemy hidden until then that it so spots reveals it, its team spotting it for the
//! scanner's self reveal time, see [`ScannerReveal`].
//!
//! # A team's sightings
//!
//! A vehicle that spots an enemy tells its allies alive in radio contact with it, which know of it then as it does, still
//! for LINGER once last told, longer or shorter by the optional devices of the one spotting and of the one spotted. Two are
//! in contact within both of their radios' ranges added, on the ground plane, see `Vehicle::radio_range`, and none passes on
//! what it is told:
//!
//! ```text
//!   A, 300 m        B, 300 m        C, 300 m       A spots an enemy: B knows of it, C doesn't,
//!   ●────── 500 m ──●────── 500 m ──●              though B is in contact with both
//! ```
//!
//! It knows of its allies the same way: each tells where it is to those in contact with it, and one that sees another tells
//! those in contact with itself. An ally is seen as an enemy is, near, or a checkpoint of it within the view range with
//! nothing of the map in the way, but neither its camouflage nor the foliage hides it.
//!
//! What a team spots is what any of its vehicles does, or knows of still: a player whose vehicle is destroyed is shown
//! that, and a vehicle is observed by its enemies then.

use std::cmp::Ordering;

use glam::{Vec3, Vec4};
use rand::Rng;

use wgtk::app::base::{Ctx, EntityGuard};

use crate::base::debug::{self, DebugChannel, DebugPlace};
use crate::res::collision::VehiclePart;

use super::ballistics::history::ShotTargetHistory;
use super::{Battle, CLIENT_VIEW_DELAY, VIEW_RANGE};
use super::detection::scanner::ScanSector;
use super::vehicle::Vehicle;
use super::driver::Driver;
use super::physics::World;


/// How close an enemy is always spotted, in metres on the ground plane from hull to hull,
/// whatever is in the way: `VISIBILITY.MIN_RADIUS`.
const MIN_RADIUS: f32 = 50.0;

/// How long a vehicle still knows of an enemy once last told of it, in seconds: the
/// wiki's spotting duration.
const LINGER: f64 = 10.0;

/// How near an observer the foliage doesn't hide from it, and how near a vehicle that
/// just fired it hides it less, in metres in 3D from where the vehicle's gun pitches to
/// where a plant stands: the game's 15 m rule, where the client starts fading a plant
/// around its sniper camera, see the module's documentation.
const FOLIAGE_RADIUS: f32 = 15.0;

/// How much the foliage adds to a vehicle's camouflage at most, all its plants
/// together: the wiki's 80 %.
const VEGETATION_CAP: f32 = 0.8;

/// How much of its density the densest plant near a vehicle that just fired still
/// hides it by, the others near it none, see the module's documentation: the wiki's
/// 30 %.
const FIRED_FOLIAGE: f32 = 0.3;

/// How far inside a vehicle's boxes its eye and its points are, in metres, see
/// [`Viewed`]: off their faces, so that the wall it leans on or the ground it stands
/// on doesn't hide them. Our choice.
const POINT_INSET: f32 = 0.1;

/// The checkpoints of a vehicle, in the order they are looked at.
const POINTS: [Point; 6] = [
    Point::Top,
    Point::Gun,
    Point::Front,
    Point::Rear,
    Point::Left,
    Point::Right,
];

/// The colour of a spotted vehicle's text in the debug drawing, of 255: magenta. As the two
/// after it, it is pure for contrast, and not a team's, neither red, green, gold nor purple. See
/// [`Spotting::debug_draw`].
const DEBUG_SPOTTED: Vec4 = Vec4::new(255.0, 64.0, 255.0, 255.0);
/// The colour of the text of a vehicle that isn't spotted, of 255: cyan.
const DEBUG_HIDDEN: Vec4 = Vec4::new(64.0, 224.0, 255.0, 255.0);
/// The colour of the text of a vehicle that no enemy looks at, of 255: white.
const DEBUG_UNSEEN: Vec4 = Vec4::new(255.0, 255.0, 255.0, 255.0);
/// The radius of a vehicle's checkpoints in the debug drawing, in metres, but its ports. See
/// [`Spotting::debug_draw`].
const DEBUG_POINT_RADIUS: f32 = 0.08;
/// The radius of its ports there, in metres.
const DEBUG_PORT_RADIUS: f32 = 0.15;
/// How its enemies' best line of sight to a vehicle is drawn in the debug drawing: a line
/// in the colour of their team, of 255, the first blue, the second orange, darker by
/// [`DEBUG_HIDDEN_SHADE`] if it doesn't spot it, see [`Spotting::debug_draw`].
const DEBUG_TEAM_COLORS: [Vec4; 2] = [
    Vec4::new(80.0, 150.0, 255.0, 255.0),
    Vec4::new(255.0, 150.0, 40.0, 255.0),
];
/// What the colour of that line is multiplied by if it doesn't spot the vehicle.
const DEBUG_HIDDEN_SHADE: f32 = 0.6;


/// See the module's documentation.
#[derive(Debug)]
pub struct Spotting {
    /// For each of the battle's vehicles, by index, the game time that each of them, by index, last spotted it or was told
    /// of it at: none for its allies, nor once it is destroyed. It is later than it was by as long as their optional devices
    /// have it linger more, or earlier.
    sightings: Vec<Vec<Option<f64>>>,
    /// The same for its allies, itself among them: when each last saw it, was told of it, or was in contact with it.
    ally_sightings: Vec<Vec<Option<f64>>>,
    /// For each of the battle's vehicles, by index, whether each of them, by index, is in radio contact with it this tick:
    /// itself and its allies, alive.
    contacts: Vec<Vec<bool>>,
    /// For each of the battle's vehicles, by index, its enemies' best look at it this
    /// tick, see [`Self::best_look`].
    looks: Vec<Option<Look>>,
    /// For each of the battle's vehicles, by index, its checkpoints in the world this
    /// tick, its ports first, see [`Viewed`].
    points: Vec<[Vec3; 6]>,
    /// For each of the battle's vehicles, by index, which of its view range ports it
    /// looks from this tick, see the module's documentation.
    ports: Vec<usize>,
    /// For each of the battle's vehicles, by index, until when its enemies spot it
    /// whatever they see, an infrared scanner's having spotted one of them, see
    /// [`ScannerReveal`]: the game time they all do until.
    reveals: Vec<Option<f64>>,
    /// For each of the battle's vehicles, by index, the sector its infrared scanner
    /// scans this tick, if it does.
    sectors: Vec<Option<ScanSector>>,
    /// For each of the battle's vehicles, by index, whether some enemy alive is within
    /// its infrared scanner's sector this tick.
    under_scan: Vec<bool>,
    /// For each of the battle's vehicles, by index, whether it is within an enemy
    /// infrared scanner's sector this tick, alive.
    scanned: Vec<bool>,
    /// The enemies the infrared scanners spotted this tick, hidden until then.
    scanner_reveals: Vec<ScannerReveal>,
}

/// An enemy an infrared scanner spotted, hidden until then, see the module's
/// documentation.
#[derive(Debug, Clone, Copy)]
pub struct ScannerReveal {
    /// The index in the battle of the scanner's vehicle.
    pub scanner_index: usize,
    /// The index in the battle of the enemy spotted.
    pub target_index: usize,
}

/// How an observer looks at a checkpoint of an enemy, see [`look_at_point`], whether it spots
/// it or not and why.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// The checkpoint of the enemy looked at, none if near, see [`near_look`].
    pub point: Option<Point>,
    /// How far the checkpoint is from the observer's port, on the ground plane, in
    /// metres, or near, its hull from the observer's.
    pub distance: f32,
    /// What is in the way, as far as it was looked at.
    pub sight: Sight,
    /// The enemy's camouflage, then raised by the foliage in the way, of 1, see the
    /// module's documentation.
    pub camouflage: f32,
    pub hidden: f32,
    /// How many plants in the way hide it.
    pub plants: usize,
    /// How far the observer spots it, so hidden, in metres on the ground plane.
    pub range: f32,
    /// Where the observer looks from, its port, in the world, or near, the middle of its
    /// hull's box.
    pub eye: Vec3,
    /// Where it looks at, the checkpoint, in the world, or near, the middle of the hull's box
    /// of its target.
    pub at: Vec3,
}

/// What is in the way of a [`Look`], as far as it was looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sight {
    /// Within [`MIN_RADIUS`], hull to hull: nothing was looked at, it is spotted, see
    /// [`near_look`].
    Near,
    /// Beyond its range before the foliage: nothing was looked at, it isn't spotted.
    Far,
    /// The map is in the way, see `World::sees`.
    Blocked,
    /// Nothing of the map is in the way: the foliage was looked at.
    Clear,
}

/// A checkpoint of a vehicle that its enemies look at, see the module's documentation,
/// in the order they are: its top first, the highest, most often in sight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Point {
    /// The middle of its top, its static view range port.
    Top,
    /// Where its gun is mounted, its dynamic view range port.
    Gun,
    /// The middle of its hull's front.
    Front,
    /// The middle of its hull's rear.
    Rear,
    /// The middle of its turret's left side, halfway up what of it rises over its hull.
    Left,
    /// The middle of its turret's right side, as high.
    Right,
}

/// Where a vehicle looks from and its checkpoints, in the world this tick, see the
/// module's documentation.
#[derive(Debug, Clone, Copy)]
struct Viewed {
    /// The middle of its hull's box.
    center: Vec3,
    /// Its view range ports, static then dynamic.
    ports: [Vec3; 2],
    /// Its checkpoints, in [`POINTS`] order.
    points: [Vec3; 6],
    /// Where its gun pitches as its client shows it, its dynamic port
    /// [`CLIENT_VIEW_DELAY`] ago, see [`ShotTargetHistory::position_at`]: the plants near
    /// it the client fades, and it sees through. Its round trip doesn't count: the
    /// spotting decided now reaches the client as late as the vehicle it shows now did.
    /// A bot's is its dynamic port now.
    sight: Vec3,
}

/// Where an observer looks from, see [`look_at_vehicle`].
#[derive(Debug, Clone, Copy)]
struct SpottingEye {
    /// Its port this tick, see [`Viewed::ports`].
    port: Vec3,
    /// Where its gun pitches as its client shows it, see [`Viewed::sight`]: the foliage
    /// near it it sees through.
    gun: Vec3,
    /// How far it sees, in metres.
    view_range: f32,
    /// What the camouflage the foliage gives its target is multiplied by: 1, but within
    /// its infrared scanner's sector, or with some optional devices.
    foliage_factor: f32,
}

impl Spotting {

    /// No vehicle spotted yet, of a battle of `vehicle_count`, each looking first from a random
    /// one of its ports.
    pub fn new(vehicle_count: usize) -> Self {
        let mut rng = rand::thread_rng();
        Self {
            sightings: vec![vec![None; vehicle_count]; vehicle_count],
            ally_sightings: vec![vec![None; vehicle_count]; vehicle_count],
            contacts: vec![vec![false; vehicle_count]; vehicle_count],
            looks: vec![None; vehicle_count],
            points: vec![[Vec3::ZERO; 6]; vehicle_count],
            ports: (0..vehicle_count).map(|_| rng.gen_range(0..2)).collect(),
            reveals: vec![None; vehicle_count],
            sectors: vec![None; vehicle_count],
            under_scan: vec![false; vehicle_count],
            scanned: vec![false; vehicle_count],
            scanner_reveals: Vec::new(),
        }
    }

    /// At game time `now`, what each vehicle spots of its enemies alive, and tells its allies of, see the
    /// module's documentation:
    ///
    /// 1. Each vehicle's ports and checkpoints in the world, the sector its
    ///    infrared scanner scans, and who is in radio contact, once for the tick.
    /// 2. For each target alive, whether it fired lately, and its camouflage now, cut
    ///    to its share at a shot if it did.
    /// 3. Which enemies' sectors it is within, and so which of them scan it.
    /// 4. Each enemy alive within [`MIN_RADIUS`] of it, hull to hull, spots it, see
    ///    [`near_look`].
    /// 5. Each other enemy alive looks at its checkpoints from its port of this tick, see
    ///    [`look_at_vehicle`], as its sector has it if it is within it. The look kept of them all
    ///    is the best, see [`compare_looks`].
    /// 6. Those spotting it know of it now, and who is in contact with them. The others' last
    ///    sighting of it lingers. Hidden from all until then, and spotted by scanners within their
    ///    sectors only, it reveals the first scanner, see [`ScannerReveal`].
    /// 7. Its allies in contact with it know of it, and those told by one that sees it, see
    ///    [`Self::update_ally_sightings`].
    /// 8. Each vehicle's other port looks the next tick.
    ///
    /// A destroyed vehicle is forgotten.
    pub fn update(
        &mut self,
        ctx: &Ctx<Battle>,
        now: f64,
        vehicles: &[EntityGuard<Vehicle>],
        world: &World,
        history: &ShotTargetHistory,
    ) {

        // 1. Where each vehicle looks from and is looked at, as it stands now, its gun
        //    as its client shows it, and its scanner's sector.
        let viewed = vehicles.iter()
            .map(|vehicle| viewed(world, history, now, vehicle))
            .collect::<Vec<_>>();

        for (points, seen) in self.points.iter_mut().zip(&viewed) {
            *points = seen.points;
        }
        for (sector, vehicle) in self.sectors.iter_mut().zip(vehicles) {
            *sector = vehicle.scan_sector(ctx, world);
        }
        self.under_scan.fill(false);
        self.scanned.fill(false);
        self.scanner_reveals.clear();
        self.update_contacts(vehicles, &viewed);

        for (target_index, target) in vehicles.iter().enumerate() {

            // 2. A wreck is forgotten: nobody spots it.
            self.looks[target_index] = None;
            if !target.alive() {
                self.sightings[target_index].fill(None);
                self.ally_sightings[target_index].fill(None);
                self.reveals[target_index] = None;
                continue;
            }

            // 3. How hard it is to see, its foliage aside: still or moving, and for a
            //    while after it fired, only its share at a shot, when the foliage near it
            //    hides it less too.
            let driven = world.vehicle(target.physics_id);
            let (camouflage, revealed) = target.camouflage(driven, now);
            let moving = target.moving(driven);
            let observers = (0..vehicles.len())
                .filter(|&observer_index| vehicles[observer_index].alive() && vehicles[observer_index].team != target.team);

            // 4. The enemies scanning it, within their sectors.
            let center = viewed[target_index].center;
            for observer_index in observers.clone() {
                if self.sectors[observer_index].as_ref().is_some_and(|sector| sector.covers(center)) {
                    self.under_scan[observer_index] = true;
                    self.scanned[target_index] = true;
                }
            }

            // 5. Each enemy alive spots it near it, hull to hull, whatever is in the way, else
            //    looks at its checkpoints from its port of this tick, as its sector has it
            //    within it. Those that spot it tell their allies. The look kept, for the debug
            //    drawing, is the best.
            let hidden = !self.is_spotted(target_index, now);
            let mut best = None;
            let mut scanner = None;
            let mut spotted_unscanned = false;
            for observer_index in observers {

                let device_effects = vehicles[observer_index].device_effects();
                let near = near_look(vehicles[observer_index].view_range(), &viewed[observer_index], &viewed[target_index], camouflage);
                let sector = self.sectors[observer_index].as_ref().filter(|sector| near.is_none() && sector.covers(center));
                let look = near.unwrap_or_else(|| {
                    let from = SpottingEye {
                        port: viewed[observer_index].ports[self.ports[observer_index]],
                        gun: viewed[observer_index].sight,
                        view_range: sector.map_or(vehicles[observer_index].view_range(), |sector| sector.range),
                        foliage_factor: sector.map_or(1.0, |sector| sector.foliage_factor) * device_effects.enemy_foliage_factor,
                    };
                    let moving_factor =
                        if moving {
                            sector.map_or(1.0, |sector| sector.moving_factor) * device_effects.enemy_moving_factor
                        } else {
                            1.0
                        };

                    look_at_vehicle(world, from, &viewed[target_index], camouflage * moving_factor, revealed)
                });

                if best.as_ref().is_none_or(|best| compare_looks(&look, best) == Ordering::Less) {
                    best = Some(look);
                }
                if !look.spots() {
                    continue;
                }

                match sector {
                    Some(sector) => scanner = scanner.or(Some((observer_index, sector.self_reveal_time))),
                    None => spotted_unscanned = true,
                }

                // Lingering longer or shorter, by the optional devices of both.
                let linger_change = device_effects.enemy_spotting_increase - target.device_effects().own_spotting_decrease;
                let sighted_at = now + f64::from(linger_change);
                tell_contacts(&mut self.sightings[target_index], &self.contacts[observer_index], sighted_at);

            }
            self.looks[target_index] = best;

            // 6. Hidden until then, spotted by scanners only, it reveals the first.
            if let Some((scanner_index, self_reveal_time)) = scanner.filter(|_| hidden && !spotted_unscanned) {
                self.scanner_reveals.push(ScannerReveal { scanner_index, target_index });
                if let Some(time) = self_reveal_time {
                    self.reveal_vehicle(scanner_index, now + f64::from(time));
                }
            }

            // 7. Its allies know of it too.
            self.update_ally_sightings(vehicles, world, &viewed, target_index, now);

        }

        // 8. Each vehicle's other port looks the next tick.
        for port in &mut self.ports {
            *port = 1 - *port;
        }

    }

    /// Which of the battle's vehicles are in radio contact as they stand now, see the module's documentation.
    fn update_contacts(&mut self, vehicles: &[EntityGuard<Vehicle>], viewed: &[Viewed]) {

        let radio_ranges = vehicles.iter()
            .map(|vehicle| vehicle.radio_range())
            .collect::<Vec<_>>();

        for (vehicle_index, vehicle) in vehicles.iter().enumerate() {
            for (other_index, other) in vehicles.iter().enumerate() {
                let allies = vehicle.team == other.team && vehicle.alive() && other.alive();
                let reached = vehicle_index == other_index || are_in_contact(
                    viewed[vehicle_index].center,
                    radio_ranges[vehicle_index],
                    viewed[other_index].center,
                    radio_ranges[other_index],
                );
                self.contacts[vehicle_index][other_index] = allies && reached;
            }
        }

    }

    /// The allies of the battle's `target_index`th vehicle, alive, know of it at game time `now`: those in contact with it,
    /// and those in contact with one that sees it, see the module's documentation. Only those that it takes are looked from.
    fn update_ally_sightings(
        &mut self,
        vehicles: &[EntityGuard<Vehicle>],
        world: &World,
        viewed: &[Viewed],
        target_index: usize,
        now: f64,
    ) {

        tell_contacts(&mut self.ally_sightings[target_index], &self.contacts[target_index], now);

        for (observer_index, observer) in vehicles.iter().enumerate() {

            // None of another team, nor destroyed, has a contact, itself included.
            let tells_more = observer.team == vehicles[target_index].team && self.contacts[observer_index].iter()
                .zip(&self.contacts[target_index])
                .any(|(&told, &in_contact)| told && !in_contact);

            if !tells_more {
                continue;
            }

            let from = SpottingEye {
                port: viewed[observer_index].ports[self.ports[observer_index]],
                gun: viewed[observer_index].sight,
                view_range: observer.view_range(),
                foliage_factor: 0.0,
            };
            let near = near_look(from.view_range, &viewed[observer_index], &viewed[target_index], 0.0);
            if near.is_some() || look_at_vehicle(world, from, &viewed[target_index], 0.0, false).spots() {
                tell_contacts(&mut self.ally_sightings[target_index], &self.contacts[observer_index], now);
            }

        }

    }

    /// Have all its enemies spot the battle's `vehicle_index`th vehicle until game time `until`, whatever
    /// they see, or longer if they already do: an infrared scanner's self reveal, a laser
    /// target designator's mark.
    pub fn reveal_vehicle(&mut self, vehicle_index: usize, until: f64) {
        let reveal = &mut self.reveals[vehicle_index];
        if reveal.is_none_or(|revealed_until| revealed_until < until) {
            *reveal = Some(until);
        }
    }

    /// Whether the battle's `vehicle_index`th vehicle knows of its `ally_index`th, an ally, at game time `now`: it was in
    /// contact with it, saw it or was told of it within [`LINGER`].
    pub fn knows_ally(&self, vehicle_index: usize, ally_index: usize, now: f64) -> bool {
        self.ally_sightings[ally_index][vehicle_index].is_some_and(|sighted_at| now - sighted_at <= LINGER)
    }

    /// Whether the battle's `vehicle_index`th vehicle knows of its `target_index`th, an enemy, at game time `now`: it
    /// spotted it or was told of it within [`LINGER`].
    pub fn knows_enemy(&self, vehicle_index: usize, target_index: usize, now: f64) -> bool {
        self.sightings[target_index][vehicle_index].is_some_and(|sighted_at| now - sighted_at <= LINGER)
            || self.is_revealed(target_index, now)
    }

    /// Whether any of its enemies spots the battle's `vehicle_index`th vehicle at game time `now`, or knows of it still.
    pub fn is_spotted(&self, vehicle_index: usize, now: f64) -> bool {
        self.sightings[vehicle_index].iter().flatten().any(|sighted_at| now - sighted_at <= LINGER)
            || self.is_revealed(vehicle_index, now)
    }

    /// Whether all its enemies spot the battle's `vehicle_index`th vehicle at game time `now`, see
    /// [`Self::reveal_vehicle`].
    fn is_revealed(&self, vehicle_index: usize, now: f64) -> bool {
        self.reveals[vehicle_index].is_some_and(|revealed_until| now <= revealed_until)
    }

    /// Whether some enemy alive is within the sector of the battle's `vehicle_index`th
    /// vehicle's infrared scanner this tick.
    pub fn is_under_scan(&self, vehicle_index: usize) -> bool {
        self.under_scan[vehicle_index]
    }

    /// Whether the battle's `vehicle_index`th vehicle, alive, is within an enemy infrared
    /// scanner's sector this tick.
    pub fn is_scanned(&self, vehicle_index: usize) -> bool {
        self.scanned[vehicle_index]
    }

    /// The enemies the infrared scanners spotted this tick, hidden until then.
    pub fn scanner_reveals(&self) -> &[ScannerReveal] {
        &self.scanner_reveals
    }

    /// Its enemies' best look at the battle's `vehicle_index`th vehicle this tick, alive: one
    /// spotting it if any, else the nearest to.
    pub fn best_look(&self, vehicle_index: usize) -> Option<&Look> {
        self.looks.get(vehicle_index)?.as_ref()
    }

    /// Draw, for each of the battle's vehicles alive, how its enemies best looked at it
    /// this tick, see [`Self::update`], in the channels drawn, see the `debug` module:
    ///
    /// - [`DebugChannel::Spotting`]: a text where it stands, following it:
    ///
    ///   ```text
    ///     Bot 3                          its name
    ///     camo 0.31 -> 0.66, 2 plants    its camouflage, then hidden by the foliage
    ///     312 m of 230 m: clear, top     how far, of how far it is spotted, what is in
    ///                                    the way, of which of its checkpoints, or of its
    ///                                    hull if near
    ///   ```
    ///
    ///   magenta if spotted, cyan if not, white if no enemy looks at it.
    /// - [`DebugChannel::Points`]: its checkpoints, following it, its ports bigger,
    ///   and the line of sight of that look, in the world, in its enemies' colour,
    ///   darker if it doesn't spot it, see [`DEBUG_TEAM_COLORS`].
    pub fn debug_draw(&self, vehicles: &[EntityGuard<Vehicle>], world: &World) {

        for (vehicle_index, vehicle) in vehicles.iter().enumerate().filter(|(_, vehicle)| vehicle.alive()) {

            let hull = &world.vehicle(vehicle.physics_id).hull;
            let look = self.best_look(vehicle_index);

            debug::at(DebugPlace::on(vehicle.physics_id, hull.position, hull.orientation), || {
                if debug::draws(DebugChannel::Spotting) {
                    let (text, color) = debug_spotting_text(vehicle, look);
                    debug::text(DebugChannel::Spotting, hull.position, text, color);
                }
                for (number, &point) in self.points[vehicle_index].iter().enumerate() {
                    let radius = if number < 2 { DEBUG_PORT_RADIUS } else { DEBUG_POINT_RADIUS };
                    debug::sphere(DebugChannel::Points, point, radius);
                }
            });

            if let Some(look) = look {
                let enemies = vehicle.team.enemy().index();
                let shade = if look.spots() { 1.0 } else { DEBUG_HIDDEN_SHADE };
                debug::line(DebugChannel::Points, look.eye, look.at, DEBUG_TEAM_COLORS[enemies] * shade);
            }

        }

    }

}

impl Look {

    /// Whether the observer spots the point, see the module's documentation.
    pub fn spots(&self) -> bool {
        match self.sight {
            Sight::Near => true,
            Sight::Far |
            Sight::Blocked => false,
            Sight::Clear => self.distance <= self.range,
        }
    }

}

/// A vehicle's ports and checkpoints in the world, as it stands and its turret is
/// turned at game time `now`, see the module's documentation, and its gun as its client
/// shows it, see [`Viewed::sight`].
fn viewed(world: &World, history: &ShotTargetHistory, now: f64, vehicle: &Vehicle) -> Viewed {

    let driven = world.vehicle(vehicle.physics_id);
    let mobility = &driven.hull.mobility_def;
    let pivot = driven.turret.aiming_def.turret_position;
    let [chassis, _, turret, gun] = driven.part_transforms(vehicle.collision.hull_position);

    // Both boxes in the vehicle's frame, the turret's as it faces ahead.
    let inset = Vec3::splat(POINT_INSET);
    let [hull_min, hull_max] = [mobility.bounds[0] + inset, mobility.bounds[1] - inset];
    let [turret_min, turret_max] = [mobility.turret_bounds[0] + inset, mobility.turret_bounds[1] - inset];
    let hull_middle = (hull_min + hull_max) / 2.0;
    let turret_middle = (turret_min + turret_max) / 2.0;

    // Its static port, on its top, doesn't turn with its turret.
    let top = if turret_max.y >= hull_max.y {
        turret_middle.with_y(turret_max.y)
    } else {
        hull_middle.with_y(hull_max.y)
    };

    let top = chassis.transform_point3(top);
    let mount = Vec3::from(gun.translation);

    // Its turret's sides, halfway up what of it rises over its hull, its box reaching
    // down into it.
    let side_height = if turret_max.y > hull_max.y {
        (turret_min.y.max(hull_max.y) + turret_max.y) / 2.0
    } else {
        turret_middle.y
    };

    let left = turret_middle.with_x(turret_min.x).with_y(side_height);
    let right = turret_middle.with_x(turret_max.x).with_y(side_height);

    // Its gun as its client shows it, a bot's now.
    let delay = if matches!(vehicle.driver, Driver::Client(_)) { CLIENT_VIEW_DELAY } else { 0.0 };
    let sight = history.position_at(vehicle.entity.entity_id(), VehiclePart::Gun, now - f64::from(delay));

    Viewed {
        center: chassis.transform_point3(hull_middle),
        ports: [top, mount],
        points: [
            top,
            mount,
            chassis.transform_point3(hull_middle.with_z(hull_max.z)),
            chassis.transform_point3(hull_middle.with_z(hull_min.z)),
            turret.transform_point3(left - pivot),
            turret.transform_point3(right - pivot),
        ],
        sight: sight.unwrap_or(mount),
    }

}

/// A vehicle sighted at game time `sighted_at` is by all those in contact with who sights it: when each last did, and which
/// are in contact, by index.
fn tell_contacts(sightings: &mut [Option<f64>], contacts: &[bool], sighted_at: f64) {
    for (sighting, &in_contact) in sightings.iter_mut().zip(contacts) {
        if in_contact {
            *sighting = Some(sighting.map_or(sighted_at, |last_sighted_at| last_sighted_at.max(sighted_at)));
        }
    }
}

/// Whether two vehicles, there in the world, are within both of these ranges of their radios added, in metres on the
/// ground plane.
fn are_in_contact(position: Vec3, radio_range: f32, other_position: Vec3, other_radio_range: f32) -> bool {
    (other_position - position).with_y(0.0).length() <= radio_range + other_radio_range
}

/// How an observer, seeing as far as `view_range`, looks at a target of the given
/// camouflage, if near it: within [`MIN_RADIUS`] on the ground plane, the middle of its
/// hull to the middle of the target's, it spots it, whatever is in the way.
fn near_look(view_range: f32, observer: &Viewed, target: &Viewed, camouflage: f32) -> Option<Look> {
    let distance = (target.center - observer.center).with_y(0.0).length();
    (distance <= MIN_RADIUS).then_some(Look {
        point: None,
        distance,
        sight: Sight::Near,
        camouflage,
        hidden: camouflage,
        plants: 0,
        range: spotting_range(view_range, camouflage),
        eye: observer.center,
        at: target.center,
    })
}

/// How an observer looking from `from` looks at a target's checkpoints, of the given
/// camouflage, `revealed` if it just fired: the first that it spots, else the nearest
/// to, see [`compare_looks`].
fn look_at_vehicle(world: &World, from: SpottingEye, target: &Viewed, camouflage: f32, revealed: bool) -> Look {
    let mut best: Option<Look> = None;
    let revealed = revealed.then_some(target.ports[1]);
    for (&point, &at) in POINTS.iter().zip(&target.points) {
        let look = look_at_point(world, from, point, at, camouflage, revealed);
        if look.spots() {
            return look;
        }
        if best.is_none_or(|best| compare_looks(&look, &best) == Ordering::Less) {
            best = Some(look);
        }
    }
    best.expect("a vehicle has checkpoints")
}

/// How an observer looking from `from` looks at a target's checkpoint `point` at `at`,
/// of the given camouflage, `revealed` where its gun pitches if it just fired,
/// see the module's documentation, beyond [`near_look`]. The foliage is looked at last, as
/// it only hides more.
fn look_at_point(world: &World, from: SpottingEye, point: Point, at: Vec3, camouflage: f32, revealed: Option<Vec3>) -> Look {

    let distance = (at - from.port).with_y(0.0).length();
    let mut look = Look {
        point: Some(point),
        distance,
        sight: Sight::Far,
        camouflage,
        hidden: camouflage,
        plants: 0,
        range: spotting_range(from.view_range, camouflage),
        eye: from.port,
        at,
    };
    if distance > look.range {
        return look;
    }
    if !world.sees(from.port, at) {
        look.sight = Sight::Blocked;
        return look;
    }

    let (foliage, plants) = foliage_camouflage(world, from, at, revealed);
    look.sight = Sight::Clear;
    look.hidden = (camouflage + foliage).min(1.0);
    look.plants = plants;
    look.range = spotting_range(from.view_range, look.hidden);
    look

}

/// How far an observer seeing as far as `view_range` spots a vehicle of the given
/// camouflage, in metres on the ground plane.
fn spotting_range(view_range: f32, camouflage: f32) -> f32 {
    (MIN_RADIUS + (view_range - MIN_RADIUS) * (1.0 - camouflage)).min(VIEW_RANGE)
}

/// A vehicle's text in the debug drawing, of how its enemies best look at it, if any
/// do, and its colour, see [`Spotting::debug_draw`].
fn debug_spotting_text(vehicle: &Vehicle, look: Option<&Look>) -> (String, Vec4) {

    let Some(look) = look else {
        return (vehicle.info.name.clone(), DEBUG_UNSEEN);
    };

    let sight = match look.sight {
        Sight::Near => "near",
        Sight::Far => "far",
        Sight::Blocked => "blocked",
        Sight::Clear => "clear",
    };

    let point = match look.point {
        None => "hull",
        Some(Point::Top) => "top",
        Some(Point::Gun) => "gun",
        Some(Point::Front) => "front",
        Some(Point::Rear) => "rear",
        Some(Point::Left) => "left",
        Some(Point::Right) => "right",
    };

    let text = format!(
        "{}\ncamo {:.2} -> {:.2}, {} plants\n{:.0} m of {:.0} m: {sight}, {point}",
        vehicle.info.name,
        look.camouflage,
        look.hidden,
        look.plants,
        look.distance,
        look.range,
    );
    (text, if look.spots() { DEBUG_SPOTTED } else { DEBUG_HIDDEN })

}

/// How much the foliage between an observer looking from `from` and a checkpoint at
/// `at`, of a target `revealed` where its gun pitches if it just fired, adds to
/// the target's camouflage, by the observer's foliage factor, and how many plants hide
/// it, see the module's documentation.
fn foliage_camouflage(world: &World, from: SpottingEye, at: Vec3, revealed: Option<Vec3>) -> (f32, usize) {

    let mut far = 0.0;
    let mut near: f32 = 0.0;
    let mut plants = 0;
    for crossing in world.foliage(from.port, at) {
        if crossing.position.distance(from.gun) <= FOLIAGE_RADIUS {
            continue;
        }
        plants += 1;
        if revealed.is_some_and(|gun| crossing.position.distance(gun) <= FOLIAGE_RADIUS) {
            near = near.max(crossing.density * FIRED_FOLIAGE);
        } else {
            far += crossing.density;
        }
    }

    ((far + near).min(VEGETATION_CAP) * from.foliage_factor, plants)

}

/// Which of two looks at an enemy is the better, see [`Spotting::best_look`]: one spotting
/// it, else the one nearer to.
fn compare_looks(a: &Look, b: &Look) -> Ordering {
    (!a.spots()).cmp(&!b.spots())
        .then((a.distance - a.range).total_cmp(&(b.distance - b.range)))
}

#[cfg(test)]
mod tests {

    use std::sync::Arc;

    use glam::Affine3A;

    use wgtk::space::foliage::{Foliage, FoliageHull, FoliagePlant};
    use wgtk::space::bin::SpeedTreeId;

    use crate::base::battle::physics::fixture::blocks;
    use super::*;

    /// Radios reach each other by both their ranges, one destroyed by the other's alone, whatever their heights.
    #[test]
    fn contact_by_both_ranges() {
        let other = Vec3::new(300.0, 90.0, 400.0);
        assert!(are_in_contact(Vec3::ZERO, 250.0, other, 250.0));
        assert!(!are_in_contact(Vec3::ZERO, 250.0, other, 249.0));
        assert!(are_in_contact(Vec3::ZERO, 0.0, other, 500.0) && !are_in_contact(Vec3::ZERO, 0.0, other, 499.0));
    }

    /// The second of three in a row tells the two others of an enemy, the fourth, the first tells the second alone, and
    /// those told know of it for a while. Revealed, all do. The third is known to the first once the second sees it,
    /// which has no enemy spot it.
    #[test]
    fn tells_contacts_only() {

        let mut spotting = Spotting::new(4);
        spotting.contacts = vec![
            vec![true, true, false, false],
            vec![true, true, true, false],
            vec![false, true, true, false],
            vec![false, false, false, true],
        ];

        tell_contacts(&mut spotting.sightings[3], &spotting.contacts[0], 100.0);
        assert_eq!([0, 1, 2].map(|vehicle_index| spotting.knows_enemy(vehicle_index, 3, 109.0)), [true, true, false]);
        assert!(spotting.is_spotted(3, 109.0) && !spotting.is_spotted(3, 111.0) && !spotting.is_spotted(0, 100.0));

        tell_contacts(&mut spotting.sightings[3], &spotting.contacts[1], 105.0);
        assert_eq!([0, 1, 2].map(|vehicle_index| spotting.knows_enemy(vehicle_index, 3, 114.0)), [true; 3]);

        spotting.reveal_vehicle(3, 200.0);
        assert!(spotting.knows_enemy(2, 3, 200.0) && !spotting.knows_enemy(2, 3, 201.0));

        tell_contacts(&mut spotting.ally_sightings[2], &spotting.contacts[2], 300.0);
        assert!(spotting.knows_ally(1, 2, 300.0) && !spotting.knows_ally(0, 2, 300.0));
        tell_contacts(&mut spotting.ally_sightings[2], &spotting.contacts[1], 300.0);
        assert!(spotting.knows_ally(0, 2, 310.0) && !spotting.knows_ally(0, 2, 311.0) && !spotting.is_spotted(2, 300.0));

    }

    #[test]
    fn spots_near_hull_to_hull_only() {

        // Hull to hull 45 m apart on the ground plane, its checkpoints further: near.
        // 55 m apart: not, its checkpoints left to look at.
        let observer = viewed_at(Vec3::new(0.0, 1.0, 0.0));
        let close = near_look(400.0, &observer, &viewed_at(Vec3::new(0.0, 20.0, 45.0)), 0.3)
            .expect("near");
        assert!(close.spots() && close.point.is_none() && (close.distance - 45.0).abs() < 1e-4, "{close:?}");
        assert!(near_look(400.0, &observer, &viewed_at(Vec3::new(0.0, 1.0, 55.0)), 0.3).is_none());

    }

    #[test]
    fn spots_within_its_range_by_camouflage_but_behind_walls() {

        // A wall 20 m wide and 5 m high 30 m in front of the observer.
        let space = blocks(&[(Vec3::new(-10.0, 0.0, -71.0), Vec3::new(10.0, 5.0, -69.0))]);
        let world = World::new(Arc::new(space), None);
        let eye = Vec3::new(0.0, 2.0, -100.0);

        // Along the wall, in the open: seeing 400 m, a camouflage of 0.5 is seen within
        // 225 m, none within 400 m, and nothing beyond 445 m.
        assert!(look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(220.0, 1.5, -100.0), 0.5, None).spots());
        assert!(!look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(240.0, 1.5, -100.0), 0.5, None).spots());
        assert!(look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(390.0, 1.5, -100.0), 0.0, None).spots());
        assert!(!look_at_point(&world, eye_at(eye, 500.0), Point::Top, Vec3::new(450.0, 1.5, -100.0), 0.0, None).spots());

        // Behind the wall, never: within 50 m too, which is left to `near`.
        let behind = look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(0.0, 1.5, -55.0), 0.0, None);
        assert!(!behind.spots() && behind.sight == Sight::Blocked, "{behind:?}");
        assert!(!look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(0.0, 1.5, -40.0), 0.0, None).spots());

    }

    #[test]
    fn foliage_hides_but_near_the_observer_or_a_shooter() {

        // Bushes 6 m wide and 4 m high, hiding 0.5 each, on the line from the observer
        // along +X: one 100 m out, one 10 m from it, one around a vehicle 200 m out.
        let mut space = blocks(&[]);
        space.foliage = Foliage::new(vec![
            bush(1, Vec3::new(100.0, 0.0, -100.0)),
            bush(2, Vec3::new(10.0, 0.0, -100.0)),
            bush(3, Vec3::new(200.0, 0.0, -100.0)),
        ]);
        let world = World::new(Arc::new(space), None);
        let eye = Vec3::new(0.0, 2.0, -100.0);

        // Seeing 400 m, of no camouflage: the bush 100 m out adds 0.5 to it, it is seen
        // within 225 m, at 150 m; the one near the observer it sees through, else both
        // would hide it, seen within 120 m only, their 0.8 at most.
        let open = look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(150.0, 1.5, -100.0), 0.0, None);
        assert!(open.spots() && open.plants == 1 && (open.hidden - 0.5).abs() < 1e-4, "{open:?}");

        // In the bush 200 m out too, both hide it, at most 0.8, seen within 120 m.
        let still = look_at_point(&world, eye_at(eye, 400.0), Point::Top, Vec3::new(200.0, 1.5, -100.0), 0.0, None);
        assert!(!still.spots() && (still.hidden - 0.8).abs() < 1e-4, "{still:?}");

        // Having just fired, its own bush hides it by 30 % of its 0.5 only, the one
        // further out by all of it: 0.65.
        let target = Vec3::new(200.0, 1.5, -100.0);
        let fired = look_at_point(&world, eye_at(eye, 400.0), Point::Top, target, 0.0, Some(target));
        assert!((fired.hidden - 0.65).abs() < 1e-4, "{fired:?}");

        // Over the bushes, nothing hides it.
        let over = look_at_point(
            &world,
            eye_at(Vec3::new(0.0, 6.0, -100.0), 400.0),
            Point::Top,
            Vec3::new(390.0, 6.0, -100.0),
            0.0,
            None,
        );
        assert!(over.spots(), "{over:?}");

    }

    #[test]
    fn sees_through_the_plants_standing_near_it() {

        // A bush 6 m wide standing 19 m from the observer: it hides what is behind it.
        let mut space = blocks(&[]);
        space.foliage = Foliage::new(vec![bush(1, Vec3::new(19.0, 0.0, -100.0))]);
        let world = World::new(Arc::new(space), None);
        let eye = Vec3::new(0.0, 2.0, -100.0);
        let target = Vec3::new(150.0, 1.5, -100.0);
        let hidden = look_at_point(&world, eye_at(eye, 400.0), Point::Top, target, 0.0, None);
        assert!(hidden.plants == 1 && (hidden.hidden - 0.5).abs() < 1e-4, "{hidden:?}");

        // Its gun 15 m from it on the ground plane but 2 m over its foot, its near side
        // 12 m away: still hidden, measured in 3D from the gun to the plant's origin.
        let from = SpottingEye {
            port: eye,
            gun: Vec3::new(4.0, 2.0, -100.0),
            view_range: 400.0,
            foliage_factor: 1.0,
        };
        let hidden = look_at_point(&world, from, Point::Top, target, 0.0, None);
        assert!(hidden.plants == 1, "{hidden:?}");

        // A metre nearer, 14 m from it: seen through.
        let from = SpottingEye {
            port: eye,
            gun: Vec3::new(5.0, 1.0, -100.0),
            view_range: 400.0,
            foliage_factor: 1.0,
        };
        let seen = look_at_point(&world, from, Point::Top, target, 0.0, None);
        assert!(seen.plants == 0 && seen.hidden == 0.0, "{seen:?}");

    }

    #[test]
    fn spots_a_turret_over_a_wall_hiding_its_hull() {

        // A wall 1.5 m high 100 m in front of the observer, a vehicle just behind it, its
        // hull's checkpoints and its turret's sides under the wall's top, its turret's
        // top over it.
        let space = blocks(&[(Vec3::new(-10.0, 0.0, -1.0), Vec3::new(10.0, 1.5, 1.0))]);
        let world = World::new(Arc::new(space), None);
        let eye = Vec3::new(0.0, 2.4, -100.0);
        let mut target = Viewed {
            center: Vec3::new(0.0, 0.9, 4.0),
            ports: [Vec3::new(0.0, 2.4, 4.0), Vec3::new(0.0, 1.3, 5.0)],
            points: [
                Vec3::new(0.0, 2.4, 4.0),
                Vec3::new(0.0, 1.3, 5.0),
                Vec3::new(0.0, 0.9, 7.0),
                Vec3::new(0.0, 0.9, 1.5),
                Vec3::new(-1.2, 1.4, 4.0),
                Vec3::new(1.2, 1.4, 4.0),
            ],
            sight: Vec3::new(0.0, 1.3, 5.0),
        };

        // Its top is spotted, the first checkpoint looked at.
        let look = look_at_vehicle(&world, eye_at(eye, 400.0), &target, 0.0, false);
        assert!(look.spots() && look.point == Some(Point::Top), "{look:?}");

        // Its top down behind the wall too, nothing of it is.
        target.points[0] = Vec3::new(0.0, 1.2, 4.0);
        let look = look_at_vehicle(&world, eye_at(eye, 400.0), &target, 0.0, false);
        assert!(!look.spots() && look.sight == Sight::Blocked, "{look:?}");

    }

    /// An observer whose port and gun are both at `at`, seeing as far as `view_range`.
    fn eye_at(at: Vec3, view_range: f32) -> SpottingEye {
        SpottingEye {
            port: at,
            gun: at,
            view_range,
            foliage_factor: 1.0,
        }
    }

    /// A vehicle whose hull's middle, ports and checkpoints are all at `at`.
    fn viewed_at(at: Vec3) -> Viewed {
        Viewed {
            center: at,
            ports: [at; 2],
            points: [at; 6],
            sight: at,
        }
    }

    /// A bush 6 m wide and 4 m high standing at `at`, a box, hiding half of what is
    /// behind it.
    fn bush(tree: u32, at: Vec3) -> FoliagePlant {
        let hull = FoliageHull::cuboid(Vec3::new(-3.0, 0.0, -3.0), Vec3::new(3.0, 4.0, 3.0));
        FoliagePlant {
            tree: SpeedTreeId(tree),
            transform: Affine3A::from_translation(at),
            hull: Arc::new(hull),
            density: 0.5,
        }
    }

}
