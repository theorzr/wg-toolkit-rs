//! A battle's chat, on the client's `bw_chat2` messenger, see [`messenger`], through
//! its avatar:
//!
//! ```text
//!   client                              server
//!   REINIT_BATTLE_CHAT            ->
//!                                 <-    INIT_BATTLE_CHAT         its history, none
//!   BROADCAST_BATTLE_MESSAGE      ->                             strArg1   its text
//!     (request id)                                               int32Arg1 to all, not
//!                                                                          only its team
//!                                 <-    RESPONSE_SUCCESS         (that request id)
//!                                 <-    ON_BATTLE_MESSAGE_BROADCAST, to each it is for:
//!                                         floatArg1 when, in seconds since the epoch
//!                                         int32Arg1 to all
//!                                         int64Arg1 the vehicle of who sent it
//!                                         strArg1   its text
//! ```
//!
//! The client only sends once its battle chat is set up, given its history, empty here:
//! once it is ready, and again whenever it asks. It awaits an answer to each of its
//! messages, 10 at most. A line starting with `/` is a command to the server, answered
//! to it alone, see [`Battle::receive_chat_message`], as a message of the server, see
//! [`ChatAction::battle_server_message`]: from no vehicle, 0, which the client finds no
//! sender for in its arena, and shows after an empty name.

use std::time::{SystemTime, UNIX_EPOCH};

use tracing::{debug, info};
use clap::ValueEnum;
use glam::Vec3;

use wgtk::app::entity::{EntityId, EntityRef};
use wgtk::app::base::{Ctx, EntityGuard};
use wgtk::script::Bytes;

use crate::base::messenger::{self, BattleChannel, ChatAction, ChatArgs, INIT_BATTLE_CHAT, ON_BATTLE_MESSAGE_BROADCAST};
use crate::base::chat_command::{ChatCommand, ChatCommandLine};
use crate::res::collision::{VehicleIntersection, VehiclePart};
use crate::base::debug::{DebugChannel, DebugChannels};

use super::bot::{Bot, BotFire, BotFireMode, BotRoute, BotSpot, BotTravel};
use super::vehicle::{MobilityFactors, Vehicle};
use super::avatar::Avatar;
use super::driver::Driver;
use super::Battle;


/// How far past the point under a participant's gun marker its gun's line goes to find
/// the vehicle there, in metres, see [`Battle::marked_spot`]: the client gives a point
/// on its surface.
const MARKED_DEPTH: f32 = 2.0;

/// How long a gun reloads after `/reload` without a time, in seconds, see
/// [`Battle::reload_command`]. The user's choice.
const FORCED_RELOAD: f32 = 0.1;

/// The most `/power` and `/speed` multiply a vehicle's engine power and top speeds by,
/// see [`Battle::boost_command`]. The user's choice.
const MAX_MOBILITY_FACTOR: f32 = 100.0;

/// What a player is told if a command can't reach the vehicles of its battle. Our choice.
const NO_VEHICLE_TEXT: &str = "The vehicles can't be reached now, try again";

/// The permission to use `/debug`, and to be shown from the start of a battle what `--debug-draw` says.
pub const DEBUG_PERMISSION: &str = "battle.debug";

/// The commands of the battle's chat, see [`Battle::run_chat_command`].
const COMMANDS: [ChatCommand; 8] = [
    ChatCommand {
        name: "debug",
        usage: "[<channel>...|off]",
        help: "draw what the server computes",
        permission: Some(DEBUG_PERMISSION),
    },
    ChatCommand {
        name: "bot",
        usage: "<who> <order>",
        help: "order bots (goto, follow, speed, fire, shell, stop, start, clear)",
        permission: Some("battle.bot"),
    },
    ChatCommand {
        name: "route",
        usage: "[start|stop|add|clear]",
        help: "the route bots follow",
        permission: Some("battle.route"),
    },
    ChatCommand {
        name: "reload",
        usage: "[<s>|on|off]",
        help: "reload this fast, shells not counted",
        permission: Some("battle.reload"),
    },
    ChatCommand {
        name: "invincible",
        usage: "[<n>|on|off]",
        help: "take no damage, or n a hit",
        permission: Some("battle.invincible"),
    },
    ChatCommand {
        name: "boost",
        usage: "[<power> <speed> <traverse>]",
        help: "multiply engine, top speeds and traverse",
        permission: Some("battle.boost"),
    },
    ChatCommand {
        name: "flip",
        usage: "",
        help: "back on your tracks",
        permission: Some("battle.flip"),
    },
    ChatCommand {
        name: "noclip",
        usage: "",
        help: "fly through everything, or fall again",
        permission: Some("battle.noclip"),
    },
];


/// What its clients write in its chat, and the commands among it. They are here rather than with the
/// rest of the battle, being only for its devs.
impl Battle {

    /// A chat action of a client, see the `chat` module: its battle chat set up again, or
    /// a message, to its team or to all, shown to each it is for, or a command to the
    /// server, a line starting with `/`, see [`Self::run_chat_command`], its request answered.
    pub fn receive_chat_message(
        &mut self,
        ctx: &mut Ctx<Self>,
        avatar: EntityRef<Avatar>,
        action_id: i16,
        request_id: u16,
        args: ChatArgs,
    ) {

        let Some(participant_index) = self.participants.iter().position(|participant| participant.avatar == avatar) else {
            return;
        };
        let avatar = self.participants[participant_index].avatar;

        match action_id {
            messenger::REINIT_BATTLE_CHAT => {
                init(ctx, avatar);
            }
            messenger::BROADCAST_BATTLE_MESSAGE => {

                let text = String::from_utf8_lossy(&args.strArg1.0);
                let channel = BattleChannel::from_wire(args.int32Arg1);
                match text.strip_prefix('/') {
                    Some(line) => self.run_chat_command(ctx, participant_index, line),
                    None => self.broadcast_chat_message(ctx, participant_index, &text, channel),
                }

                ChatAction::answer(request_id, action_id).send_to_avatar(ctx, avatar)

            }
            _ => {
                debug!(battle = %ctx.me(), %avatar, action_id, ?args, "Ignored a chat action");
            }
        }

    }

    /// Show a participant's message on this channel, to its team or to all, as from its
    /// vehicle.
    fn broadcast_chat_message(&self, ctx: &mut Ctx<Self>, participant_index: usize, text: &str, channel: BattleChannel) {

        let Some(vehicles) = ctx.entities(&self.vehicles) else { return };
        let sender = &vehicles[self.participants[participant_index].vehicle_index];
        info!(battle = %ctx.me(), entity_id = %sender.entity.entity_id(), ?channel, "Sent a chat message");

        let shown = self.participants.iter()
            .filter(|participant| participant.arrived)
            .filter(|participant| channel == BattleChannel::Common || vehicles[participant.vehicle_index].team == sender.team);

        for participant in shown {
            message(ctx, participant.avatar, sender.entity.entity_id(), channel, text);
        }

    }

    /// A participant's command to the server, its chat line after its `/`, answered to it
    /// alone on [`Self::server_channel`], as a message of the server, see
    /// `ChatAction::battle_server_message`:
    ///
    /// ```text
    ///   /help                  the commands its player's permissions allow, see `COMMANDS`
    ///   /debug                 the debug drawing's channels it is shown, see
    ///                          `debug_command`
    ///   /debug <channel>...    each of these channels shown to it if it wasn't, else
    ///                          no more
    ///   /debug off             none shown
    ///   /bot ...               orders to bots, see `bot_command`
    ///   /route ...             the route bots follow, see `route_command`
    ///   /reload [<s>|on|off]   its gun reloading this fast, its shells not counted, see
    ///                          `reload_command`
    ///   /invincible [<n>|on|off]
    ///                          its vehicle taking no damage, or n a hit, see
    ///                          `invincible_command`
    ///   /boost [<power> <speed> <traverse>]
    ///                          its engine, top speeds and traverse multiplied,
    ///                          see `boost_command`
    ///   /flip                  its vehicle back on its tracks, see `flip_command`
    ///   /noclip                its vehicle flying through everything if it wasn't,
    ///                          else falling again, see `noclip_command`
    /// ```
    fn run_chat_command(&mut self, ctx: &mut Ctx<Self>, participant_index: usize, line: &str) {

        let permissions = &self.participants[participant_index].permissions;
        let reply = ChatCommand::read(&COMMANDS, permissions, line).and_then(|command| match command {
            ChatCommandLine::Help(list) => Ok(list),
            ChatCommandLine::Command("debug", words) => self.debug_command(ctx, participant_index, words),
            ChatCommandLine::Command("bot", words) => self.bot_command(ctx, participant_index, words),
            ChatCommandLine::Command("route", words) => self.route_command(ctx, participant_index, words),
            ChatCommandLine::Command("reload", words) => self.reload_command(ctx, participant_index, words),
            ChatCommandLine::Command("invincible", words) => self.invincible_command(ctx, participant_index, words),
            ChatCommandLine::Command("boost", words) => self.boost_command(ctx, participant_index, words),
            ChatCommandLine::Command("flip", _) => self.flip_command(ctx, participant_index),
            ChatCommandLine::Command("noclip", _) => self.noclip_command(ctx, participant_index),
            ChatCommandLine::Command(name, _) => Err(format!("/{name} does nothing yet")),
        });

        let avatar = self.participants[participant_index].avatar;
        let channel = self.server_channel();
        let message = match reply {
            Ok(text) => ChatAction::battle_server_message(channel, &text, false),
            Err(text) => ChatAction::battle_server_message(channel, &text, true),
        };

        message.send_to_avatar(ctx, avatar);

    }

    /// The `/debug` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: the channels it is shown after it, of all, else what
    /// is wrong. None changes if one of its words is no channel, and no other participant's do.
    fn debug_command<'a>(&mut self, ctx: &mut Ctx<Self>, participant_index: usize, words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        let Some(frame) = &self.debug else {
            return Err("No debug drawing in this battle".to_string());
        };

        let participant = &mut self.participants[participant_index];
        let mut channels = participant.debug_channels;
        for word in words {
            if word == "off" {
                channels = DebugChannels::default();
                continue;
            }
            match DebugChannel::from_str(word, true) {
                Ok(channel) => channels.toggle(channel),
                Err(_) => return Err(format!("Unknown debug channel: {word}, of {}", DebugChannels::all())),
            }
        }

        participant.debug_channels = channels;
        frame.show_channels(ctx, participant.avatar, channels);
        info!(battle = %ctx.me(), avatar = %participant.avatar, %channels, "Changed the debug drawing's channels of a player");
        Ok(format!("Debug drawing: {channels}, of {}", DebugChannels::all()))

    }

    /// The `/bot` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: the orders of the bots it names after it, else
    /// what is wrong.
    ///
    /// ```text
    ///   /bot <who> <order>
    ///     who: a bot's number, as the players' list names it, `aimed` for the one under
    ///       its gun marker, `all`, `allies` or `enemies`, see `bots_named`
    ///     order:
    ///       goto [here] [<km/h>]   drive where its gun marker is, or to its vehicle, and
    ///                              stay there
    ///       follow [loop] [<km/h>] drive along the route, see `route_command`, once or
    ///                              round
    ///       speed <km/h>|off       drive at most this fast, from now on, or as fast as
    ///                              it can: a speed after goto or follow sets it too
    ///       fire [once|hold|off] [aimed|ground|me|<number>]
    ///                              fire each time loaded, once, only aim, or no more,
    ///                              at the spot under its gun marker, on the vehicle
    ///                              there, the point under it, its own vehicle, or a
    ///                              bot's, see `fire_spot`
    ///       shell <n>              load its gun's nth shell, from 1
    ///       stop                   stand still holding fire, its orders kept
    ///       start                  carry them out again
    ///       clear                  no orders
    /// ```
    fn bot_command<'a>(&mut self, ctx: &mut Ctx<Self>, participant_index: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        let Some(who) = words.next() else {
            return Err(
                "/bot <number|aimed|all|allies|enemies> <goto [here] [km/h]|follow [loop] [km/h]|\
                speed <km/h|off>|fire [once|hold|off] [aimed|ground|me|<number>]|shell <n>|stop|start|clear>"
                    .to_string(),
            );
        };
        let mut vehicles = ctx.entities(&self.vehicles).ok_or(NO_VEHICLE_TEXT)?;
        let bots = self.bot_indices(&vehicles, participant_index, who)?;
        let order = words.next().ok_or("No order after the bots")?;
        let now = ctx.game_time();

        match order {
            "goto" | "follow" => {

                // Its options, in any order: a speed, and `here` or `loop`.
                let mut option = None;
                let mut speed = None;
                for word in words {
                    match word.parse::<f32>() {
                        Ok(kmh) if kmh > 0.0 => speed = Some(kmh / 3.6),
                        Ok(_) => return Err(format!("Not a speed: {word} km/h")),
                        Err(_) => option = Some(word),
                    }
                }

                let driven = self.world.vehicle(vehicles[self.participants[participant_index].vehicle_index].physics_id);
                let travel = if order == "goto" {
                    match option {
                        Some("here") => BotTravel::Goto(driven.hull.position),
                        None => BotTravel::Goto(driven.turret.marked().ok_or("No point under your gun marker")?),
                        Some(word) => return Err(format!("Unknown goto option: {word}, of here")),
                    }
                } else {
                    match option {
                        _ if self.route.points.is_empty() => {
                            return Err("No route: /route start, drive, then /route stop".to_string());
                        }
                        None |
                        Some("loop") => {
                            BotTravel::Follow {
                                points: self.route.points.clone(),
                                next: 0,
                                looped: option.is_some(),
                            }
                        }
                        Some(word) => {
                            return Err(format!("Unknown follow option: {word}, of loop"));
                        }
                    }
                };

                for &vehicle_index in &bots {
                    if let Some(bot) = vehicles[vehicle_index].as_bot_mut() {
                        bot.set_travel(Some(travel.clone()));
                        if speed.is_some() {
                            bot.set_speed(speed);
                        }
                    }
                }

            }
            "speed" => {
                let speed = match words.next() {
                    Some("off") => {
                        None
                    }
                    Some(word) => {
                        let kmh = word.parse::<f32>()
                            .ok()
                            .filter(|&kmh| kmh > 0.0)
                            .ok_or_else(|| format!("Not a speed: {word} km/h"))?;

                        Some(kmh / 3.6)
                    }
                    None => {
                        return Err("No speed after speed: km/h, or off".to_string());
                    }
                };
                for &vehicle_index in &bots {
                    if let Some(bot) = vehicles[vehicle_index].as_bot_mut() {
                        bot.set_speed(speed);
                    }
                }
            }
            "fire" => {

                // Its options, in any order: a mode, and a target.
                let mut mode = Some(BotFireMode::Repeat);
                let mut target = None;
                for word in words {
                    match word {
                        "once" => mode = Some(BotFireMode::Once),
                        "hold" => mode = Some(BotFireMode::Hold),
                        "off" => mode = None,
                        word => target = Some(word),
                    }
                }

                let fire = match mode {
                    Some(mode) => Some(BotFire::new(self.fire_spot(&vehicles, participant_index, target)?, mode)),
                    None => None,
                };

                for &vehicle_index in &bots {
                    let vehicle = &mut *vehicles[vehicle_index];
                    let own = fire.is_some_and(|fire| fire.spot.vehicle() == Some(vehicle.physics_id));
                    if let (Some(bot), false) = (vehicle.as_bot_mut(), own) {
                        bot.set_fire(fire);
                    }
                }
            }
            "shell" => {
                let number = words.next()
                    .and_then(|number| number.parse::<usize>().ok())
                    .filter(|&number| number >= 1)
                    .ok_or("No shell number after shell, from 1")?;

                for &vehicle_index in &bots {
                    let vehicle = &mut *vehicles[vehicle_index];
                    let Some((def, _)) = vehicle.gun.ammo.get(number - 1) else {
                        return Err(format!("No shell {number}: {} has {}", vehicle.info.name, vehicle.gun.ammo.len()));
                    };
                    let compact_descr = def.compact_descr.to_int();
                    vehicle.with_gun(ctx, |gun, _, components| gun.change_loaded(components, now, compact_descr));
                }
            }
            "stop" | "start" => {
                for &vehicle_index in &bots {
                    if let Some(bot) = vehicles[vehicle_index].as_bot_mut() {
                        bot.set_stopped(order == "stop");
                    }
                }
            }
            "clear" => {
                for &vehicle_index in &bots {
                    if let Some(bot) = vehicles[vehicle_index].as_bot_mut() {
                        *bot = Bot::default();
                    }
                }
            }
            _ => {
                return Err(format!("Unknown bot order: {order}, of goto, follow, speed, fire, shell, stop, start, clear"));
            }
        }

        let orders: Vec<_> = bots.iter()
            .map(|&vehicle_index| {
                let vehicle = &vehicles[vehicle_index];
                let orders = vehicle.as_bot().map(|bot| bot.to_string()).unwrap_or_default();
                format!("{}: {orders}", vehicle.info.name)
            })
            .collect();

        info!(battle = %ctx.me(), order, bots = bots.len(), "Ordered bots");
        Ok(orders.join("; "))

    }

    /// The indices of the bots alive `who` names, for the `participant_index`th participant, see
    /// [`Self::bot_command`]: by its number in the players' list, `Bot <number>`, the one
    /// under its gun marker, see [`Self::marked_spot`], all, its team's or the other's.
    fn bot_indices(&self, vehicles: &[EntityGuard<Vehicle>], participant_index: usize, who: &str) -> Result<Vec<usize>, String> {

        let team = vehicles[self.participants[participant_index].vehicle_index].team;
        let aimed =
            if who == "aimed" {
                let (vehicle_index, _, _) = self.marked_spot(vehicles, participant_index).ok_or("No vehicle under your gun marker")?;
                Some(vehicle_index)
            } else {
                None
            };

        let name = match who {
            "aimed" | "all" | "allies" | "enemies" => {
                None
            }
            number => {
                let number = number.parse::<u32>()
                    .map_err(|_| format!("Unknown bots: {who}, of a number, aimed, all, allies, enemies"))?;
                Some(format!("Bot {number}"))
            }
        };

        let named: Vec<_> = vehicles.iter()
            .enumerate()
            .filter(|(_, vehicle)| matches!(vehicle.driver, Driver::Bot(_)) && vehicle.alive())
            .filter(|&(vehicle_index, vehicle)| match who {
                "aimed" => aimed == Some(vehicle_index),
                "all" => true,
                "allies" => vehicle.team == team,
                "enemies" => vehicle.team != team,
                _ => name.as_ref() == Some(&vehicle.info.name),
            })
            .map(|(vehicle_index, _)| vehicle_index)
            .collect();

        if named.is_empty() {
            return Err(format!("No bot alive: {who}"));
        }
        Ok(named)

    }

    /// Where the `participant_index`th participant's bots fire, at the `target` of its `/bot fire`
    /// order, see [`Self::bot_command`]: by default, or `aimed`, the spot under its gun
    /// marker, on the vehicle there, see [`Self::marked_spot`]; `ground`, the point
    /// under it, staying there; `me`, its own vehicle, or a bot's number, that bot's, at
    /// its hull's centre. Else what is wrong.
    fn fire_spot(
        &self,
        vehicles: &[EntityGuard<Vehicle>],
        participant_index: usize,
        target: Option<&str>,
    ) -> Result<BotSpot, String> {

        let own_index = self.participants[participant_index].vehicle_index;
        let vehicle_index = match target {
            None |
            Some("aimed") => {
                let (vehicle_index, hit, hull_position) = self.marked_spot(vehicles, participant_index).ok_or("No vehicle under your gun marker")?;
                return Ok(BotSpot::Vehicle {
                    vehicle: vehicles[vehicle_index].physics_id,
                    part: hit.part,
                    local: hit.local_point,
                    hull_position,
                });
            }
            Some("ground") => {
                let driven = self.world.vehicle(vehicles[own_index].physics_id);
                let point = driven.turret.marked().ok_or("No point under your gun marker")?;
                return Ok(BotSpot::Point(point));
            }
            Some("me") => {
                own_index
            }
            Some(word) => {
                let number = word.parse::<u32>()
                    .map_err(|_| format!("Unknown target: {word}, of aimed, ground, me, a bot's number"))?;
                let name = format!("Bot {number}");
                vehicles.iter()
                    .position(|vehicle| matches!(vehicle.driver, Driver::Bot(_)) && vehicle.info.name == name)
                    .ok_or_else(|| format!("No bot {number}"))?
            }
        };

        let vehicle = &vehicles[vehicle_index];
        if !vehicle.alive() {
            return Err(format!("{} is destroyed", vehicle.info.name));
        }

        let [min, max] = vehicle.collision.parts[VehiclePart::Hull as usize].bounds;
        Ok(BotSpot::Vehicle {
            vehicle: vehicle.physics_id,
            part: VehiclePart::Hull,
            local: (min + max) / 2.0,
            hull_position: vehicle.collision.hull_position,
        })

    }

    /// The vehicle alive under the gun marker of the `participant_index`th participant, by index, if
    /// any, where on it, see [`VehicleIntersection`], and where its hull sits on its
    /// chassis: the first its gun's line to the point its client last tracked crosses, that
    /// line going [`MARKED_DEPTH`] past it.
    pub fn marked_spot(
        &self,
        vehicles: &[EntityGuard<Vehicle>],
        participant_index: usize,
    ) -> Option<(usize, VehicleIntersection, Vec3)> {

        let own_index = self.participants[participant_index].vehicle_index;
        let driven = self.world.vehicle(vehicles[own_index].physics_id);
        let marked = driven.turret.marked()?;
        let eye = driven.turret.gun_aim(&driven.hull).position;
        let to = marked + (marked - eye).normalize_or_zero() * MARKED_DEPTH;

        vehicles.iter()
            .enumerate()
            .filter(|&(vehicle_index, vehicle)| vehicle_index != own_index && vehicle.alive())
            .filter_map(|(vehicle_index, vehicle)| {
                let target = vehicle.shot_target(&self.world);
                let hit = target.collision.first_hit(&target.transforms, eye, to)?;
                Some((vehicle_index, hit, target.collision.hull_position))
            })
            .min_by(|(_, a, _), (_, b, _)| a.distance.total_cmp(&b.distance))

    }

    /// The `/route` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: what its bots' route is after it, else what is
    /// wrong.
    ///
    /// ```text
    ///   /route                 how many points it has
    ///   /route start           record its vehicle's way as it drives, see BotRoute::record
    ///   /route stop            no more
    ///   /route add             add the point under its gun marker
    ///   /route clear           no points, and no more recording
    /// ```
    fn route_command<'a>(&mut self, ctx: &Ctx<Self>, participant_index: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        match words.next() {
            None => {
                let count = self.route.points.len();
                return Ok(format!("{count} points on the route. /route start|stop|add|clear"));
            }
            Some("start") => {
                self.route.recorder_index = Some(self.participants[participant_index].vehicle_index);
            }
            Some("stop") => {
                self.route.recorder_index = None;
            }
            Some("add") => {
                let own_vehicle = self.participant_vehicle(ctx, participant_index)?;
                let driven = self.world.vehicle(own_vehicle.physics_id);
                let point = driven.turret.marked().ok_or("No point under your gun marker")?;
                self.route.points.push(point);
            }
            Some("clear") => {
                self.route = BotRoute::default();
            }
            Some(word) => {
                return Err(format!("Unknown route command: {word}, of start, stop, add, clear"));
            }
        }

        let route = &self.route;
        let recording = if route.recorder_index.is_some() { ", recording" } else { "" };
        info!(
            battle = %ctx.me(),
            points = route.points.len(),
            recording = route.recorder_index.is_some(),
            "Changed the bots' route",
        );
        Ok(format!("{} points on the route{recording}", route.points.len()))

    }

    /// The `/reload` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: how long its gun reloads after it, its shells
    /// fired not counted then, see `Gun::set_forced_reload`, else what is wrong.
    ///
    /// ```text
    ///   /reload                in FORCED_RELOAD if it didn't, else as long as it should
    ///   /reload on             in FORCED_RELOAD
    ///   /reload <seconds>      in this many seconds
    ///   /reload off            as long as it should
    /// ```
    fn reload_command<'a>(&mut self, ctx: &Ctx<Self>, participant_index: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        let now = ctx.game_time();
        let mut vehicle = self.participant_vehicle(ctx, participant_index)?;
        let time = match words.next() {
            None if vehicle.gun.forced_reload().is_some() => {
                None
            }
            None |
            Some("on") => {
                Some(FORCED_RELOAD)
            }
            Some("off") => {
                None
            }
            Some(word) => {
                let seconds = word.parse::<f32>()
                    .ok()
                    .filter(|&seconds| seconds >= 0.0)
                    .ok_or_else(|| format!("Not a reload time: {word} s, or on, off"))?;

                Some(seconds)
            }
        };

        vehicle.gun.set_forced_reload(now, time);
        info!(battle = %ctx.me(), entity_id = %vehicle.entity.entity_id(), forced_reload = ?time, "Changed the gun's reload");
        match time {
            Some(seconds) => Ok(format!("Reload: {seconds} s, shells not counted")),
            None => Ok("Reload: as long as it should".to_string()),
        }

    }

    /// The `/invincible` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: whether its vehicle is invincible after it, and
    /// the damage a hit deals it then, see `Vehicle::invincible`, else what is
    /// wrong.
    ///
    /// ```text
    ///   /invincible            no damage if it wasn't invincible, else no more
    ///   /invincible on         no damage
    ///   /invincible <n>        n a hit, never its last health point
    ///   /invincible off        as its shells deal
    /// ```
    fn invincible_command<'a>(&mut self, ctx: &Ctx<Self>, participant_index: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        let mut vehicle = self.participant_vehicle(ctx, participant_index)?;
        let invincible = match words.next() {
            None if vehicle.invincible.is_some() => {
                None
            }
            None |
            Some("on") => {
                Some(0)
            }
            Some("off") => {
                None
            }
            Some(word) => {
                let damage = word.parse::<i64>()
                    .ok()
                    .filter(|&damage| damage >= 0)
                    .ok_or_else(|| format!("Not a damage: {word}, or on, off"))?;

                Some(damage)
            }
        };

        vehicle.invincible = invincible;
        info!(battle = %ctx.me(), entity_id = %vehicle.entity.entity_id(), ?invincible, "Changed a vehicle's invincibility");
        match invincible {
            Some(damage) => Ok(format!("Invincible: {damage} damage a hit")),
            None => Ok("Invincible: off".to_string()),
        }

    }

    /// The `/boost` command of a participant, with the words after it, see
    /// [`Self::run_chat_command`]: what its vehicle's engine power, top speeds and
    /// traverse, how fast its hull turns, are multiplied by after it, see
    /// `Vehicle::set_mobility_factors`, else what is wrong.
    ///
    /// ```text
    ///   /boost                              the factors it has
    ///   /boost <power> <speed> <traverse>   these factors, its own at 1 1 1
    /// ```
    fn boost_command<'a>(
        &mut self,
        ctx: &mut Ctx<Self>,
        participant_index: usize,
        words: impl Iterator<Item = &'a str>,
    ) -> Result<String, String> {

        let mut vehicle = self.participant_vehicle(ctx, participant_index)?;
        let words = words.collect::<Vec<_>>();
        let factors = match words.as_slice() {
            [] => return Ok(boost_text(vehicle.mobility_factors())),
            [power, speed, traverse] => MobilityFactors {
                engine_power: mobility_factor(power)?,
                top_speed: mobility_factor(speed)?,
                traverse: mobility_factor(traverse)?,
            },
            _ => return Err("Usage: /boost <power> <speed> <traverse>, 1 1 1 as it comes".to_string()),
        };

        let driven = self.world.vehicle_mut(vehicle.physics_id);
        vehicle.set_mobility_factors(ctx, driven, factors);
        info!(battle = %ctx.me(), entity_id = %vehicle.entity.entity_id(), ?factors, "Boosted a vehicle");
        Ok(boost_text(factors))

    }

    /// The `/flip` command of a participant, see [`Self::run_chat_command`]: its
    /// vehicle back on its tracks where it lies, on its roof or its side say, see
    /// `Hull::set_upright`, else what is wrong.
    fn flip_command(&mut self, ctx: &Ctx<Self>, participant_index: usize) -> Result<String, String> {

        let vehicle = self.participant_vehicle(ctx, participant_index)?;
        if !vehicle.alive() {
            return Err("Cannot flip a destroyed vehicle".to_string());
        }

        let hull = &mut self.world.vehicle_mut(vehicle.physics_id).hull;
        hull.set_upright();
        info!(
            battle = %ctx.me(),
            entity_id = %vehicle.entity.entity_id(),
            "Flipped a vehicle back on its tracks, at {:?}",
            hull.position,
        );
        Ok("Flipped back on its tracks".to_string())

    }

    /// The `/noclip` command of a participant, see [`Self::run_chat_command`]: its
    /// vehicle flying through everything if it wasn't, forward and back along where its
    /// gun aims, see `Vehicle::fly`, else falling under its weight again from where it
    /// is, see `Hull::set_noclip`; else what is wrong.
    fn noclip_command(&mut self, ctx: &Ctx<Self>, participant_index: usize) -> Result<String, String> {

        let vehicle = self.participant_vehicle(ctx, participant_index)?;
        if !vehicle.alive() {
            return Err("Cannot fly a destroyed vehicle".to_string());
        }

        let hull = &mut self.world.vehicle_mut(vehicle.physics_id).hull;
        let noclip = !hull.noclip;
        hull.set_noclip(noclip);
        info!(
            battle = %ctx.me(),
            entity_id = %vehicle.entity.entity_id(),
            noclip,
            "Changed a vehicle's noclip, at {:?}",
            hull.position,
        );
        if noclip {
            Ok("Noclip: on, flying where the gun aims".to_string())
        } else {
            Ok("Noclip: off".to_string())
        }

    }

    /// The vehicle of a participant, for its command, else what is wrong.
    fn participant_vehicle(&self, ctx: &Ctx<Self>, participant_index: usize) -> Result<EntityGuard<Vehicle>, String> {
        ctx.entity(self.vehicles[self.participants[participant_index].vehicle_index])
            .ok_or_else(|| NO_VEHICLE_TEXT.to_string())
    }

}

/// What a vehicle's `/boost` is, as told to its player.
fn boost_text(factors: MobilityFactors) -> String {
    format!(
        "Boost: engine power x{}, top speed x{}, traverse x{}",
        factors.engine_power,
        factors.top_speed,
        factors.traverse,
    )
}

/// The factor of a `/boost` word: a number above 0 up to
/// [`MAX_MOBILITY_FACTOR`], or what is wrong.
fn mobility_factor(word: &str) -> Result<f32, String> {
    word.parse::<f32>()
        .ok()
        .filter(|factor| factor.is_finite() && *factor > 0.0 && *factor <= MAX_MOBILITY_FACTOR)
        .ok_or_else(|| format!("Not a factor: {word}, above 0 up to {MAX_MOBILITY_FACTOR}"))
}

/// Set up a client's battle chat, as its avatar is told: its history, none.
pub fn init(ctx: &mut Ctx<Battle>, avatar: EntityRef<Avatar>) {
    let args = ChatArgs {
        strArg1: messenger::compressed_history(Vec::new()),
        ..ChatArgs::default()
    };
    ChatAction::new(INIT_BATTLE_CHAT, 0, args).send_to_avatar(ctx, avatar);
}

/// Show a client a message from the vehicle of the entity id `sender_id`, sent now, on this
/// channel.
pub fn message(
    ctx: &mut Ctx<Battle>,
    avatar: EntityRef<Avatar>,
    sender_id: EntityId,
    channel: BattleChannel,
    text: &str,
) {

    let sent = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());

    let args = ChatArgs {
        int32Arg1: channel as i32,
        int64Arg1: sender_id.0.into(),
        floatArg1: sent,
        strArg1: Bytes(text.as_bytes().to_vec()),
        ..ChatArgs::default()
    };

    ChatAction::new(ON_BATTLE_MESSAGE_BROADCAST, 0, args).send_to_avatar(ctx, avatar);

}

