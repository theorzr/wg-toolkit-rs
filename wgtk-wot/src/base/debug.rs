//! What a battle draws in its clients' world to be debugged, by channel. Each client has its
//! own, those chosen with `--debug-draw`, then by its `/debug`, if its player may use it.
//! A channel is a [`DebugDrawEntity`], shown only to the clients that have it, so that what
//! several of them see is computed once.
//!
//! A battle has a [`DebugFrame`], kept from a tick to the next. Each tick, it opens it
//! on its thread, cleared, see [`DebugFrame::begin`], then whatever has something to
//! debug draws in it as it computes, however deep, channel by channel, see
//! [`DebugChannel`]: a [`sphere`], a [`line`], a [`cross`], a [`cuboid`], a [`cross_section`] or a [`text`], nothing if
//! no client has the channel, no frame is open, or what draws is [`muted`]. Then the
//! battle takes it back and shows it, see [`DebugFrame::end`] and [`DebugFrame::show`].
//! The frame keeps its groups and their room from a tick to the next: drawing the same
//! as the last tick takes no memory, only what changed and is sent does.
//!
//! What is drawn [`lasting`] is kept by the frame for that long, drawn again each tick:
//! a shell's flight, drawn as it flies on, tick by tick. No more than
//! [`MAX_LASTING_LINES`] lines and [`MAX_LASTING_TEXTS`] texts last, the oldest dropped
//! first: the client draws its lines and texts anew each frame, in a buffer of its own,
//! and its game ends once that buffer overflows.
//!
//! What is drawn is given in the world, where it is as it is drawn, and goes where
//! [`at`] says: in the world, by default, or in a vehicle's frame, see
//! [`DebugPlace::on`], x right, y up, z ahead, from where it stands as it is drawn. Our
//! client mod moves a vehicle's frame with it, turning with it, as the client draws it,
//! while the client has it. The battle names each vehicle's group by its entity's id as
//! it shows the frame.
//!
//! ```text
//!   group name                 drawn
//!   <channel>                  in the world
//!   entity:<id>:<channel>      in the frame of the vehicle of that entity id
//! ```
//!
//! A line has a colour, red, green and blue, packed in its width as `0xRRGGBB`, see
//! [`line`]: our client mod draws it that colour, seen through the map, where the client
//! draws its lines as white boxes that wide.
//!
//! The groups that changed since the last tick are drawn anew, their version one more,
//! see [`ChannelEntity::show`], told by a hash of each: what is drawn is rounded to
//! [`SNAP`], so that a vehicle's own shapes, still in its frame, don't change. The
//! client draws spheres as models, see our client mod's `debug_draw`, white, hidden by
//! the map; lines and texts of a colour, seen through it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::cell::RefCell;
use std::fmt;

use glam::{Affine3A, Quat, Vec3, Vec4};
use clap::ValueEnum;

use wgtk::app::base::{Ctx, Entity, EntityInit, Registration, SpaceKey};
use wgtk::app::entity::{EntityId, EntityRef, Property};
use wgtk::script_dict;

use crate::base::battle::physics::VehicleId;

use super::battle::avatar::Avatar;
use super::battle::Battle;
use super::BaseState;


/// How finely what is drawn is placed, in metres, see the module's documentation.
const SNAP: f32 = 0.01;
/// How big a text is, of the client's default size, 1: twice as big, to be read from
/// behind its own vehicle. Our client mod ignores it, drawing its texts on the screen as
/// big as their font however far, see its `debug_draw`.
const TEXT_SIZE: f32 = 2.0;
/// How big a cross is along each axis, in metres, see [`cross`].
const CROSS_SIZE: f32 = 0.3;
/// How alike the normals of two triangles are, their dot product, for the edge between
/// them not to be drawn, see [`mesh`]: within about 2°, one plane.
const FLAT_EDGE: f32 = 0.9994;
/// The version of a group that comes: the client takes one it doesn't know as already drawn at
/// version 0, see `DebugDrawEntity.__update`.
const FIRST_VERSION: u32 = 1;
/// How many lines and texts last at most, see the module's documentation. The client
/// overflowed with about ten vehicles firing bursts for 10 s, their shells' paths and
/// hit texts lasting.
const MAX_LASTING_LINES: usize = 500;
const MAX_LASTING_TEXTS: usize = 8;

thread_local! {
    /// The frame open on this thread, see [`DebugFrame::begin`].
    static FRAME: RefCell<Option<DebugFrame>> = const { RefCell::new(None) };
}


/// What a battle may draw to be debugged, each chosen with `--debug-draw` or `/debug`,
/// see the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DebugChannel {
    /// Under each vehicle, how its enemies best look at it, see `Spotting::debug_draw`.
    Spotting,
    /// Each vehicle's checkpoints, and its enemies' best line of sight to one of them.
    Points,
    /// Where each vehicle touches the space and the others, as its body steps, see the
    /// physics' `body` and `collision` modules.
    Contacts,
    /// Each shell's flight, as it is worked out, and where it ends, see the ballistics'
    /// `shot` module.
    Shells,
    /// Over each bot, its orders, its way to its goal and its aim, see `Bot::debug_draw`,
    /// and the bots' route, see `BotRoute::debug_draw`.
    Bots,
    /// The water's shoreline near the vehicles, and how deep the water is under those in
    /// it, see `World::debug_draw_water`.
    Water,
    /// The foliage's hulls of the plants near the players' vehicles, trees and bushes,
    /// which hide what is behind them, see `World::debug_draw_foliage`.
    Foliage,
    /// The modules and the crew of the vehicle of each player that has the channel, and of
    /// the one under its gun marker, see `Vehicle::debug_draw_modules`.
    Modules,
}

/// A set of [`DebugChannel`]s.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebugChannels(u32);

/// Where what is drawn goes, see [`at`].
#[derive(Debug, Clone, Copy)]
pub enum DebugPlace {
    /// In the world.
    World,
    /// In a vehicle's frame, from the world to it, see [`Self::on`].
    On(VehicleId, Affine3A),
}

/// What a battle draws to be debugged, see the module's documentation.
#[derive(Debug)]
pub struct DebugFrame {
    /// Each channel's entity.
    channel_entities: Vec<ChannelEntity>,
    /// The channels it draws in this tick, those that a client has.
    channels: DebugChannels,
    /// Where what is drawn goes now, see [`at`].
    place: DebugPlace,
    /// Whether what is drawn now is dropped, see [`muted`].
    muted: bool,
    /// The game time of the tick it is open for, see [`Self::begin`].
    now: f64,
    /// Until when what is drawn now is kept, if it is, see [`lasting`].
    until: Option<f64>,
    /// What is drawn lasting, see [`lasting`].
    lasting: Vec<Lasting>,
    /// Its groups, those drawn in this tick and those kept from the last, cleared, for
    /// their room.
    groups: Vec<Group>,
}

/// The entity of a channel, which shows what is drawn in it.
#[derive(Debug)]
struct ChannelEntity {
    /// The channel.
    channel: DebugChannel,
    /// The entity, at the middle of the map, which only the clients that have the channel know.
    entity: EntityRef<DebugDrawEntity>,
    /// What it drew last, to tell what changes: a group changed gets a version more.
    drawn: Vec<Drawn>,
    /// What it draws this tick, see [`Self::show`], then swapped with `drawn`.
    drawing: Vec<Drawn>,
}

/// A group of a [`DebugFrame`]: its channel, the vehicle it follows, if any, what it
/// draws, unnamed, and whether anything was drawn in it this tick.
#[derive(Debug)]
struct Group {
    channel: DebugChannel,
    vehicle: Option<VehicleId>,
    object: DebugDrawObject,
    used: bool,
}

/// A shape a [`DebugFrame`] keeps, see [`lasting`]: until when, its channel, the vehicle
/// it follows, if any, and itself, in the frame it is drawn in.
#[derive(Debug)]
struct Lasting {
    until: f64,
    channel: DebugChannel,
    vehicle: Option<VehicleId>,
    shape: Shape,
}

/// A shape drawn, in the frame it is drawn in.
#[derive(Debug, Clone)]
enum Shape {
    Sphere(DebugSphere),
    Line(DebugLine),
    Text(DebugText),
}

/// A group a [`ChannelEntity`] draws: which of its groups, the id of the entity it follows,
/// if any, hashes of its name and of what it draws, and its version.
#[derive(Debug, Clone, Copy)]
struct Drawn {
    group: usize,
    entity_id: Option<EntityId>,
    name: u64,
    shapes: u64,
    version: u32,
}

impl DebugChannel {

    /// Its name, as `--debug-draw` and `/debug` take it.
    pub fn name(self) -> &'static str {
        match self {
            DebugChannel::Spotting => "spotting",
            DebugChannel::Points => "points",
            DebugChannel::Contacts => "contacts",
            DebugChannel::Shells => "shells",
            DebugChannel::Bots => "bots",
            DebugChannel::Water => "water",
            DebugChannel::Foliage => "foliage",
            DebugChannel::Modules => "modules",
        }
    }

}

impl DebugChannels {

    /// The set of these channels.
    pub fn of(channels: &[DebugChannel]) -> Self {
        Self(channels.iter().fold(0, |set, &channel| set | 1 << channel as u32))
    }

    /// Every channel.
    pub fn all() -> Self {
        Self::of(DebugChannel::value_variants())
    }

    /// Whether it has no channel.
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether it has this channel.
    pub fn contains(self, channel: DebugChannel) -> bool {
        self.0 & 1 << channel as u32 != 0
    }

    /// Take this channel out if it has it, else put it in.
    pub fn toggle(&mut self, channel: DebugChannel) {
        self.0 ^= 1 << channel as u32;
    }

}

/// The channels of any of these sets.
impl FromIterator<DebugChannels> for DebugChannels {
    fn from_iter<I: IntoIterator<Item = DebugChannels>>(sets: I) -> Self {
        Self(sets.into_iter().fold(0, |all, set| all | set.0))
    }
}

/// Its channels' names, `none` if it has none.
impl fmt::Display for DebugChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {

        if self.is_empty() {
            return f.write_str("none");
        }

        let channels = DebugChannel::value_variants()
            .iter()
            .filter(|&&channel| self.contains(channel));
        for (index, channel) in channels.enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            f.write_str(channel.name())?;
        }
        Ok(())

    }
}

impl DebugPlace {

    /// In the frame of a vehicle, standing at `position`, turned by `orientation`, as it
    /// is when drawn.
    pub fn on(vehicle: VehicleId, position: Vec3, orientation: Quat) -> Self {
        Self::On(vehicle, Affine3A::from_rotation_translation(orientation, position).inverse())
    }

}

impl DebugFrame {

    /// Its channels' entities, in a battle's space, at `center`, shown to no client yet.
    pub fn new(ctx: &mut Ctx<Battle>, space: SpaceKey, center: Vec3) -> Self {
        Self {
            channel_entities: DebugChannel::value_variants()
                .iter()
                .map(|&channel| ChannelEntity::new(ctx, space, center, channel))
                .collect(),
            channels: DebugChannels::default(),
            place: DebugPlace::World,
            muted: false,
            now: 0.0,
            until: None,
            lasting: Vec::new(),
            groups: Vec::new(),
        }
    }

    /// Show these channels to a client, and no other one.
    pub fn show_channels(&self, ctx: &mut Ctx<Battle>, client: EntityRef<Avatar>, channels: DebugChannels) {
        for channel_entity in &self.channel_entities {
            if channels.contains(channel_entity.channel) {
                ctx.show(client, channel_entity.entity);
            } else {
                ctx.hide(client, channel_entity.entity);
            }
        }
    }

    /// Open it on this thread, for a tick at game time `now` to draw these channels in, those
    /// that a client has, cleared: the groups drawn in the last kept, empty, the others gone,
    /// but what lasts. See [`Self::end`].
    pub fn begin(mut self, now: f64, channels: DebugChannels) {

        self.groups.retain(|group| group.used);
        for group in &mut self.groups {
            group.object.lines.clear();
            group.object.boxes.clear();
            group.object.spheres.clear();
            group.object.texts.clear();
            group.used = false;
        }

        self.now = now;
        self.channels = channels;
        self.place = DebugPlace::World;
        self.muted = false;
        self.until = None;
        FRAME.set(Some(self));

    }

    /// Close the frame open on this thread, if any, see [`Self::begin`].
    pub fn end() -> Option<Self> {
        FRAME.take()
    }

    /// Draw each channel in the world of the clients that have it, each vehicle's groups by
    /// its entity's id, as `entity_id` gives it, those of a vehicle without dropped. What lasts
    /// is drawn again, until it is over.
    pub fn show(
        &mut self,
        ctx: &mut Ctx<Battle>,
        entity_id: impl Fn(VehicleId) -> Option<EntityId>,
    ) {

        // What lasts, drawn again, until it is over, the oldest dropped past the most.
        let now = self.now;
        self.lasting.retain(|lasting| lasting.until > now);
        drop_oldest(&mut self.lasting);
        for lasting in self.lasting.iter().filter(|lasting| self.channels.contains(lasting.channel)) {
            let object = group_in(&mut self.groups, lasting.channel, lasting.vehicle);
            add(object, lasting.shape.clone());
        }

        for channel_entity in &mut self.channel_entities {
            channel_entity.show(ctx, &mut self.groups, &entity_id);
        }

    }

}

impl ChannelEntity {

    /// That of this channel, in a battle's space, at `center`, shown to no client yet.
    fn new(ctx: &mut Ctx<Battle>, space: SpaceKey, center: Vec3, channel: DebugChannel) -> Self {

        let entity = ctx.create(DebugDrawEntity);
        ctx.enter_space(entity, space, EntityInit { position: center, ..EntityInit::default() });

        Self {
            channel,
            entity,
            drawn: Vec::new(),
            drawing: Vec::new(),
        }

    }

    /// Draw the groups of its channel among these, see [`DebugFrame::show`]: those that changed
    /// since the last tick, or came, drawn anew, a version more, those gone taken away.
    /// Nothing is sent if none did; what is sent is moved out of its groups.
    fn show(
        &mut self,
        ctx: &mut Ctx<Battle>,
        groups: &mut [Group],
        entity_id: &impl Fn(VehicleId) -> Option<EntityId>,
    ) {

        // Each group drawn, by its name, a version more if it changed.
        self.drawing.clear();
        let mut changed = false;
        let used = groups.iter()
            .enumerate()
            .filter(|(_, group)| group.used && group.channel == self.channel);
        for (index, group) in used {

            let entity_id = match group.vehicle {
                None => None,
                Some(vehicle) => match entity_id(vehicle) {
                    Some(entity_id) => Some(entity_id),
                    None => continue,
                },
            };

            let name = hash_of(&entity_id);
            let shapes = shapes_hash(&group.object);
            let version = match self.drawn.iter().find(|before| before.name == name) {
                Some(before) if before.shapes == shapes => before.version,
                Some(before) => {
                    changed = true;
                    before.version.wrapping_add(1)
                }
                None => {
                    changed = true;
                    FIRST_VERSION
                }
            };

            self.drawing.push(Drawn {
                group: index,
                entity_id,
                name,
                shapes,
                version,
            });

        }

        changed |= self.drawing.len() != self.drawn.len();
        std::mem::swap(&mut self.drawn, &mut self.drawing);
        if !changed {
            return;
        }

        // Sent, moved out of the groups.
        let objects = self.drawn.iter()
            .map(|drawn| {

                let group = &mut groups[drawn.group];
                let name = match drawn.entity_id {
                    None => group.channel.name().to_string(),
                    Some(entity_id) => format!("entity:{entity_id}:{}", group.channel.name()),
                };

                DebugDrawObject {
                    name,
                    version: drawn.version,
                    destroyTime: -1.0,
                    ..std::mem::take(&mut group.object)
                }

            })
            .collect();

        ctx.set(self.entity, DebugDrawEntity::DRAW_OBJECTS, objects);

    }

}

/// Whether what is drawn now in a channel is kept: a frame is open, drawing it, not
/// muted. To make no text that would be dropped.
pub fn draws(channel: DebugChannel) -> bool {
    FRAME.with_borrow(|frame| {
        frame.as_ref().is_some_and(|frame| !frame.muted && frame.channels.contains(channel))
    })
}

/// Draw in this place while `draw` runs, see [`DebugPlace`], then where it was.
pub fn at<R>(place: DebugPlace, draw: impl FnOnce() -> R) -> R {

    let before = FRAME.with_borrow_mut(|frame| {
        frame.as_mut().map(|frame| std::mem::replace(&mut frame.place, place))
    });

    let result = draw();

    if let Some(before) = before {
        FRAME.with_borrow_mut(|frame| if let Some(frame) = frame {
            frame.place = before;
        });
    }
    result

}

/// Keep what is drawn while `draw` runs for `seconds` of game time, drawn again each
/// tick, see the module's documentation.
pub fn lasting<R>(seconds: f32, draw: impl FnOnce() -> R) -> R {

    let before = FRAME.with_borrow_mut(|frame| {
        frame.as_mut().map(|frame| {
            let until = frame.now + f64::from(seconds);
            std::mem::replace(&mut frame.until, Some(until))
        })
    });

    let result = draw();

    if let Some(before) = before {
        FRAME.with_borrow_mut(|frame| if let Some(frame) = frame {
            frame.until = before;
        });
    }
    result

}

/// Drop what is drawn while `draw` runs, wherever.
pub fn muted<R>(draw: impl FnOnce() -> R) -> R {

    let before = FRAME.with_borrow_mut(|frame| {
        frame.as_mut().map(|frame| std::mem::replace(&mut frame.muted, true))
    });

    let result = draw();

    if let Some(before) = before {
        FRAME.with_borrow_mut(|frame| if let Some(frame) = frame {
            frame.muted = before;
        });
    }
    result

}

/// A sphere at `center`, in the world, of this radius, in metres.
pub fn sphere(channel: DebugChannel, center: Vec3, radius: f32) {
    draw(channel, |local| Shape::Sphere(DebugSphere {
        position: snap(local.transform_point3(center)),
        radius: Vec3::splat(radius),
    }));
}

/// A line from `from` to `to`, in the world, in this colour, red, green and blue, of
/// 255, see the module's documentation.
pub fn line(channel: DebugChannel, from: Vec3, to: Vec3, color: Vec4) {

    let [red, green, blue, _] = color.to_array()
        .map(|channel| channel.clamp(0.0, 255.0) as u32);

    draw(channel, |local| Shape::Line(DebugLine {
        points: [
            snap(local.transform_point3(from)),
            snap(local.transform_point3(to)),
        ],
        width: (red << 16 | green << 8 | blue) as f32,
    }));

}

/// A cross at `at`, in the world, in this colour, see [`line`]: a line along each axis,
/// [`CROSS_SIZE`] long, through it.
pub fn cross(channel: DebugChannel, at: Vec3, color: Vec4) {
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        let half = axis * CROSS_SIZE / 2.0;
        line(channel, at - half, at + half, color);
    }
}

/// A mesh's edges, in this colour, see [`line`]: each edge of these triangles once, in
/// a frame that `transform` places in the world, but those between two triangles of
/// one plane, a diagonal of a flat side, see [`FLAT_EDGE`].
pub fn mesh(channel: DebugChannel, transform: &Affine3A, triangles: &[[Vec3; 3]], color: Vec4) {

    // Each edge, the normal of the first triangle it is of, and whether it is between
    // two triangles of one plane.
    let mut edges: Vec<([Vec3; 2], Vec3, bool)> = Vec::new();
    for &[a, b, c] in triangles {
        let normal = (b - a).cross(c - a).normalize_or_zero();
        for [from, to] in [[a, b], [b, c], [c, a]] {
            match edges.iter_mut().find(|(edge, ..)| *edge == [from, to] || *edge == [to, from]) {
                Some((_, first, flat)) => *flat = first.dot(normal).abs() >= FLAT_EDGE,
                None => edges.push(([from, to], normal, false)),
            }
        }
    }

    for ([from, to], _, flat) in edges {
        if !flat {
            line(channel, transform.transform_point3(from), transform.transform_point3(to), color);
        }
    }

}

/// The edges of a box, in this colour, see [`line`]: its minimum and its maximum, in a frame that
/// `transform` places in the world.
pub fn cuboid(channel: DebugChannel, transform: &Affine3A, [min, max]: [Vec3; 2], color: Vec4) {

    // Each edge goes along an axis, from one of the 4 corners at the box's minimum along it.
    for axis in 0..3 {
        for corner in 0..4 {

            let mut from = min;
            if corner & 1 != 0 {
                from[(axis + 1) % 3] = max[(axis + 1) % 3];
            }
            if corner & 2 != 0 {
                from[(axis + 2) % 3] = max[(axis + 2) % 3];
            }

            let mut to = from;
            to[axis] = max[axis];
            line(channel, transform.transform_point3(from), transform.transform_point3(to), color);

        }
    }

}

/// The outline of a box cut across at `z`, in this colour, see [`line`]: its minimum and its maximum, in a frame that
/// `transform` places in the world.
pub fn cross_section(channel: DebugChannel, transform: &Affine3A, [min, max]: [Vec3; 2], z: f32, color: Vec4) {
    let corners = [
        Vec3::new(min.x, min.y, z),
        Vec3::new(max.x, min.y, z),
        Vec3::new(max.x, max.y, z),
        Vec3::new(min.x, max.y, z),
    ];
    for (index, &corner) in corners.iter().enumerate() {
        let next = corners[(index + 1) % corners.len()];
        line(channel, transform.transform_point3(corner), transform.transform_point3(next), color);
    }
}

/// A text at `at`, in the world, of several lines, in this colour, red, green, blue and
/// alpha, of 255. Made only if [`draws`] says it is kept.
pub fn text(channel: DebugChannel, at: Vec3, text: String, color: Vec4) {
    draw(channel, |local| Shape::Text(DebugText {
        position: snap(local.transform_point3(at)),
        text,
        color,
        textSize: TEXT_SIZE,
    }));
}

/// Draw a shape in a channel, where the frame open draws now, if kept, see [`draws`],
/// made by `shape` from how to put what is in the world in that frame: in its group, or
/// kept, see [`lasting`].
fn draw(channel: DebugChannel, shape: impl FnOnce(&Affine3A) -> Shape) {
    FRAME.with_borrow_mut(|frame| {

        let Some(frame) = frame else { return };
        if frame.muted || !frame.channels.contains(channel) {
            return;
        }

        let (vehicle, local) = match frame.place {
            DebugPlace::World => (None, Affine3A::IDENTITY),
            DebugPlace::On(vehicle, local) => (Some(vehicle), local),
        };
        let shape = shape(&local);

        match frame.until {
            Some(until) => frame.lasting.push(Lasting {
                until,
                channel,
                vehicle,
                shape,
            }),
            None => add(group_in(&mut frame.groups, channel, vehicle), shape),
        }

    });
}

/// Drop the oldest of what lasts past [`MAX_LASTING_LINES`] lines and
/// [`MAX_LASTING_TEXTS`] texts, these kept in the order they were drawn.
fn drop_oldest(lasting: &mut Vec<Lasting>) {

    let mut lines = 0usize;
    let mut texts = 0usize;
    for lasting in lasting.iter() {
        match lasting.shape {
            Shape::Line(_) => lines += 1,
            Shape::Text(_) => texts += 1,
            Shape::Sphere(_) => {}
        }
    }

    // The first of each kind past its most are the oldest.
    let mut lines_over = lines.saturating_sub(MAX_LASTING_LINES);
    let mut texts_over = texts.saturating_sub(MAX_LASTING_TEXTS);
    lasting.retain(|lasting| {
        let over = match lasting.shape {
            Shape::Line(_) => &mut lines_over,
            Shape::Text(_) => &mut texts_over,
            Shape::Sphere(_) => return true,
        };
        if *over > 0 {
            *over -= 1;
            false
        } else {
            true
        }
    });

}

/// The group of a channel among these, following a vehicle, if any, made if new, see
/// [`DebugFrame`].
fn group_in(
    groups: &mut Vec<Group>,
    channel: DebugChannel,
    vehicle: Option<VehicleId>,
) -> &mut DebugDrawObject {

    let found = groups.iter()
        .position(|group| group.channel == channel && group.vehicle == vehicle);
    let index = match found {
        Some(index) => index,
        None => {
            groups.push(Group {
                channel,
                vehicle,
                object: DebugDrawObject::default(),
                used: false,
            });
            groups.len() - 1
        }
    };

    let group = &mut groups[index];
    group.used = true;
    &mut group.object

}

/// Add a shape to what a group draws.
fn add(object: &mut DebugDrawObject, shape: Shape) {
    match shape {
        Shape::Sphere(sphere) => object.spheres.push(sphere),
        Shape::Line(line) => object.lines.push(line),
        Shape::Text(text) => object.texts.push(text),
    }
}

/// A point rounded to [`SNAP`].
fn snap(point: Vec3) -> Vec3 {
    (point / SNAP).round() * SNAP
}

/// A hash of a value.
fn hash_of<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// A hash of what a group draws, whatever its name and version: the same shapes, the
/// same hash.
fn shapes_hash(object: &DebugDrawObject) -> u64 {

    let mut hasher = DefaultHasher::new();
    for sphere in &object.spheres {
        hash_floats(&mut hasher, &sphere.position.to_array());
        hash_floats(&mut hasher, &sphere.radius.to_array());
    }
    for line in &object.lines {
        for point in &line.points {
            hash_floats(&mut hasher, &point.to_array());
        }
        hash_floats(&mut hasher, &[line.width]);
    }
    for cuboid in &object.boxes {
        hash_floats(&mut hasher, &cuboid.position.to_array());
        hash_floats(&mut hasher, &cuboid.size.to_array());
        hash_floats(&mut hasher, &cuboid.rotation.to_array());
    }
    for text in &object.texts {
        hash_floats(&mut hasher, &text.position.to_array());
        text.text.hash(&mut hasher);
        hash_floats(&mut hasher, &text.color.to_array());
        hash_floats(&mut hasher, &[text.textSize]);
    }
    hasher.finish()

}

/// Hash these numbers, by their bits.
fn hash_floats(hasher: &mut DefaultHasher, values: &[f32]) {
    for value in values {
        value.to_bits().hash(hasher);
    }
}

/// What the server draws in its clients' world to be debugged, groups of lines,
/// boxes, spheres and texts, by the client's `DebugDrawEntity.pyc`, which redraws a group
/// once its version changes. The retail client lacks the models of its lines, boxes
/// and spheres, `helpers/models/unit_cube.model` and `unit_sphere.model`: our client
/// mod gives it others the game has, see its `debug_draw`.
#[derive(Debug)]
pub struct DebugDrawEntity;

impl Entity for DebugDrawEntity {

    type State = BaseState;

    const NAME: &'static str = "DebugDrawEntity";

    fn register(entity: &mut Registration<Self>) {
        entity
            .property(Self::DRAW_OBJECTS);
    }

}

impl DebugDrawEntity {
    /// The groups it draws.
    pub const DRAW_OBJECTS: Property<Self, Vec<DebugDrawObject>> = Property::new("drawObjects");
}

script_dict! {
    /// A group of what a [`DebugDrawEntity`] draws, by its name.
    #[derive(Debug, Clone, Default)]
    pub struct DebugDrawObject {
        /// Its name.
        pub name: String,
        /// Changed, the client draws the group again.
        pub version: u32,
        /// Unused by the client, -1.
        pub destroyTime: f32,
        /// Its lines.
        pub lines: Vec<DebugLine>,
        /// Its boxes.
        pub boxes: Vec<DebugBox>,
        /// Its spheres.
        pub spheres: Vec<DebugSphere>,
        /// Its texts.
        pub texts: Vec<DebugText>,
    }
}

script_dict! {
    /// A line of a [`DebugDrawObject`] between its two points, as wide as `width`, in
    /// metres: our client mod draws it thin, its width its colour, see its `debug_draw`.
    /// The client's takes any number of points, joining them with spheres as big.
    #[derive(Debug, Clone)]
    pub struct DebugLine {
        /// Its ends.
        pub points: [Vec3; 2],
        /// Its width, in metres.
        pub width: f32,
    }
}

script_dict! {
    /// A box of a [`DebugDrawObject`]: its size, its yaw, pitch and roll, and where the
    /// middle of its top is, as our client mod's model of it draws it, see its
    /// `debug_draw`.
    #[derive(Debug, Clone)]
    pub struct DebugBox {
        /// Where the middle of its top is.
        pub position: Vec3,
        /// Its size along each axis, in metres.
        pub size: Vec3,
        /// Its yaw, pitch and roll, in radians.
        pub rotation: Vec3,
    }
}

script_dict! {
    /// A sphere of a [`DebugDrawObject`], its radius along each axis.
    #[derive(Debug, Clone)]
    pub struct DebugSphere {
        /// Its centre.
        pub position: Vec3,
        /// Its radius along each axis, in metres.
        pub radius: Vec3,
    }
}

script_dict! {
    /// A text of a [`DebugDrawObject`], facing the camera, its bottom at `position`: of
    /// several lines, its colour red, green, blue and alpha, of 255.
    #[derive(Debug, Clone)]
    pub struct DebugText {
        /// Where its bottom is.
        pub position: Vec3,
        /// Its lines.
        pub text: String,
        /// Its red, green, blue and alpha, of 255.
        pub color: Vec4,
        /// Its size.
        pub textSize: f32,
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    /// A box is its 12 edges, each once: 4 along each axis, as long as the box is along it.
    #[test]
    fn cuboid_edges() {

        let frame = DebugFrame {
            channel_entities: Vec::new(),
            channels: DebugChannels::default(),
            place: DebugPlace::World,
            muted: false,
            now: 0.0,
            until: None,
            lasting: Vec::new(),
            groups: Vec::new(),
        };
        frame.begin(0.0, DebugChannels::of(&[DebugChannel::Modules]));

        let bounds = [Vec3::new(-1.0, 0.0, 1.0), Vec3::new(1.0, 1.0, 4.0)];
        cuboid(DebugChannel::Modules, &Affine3A::IDENTITY, bounds, Vec4::splat(255.0));

        let frame = DebugFrame::end().unwrap();
        let lines = &frame.groups[0].object.lines;
        assert_eq!(lines.len(), 12);
        for edge in [Vec3::X * 2.0, Vec3::Y, Vec3::Z * 3.0] {
            let along = lines.iter().filter(|line| line.points[1] - line.points[0] == edge);
            assert_eq!(along.count(), 4, "{edge}");
        }
        for (index, line) in lines.iter().enumerate() {
            assert!(!lines[..index].iter().any(|other| other.points == line.points));
        }

    }

}
