//! The battles of the server: each in a space of its own, with two teams of its clients'
//! vehicles and bots, see [`BattleOptions`]: every vehicle the same, but who drives it,
//! see [`Driver`].
//!
//! A battle is a global, placed on the least loaded base app, see [`BattlePlacement`].
//! It gathers the clients the queue or a prebattle switched into it, waiting for
//! them to enter, see [`Gathering`], then is made with them all at once: their vehicles,
//! each one's own arena info, and the bots, on the teams its lineup says, see
//! [`Lineup`]. It counts down once they are all ready, done loading, and
//! goes on while any client is in it, a vehicle whose client left standing where it
//! stopped, until a team has no vehicle left alive or its time is up. Over, it tells its
//! clients who won, then is done with them a little later: they go back to their garage,
//! see [`period`].
//!
//! A battle holds all it needs, and only tells its clients what happens through the app
//! it is given, so that an app may run several, a thread of its own each, say. The base
//! app only finds a client's battle, see [`crate::base`].
//!
//! ```text
//!   (here)       a battle: made, its tick, its shells landing, its clients' calls
//!   lineup       who fights it, on which team
//!   placement    what it is hosted from, as a global placed on a base app
//!   arena        its kind as the client knows it: random or training
//!   participant  a client in it: its avatar, its vehicle, what it sees
//!   spotting     what each team spots of the other's vehicles
//!   period       waiting, counting down, fighting
//!   vehicle      a vehicle of it, a player's or a bot's: shown, its gun, damaged
//!   rocket       a vehicle's rocket boosters: deployed, lit, burning, reloading
//!   nitro        a vehicle's liquid fuel boosters: lit, put out, refilling
//!   scanner      a vehicle's infrared scanner: deployed, scanning, cooling down
//!   designator   a vehicle's laser target designator: deployed, on, cooling down
//!   team_info    each team's info entity, and its designators' markers
//!   bot          the server driving a vehicle as a dev orders it: where, at what
//!   shell        its shells in flight, and their tracers
//!   hit          what a shell does to a vehicle, as the clients are told
//!   area         what broke of its destructibles, by chunk
//!   spawn        where its vehicles start
//!   chat         its clients' messages, and the server's commands
//! ```

mod participant;
mod lineup;
mod placement;
mod arena;
mod spotting;
mod period;
mod vehicle;
mod rocket;
mod nitro;
mod scanner;
mod designator;
mod team_info;
mod fury;
mod bot;
mod shell;
mod hit;
mod efficiency;
mod area;
mod spawn;
mod chat;
mod team;

use std::time::{Duration, Instant};
use std::sync::Arc;
use std::io;

use glam::{Vec2, Vec3, Vec3Swizzles, Vec4};
use tracing::{debug, info, warn};
use clap::ValueEnum;

use wgtk::app::base::{self, CellPlayerInit, ClientKey, EntityInit, Interest, SpaceKey, Visibility};
use wgtk::app::entity::{AnyEntity, Audience, EntityId, EntityKey};
use wgtk::space::Space;

use crate::base::{
    avatar_cell_data, VehicleLoadout, VehicleSettingCode, EXPLOSION_STEP, GROUND_EFFECT_MATERIAL, NO_PREFAB_EFFECTS,
    TICK,
};
use crate::base::ballistics::shot::{Shot, ShotLanding, ShotObstacles, ShotTarget, DEBUG_SHOT_SECONDS};
use crate::base::physics::{ground_at, MovementFlags, Vehicle, VehicleId, World};
use crate::base::debug::{self, DebugChannel, DebugChannels, DebugFrame};
use crate::game::collision::{VehicleIntersection, VehiclePart};
use crate::base::ballistics::ricochet::{self, GroundMaterial};
use crate::base::messenger::{self, BattleChannel, ChatAction};
use crate::base::ballistics::impact::{self, ShellOutcome};
use crate::base::ballistics::dual::DualGunChargerAction;
use crate::base::ballistics::history::ShotTargetHistory;
use crate::game::item_def::{ShellKind, VehicleDef};
use crate::game::arena_def::ArenaGameplay;
use crate::base::garage::player::Player;
use crate::base::map::{Map, MapId};
use crate::game::schema;

use bot::{Bot, BotAlly, BotFire, BotFireMode, BotRoute, BotSpot, BotTravel};
use vehicle::{hold_gun, BattleVehicle, Driver, MobilityFactors};
use hit::{ShellHit, ShellHitResult, VehicleHitFlags};
use area::{explosion_obstacle, DestructibleAreas};
pub use arena::{ArenaBonusType, ArenaGuiType};
use shell::{show_shot, show_tracer, Shells};
pub use lineup::{Lineup, LineupBot};
pub use placement::{BattlePlacement, PlacedBot, PlacedLineup};
use spawn::{TeamSpawn, TeamStart};
use participant::Participant;
use team_info::TeamInfos;
use period::ArenaPeriod;
use spotting::Spotting;
pub use team::Team;



/// The scale of the packed horizontal offsets in position updates, as captured: we only
/// send detailed ones.
const PACKED_XZ_SCALE: f32 = 0.007644442;

/// The farthest a vehicle spots others, in metres on the ground plane, whatever its own
/// view range: `VISIBILITY.MAX_RADIUS`. A bot fires at those it sees itself as far.
pub const VIEW_RANGE: f32 = 445.0;

/// How long a battle waits for the clients switched into it to enter before it is made
/// with those that did. Our choice: a client logs in again within a second or two.
const GATHER_WAIT: Duration = Duration::from_secs(20);

/// How far past the point under a participant's gun marker its gun's line goes to find
/// the vehicle there, in metres, see [`Battle::marked_spot`]: the client gives a point
/// on its surface.
const MARKED_DEPTH: f32 = 2.0;

/// How many updates late BigWorld's avatar filter shows the vehicles, see
/// [`CLIENT_VIEW_DELAY`]: its `s_latencyFrames_`.
const AVATAR_FILTER_UPDATES: f32 = 2.0;
/// The least BigWorld's avatar filter shows the vehicles late by, in seconds, see
/// [`CLIENT_VIEW_DELAY`]: its `s_latencyMinimum_`.
const AVATAR_FILTER_MINIMUM: f32 = 0.1;
/// How long after the vehicles move a client shows them moved, besides its round trip, in
/// seconds, see [`view_delay`]: as long as BigWorld's avatar filter blends their moves
/// over, [`AVATAR_FILTER_UPDATES`] of our ticks, at least [`AVATAR_FILTER_MINIMUM`]. At
/// 10 Hz, the real server takes a client's relative aim from where its vehicle was
/// 0.22 s before, as captured, its round trip a few hundredths of a second.
const CLIENT_VIEW_DELAY: f32 = f32::max(AVATAR_FILTER_UPDATES * TICK.as_secs_f32(), AVATAR_FILTER_MINIMUM);

/// How a shell's hit on a vehicle is drawn to be debugged, in [`DebugChannel::Shells`],
/// see [`debug_hit`]: a text this many metres above where it hit, white.
const DEBUG_HIT_RISE: f32 = 1.0;
const DEBUG_HIT_TEXT: Vec4 = Vec4::new(255.0, 255.0, 255.0, 255.0);

/// How long a gun reloads after `/reload` without a time, in seconds, see
/// [`Battle::reload_command`]. The user's choice.
const FORCED_RELOAD: f32 = 0.1;

/// The most `/power` and `/speed` multiply a vehicle's engine power and top speeds by,
/// see [`Battle::boost_command`]. The user's choice.
const MAX_MOBILITY_FACTOR: f32 = 100.0;
/// What `/help` tells a participant, a line each: the commands of the battle's chat,
/// see [`Battle::command`].
const COMMANDS_HELP: [&str; 10] = [
    "Commands:",
    "/help: this list",
    "/debug [<channel>...|off]: draw what the server computes",
    "/bot <who> <order>: order bots (goto, follow, speed, fire, shell, stop, start, clear)",
    "/route [start|stop|add|clear]: the route bots follow",
    "/reload [<s>|on|off]: reload this fast, shells not counted",
    "/invincible [<n>|on|off]: take no damage, or n a hit",
    "/boost [<power> <speed> <traverse>]: multiply engine, top speeds and traverse",
    "/flip: back on your tracks",
    "/noclip: fly through everything, or fall again",
];


/// A battle, with its clients, see the module's documentation.
#[derive(Debug)]
pub struct Battle {
    /// Its id, which its clients are switched into it with.
    id: u32,
    /// The app's space it is in, its entities' and its clients' cells'.
    space: SpaceKey,
    /// The app's game time it was made at, in seconds, see [`base::App::game_time`], and
    /// when: the battle's clock, its clients' server time, see [`Self::game_time`].
    started: f64,
    clock: Instant,
    /// Its clients, each driving one of its vehicles.
    participants: Vec<Participant>,
    /// Its period: waiting for its clients, counting down, fighting or over, see
    /// [`ArenaPeriod::next`].
    period: ArenaPeriod,
    /// Its vehicles, its clients' first, then the bots on either side: their index here
    /// is their `vehiclesInfo` entry's.
    vehicles: Vec<BattleVehicle>,
    /// The world its vehicles move in, on its map's space: their hulls and turrets, and
    /// what broke of the map.
    world: World,
    /// What each team spots of the other's vehicles, which its clients see.
    spotting: Spotting,
    /// The route its bots follow, which its devs trace with `/route`.
    route: BotRoute,
    /// The shells in flight, until they land.
    shells: Shells,
    /// The destructibles' entities of its map's chunks, telling the clients what broke.
    areas: DestructibleAreas,
    /// Each team's info entity, which only its clients know, with its laser target
    /// designators' markers.
    team_infos: TeamInfos,
    /// What it draws in its clients' world to be debugged, if its options say so.
    debug: Option<DebugFrame>,
    /// Its vehicles as they were on its last ticks, which shells fly against as their
    /// shooters saw them, and clients aim from.
    history: ShotTargetHistory,
    /// Whether a client has its vehicle: it runs from then on.
    running: bool,
    /// Whether its guns are loaded as it starts fighting, instead of reloading whole from
    /// then, see [`Self::start_fighting`].
    start_loaded: bool,
    /// Its bonus type, as its clients know it: whether it has all-chat say.
    bonus_type: ArenaBonusType,
}

/// How big a battle's teams are, and what it draws to be debugged, as the server is
/// launched with.
#[derive(Debug, Clone)]
pub struct BattleOptions {
    /// How many vehicles each team has, its clients' then bots.
    pub team_size: u32,
    /// Whether its clients fill the first team, the second only once it is full, instead
    /// of going on either team in turn.
    pub same_team: bool,
    /// The vehicles bots drive, each the next, round: the first client's own when none.
    pub bot_vehicle_defs: Vec<VehicleDef>,
    /// What it draws to be debugged in its clients' world as it starts, see
    /// [`DebugFrame`]: its clients' `/debug` changes it, see [`Battle::command`].
    pub debug_draw: DebugChannels,
    /// How far in front of the first team the second starts, if not at its spawn.
    pub enemy_distance: Option<f32>,
    /// Where the first team starts, if not at its spawn, and its yaw in radians.
    pub spawn: Option<(Vec2, f32)>,
    /// Whether its guns are loaded as it starts fighting, instead of reloading whole from
    /// then.
    pub start_loaded: bool,
}

/// What a battle is made of, its clients aside.
#[derive(Debug)]
pub struct BattleSetup<'a> {
    /// Its map: its bounds, its bases and spawn points, its spawn slots.
    pub map: &'a Map,
    /// The map's space, which its vehicles move in: its terrain and static models.
    pub space: Arc<Space>,
    /// How big its teams are, and what it draws to be debugged.
    pub options: BattleOptions,
    /// The vehicle bots drive when the options give none: the first client's.
    pub own_def: Option<VehicleDef>,
    /// Who fights it besides its clients, and on which team.
    pub lineup: Lineup,
    /// Its bonus type, as its clients know it.
    pub bonus_type: ArenaBonusType,
}

/// A client entering a battle, with its avatar.
#[derive(Debug)]
pub struct Arrival {
    /// The client, connected again to this base app for the battle.
    pub client: ClientKey,
    /// Its avatar, created for it as it entered, base side only until the battle is made.
    pub avatar: EntityKey<schema::Avatar>,
    /// Who plays it: the name and id the others see.
    pub player: Player,
    /// The vehicle it goes to battle with.
    pub loadout: VehicleLoadout,
}

/// A battle waiting for its clients to enter before it is made, as the base app gathers
/// them, see [`crate::base`].
#[derive(Debug)]
pub struct Gathering {
    /// How many clients were switched into it.
    pub expected: usize,
    /// Those that entered so far, in the order they did.
    pub arrivals: Vec<Arrival>,
    /// Its map among the base app's.
    pub map: MapId,
    /// The gameplay it is of, its map's space loaded for it.
    pub gameplay: ArenaGameplay,
    /// Who fights it besides its clients, and on which team.
    pub lineup: Lineup,
    /// Its bonus type, as its clients know it.
    pub bonus_type: ArenaBonusType,
    /// How its clients show it.
    pub gui_type: ArenaGuiType,
    /// When it started gathering, which [`GATHER_WAIT`] counts from.
    since: Instant,
}

impl Gathering {

    /// A battle's gathering, for this many clients switched into it, on this map of the
    /// base app's, of this gameplay, with this lineup, of these bonus and
    /// GUI types.
    pub fn new(
        expected: usize,
        map: MapId,
        gameplay: ArenaGameplay,
        lineup: Lineup,
        bonus_type: ArenaBonusType,
        gui_type: ArenaGuiType,
    ) -> Self {
        Self {
            expected,
            arrivals: Vec::new(),
            map,
            gameplay,
            lineup,
            bonus_type,
            gui_type,
            since: Instant::now(),
        }
    }

    /// Whether the battle is made now, once its map's space is no longer loading: all its
    /// clients entered, or those that did after [`GATHER_WAIT`].
    pub fn due(&self, space_loading: bool) -> bool {
        !space_loading && (self.arrivals.len() >= self.expected || self.since.elapsed() >= GATHER_WAIT)
    }

}

impl Battle {

    /// A battle in its own space, with its map, made for these clients entering it with
    /// their avatars: their vehicles, on either team in turn, or on the first until full
    /// if its options say so, in rows from their team's
    /// start, their avatars' cell sides on them, then the bots filling each team, and each
    /// client's arena info entity, which each client gets in that order. Each sees its
    /// allies and the enemies its team spots, see [`Participant::spot`].
    pub fn new(app: &mut base::App, setup: BattleSetup, space: SpaceKey, id: u32, arrivals: Vec<Arrival>) -> io::Result<Self> {

        let terrain = &setup.space.terrain;
        let mut world = World::new(setup.space.clone(), Some(setup.map.def().bounds));

        // The clients' vehicles, on their team by the lineup, on their team's spawn slots
        // by class: the first team's in rows where the options
        // spawn it, from where its first vehicle stands then, the second's in rows in
        // front of the first team's first vehicle if the options say so, which comes
        // first.
        let first_spawn = match setup.options.spawn {
            Some((at, yaw)) => TeamSpawn::rows(TeamStart::at(at, yaw, terrain)),
            None => TeamSpawn::team(setup.map, terrain, Team::One),
        };
        let mut spawns = [first_spawn, TeamSpawn::team(setup.map, terrain, Team::Two)];
        let mut team_sizes = [0; 2];
        let mut vehicles = Vec::new();
        for (index, arrival) in arrivals.iter().enumerate() {

            let team = setup.lineup.team(index, arrival.player.id, &setup.options);
            let side = team.index();
            let at = spawns[side].next_start(arrival.loadout.class, terrain);
            let info_index = vehicles.len() as u32;
            let vehicle = BattleVehicle::player(app, &mut world, arrival.client, arrival.avatar, space, &arrival.loadout, arrival.player.clone(), team, at, info_index)?;

            if team_sizes[side] == 0 {
                let hull = &world.vehicle(vehicle.id).hull;
                let settled = TeamStart {
                    position: hull.position,
                    direction: hull.direction(),
                };
                spawns[side].first_settled(settled);
                if let Some(distance) = setup.options.enemy_distance.filter(|_| side == 0) {
                    spawns[1] = TeamSpawn::rows(settled.facing(distance, terrain));
                }
            }

            team_sizes[side] += 1;
            vehicles.push(vehicle);

        }

        for (vehicle, arrival) in vehicles.iter().zip(&arrivals) {
            let hull = &world.vehicle(vehicle.id).hull;
            app.create_cell_player(arrival.avatar, space, CellPlayerInit {
                vehicle_id: vehicle.entity.id(),
                position: hull.position,
                direction: hull.direction(),
                packed_xz_scale: PACKED_XZ_SCALE,
                data: avatar_cell_data(vehicle.team, vehicle.entity.id()),
                components_data: schema::AvatarComponentsData::default(),
            })?;
            app.set_interest(arrival.client, Interest::Manual)?;
        }

        // The lineup's bots, on their team's next spawn slots after its clients.
        let own = setup.own_def.as_ref()
            .zip(arrivals.first())
            .map(|(own_def, first)| (own_def, first.loadout.descr.as_slice()));
        let bots = setup.lineup.into_bots(team_sizes, &setup.options, own);
        for (index, lineup_bot) in bots.into_iter().enumerate() {
            let at = spawns[lineup_bot.team.index()].next_start(lineup_bot.vehicle_def.class, terrain);
            let info_index = vehicles.len() as u32;
            let bot = BattleVehicle::bot(
                app,
                &mut world,
                space,
                &lineup_bot.vehicle_def,
                &lineup_bot.vehicle_descr,
                lineup_bot.team,
                lineup_bot.name,
                at,
                info_index,
                index as i32,
            )?;
            info!(battle = id, entity_id = %bot.entity.id(), team = ?lineup_bot.team, "Added a bot to the arena: {}, {}", bot.info.name, lineup_bot.vehicle_def.name);
            vehicles.push(bot);
        }

        // Each team's info entity, its own clients' only, with the markers of its laser
        // target designators, for a team that has some.
        let designated = Team::ALL.map(|team| {
            vehicles.iter().any(|vehicle| vehicle.team == team && vehicle.has_designator())
        });
        let team_infos = TeamInfos::new(app, space, designated)?;

        // Each client's arena info entity, its own only, created right away as entities
        // without an alias are, with the vehicles, and its team's.
        let mut participants = Vec::with_capacity(arrivals.len());
        for (index, arrival) in arrivals.into_iter().enumerate() {
            let info = app.create_entity::<schema::AvatarInfo>(space, EntityInit {
                controlled_by: Some(arrival.avatar.any()),
                visibility: Visibility::Interest,
                ..EntityInit::default()
            })?;
            let mut entity = app.entity(info)?;
            entity.set_avatarID(arrival.avatar.id())?;
            let mut vehicles_info = entity.add_component::<schema::AvatarVehiclesInfo>(Audience::AllClients)?;
            vehicles_info.set_vehiclesInfo(vehicles.iter().map(|vehicle| vehicle.info.clone()).collect())?;
            let vehicles_info = vehicles_info.key();
            info!(battle = id, client = %arrival.client, entity_id = %info.id(), "Created the arena info");
            team_infos.show(app, arrival.client, vehicles[index].team)?;
            participants.push(Participant::new(
                arrival.client,
                arrival.avatar,
                arrival.loadout,
                index,
                vehicles_info,
                vehicles.len(),
                arrival.player.dev,
            ));
        }

        let areas = DestructibleAreas::new(app, space, &world.space().statics)?;
        info!(battle = id, chunks = areas.len(), "Created the destructibles' areas");
        
        let center = (setup.map.def().bounds.0 + setup.map.def().bounds.1) / 2.0;
        let debug = DebugFrame::new(app, space, Vec3::new(center.x, 0.0, center.y), setup.options.debug_draw)?;

        Ok(Self {
            id,
            space,
            started: f64::from(app.game_time()) * TICK.as_secs_f64(),
            clock: Instant::now(),
            participants,
            period: ArenaPeriod::new(),
            spotting: Spotting::new(vehicles.len()),
            route: BotRoute::default(),
            vehicles,
            world,
            shells: Shells::default(),
            areas,
            team_infos,
            debug: Some(debug),
            history: ShotTargetHistory::default(),
            running: false,
            start_loaded: setup.options.start_loaded,
            bonus_type: setup.bonus_type,
        })

    }

    /// The space it is in.
    pub fn space(&self) -> SpaceKey {
        self.space
    }

    /// Whether no client is left in it.
    pub fn is_empty(&self) -> bool {
        self.participants.is_empty()
    }

    /// Whether it has been over long enough for its clients to go back to their garage,
    /// see [`ArenaPeriod::done`].
    pub fn is_done(&self) -> bool {
        self.period.done()
    }

    /// Its clients.
    pub fn clients(&self) -> impl Iterator<Item = ClientKey> + '_ {
        self.participants.iter().map(|participant| participant.client)
    }

    /// Tell one of its clients a message of the server, on [`Self::server_channel`].
    pub fn tell_server_message(&self, app: &mut base::App, client: ClientKey, text: &str) -> io::Result<()> {
        let Some(participant) = self.participants.iter().find(|participant| participant.client == client) else {
            return Ok(());
        };
        ChatAction::battle_server_message(self.server_channel(), text, false).send_to_avatar(app, participant.avatar)
    }

    /// The channel it tells its clients the server's messages on: all-chat if it has it,
    /// else their team's. The client drops a message on a channel it turned off: all-chat
    /// in a battle without it, the team's of a player alone on its team.
    fn server_channel(&self) -> BattleChannel {
        if self.bonus_type.has_common_chat() { BattleChannel::Common } else { BattleChannel::Team }
    }

    /// Its winner once a team has no vehicle left alive: the other team, or nobody, a
    /// draw, if neither has. A draw too once none of its clients' vehicles is alive, only
    /// bots left to fight.
    fn exterminated(&self) -> Option<Option<Team>> {
        let [first, second] = Team::ALL.map(|team| self.vehicles.iter().any(|vehicle| vehicle.team == team && vehicle.alive()));
        let players_alive = self.participants
            .iter()
            .any(|participant| self.vehicles[participant.vehicle].alive());
        if !players_alive {
            Some(None)
        } else if first && second {
            None
        } else if first {
            Some(Some(Team::One))
        } else if second {
            Some(Some(Team::Two))
        } else {
            Some(None)
        }
    }

    /// Its game time, in seconds: the app's, which its clients count their server time
    /// in, the times they are told being read against it.
    fn game_time(&self) -> f64 {
        self.started + self.clock.elapsed().as_secs_f64()
    }

    /// Its clients' avatars, which are shown what happens.
    fn avatars(&self) -> Vec<EntityKey<schema::Avatar>> {
        self.participants.iter().map(|participant| participant.avatar).collect()
    }

    /// The simulated vehicle a client drives.
    fn own_vehicle_mut(&mut self, client: ClientKey) -> Option<&mut Vehicle> {
        let id = self.vehicles[self.own(client)?].id;
        Some(self.world.vehicle_mut(id))
    }

    /// The index of the vehicle a client drives.
    fn own(&self, client: ClientKey) -> Option<usize> {
        self.participants.iter()
            .find(|participant| participant.client == client)
            .map(|participant| participant.vehicle)
    }

    /// The vehicles an explosion can reach, as they were at game time `seen`, see
    /// [`ShotTargetHistory::at`]: every one alive, its shooter's own too.
    fn explosion_targets(&self, seen: f64) -> Vec<ShotTarget> {

        let mut targets = Vec::new();
        self.history.at(seen, &mut targets);
        targets.retain(|target| {
            self.vehicles.iter().any(|vehicle| vehicle.entity.id() == target.entity_id && vehicle.alive())
        });
        targets

    }

    // -- Its clients --

    /// A client is ready, done loading: once all are, it counts down, see [`Self::tick`].
    /// One ready once it counted down already is told where it is.
    pub fn ready(&mut self, app: &mut base::App, client: ClientKey) -> io::Result<()> {
        let period = self.period;
        let Some(participant) = self.participants.iter_mut().find(|participant| participant.client == client) else { return Ok(()) };
        participant.ready = true;
        participant.show_period(app, period)?;
        chat::init(app, participant.avatar)
    }

    /// A client leaves it: its vehicle stops, and stands there, nobody driving it.
    pub fn leave(&mut self, client: ClientKey) {
        let Some(at) = self.participants.iter().position(|participant| participant.client == client) else { return };
        let participant = self.participants.remove(at);
        let vehicle = &mut self.vehicles[participant.vehicle];
        vehicle.driver = Driver::Nobody;
        self.world.vehicle_mut(vehicle.id).hull.flags = MovementFlags::empty();
        info!(battle = self.id, %client, left = self.participants.len(), "Left a battle");
    }

    /// An entity of it was created on a client: its own vehicle, the client drives it
    /// from there on, see [`BattleVehicle::enter`], and it runs.
    pub fn entity_entered(&mut self, app: &mut base::App, client: ClientKey, entity: EntityKey<AnyEntity>) -> io::Result<()> {
        debug!(battle = self.id, %client, %entity, "Created an entity on the client");
        let Some(participant) = self.participants.iter().find(|participant| participant.client == client) else { return Ok(()) };
        let own = &mut self.vehicles[participant.vehicle];
        if own.entity.any() != entity {
            return Ok(());
        }
        own.enter(app, &participant.loadout)?;
        self.running = true;
        Ok(())
    }

    /// A cell method of its avatar a client called.
    pub fn avatar_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::AvatarCell) {

        match call {
            schema::AvatarCell::VehicleShoot {} => {
                if let Err(e) = self.shoot(app, client) {
                    warn!(%client, "Failed to shoot: {e}");
                }
                return;
            }
            schema::AvatarCell::VehicleChangeSetting { code, value } => {
                if let Err(e) = self.change_setting(app, client, code, value) {
                    warn!(%client, "Failed to change setting {code} to {value}: {e}");
                }
                return;
            }
            schema::AvatarCell::AutoAim { target, .. } => {
                if let Err(e) = self.auto_aim(app, client, target) {
                    warn!(%client, "Failed to lock the auto-aim: {e}");
                }
                return;
            }
            schema::AvatarCell::SetDualGunCharger { action } => {
                if let Err(e) = self.charge_volley(app, client, action) {
                    warn!(%client, "Failed to charge the volley: {e}");
                }
                return;
            }
            schema::AvatarCell::SwitchViewPointOrBindToVehicle { .. } |
            schema::AvatarCell::BindToVehicle { .. } |
            schema::AvatarCell::MoveTo { .. } => {
                if let Err(e) = self.watch(app, client, call) {
                    warn!(%client, "Failed to switch the viewpoint: {e}");
                }
                return;
            }
            _ => {}
        }

        let Some(driven) = self.own_vehicle_mut(client) else {
            warn!(%client, "Ignored a cell method call without a vehicle: {call:?}");
            return;
        };

        match call {
            schema::AvatarCell::VehicleShoot {} |
            schema::AvatarCell::VehicleChangeSetting { .. } |
            schema::AvatarCell::AutoAim { .. } |
            schema::AvatarCell::SetDualGunCharger { .. } |
            schema::AvatarCell::SwitchViewPointOrBindToVehicle { .. } |
            schema::AvatarCell::BindToVehicle { .. } |
            schema::AvatarCell::MoveTo { .. } => unreachable!(),
            schema::AvatarCell::VehicleMoveWith { flags } => {
                info!(%client, "Changed the movement flags: {flags:#04x}");
                driven.hull.flags = MovementFlags::from_bits_retain(flags);
            }
            schema::AvatarCell::VehicleStopTrackingWithGun { yaw, pitch } => hold_gun(client, driven, yaw, pitch),
        }

    }

    /// Fire a client's gun, if loaded and the battle is on: the shell's tracer and the
    /// gun's effects, of its whole burst, then one shell fewer, the shell it loads next
    /// and the reload, once the burst's other shells are fired too, see [`Self::step`].
    /// Where the shell lands follows with [`Self::land`].
    fn shoot(&mut self, app: &mut base::App, client: ClientKey) -> io::Result<()> {

        let now = self.game_time();
        if !self.period.fighting() {
            debug!(%client, "Refused a shot: the battle is not on");
            return Ok(());
        }
        let Some(own) = self.own(client).filter(|&own| self.vehicles[own].alive()) else { return Ok(()) };
        let avatars = self.avatars();
        let own = &mut self.vehicles[own];
        let driven = self.world.vehicle(own.id);
        if !driven.turret.fires() {
            debug!(%client, "Refused a shot: its gun is locked or under water");
            return Ok(());
        }
        let Some(shot) = own.gun.fire(now, &driven.turret.gun_aim(&driven.hull)) else {
            debug!(%client, "Refused a shot: not loaded, or out of shells");
            return Ok(());
        };

        let mut shots = [shot];
        own.fired(app, self.id, self.world.vehicle_mut(own.id), &mut shots, now, true)?;
        for shot in shots {
            show_shot(app, &avatars, own.entity, &shot)?;
            self.shells.fly(now, own.entity.id(), shot);
        }
        Ok(())

    }

    /// A client charges its dual gun's volley, or stops charging it, as this
    /// `DUALGUN_CHARGER_ACTION_TYPE`, see
    /// [`DualGun::charge`](crate::base::ballistics::dual::DualGun::charge): told
    /// where its volley is, if it changed. The volley fires once charged, see
    /// [`Self::step`].
    fn charge_volley(&mut self, app: &mut base::App, client: ClientKey, action: u8) -> io::Result<()> {

        let now = self.game_time();
        let Some(action) = DualGunChargerAction::from_wire(action) else {
            warn!(%client, "Ignored a volley action: {action}");
            return Ok(());
        };
        if !self.period.fighting() {
            debug!(%client, "Refused a volley: the battle is not on");
            return Ok(());
        }

        let Some(own) = self.own(client).filter(|&own| self.vehicles[own].alive()) else { return Ok(()) };
        let own = &mut self.vehicles[own];
        let status = own.gun.charge_volley(now, action);
        info!(%client, ?action, "Received a volley's charge: {status:?}");
        match status {
            Some(status) => own.show_volley(app, status, now),
            None => Ok(()),
        }

    }

    /// A cell method of its vehicle's automatic gun a client called: its trigger held,
    /// while the battle is on and the vehicle alive, or let go, see
    /// [`AutoShootGun`](crate::base::ballistics::auto_shoot::AutoShootGun). It fires,
    /// and its clients are shown it, as the battle steps, see [`Self::step`].
    pub fn auto_shoot_call(&mut self, client: ClientKey, call: schema::AutoShootGunControllerCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let own = &mut self.vehicles[own];
        let alive = own.alive();
        let overheated = own.gun.heat().is_some_and(|heat| !heat.fires());
        let Some(auto_shoot) = own.gun.auto_shoot_mut() else {
            warn!(%client, "Ignored an automatic gun's call without one: {call:?}");
            return;
        };

        debug!(%client, "Received an automatic gun's call: {call:?}");
        match call {
            schema::AutoShootGunControllerCell::ActivateShooting {} => {
                if !fighting || !alive {
                    debug!(%client, "Refused an automatic gun's trigger: the battle is not on, or the vehicle is destroyed");
                } else if overheated {
                    debug!(%client, "Refused an automatic gun's trigger: the gun is overheated");
                } else {
                    auto_shoot.activate(now);
                }
            }
            schema::AutoShootGunControllerCell::DeactivateShooting {} => auto_shoot.release(),
        }

    }

    /// A cell method of its vehicle's rocket boosters a client called: they light, see
    /// [`Self::light_boosters`].
    pub fn rocket_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::RocketAccelerationControllerCell) {
        debug!(%client, "Received a rocket boosters' call: {call:?}");
        match call {
            schema::RocketAccelerationControllerCell::TryActivate {} => self.light_boosters(app, client),
        }
    }

    /// A cell method of its vehicle's staged jet boosters a client called: they light,
    /// see [`Self::light_boosters`].
    pub fn staged_rocket_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::StagedJetBoostersControllerCell) {
        debug!(%client, "Received a staged jet boosters' call: {call:?}");
        match call {
            schema::StagedJetBoostersControllerCell::TryActivate {} => self.light_boosters(app, client),
        }
    }

    /// Light a client's vehicle's rocket boosters, see [`BattleVehicle::light_boosters`].
    fn light_boosters(&mut self, app: &mut base::App, client: ClientKey) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];
        let driven = self.world.vehicle_mut(vehicle.id);

        if let Err(e) = vehicle.light_boosters(app, driven, client, now, fighting) {
            warn!(%client, "Failed to light the rocket boosters: {e}");
        }

    }

    /// A cell method of its vehicle's siege modes a client called, for one with a
    /// pillbox mode: its siege key pressed shortly or held switches them, see
    /// [`BattleVehicle::switch_pillbox_siege`].
    pub fn pillbox_siege_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::PillboxSiegeComponentCell) {

        let now = self.game_time();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];
        let driven = self.world.vehicle_mut(vehicle.id);

        debug!(%client, "Received a pillbox mode's call: {call:?}");
        let held = match call {
            schema::PillboxSiegeComponentCell::HandleShortKeyEvent {} => false,
            schema::PillboxSiegeComponentCell::HandleLongKeyEvent {} => true,
        };

        if let Err(e) = vehicle.switch_pillbox_siege(app, driven, client, now, held) {
            warn!(%client, "Failed to switch the pillbox mode: {e}");
        }

    }

    /// A cell method of its vehicle's liquid fuel boosters a client called: they light
    /// or go out, see [`BattleVehicle::switch_liquid_boosters`].
    pub fn nitro_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::RechargeableNitroControllerCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];
        let driven = self.world.vehicle_mut(vehicle.id);

        debug!(%client, "Received a liquid fuel boosters' call: {call:?}");
        let lit = match call {
            schema::RechargeableNitroControllerCell::TryActivate {} => true,
            schema::RechargeableNitroControllerCell::TryDeactivate {} => false,
        };

        if let Err(e) = vehicle.switch_liquid_boosters(app, driven, client, lit, now, fighting) {
            warn!(%client, "Failed to switch the liquid fuel boosters: {e}");
        }

    }

    /// A cell method of its vehicle's infrared scanner a client called: it switches on
    /// or off, see [`BattleVehicle::switch_scanner`].
    pub fn scanner_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::SightPointerComponentCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];
        let driven = self.world.vehicle_mut(vehicle.id);

        debug!(%client, "Received an infrared scanner's call: {call:?}");
        let on = match call {
            schema::SightPointerComponentCell::TryActivate {} => true,
            schema::SightPointerComponentCell::TryDeactivate {} => false,
        };

        if let Err(e) = vehicle.switch_scanner(app, driven, client, on, now, fighting) {
            warn!(%client, "Failed to switch the infrared scanner: {e}");
        }

    }

    /// A cell method of its vehicle's laser target designator a client called: it
    /// switches on, see [`BattleVehicle::switch_designator`].
    pub fn designator_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::TargetDesignatorControllerCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };

        debug!(%client, "Received a laser target designator's call: {call:?}");
        let schema::TargetDesignatorControllerCell::TryActivate {} = call;

        if let Err(e) = self.vehicles[own].switch_designator(app, client, now, fighting) {
            warn!(%client, "Failed to switch the laser target designator: {e}");
        }

    }

    /// A cell method of its vehicle's charge shot a client called: its shot starts
    /// heating up, see [`BattleVehicle::charge_shot`].
    pub fn charge_shot_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::ChargeShotComponentCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];

        debug!(%client, "Received a charge shot's call: {call:?}");
        let result = match call {
            schema::ChargeShotComponentCell::TryCharge {} => vehicle.charge_shot(app, now, fighting),
        };

        if let Err(e) = result {
            warn!(%client, "Failed to charge the shot: {e}");
        }

    }

    /// A cell method of its vehicle's gun's charge a client called: its limit is lifted
    /// or set again, see [`BattleVehicle::switch_overcharge`].
    pub fn propellant_gun_call(&mut self, client: ClientKey, call: schema::PropellantGunControllerCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };

        debug!(%client, "Received a gun charge's call: {call:?}");
        match call {
            schema::PropellantGunControllerCell::SwitchOvercharge {} => self.vehicles[own].switch_overcharge(now, fighting),
        }

    }

    /// A cell method of its vehicle's rocket launcher a client called: its rocket is
    /// launched, see [`Self::activate_secondary_gun`].
    pub fn rocket_launcher_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::AuxiliaryRocketLauncherComponentCell) {

        debug!(%client, "Received a rocket launcher's call: {call:?}");
        let result = match call {
            schema::AuxiliaryRocketLauncherComponentCell::TryActivate {} => self.activate_secondary_gun(app, client),
        };
        if let Err(e) = result {
            warn!(%client, "Failed to launch a rocket: {e}");
        }

    }

    /// A cell method of its vehicle's support weapon a client called: its burst is
    /// fired, see [`Self::activate_secondary_gun`].
    pub fn support_weapon_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::SupportWeaponComponentCell) {

        debug!(%client, "Received a support weapon's call: {call:?}");
        let result = match call {
            schema::SupportWeaponComponentCell::TryActivate {} => self.activate_secondary_gun(app, client),
        };
        if let Err(e) = result {
            warn!(%client, "Failed to fire the support weapon: {e}");
        }

    }

    /// Start a client's secondary gun's burst, if it is loaded and the battle is on, see
    /// [`Gun::activate_secondary`](crate::base::ballistics::gun::Gun::activate_secondary):
    /// its shells due now are fired at once, see [`BattleVehicle::fire_secondary_due`],
    /// each shown its tracer, the others as the battle steps. Where they land follows
    /// with [`Self::land`].
    fn activate_secondary_gun(&mut self, app: &mut base::App, client: ClientKey) -> io::Result<()> {

        let now = self.game_time();
        if !self.period.fighting() {
            debug!(%client, "Refused a secondary gun: the battle is not on");
            return Ok(());
        }
        let Some(own) = self.own(client).filter(|&own| self.vehicles[own].alive()) else { return Ok(()) };
        if !self.world.vehicle(self.vehicles[own].id).turret.fires() {
            debug!(%client, "Refused a secondary gun: its gun is locked or under water");
            return Ok(());
        }

        if !self.vehicles[own].gun.activate_secondary(now) {
            debug!(%client, "Refused a secondary gun: not loaded");
            return Ok(());
        }

        let avatars = self.avatars();
        let vehicle = &mut self.vehicles[own];
        for shot in vehicle.fire_secondary_due(app, self.id, self.world.vehicle(vehicle.id), now)? {
            show_tracer(app, &avatars, vehicle.entity.id(), &shot, false)?;
            self.shells.fly(now, vehicle.entity.id(), shot);
        }
        Ok(())

    }

    /// A cell method of its vehicle's surge a client called: a charge is spent hurrying
    /// its shell loading, see [`BattleVehicle::auto_reload_surge`].
    pub fn auto_reload_surge_call(&mut self, app: &mut base::App, client: ClientKey, call: schema::AutoreloaderSurgeControllerCell) {

        let now = self.game_time();
        let fighting = self.period.fighting();
        let Some(own) = self.own(client) else { return };
        let vehicle = &mut self.vehicles[own];

        debug!(%client, "Received a surge's call: {call:?}");
        let result = match call {
            schema::AutoreloaderSurgeControllerCell::Activate {} => vehicle.auto_reload_surge(app, now, fighting),
        };

        if let Err(e) = result {
            warn!(%client, "Failed to spend the surge's charge: {e}");
        }

    }

    /// A client changes one of its vehicle's settings, by its `VEHICLE_SETTING` code,
    /// see [`BattleVehicle::change_setting`], switches its siege mode, see
    /// [`BattleVehicle::switch_siege`], or its hull auto-rotation, see
    /// `Turret::hull_auto_rotate`.
    fn change_setting(&mut self, app: &mut base::App, client: ClientKey, code: u8, value: i32) -> io::Result<()> {

        let now = self.game_time();
        let Some(setting) = VehicleSettingCode::from_wire(code) else {
            debug!(%client, "Ignored a setting: {code} = {value}");
            return Ok(());
        };
        let Some(own) = self.own(client) else {
            warn!(%client, "Ignored a setting without a vehicle: {setting:?} = {value}");
            return Ok(());
        };

        let vehicle = &mut self.vehicles[own];
        match setting {
            VehicleSettingCode::SiegeMode => {
                let driven = self.world.vehicle_mut(vehicle.id);
                vehicle.switch_siege(app, driven, client, now, value != 0)
            }
            VehicleSettingCode::Autorotation => {
                self.world.vehicle_mut(vehicle.id).turret.hull_auto_rotate = value != 0;
                info!(%client, on = value != 0, "Switched the hull auto-rotation");
                Ok(())
            }
            VehicleSettingCode::CurrentShells |
            VehicleSettingCode::NextShells |
            VehicleSettingCode::ReloadPartialClip |
            VehicleSettingCode::ResetFullClip => vehicle.change_setting(app, client, now, setting, value),
        }

    }

    /// A client, its vehicle destroyed, watches another vehicle, see
    /// [`Participant::watch`], or its avatar follows one, see [`Participant::bind`], or
    /// its free camera, see [`Participant::move_to`]. Its viewpoints, none of which the
    /// battle has, it is refused.
    fn watch(&mut self, app: &mut base::App, client: ClientKey, call: schema::AvatarCell) -> io::Result<()> {

        let Some(participant) = self.participants.iter_mut().find(|participant| participant.client == client) else {
            return Ok(());
        };

        match call {
            schema::AvatarCell::SwitchViewPointOrBindToVehicle { is_viewpoint: true, id } => {
                info!(%client, viewpoint = id.0, "Refused to switch the viewpoint: no viewpoints");
                Ok(())
            }
            schema::AvatarCell::SwitchViewPointOrBindToVehicle { id, .. } => participant.watch(app, &self.vehicles, &self.world, id),
            schema::AvatarCell::BindToVehicle { vehicle } => participant.bind(app, &self.vehicles, &self.world, vehicle),
            schema::AvatarCell::MoveTo { position } => participant.move_to(app, &self.vehicles, position),
            _ => Ok(()),
        }

    }

    /// A client locks its auto-aim on a vehicle, or unlocks it, see
    /// [`Participant::auto_aim`].
    fn auto_aim(&mut self, app: &mut base::App, client: ClientKey, target: EntityId) -> io::Result<()> {
        let Some(participant) = self.participants.iter_mut().find(|participant| participant.client == client) else {
            return Ok(());
        };
        participant.auto_aim(app, &self.vehicles, target)
    }

    /// A cell method of its vehicle a client called. Its gun tracks a point given from
    /// where the client shows its vehicle, which is where it was [`view_delay`] ago, see
    /// [`ShotTargetHistory::position_at`].
    pub fn vehicle_call(&mut self, app: &base::App, client: ClientKey, call: schema::VehicleCell) {

        let now = self.game_time();
        let Some(own) = self.own(client) else {
            warn!(%client, "Ignored a cell method call without a vehicle: {call:?}");
            return;
        };
        let id = self.vehicles[own].id;
        let entity_id = self.vehicles[own].entity.id();

        match call {
            schema::VehicleCell::TrackRelativePointWithGun { point } => {
                let delay = view_delay(app, client);
                let seen = self.history.position_at(entity_id, VehiclePart::Chassis, now - f64::from(delay));
                let driven = self.world.vehicle_mut(id);
                let seen = seen.unwrap_or(driven.hull.position);
                debug!(%client, delay, "Tracked a point with the gun: {point:?}, from {seen:?}, now at {:?}", driven.hull.position);
                driven.turret.track(seen + point);
            }
            schema::VehicleCell::StopTrackingWithGun { yaw, pitch } => hold_gun(client, self.world.vehicle_mut(id), yaw, pitch),
        }

    }

    // -- Its chat --

    /// A chat action of a client, see the `chat` module: its battle chat set up again, or
    /// a message, to its team or to all, shown to each it is for, or a command to the
    /// server, a line starting with `/`, see [`Self::command`], its request answered.
    pub fn chat(
        &mut self,
        app: &mut base::App,
        client: ClientKey,
        action_id: i16,
        request_id: u16,
        args: schema::ChatArgs,
    ) -> io::Result<()> {

        let Some(from) = self.participants.iter().position(|participant| participant.client == client) else {
            return Ok(());
        };
        let avatar = self.participants[from].avatar;

        match action_id {
            messenger::REINIT_BATTLE_CHAT => chat::init(app, avatar),
            messenger::BROADCAST_BATTLE_MESSAGE => {

                let text = String::from_utf8_lossy(&args.strArg1.0);
                let channel = BattleChannel::from_wire(args.int32Arg1);
                match text.strip_prefix('/') {
                    Some(line) => self.command(app, from, line)?,
                    None => self.broadcast(app, from, &text, channel)?,
                }

                ChatAction::answer(request_id, action_id).send_to_avatar(app, avatar)

            }
            _ => {
                debug!(battle = self.id, %client, action_id, ?args, "Ignored a chat action");
                Ok(())
            }
        }

    }

    /// Show a participant's message on this channel, to its team or to all, as from its
    /// vehicle.
    fn broadcast(&self, app: &mut base::App, from: usize, text: &str, channel: BattleChannel) -> io::Result<()> {

        let sender = &self.vehicles[self.participants[from].vehicle];
        info!(battle = self.id, entity_id = %sender.entity.id(), ?channel, "Sent a chat message: {text}");

        let shown = self.participants.iter()
            .filter(|participant| channel == BattleChannel::Common || self.vehicles[participant.vehicle].team == sender.team);
        for participant in shown {
            chat::message(app, participant.avatar, sender.entity.id(), channel, text)?;
        }
        Ok(())

    }

    /// A participant's command to the server, its chat line after its `/`, answered to it
    /// alone on [`Self::server_channel`], as a message of the server, see
    /// `ChatAction::battle_server_message`:
    ///
    /// ```text
    ///   /help                  the commands, see `COMMANDS_HELP`
    ///   /debug                 the debug drawing's channels, see `debug_command`
    ///   /debug <channel>...    each of these channels drawn if it wasn't, else no more
    ///   /debug off             none drawn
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
    fn command(&mut self, app: &mut base::App, from: usize, line: &str) -> io::Result<()> {

        let mut words = line.split_whitespace();
        let reply = match words.next() {
            Some("help") => Ok(COMMANDS_HELP.join("\n")),
            Some("debug") => self.debug_command(from, words),
            Some("bot") => self.bot_command(from, words),
            Some("route") => self.route_command(from, words),
            Some("reload") => self.reload_command(from, words),
            Some("invincible") => self.invincible_command(from, words),
            Some("boost") => self.boost_command(app, from, words),
            Some("flip") => self.flip_command(from),
            Some("noclip") => self.noclip_command(from),
            Some(name) => Err(format!("Unknown command: /{name}, see /help")),
            None => Err("No command after /, see /help".to_string()),
        };

        let avatar = self.participants[from].avatar;
        let channel = self.server_channel();
        let message = match reply {
            Ok(text) => ChatAction::battle_server_message(channel, &text, false),
            Err(text) => ChatAction::battle_server_message(channel, &text, true),
        };

        message.send_to_avatar(app, avatar)

    }

    /// The `/debug` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: the channels drawn after it, of all, else what
    /// is wrong. None changes if one of its words is no channel.
    fn debug_command<'a>(&mut self, from: usize, words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /debug".to_string());
        }
        let Some(frame) = &mut self.debug else {
            return Err("No debug drawing in this battle".to_string());
        };

        let mut channels = frame.channels();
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

        frame.set_channels(channels);
        info!(battle = self.id, %channels, "Changed the debug drawing's channels");
        Ok(format!("Debug drawing: {channels}, of {}", DebugChannels::all()))

    }

    /// The `/bot` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: the orders of the bots it names after it, else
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
    fn bot_command<'a>(&mut self, from: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /bot".to_string());
        }
        let Some(who) = words.next() else {
            return Err(
                "/bot <number|aimed|all|allies|enemies> <goto [here] [km/h]|follow [loop] [km/h]|\
                speed <km/h|off>|fire [once|hold|off] [aimed|ground|me|<number>]|shell <n>|stop|start|clear>"
                    .to_string(),
            );
        };
        let bots = self.bots_named(from, who)?;
        let order = words.next().ok_or("No order after the bots")?;
        let now = self.game_time();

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

                let driven = self.world.vehicle(self.vehicles[self.participants[from].vehicle].id);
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
                        None | Some("loop") => BotTravel::Follow {
                            points: self.route.points.clone(),
                            next: 0,
                            looped: option.is_some(),
                        },
                        Some(word) => return Err(format!("Unknown follow option: {word}, of loop")),
                    }
                };

                for &index in &bots {
                    if let Some(bot) = self.vehicles[index].as_bot_mut() {
                        bot.set_travel(Some(travel.clone()));
                        if speed.is_some() {
                            bot.set_speed(speed);
                        }
                    }
                }

            }
            "speed" => {
                let speed = match words.next() {
                    Some("off") => None,
                    Some(word) => {
                        let kmh = word.parse::<f32>()
                            .ok()
                            .filter(|&kmh| kmh > 0.0)
                            .ok_or_else(|| format!("Not a speed: {word} km/h"))?;
                        Some(kmh / 3.6)
                    }
                    None => return Err("No speed after speed: km/h, or off".to_string()),
                };
                for &index in &bots {
                    if let Some(bot) = self.vehicles[index].as_bot_mut() {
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
                    Some(mode) => Some(BotFire::new(self.fire_spot(from, target)?, mode)),
                    None => None,
                };
                for &index in &bots {
                    let vehicle = &mut self.vehicles[index];
                    let own = fire.is_some_and(|fire| fire.spot.vehicle() == Some(vehicle.id));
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
                for &index in &bots {
                    let vehicle = &mut self.vehicles[index];
                    let Some((def, _)) = vehicle.gun.ammo.get(number - 1) else {
                        return Err(format!("No shell {number}: {} has {}", vehicle.info.name, vehicle.gun.ammo.len()));
                    };
                    let compact_descr = def.compact_descr.to_int();
                    vehicle.gun.change_loaded(now, compact_descr);
                }
            }
            "stop" | "start" => {
                for &index in &bots {
                    if let Some(bot) = self.vehicles[index].as_bot_mut() {
                        bot.set_stopped(order == "stop");
                    }
                }
            }
            "clear" => {
                for &index in &bots {
                    if let Some(bot) = self.vehicles[index].as_bot_mut() {
                        *bot = Bot::default();
                    }
                }
            }
            _ => return Err(format!("Unknown bot order: {order}, of goto, follow, speed, fire, shell, stop, start, clear")),
        }

        let orders: Vec<_> = bots.iter()
            .map(|&index| {
                let vehicle = &self.vehicles[index];
                let orders = vehicle.as_bot().map(|bot| bot.to_string()).unwrap_or_default();
                format!("{}: {orders}", vehicle.info.name)
            })
            .collect();
        info!(battle = self.id, order, bots = bots.len(), "Ordered bots");
        Ok(orders.join("; "))

    }

    /// The indices of the bots alive `who` names, for the `from`th participant, see
    /// [`Self::bot_command`]: by its number in the players' list, `Bot <number>`, the one
    /// under its gun marker, see [`Self::marked_spot`], all, its team's or the other's.
    fn bots_named(&self, from: usize, who: &str) -> Result<Vec<usize>, String> {

        let team = self.vehicles[self.participants[from].vehicle].team;
        let aimed = match who {
            "aimed" => {
                let (index, _, _) = self.marked_spot(from).ok_or("No vehicle under your gun marker")?;
                Some(index)
            }
            _ => None,
        };
        let name = match who {
            "aimed" | "all" | "allies" | "enemies" => None,
            number => {
                let number = number.parse::<u32>()
                    .map_err(|_| format!("Unknown bots: {who}, of a number, aimed, all, allies, enemies"))?;
                Some(format!("Bot {number}"))
            }
        };

        let named: Vec<_> = self.vehicles.iter()
            .enumerate()
            .filter(|(_, vehicle)| matches!(vehicle.driver, Driver::Bot(_)) && vehicle.alive())
            .filter(|&(index, vehicle)| match who {
                "aimed" => aimed == Some(index),
                "all" => true,
                "allies" => vehicle.team == team,
                "enemies" => vehicle.team != team,
                _ => name.as_ref() == Some(&vehicle.info.name),
            })
            .map(|(index, _)| index)
            .collect();
        if named.is_empty() {
            return Err(format!("No bot alive: {who}"));
        }
        Ok(named)

    }

    /// The vehicle alive under the gun marker of the `from`th participant, by index, if
    /// any, where on it, see [`VehicleIntersection`], and where its hull sits on its
    /// chassis: the first its gun's line to the point its client last tracked crosses, that
    /// line going [`MARKED_DEPTH`] past it.
    fn marked_spot(&self, from: usize) -> Option<(usize, VehicleIntersection, Vec3)> {

        let own = self.participants[from].vehicle;
        let driven = self.world.vehicle(self.vehicles[own].id);
        let marked = driven.turret.marked()?;
        let eye = driven.turret.gun_aim(&driven.hull).position;
        let to = marked + (marked - eye).normalize_or_zero() * MARKED_DEPTH;

        self.vehicles.iter()
            .enumerate()
            .filter(|&(index, vehicle)| index != own && vehicle.alive())
            .filter_map(|(index, vehicle)| {
                let target = vehicle.shot_target(&self.world);
                let hit = target.collision.first_hit(&target.transforms, eye, to)?;
                Some((index, hit, target.collision.hull_position))
            })
            .min_by(|(_, a, _), (_, b, _)| a.distance.total_cmp(&b.distance))

    }

    /// Where the `from`th participant's bots fire, at the `target` of its `/bot fire`
    /// order, see [`Self::bot_command`]: by default, or `aimed`, the spot under its gun
    /// marker, on the vehicle there, see [`Self::marked_spot`]; `ground`, the point
    /// under it, staying there; `me`, its own vehicle, or a bot's number, that bot's, at
    /// its hull's centre. Else what is wrong.
    fn fire_spot(&self, from: usize, target: Option<&str>) -> Result<BotSpot, String> {

        let own = self.participants[from].vehicle;
        let index = match target {
            None |
            Some("aimed") => {
                let (index, hit, hull_position) = self.marked_spot(from).ok_or("No vehicle under your gun marker")?;
                return Ok(BotSpot::Vehicle {
                    vehicle: self.vehicles[index].id,
                    part: hit.part,
                    local: hit.local_point,
                    hull_position,
                });
            }
            Some("ground") => {
                let driven = self.world.vehicle(self.vehicles[own].id);
                let point = driven.turret.marked().ok_or("No point under your gun marker")?;
                return Ok(BotSpot::Point(point));
            }
            Some("me") => own,
            Some(word) => {
                let number = word.parse::<u32>()
                    .map_err(|_| format!("Unknown target: {word}, of aimed, ground, me, a bot's number"))?;
                let name = format!("Bot {number}");
                self.vehicles.iter()
                    .position(|vehicle| matches!(vehicle.driver, Driver::Bot(_)) && vehicle.info.name == name)
                    .ok_or_else(|| format!("No bot {number}"))?
            }
        };

        let vehicle = &self.vehicles[index];
        if !vehicle.alive() {
            return Err(format!("{} is destroyed", vehicle.info.name));
        }

        let [min, max] = vehicle.collision.parts[VehiclePart::Hull as usize].bounds;
        Ok(BotSpot::Vehicle {
            vehicle: vehicle.id,
            part: VehiclePart::Hull,
            local: (min + max) / 2.0,
            hull_position: vehicle.collision.hull_position,
        })

    }

    /// The `/route` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: what its bots' route is after it, else what is
    /// wrong.
    ///
    /// ```text
    ///   /route                 how many points it has
    ///   /route start           record its vehicle's way as it drives, see BotRoute::record
    ///   /route stop            no more
    ///   /route add             add the point under its gun marker
    ///   /route clear           no points, and no more recording
    /// ```
    fn route_command<'a>(&mut self, from: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /route".to_string());
        }

        let route = &mut self.route;
        match words.next() {
            None => {
                let count = route.points.len();
                return Ok(format!("{count} points on the route. /route start|stop|add|clear"));
            }
            Some("start") => route.recorder = Some(from),
            Some("stop") => route.recorder = None,
            Some("add") => {
                let driven = self.world.vehicle(self.vehicles[self.participants[from].vehicle].id);
                let point = driven.turret.marked().ok_or("No point under your gun marker")?;
                route.points.push(point);
            }
            Some("clear") => *route = BotRoute::default(),
            Some(word) => return Err(format!("Unknown route command: {word}, of start, stop, add, clear")),
        }

        let recording = if route.recorder.is_some() { ", recording" } else { "" };
        info!(
            battle = self.id,
            points = route.points.len(),
            recording = route.recorder.is_some(),
            "Changed the bots' route",
        );
        Ok(format!("{} points on the route{recording}", route.points.len()))

    }

    /// The `/reload` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: how long its gun reloads after it, its shells
    /// fired not counted then, see `Gun::set_forced_reload`, else what is wrong.
    ///
    /// ```text
    ///   /reload                in FORCED_RELOAD if it didn't, else as long as it should
    ///   /reload on             in FORCED_RELOAD
    ///   /reload <seconds>      in this many seconds
    ///   /reload off            as long as it should
    /// ```
    fn reload_command<'a>(&mut self, from: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /reload".to_string());
        }

        let now = self.game_time();
        let vehicle = &mut self.vehicles[self.participants[from].vehicle];
        let time = match words.next() {
            None if vehicle.gun.forced_reload().is_some() => None,
            None |
            Some("on") => Some(FORCED_RELOAD),
            Some("off") => None,
            Some(word) => {
                let seconds = word.parse::<f32>()
                    .ok()
                    .filter(|&seconds| seconds >= 0.0)
                    .ok_or_else(|| format!("Not a reload time: {word} s, or on, off"))?;
                Some(seconds)
            }
        };

        vehicle.gun.set_forced_reload(now, time);
        info!(battle = self.id, entity_id = %vehicle.entity.id(), forced_reload = ?time, "Changed the gun's reload");
        match time {
            Some(seconds) => Ok(format!("Reload: {seconds} s, shells not counted")),
            None => Ok("Reload: as long as it should".to_string()),
        }

    }

    /// The `/invincible` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: whether its vehicle is invincible after it, and
    /// the damage a hit deals it then, see `BattleVehicle::invincible`, else what is
    /// wrong.
    ///
    /// ```text
    ///   /invincible            no damage if it wasn't invincible, else no more
    ///   /invincible on         no damage
    ///   /invincible <n>        n a hit, never its last health point
    ///   /invincible off        as its shells deal
    /// ```
    fn invincible_command<'a>(&mut self, from: usize, mut words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /invincible".to_string());
        }

        let vehicle = &mut self.vehicles[self.participants[from].vehicle];
        let invincible = match words.next() {
            None if vehicle.invincible.is_some() => None,
            None |
            Some("on") => Some(0),
            Some("off") => None,
            Some(word) => {
                let damage = word.parse::<i64>()
                    .ok()
                    .filter(|&damage| damage >= 0)
                    .ok_or_else(|| format!("Not a damage: {word}, or on, off"))?;
                Some(damage)
            }
        };

        vehicle.invincible = invincible;
        info!(battle = self.id, entity_id = %vehicle.entity.id(), ?invincible, "Changed a vehicle's invincibility");
        match invincible {
            Some(damage) => Ok(format!("Invincible: {damage} damage a hit")),
            None => Ok("Invincible: off".to_string()),
        }

    }

    /// The `/boost` command of a participant, with the words after it, see
    /// [`Self::command`], for devs only: what its vehicle's engine power, top speeds and
    /// traverse, how fast its hull turns, are multiplied by after it, see
    /// `BattleVehicle::set_mobility_factors`, else what is wrong.
    ///
    /// ```text
    ///   /boost                              the factors it has
    ///   /boost <power> <speed> <traverse>   these factors, its own at 1 1 1
    /// ```
    fn boost_command<'a>(&mut self, app: &mut base::App, from: usize, words: impl Iterator<Item = &'a str>) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /boost".to_string());
        }

        let vehicle = &mut self.vehicles[self.participants[from].vehicle];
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

        vehicle.set_mobility_factors(app, self.world.vehicle_mut(vehicle.id), factors)
            .map_err(|e| format!("Failed to boost the vehicle: {e}"))?;
        info!(battle = self.id, entity_id = %vehicle.entity.id(), ?factors, "Boosted a vehicle");
        Ok(boost_text(factors))

    }

    /// The `/flip` command of a participant, see [`Self::command`], for devs only: its
    /// vehicle back on its tracks where it lies, on its roof or its side say, see
    /// `Hull::set_upright`, else what is wrong.
    fn flip_command(&mut self, from: usize) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /flip".to_string());
        }

        let vehicle = &self.vehicles[self.participants[from].vehicle];
        if !vehicle.alive() {
            return Err("Cannot flip a destroyed vehicle".to_string());
        }

        let hull = &mut self.world.vehicle_mut(vehicle.id).hull;
        hull.set_upright();
        info!(battle = self.id, entity_id = %vehicle.entity.id(), "Flipped a vehicle back on its tracks, at {:?}", hull.position);
        Ok("Flipped back on its tracks".to_string())

    }

    /// The `/noclip` command of a participant, see [`Self::command`], for devs only: its
    /// vehicle flying through everything if it wasn't, forward and back along where its
    /// gun aims, see `Vehicle::fly`, else falling under its weight again from where it
    /// is, see `Hull::set_noclip`; else what is wrong.
    fn noclip_command(&mut self, from: usize) -> Result<String, String> {

        if !self.participants[from].dev {
            return Err("Only devs may use /noclip".to_string());
        }

        let vehicle = &self.vehicles[self.participants[from].vehicle];
        if !vehicle.alive() {
            return Err("Cannot fly a destroyed vehicle".to_string());
        }

        let hull = &mut self.world.vehicle_mut(vehicle.id).hull;
        let noclip = !hull.noclip;
        hull.set_noclip(noclip);
        info!(battle = self.id, entity_id = %vehicle.entity.id(), noclip, "Changed a vehicle's noclip, at {:?}", hull.position);
        if noclip {
            Ok("Noclip: on, flying where the gun aims".to_string())
        } else {
            Ok("Noclip: off".to_string())
        }

    }

    // -- Its tick --

    /// End a tick: go to its next period when due, over once a team is exterminated, see
    /// [`Self::exterminated`], step it, once a client has its vehicle, fly its shells on
    /// against its vehicles as their shooters saw them, see [`Shells::step`], breaking
    /// what they get through and landing those that hit something, then show each client
    /// what its vehicle did and took, see [`BattleVehicle::show_efficiency`], and tell
    /// what broke. All drawing to be debugged, see the `debug` module.
    pub fn tick(&mut self, app: &mut base::App) {

        let id = self.id;
        if let Some(frame) = self.debug.take() {
            frame.begin(self.game_time());
        }

        let ready = self.participants.iter().all(|participant| participant.ready);
        if let Some(period) = self.period.next(ready, self.exterminated()) {
            self.period = period;
            info!(battle = id, ?period, "Changed the battle's period");
            for participant in self.participants.iter().filter(|participant| participant.ready) {
                if let Err(e) = participant.show_period(app, period) {
                    warn!(battle = id, client = %participant.client, "Failed to tell the battle's period: {e}");
                }
            }
            if matches!(period, ArenaPeriod::Battle(_)) {
                self.start_fighting(app);
            }
        }

        if self.running {
            if let Err(e) = self.step(app) {
                warn!(battle = id, "Failed to step the battle: {e}");
            }
        }

        // Ricochets fly on from where they start in the same tick, against the same
        // vehicles: those they ricocheted off as they were.
        let now = self.game_time();
        loop {

            let obstacles = ShotObstacles {
                space: self.world.space(),
                rubble: self.world.rubble(),
            };
            let (through, landed) = self.shells.step(now, obstacles, &self.history);

            for (piece, yaw) in through {
                self.world.break_shot(piece.instance, piece.piece, yaw);
            }
            if landed.is_empty() {
                break;
            }

            for (at, shooter, mut shot, landing) in landed {
                if let Err(e) = self.land(app, at, shooter, &mut shot, landing) {
                    warn!(battle = id, shot = shot.id, "Failed to land a shot: {e}");
                }
            }

        }
        for vehicle in &mut self.vehicles {
            if let Err(e) = vehicle.show_efficiency(app) {
                warn!(battle = id, entity_id = %vehicle.entity.id(), "Failed to show a vehicle's efficiency: {e}");
            }
        }

        let breakages = self.world.take_breakages().collect::<Vec<_>>();
        if let Err(e) = self.areas.show(app, id, breakages, &self.world) {
            warn!(battle = id, "Failed to tell the destructibles broken: {e}");
        }

        if let Some(frame) = DebugFrame::end() {
            let vehicles = &self.vehicles;
            let shown = self.debug.insert(frame).show(app, |vehicle| debug_entity_id(vehicles, vehicle));
            if let Err(e) = shown {
                warn!(battle = id, "Failed to draw to be debugged: {e}");
            }
        }

    }

    /// It starts fighting: its guns, empty until now, reload whole from now, or are
    /// loaded at once if its options start them loaded, see [`BattleVehicle::load_gun`].
    fn start_fighting(&mut self, app: &mut base::App) {

        let now = self.game_time();
        for vehicle in &mut self.vehicles {
            if let Err(e) = vehicle.load_gun(app, now, self.start_loaded) {
                let entity_id = vehicle.entity.id();
                warn!(battle = self.id, %entity_id, "Failed to load a vehicle's gun: {e}");
            }
        }

    }

    /// Step it by a tick: every vehicle's siege mode, rocket boosters, liquid fuel
    /// boosters and infrared scanner step, see [`BattleVehicle::step_siege`],
    /// [`BattleVehicle::step_boosters`], [`BattleVehicle::step_liquid_boosters`] and
    /// [`BattleVehicle::step_scanner`], its gun aims
    /// with the shell it has loaded, see
    /// [`Turret::load`](crate::base::physics::Turret::load), and every vehicle moves as
    /// its driver drives it, a bot as it is ordered, see [`Bot::drive`], its fire order
    /// dropped once its target is destroyed, a wreck or one nobody drives stopping
    /// where it was shoved, and those that ran into each other are pushed apart, see
    /// [`World::step`], and are kept as they end it, see [`ShotTargetHistory::record`].
    /// Then the bots' route gets where its recorder is, see [`BotRoute::record`], each
    /// team spots the other's vehicles, see [`Spotting`], each client is shown those
    /// its team spots, and the infrared scanners' sectors and what they revealed, and
    /// each vehicle fires the rest of its burst, a bot as it is
    /// ordered too, while the battle fights, see [`Bot::fires`], and the rest of its
    /// secondary gun's, see [`BattleVehicle::fire_secondary_due`], and the clients see
    /// each where it is, see [`BattleVehicle::show`].
    fn step(&mut self, app: &mut base::App) -> io::Result<()> {

        let id = self.id;
        let now = self.game_time();
        let fighting = self.period.fighting();
        let avatars = self.avatars();
        for vehicle in self.vehicles.iter_mut() {

            let driven = self.world.vehicle_mut(vehicle.id);
            vehicle.step_siege(app, driven, now)?;
            vehicle.step_boosters(app, driven, now, fighting)?;
            vehicle.step_liquid_boosters(app, driven, now, fighting)?;
            vehicle.step_scanner(app, driven, now, fighting)?;
            vehicle.step_designator(app, now, fighting)?;
            vehicle.step_fury(app, now)?;
            if let (Some(loaded), _) = vehicle.gun.shells() {
                driven.turret.load(loaded);
            }
            
        }

        for index in 0..self.vehicles.len() {

            if !self.vehicles[index].alive() {
                self.world.vehicle_mut(self.vehicles[index].id).hull.flags = MovementFlags::empty();
                continue;
            }
            if !matches!(self.vehicles[index].driver, Driver::Bot(_)) {
                continue;
            }

            let allies = allies_of(&self.vehicles, &self.world, index);
            let lost = self.vehicles[index].as_bot()
                .and_then(|bot| bot.target())
                .is_some_and(|target| {
                    !self.vehicles.iter().any(|vehicle| vehicle.id == target && vehicle.alive())
                });
            let vehicle_id = self.vehicles[index].id;
            if let Some(bot) = self.vehicles[index].as_bot_mut() {
                if lost {
                    bot.set_fire(None);
                }
                bot.drive(&mut self.world, vehicle_id, &allies, fighting);
            }

        }
        self.team_infos.step(app, now)?;
        self.world.step(TICK.as_secs_f32());
        self.history.record(now, self.vehicles.iter().map(|vehicle| vehicle.shot_target(&self.world)));

        if let Some(recorder) = self.route.recorder {
            let recording = &self.vehicles[self.participants[recorder].vehicle];
            self.route.record(self.world.vehicle(recording.id).hull.position);
        }
        if debug::draws(DebugChannel::Bots) {
            self.route.debug_draw();
        }
        self.world.debug_draw_water();
        self.world.debug_draw_foliage(self.participants.iter()
            .map(|participant| self.world.vehicle(self.vehicles[participant.vehicle].id).hull.position));

        self.spotting.update(now, &self.vehicles, &self.world, &self.history);
        for participant in self.participants.iter_mut() {
            participant.spot(app, &self.vehicles, &self.world, &self.spotting, now)?;
            participant.keep_lock(app, &self.vehicles)?;
            participant.follow(app, &self.vehicles, &self.world)?;
        }
        for (index, vehicle) in self.vehicles.iter_mut().enumerate() {
            vehicle.sense(app, self.spotting.observed(index, now), now)?;
            vehicle.show_scan(app, self.spotting.under_scan(index), self.spotting.scanned(index))?;
        }
        for reveal in self.spotting.scanner_reveals() {
            let enemy = self.vehicles[reveal.target].entity.id();
            info!(battle = id, reveal.scanner = %self.vehicles[reveal.scanner].entity.id(), reveal.target = %enemy, "Revealed an enemy by an infrared scanner");
            self.vehicles[reveal.scanner].scanner_spotted(app, enemy)?;
            self.vehicles[reveal.target].spotted_by_scanner(app)?;
        }
        
        self.spotting.debug_draw(&self.vehicles, &self.world);

        for index in 0..self.vehicles.len() {

            let shoved = &self.world.vehicle(self.vehicles[index].id).hull;
            if matches!(self.vehicles[index].driver, Driver::Bot(_)) && (shoved.speed != 0.0 || shoved.slide != 0.0) {
                debug!(
                    battle = id,
                    entity_id = %self.vehicles[index].entity.id(),
                    position = ?shoved.position,
                    yaw = shoved.yaw(),
                    speed = shoved.speed,
                    slide = shoved.slide,
                    "Shoved a bot",
                );
            }

            if !self.vehicles[index].alive() {
                let wreck = &mut self.vehicles[index];
                wreck.show_wreck(app, self.world.vehicle(wreck.id), now)?;
                continue;
            }

            let allies = allies_of(&self.vehicles, &self.world, index);
            let vehicle = &mut self.vehicles[index];
            vehicle.end_stun(app, id, self.world.vehicle_mut(vehicle.id), now)?;
            let driven = self.world.vehicle(vehicle.id);

            if vehicle.drowns(app, id, driven, now)? {
                let vehicles_infos = self.participants.iter().map(|participant| participant.vehicles_info);
                vehicle.drown(app, id, vehicles_infos, now)?;
                continue;
            }
            vehicle.show_gun_lock(app, driven)?;

            vehicle.put_out_fire(app, id, now)?;
            vehicle.show_loaded(app, now)?;

            // What its gun fires on its own, else a bot's trigger pulled.
            let aim = driven.turret.gun_aim(&driven.hull);
            let locked = !fighting || !driven.turret.fires();
            let mut shots = vehicle.gun.fire_due(now, &aim, locked);
            let mut pulled = false;
            if let (true, Driver::Bot(bot), false) = (shots.is_empty(), &mut vehicle.driver, locked) {
                if bot.fires(driven, &allies) {
                    shots.extend(vehicle.gun.fire(now, &aim));
                    pulled = !shots.is_empty();
                    if pulled {
                        bot.fired();
                    }
                }
            }

            vehicle.fired(app, id, self.world.vehicle_mut(vehicle.id), &mut shots, now, pulled)?;
            for shot in shots {
                show_shot(app, &avatars, vehicle.entity, &shot)?;
                self.shells.fly(now, vehicle.entity.id(), shot);
            }
            for shot in vehicle.fire_secondary_due(app, id, self.world.vehicle(vehicle.id), now)? {
                show_tracer(app, &avatars, vehicle.entity.id(), &shot, false)?;
                self.shells.fly(now, vehicle.entity.id(), shot);
            }
            vehicle.step_gun(app, self.world.vehicle_mut(vehicle.id), now)?;

            // As it is after its shot, its dispersion widened.
            let driven = self.world.vehicle(vehicle.id);
            vehicle.show(app, driven, now)?;
            vehicle.show_own(app, driven, driven.turret.gun_aim(&driven.hull))?;

        }
        Ok(())

    }

    // -- Its shells --

    /// A shell gets to its end, at game time `at` (what it flew through broke as it got
    /// there, see [`Shot::through`]): what it does to the vehicle it hits, by its armour,
    /// see [`impact::hit`], or it explodes on the ground or a static model, a destructible
    /// one taking its damage, see [`World::shoot`]. An HE shell exploding there, or on a
    /// vehicle's armour it doesn't pierce, damages the other vehicles and the
    /// destructibles in its explosion's reach too, see [`Self::splash`] and
    /// [`Self::splash_rubble`]. A shell ricocheting off a vehicle or
    /// the ground goes on, see [`Self::ricochet`]; a static model stops it whole.
    fn land(
        &mut self,
        app: &mut base::App,
        at: f64,
        shooter: EntityId,
        shot: &mut Shot,
        landing: ShotLanding,
    ) -> io::Result<()> {

        // What it lost on the way it loses now, see `Shot::impact`. It explodes beside the
        // vehicles as its shooter saw them.
        shot.impact();
        let shot = &*shot;
        let seen = at - f64::from(shot.rewind);
        let id = self.id;
        let avatars = self.avatars();
        debug!(battle = id, shot = shot.id, "Landed a shell at {:?} after {:.2} s", shot.end, shot.flight_time);

        // What a destructible hit breaks the clients break as the shell explodes.
        let mut damaged = Vec::new();
        if let ShotLanding::Static { piece: Some(hit), .. } = landing {
            let yaw = shot.end_velocity.x.atan2(shot.end_velocity.z);
            let damage = shot.def.damage_at(shot.distance());
            let broken = self.world.shoot(hit.instance, hit.piece, damage, yaw);
            info!(
                battle = id,
                shot = shot.id,
                chunk_id = hit.piece.chunk_id,
                index = hit.piece.index,
                module = ?hit.piece.module,
                "Hit a destructible for {damage:.0} damage{}",
                if broken.is_empty() { "" } else { ", broke it" },
            );
            damaged.extend(broken.iter().filter_map(|breakage| explosion_obstacle(breakage.piece)));
        }

        let def = &shot.def;
        for &avatar in &avatars {
            app.entity(avatar)?.stopTracer(shot.id, shot.end)?;
        }

        match landing {
            ShotLanding::Vehicle { entity_id, hit, transforms } => {
                
                let vehicle = self.vehicles.iter().find(|vehicle| vehicle.entity.id() == entity_id);
                let Some(collision) = vehicle.map(|vehicle| vehicle.collision.clone()) else { return Ok(()) };
                let Some(impact) = impact::hit(def, shot.distance(), shot.speed_factor, shot.end, shot.end_velocity, &collision, &transforms, &mut rand::thread_rng()) else {
                    debug!(battle = id, shot = shot.id, %entity_id, "Hit a vehicle where it has no armour: {:?}", hit.part);
                    return Ok(());
                };

                info!(battle = id, shot = shot.id, %entity_id, "Hit a vehicle: {:?}, {:?} {} mm at {:?}, {:.0} damage{}",
                    impact.outcome, impact.hit.part, impact.hit.material.map_or(0.0, |m| m.armor), impact.hit.local_point,
                    impact.damage, if impact.exploded { ", exploded" } else { "" });
                
                let result = self.hit(app, shooter, entity_id, shot, &ShellHit::of_impact(&impact))?;
                debug_hit(shot.end, &impact.trace, debug_outcome(&impact), impact.damage, result.map(|result| result.dealt));

                // An HE shell it stops explodes on it as on the ground: the others around
                // it and the destructibles take it too, which the clients break as they
                // are told. Pierced, it explodes inside, for it alone.
                let mut results: Vec<_> = result.into_iter().collect();
                if impact.outcome == ShellOutcome::Ricochet {
                    let velocity = ricochet::off_armor(shot.end_velocity, impact.hit.normal);
                    self.ricochet(app, at, shooter, shot, velocity, Some(entity_id))?;
                } else {
                    if impact.exploded {
                        self.splash_rubble(shot);
                        results.extend(self.splash(app, seen, shooter, shot, Some(entity_id))?);
                    }
                    self.stun(app, seen, shot, &mut results)?;
                }

                self.show_shot_results(app, shooter, shot, &results)

            }
            ShotLanding::Terrain |
            ShotLanding::Static { .. } => {
                
                if let ShotLanding::Static { normal, .. } = landing {
                    debug!(battle = id, shot = shot.id, "Hit a static model at {:?}, facing {normal:?}", shot.end);
                }
                
                // Off the ground only: a static model stops a shell whole.
                let skims = match landing {
                    ShotLanding::Terrain => {
                        let space = self.world.space();
                        let normal = space.terrain.normal_at(shot.end.x, shot.end.z).unwrap_or(Vec3::Y);
                        let ground = GroundMaterial::of(ground_at(space, shot.end));
                        ricochet::off_ground(def, shot.end_velocity, normal, &ground, &mut rand::thread_rng())
                    }
                    _ => None,
                };
                let explodes = skims.is_none() && def.kind() == ShellKind::HighExplosive;
                if explodes {
                    damaged.extend(self.splash_rubble(shot));
                }
                
                // EXPERIMENT: the explosion comes for a shot the client does not know, so
                // that it shows it from these arguments alone.
                for &avatar in &avatars {
                    app.entity(avatar)?.explodeProjectile(
                        shot.id | 0x4000_0000,
                        def.effects_index,
                        def.prefab_effects_index.unwrap_or(NO_PREFAB_EFFECTS),
                        GROUND_EFFECT_MATERIAL,
                        def.kind_index,
                        def.caliber,
                        shot.end,
                        // Its last step: the client projects the crater along it, both ways.
                        shot.end_velocity * EXPLOSION_STEP,
                        shot.end_velocity.length(),
                        damaged.clone(),
                    )?;
                }
                
                if let Some(velocity) = skims {
                    self.ricochet(app, at, shooter, shot, velocity, None)?;
                } else if explodes {
                    let mut results = self.splash(app, seen, shooter, shot, None)?;
                    self.stun(app, seen, shot, &mut results)?;
                    self.show_shot_results(app, shooter, shot, &results)?;
                }
                
                Ok(())

            }
            ShotLanding::Range => Ok(()),
        }

    }

    /// A vehicle of it takes a shell's damage, see [`BattleVehicle::take_damage`], every
    /// client listing it destroyed once killed, and an enemy shooter counting it, see
    /// [`BattleVehicle::count_kill`]. A wreck takes none, its clients only see the hit.
    /// What it took, if it was alive, for its shooter's client, see
    /// [`Self::show_shot_results`].
    fn hit(
        &mut self,
        app: &mut base::App,
        shooter: EntityId,
        entity_id: EntityId,
        shot: &Shot,
        shell_hit: &ShellHit,
    ) -> io::Result<Option<ShellHitResult>> {

        let id = self.id;
        let now = self.game_time();
        let Some(index) = self.vehicles.iter().position(|vehicle| vehicle.entity.id() == entity_id) else {
            return Ok(None);
        };

        let vehicle = &mut self.vehicles[index];
        let alive = vehicle.alive();
        let dealt = vehicle.take_damage(app, id, shooter, shot, shell_hit, now)?;
        if !alive {
            return Ok(None);
        }

        let mut flags = shell_hit.flags;
        let killed = !vehicle.alive();
        if killed {
            let vehicles_infos = self.participants.iter().map(|participant| participant.vehicles_info);
            vehicle.mark_killed(app, vehicles_infos, shooter)?;
            flags |= VehicleHitFlags::VEHICLE_KILLED;
        }

        // An enemy shooter counts what it dealt and destroyed, its client shown the
        // damage only to the vehicles it sees, as it is shown the hits.
        let team = vehicle.team;
        let enemy = self.vehicles.iter()
            .position(|vehicle| vehicle.entity.id() == shooter && vehicle.team != team);

        if let Some(enemy) = enemy {

            let shown = self.sees(enemy, index);
            let enemy = &mut self.vehicles[enemy];
            enemy.efficiency.dealt(entity_id, dealt, &shot.def, shown);
            if killed {
                let vehicles_infos = self.participants.iter().map(|participant| participant.vehicles_info);
                enemy.count_kill(app, vehicles_infos, entity_id)?;
            }

            // Its semi-automatic loading counts the enemies it sees, a bot's all of them,
            // once a shell: the first vehicle it hits, not those its ricochets hit after.
            let hit_before = !shot.ricocheted_off.is_empty();
            if !hit_before && (shown || enemy.client_driver().is_none()) {
                enemy.fury_hit(app, now, killed)?;
            }

            // Its gun's mechanics counting the enemies it pierces.
            if shell_hit.pierced() {
                enemy.gun.pierced(&shot, now);
            }

        }

        // A laser target designator's shell marks the enemy it hits, if it survives.
        if let Some(enemy) = enemy.filter(|_| shot.designating && !shell_hit.beside && !killed) {
            self.designate(app, enemy, index, shot.end, now)?;
        }

        Ok(Some(ShellHitResult { entity_id, dealt, flags }))

    }

    /// The `designator`th vehicle's laser target designator's shell hit the `index`th, its
    /// enemy, at `point` in the world, at game time `now`. Spotted by the designator's
    /// team, it is marked and kept spotted, see [`BattleVehicle::mark_designated`]; hidden,
    /// its team is shown where it was hit, which its own client is warned of, see
    /// [`TeamInfos::mark_unspotted`].
    fn designate(&mut self, app: &mut base::App, designator: usize, index: usize, point: Vec3, now: f64) -> io::Result<()> {

        let id = self.id;
        let team = self.vehicles[designator].team;
        let creator = self.vehicles[designator].entity.id();
        let target = self.vehicles[index].entity.id();

        if self.spotting.spotted(team, index, now) {
            let Some(mark) = self.vehicles[designator].designator_spotted_mark(now) else { return Ok(()) };
            info!(battle = id, entity_id = %target, %creator, "Marked a spotted vehicle by a laser target designator: until {:.1}", mark.until);
            self.spotting.reveal(index, team, mark.until);
            return self.vehicles[index].mark_designated(app, mark);
        }

        let Some(time) = self.vehicles[designator].designator_unspotted_time() else { return Ok(()) };
        let until = now + f64::from(time);
        info!(battle = id, entity_id = %target, %creator, "Marked a hidden vehicle by a laser target designator: at {point:?}");
        self.team_infos.mark_unspotted(app, team, creator, target, point, until)?;
        self.vehicles[index].mark_designated_hidden(app, until)

    }

    /// Whether the client driving the `viewer`th vehicle, if any, sees the `index`th, see
    /// [`Participant::sees`].
    fn sees(&self, viewer: usize, index: usize) -> bool {
        self.participants.iter()
            .find(|participant| participant.vehicle == viewer)
            .is_some_and(|participant| participant.sees(index))
    }

    /// A shell ricochets off what it landed on, the vehicle `vehicle` if it was one, at
    /// game time `at`, at `velocity`, slower than it hit, its penetration following its
    /// speed, see [`Shot::ricochet`]:
    /// it flies on from there, and the players see it go on, as the server shows it,
    /// with a tracer of the same shot.
    fn ricochet(
        &mut self,
        app: &mut base::App,
        at: f64,
        shooter: EntityId,
        shot: &Shot,
        velocity: Vec3,
        vehicle: Option<EntityId>,
    ) -> io::Result<()> {

        let id = self.id;
        let Some(next) = shot.ricochet(velocity, vehicle) else {
            debug!(battle = id, shot = shot.id, ricochets = shot.ricochets, "Stopped a shell's ricochets: too many, or out of range");
            return Ok(());
        };

        info!(battle = id, shot = next.id, ricochets = next.ricochets,
            "Ricocheted a shell from {:?} at {:.0}% of its speed", next.start, next.speed_factor * 100.0);
        show_tracer(app, &self.avatars(), shooter, &next, true)?;
        self.shells.fly(at, shooter, next);
        Ok(())

    }

    /// A stunning shell explodes where it ended, see
    /// [`StunDef`](crate::game::item_def::StunDef): the crews of the vehicles alive
    /// with main armour within its stun's radius as they were at game time `seen`, see
    /// [`Self::explosion_targets`], the shooter's own too, are stunned,
    /// each for the share of the shell's damage it took, as `results` has it, see
    /// [`StunDef::of_damage`](crate::game::item_def::StunDef::of_damage). Each newly
    /// stunned has its result flag the stun's start, a result of its own if undamaged.
    fn stun(&mut self, app: &mut base::App, seen: f64, shot: &Shot, results: &mut Vec<ShellHitResult>) -> io::Result<()> {

        let Some(stun) = &shot.def.stun_def else { return Ok(()) };
        let now = self.game_time();
        let id = self.id;
        let targets = self.explosion_targets(seen);

        for vehicle in &mut self.vehicles {

            let Some(target) = targets.iter().find(|target| target.entity_id == vehicle.entity.id()) else {
                continue;
            };
            let closest = target.collision.closest_point(&target.transforms, shot.end, |group| {
                group.material.is_some_and(|material| material.is_main_armor())
            });
            if closest.is_none_or(|(_, distance)| distance > stun.radius) {
                continue;
            }

            let result = results.iter_mut().find(|result| result.entity_id == target.entity_id);
            let took = result.as_ref().map_or(0, |result| result.dealt);
            let (duration, effect) = stun.of_damage(took as f32 / shot.def.damage_near);
            let driven = self.world.vehicle_mut(vehicle.id);
            if !vehicle.stun(app, id, driven, now + duration as f64, effect, stun.effects.clone())? {
                continue;
            }

            match result {
                Some(result) => result.flags |= VehicleHitFlags::STUN_STARTED,
                None => results.push(ShellHitResult::stunned(target.entity_id)),
            }

        }

        Ok(())

    }

    /// The client that fired a shell, if any, learns what each vehicle it sees took of
    /// it, see [`Participant::sees`], in one `showShotResults`, its crew calling each
    /// out, by the gun that fired it: nothing of a blind shot, but a kill, whose wreck
    /// it sees.
    fn show_shot_results(&self, app: &mut base::App, shooter: EntityId, shot: &Shot, results: &[ShellHitResult]) -> io::Result<()> {

        let participant = self.participants.iter()
            .find(|participant| self.vehicles[participant.vehicle].entity.id() == shooter);
        let Some(participant) = participant else { return Ok(()) };

        let results: Vec<_> = results.iter()
            .filter(|result| {
                result.flags.contains(VehicleHitFlags::VEHICLE_KILLED) || self.vehicles.iter()
                    .position(|vehicle| vehicle.entity.id() == result.entity_id)
                    .is_some_and(|index| participant.sees(index))
            })
            .map(|result| schema::ShotResult {
                gunInstallationIndex: shot.installation as u8,
                hitFlags: result.flags.bits(),
                vehicleID: result.entity_id,
            })
            .collect();
        if results.is_empty() {
            return Ok(());
        }

        app.entity(participant.avatar)?.showShotResults(results)

    }

    /// An HE shell explodes on the ground or on the vehicle it `hit`: the other vehicles
    /// in its reach as they were at game time `seen`, see [`Self::explosion_targets`],
    /// take its damage, the shooter's own too. What each alive took, see [`Self::hit`].
    fn splash(
        &mut self,
        app: &mut base::App,
        seen: f64,
        shooter: EntityId,
        shot: &Shot,
        hit: Option<EntityId>,
    ) -> io::Result<Vec<ShellHitResult>> {

        let explosions: Vec<_> = self.explosion_targets(seen).into_iter()
            .filter(|target| Some(target.entity_id) != hit)
            .filter_map(|target| {
                let explosion = impact::explosion(&shot.def, shot.end, &target.collision, &target.transforms)?;
                let reached = target.transforms[explosion.hit.part as usize].transform_point3(explosion.hit.local_point);
                Some((target.entity_id, explosion, reached))
            })
            .collect();

        let mut results = Vec::new();
        for (entity_id, explosion, reached) in explosions {
            info!(battle = self.id, shot = shot.id, %entity_id, "Exploded beside a vehicle: {:.1} m away, {:.0} damage", explosion.distance, explosion.damage);
            let result = self.hit(app, shooter, entity_id, shot, &ShellHit::of_explosion(&explosion))?;
            debug_hit(reached, &explosion.trace, "Splashed", explosion.damage, result.map(|result| result.dealt));
            results.extend(result);
        }

        Ok(results)

    }

    /// An HE shell explodes on the ground, a static model or a vehicle: the destructibles
    /// still standing within its splash radius take its damage, weaker the farther, see
    /// [`impact::splash_damage`], and those it breaks fall away from it, a tree knocked
    /// down, the one it hit the way it flew. What it broke, as its explosion lists it,
    /// see [`explosion_obstacle`].
    fn splash_rubble(&mut self, shot: &Shot) -> Vec<u32> {

        let mut damaged = Vec::new();
        for (instance, piece, nearest) in self.world.standing_within(shot.end, shot.def.splash_radius) {

            let distance = nearest.distance(shot.end);
            let damage = impact::splash_damage(&shot.def, distance);
            let away = (nearest - shot.end).xz().try_normalize().unwrap_or(shot.end_velocity.xz());
            let broken = self.world.shoot(instance, piece, damage, away.x.atan2(away.y));
            info!(
                battle = self.id,
                shot = shot.id,
                chunk_id = piece.chunk_id,
                index = piece.index,
                module = ?piece.module,
                "Exploded beside a destructible: {distance:.1} m away, {damage:.0} damage{}",
                if broken.is_empty() { "" } else { ", broke it" },
            );
            damaged.extend(broken.iter().filter_map(|breakage| explosion_obstacle(breakage.piece)));

        }

        damaged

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

/// How late a client shows the battle's vehicles, in seconds: its round trip and
/// [`CLIENT_VIEW_DELAY`].
fn view_delay(app: &base::App, client: ClientKey) -> f32 {
    app.round_trip(client).unwrap_or_default().as_secs_f32() + CLIENT_VIEW_DELAY
}

/// Draw a shell's hit on a vehicle to be debugged, above `at`, for as long as its
/// flight: how it went, see [`impact::ShellImpact::trace`], then its outcome, the
/// damage the vehicle took, after its spread, unless it was destroyed already, and its
/// alpha, `damage`, before it.
fn debug_hit(at: Vec3, trace: &[String], outcome: &str, damage: f32, dealt: Option<i64>) {

    if !debug::draws(DebugChannel::Shells) {
        return;
    }

    let result = match dealt {
        _ if damage <= 0.0 => format!("{outcome}: no damage"),
        Some(dealt) => format!("{outcome}: {dealt} damage ({damage:.0} alpha)"),
        None => format!("{outcome}: already destroyed ({damage:.0} alpha)"),
    };
    let text = format!("{}\n{result}", trace.join("\n"));
    debug::lasting(DEBUG_SHOT_SECONDS, || {
        debug::text(DebugChannel::Shells, at + Vec3::Y * DEBUG_HIT_RISE, text, DEBUG_HIT_TEXT);
    });

}

/// What a shell did to a vehicle, to be debugged, see [`debug_hit`].
fn debug_outcome(impact: &impact::ShellImpact) -> &'static str {
    match (impact.outcome, impact.exploded) {
        (ShellOutcome::Pierced, _) => "Pierced",
        (ShellOutcome::NotPierced, true) => "Not pierced, exploded",
        (ShellOutcome::NotPierced, false) => "Not pierced",
        (ShellOutcome::Ricochet, _) => "Ricocheted",
        (ShellOutcome::Screens, _) => "Through screens only",
    }
}

/// The allies alive of the `index`th vehicle, as a bot drives round them, gives way to
/// them and doesn't fire through them, see [`BotAlly`]. None for a vehicle no bot drives.
fn allies_of(vehicles: &[BattleVehicle], world: &World, index: usize) -> Vec<BotAlly> {
    let vehicle = &vehicles[index];
    if !matches!(vehicle.driver, Driver::Bot(_)) {
        return Vec::new();
    }
    vehicles.iter()
        .enumerate()
        .filter(|&(other, ally)| other != index && ally.alive() && ally.team == vehicle.team)
        .map(|(_, ally)| {
            let hull = &world.vehicle(ally.id).hull;
            let [min, max] = hull.mobility_def.bounds;
            BotAlly {
                center: ally.hull_center(world),
                radius: (max - min).length() / 2.0,
                velocity: hull.velocity(),
            }
        })
        .collect()
}

/// The entity id of the battle's vehicle of this id, if any, for its debug drawing.
fn debug_entity_id(vehicles: &[BattleVehicle], id: VehicleId) -> Option<EntityId> {
    vehicles.iter()
        .find(|vehicle| vehicle.id == id)
        .map(|vehicle| vehicle.entity.id())
}
