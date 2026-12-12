//! A vehicle's rocket boosters, see [`RocketBoosters`].

use crate::game::item_defs::RocketAccelerationDef;
use crate::base::physics::MovementFlags;
use crate::game::schema;


/// Where a vehicle's rocket boosters are, numbered as the clients know them,
/// `ROCKET_ACCELERATION_STATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RocketBoostersState {
    /// Before the battle starts.
    NotRunning = 0,
    /// Deploying as the battle starts.
    Deploying = 1,
    /// Reloading, once burnt out.
    Preparing = 2,
    /// Ready to light.
    Ready = 3,
    /// Burning.
    Active = 4,
    /// Out of use, the vehicle destroyed.
    Disabled = 5,
    /// Spent, lit as many times as they light.
    Empty = 6,
}

/// Which rockets of a vehicle's staged jet boosters burn, numbered as the clients know
/// them, `AcceleratorStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JetBoostersSides {
    /// None: they don't burn, or its driver backs or leaves it.
    None = 0,
    /// The left one, which turns it right.
    Left = 1,
    /// The right one, which turns it left.
    Right = 2,
    /// Both, which drive it forward.
    Both = 3,
}

/// A vehicle's rocket boosters, see [`RocketAccelerationDef`]: deployed as the battle
/// starts, then lit, burning a while, reloading, until spent. They can't be put out.
#[derive(Debug, Clone)]
pub struct RocketBoosters {
    /// What they are.
    pub def: RocketAccelerationDef,
    /// Where they are.
    state: RocketBoostersState,
    /// The game time their state started at.
    since: f64,
    /// The game time their state ends at, if it does.
    until: Option<f64>,
    /// How many times they light still, none for no end.
    uses: Option<u8>,
    /// Which of their rockets burn, staged ones', see [`Self::steer`].
    sides: JetBoostersSides,
}

impl RocketBoosters {

    /// Boosters of this definition, not running before the battle starts.
    pub fn new(def: RocketAccelerationDef) -> Self {
        let uses = def.uses;
        Self {
            def,
            state: RocketBoostersState::NotRunning,
            since: 0.0,
            until: None,
            uses,
            sides: JetBoostersSides::None,
        }
    }

    /// Where they are.
    pub fn state(&self) -> RocketBoostersState {
        self.state
    }

    /// Whether they burn, which makes their vehicle stronger and faster forward, but
    /// slower backward and turning.
    pub fn burning(&self) -> bool {
        self.state == RocketBoostersState::Active
    }

    /// Whether they push their vehicle at game time `now`: as they light, for their
    /// push's duration, see [`RocketPushDef`](crate::game::item_defs::RocketPushDef).
    pub fn pushing(&self, now: f64) -> bool {
        self.burning() && now < self.since + f64::from(self.def.push_def.duration)
    }

    /// Step them at game time `now`, while the battle is `fighting` or not: they deploy
    /// as it starts, are ready once deployed or reloaded, and reload once burnt out,
    /// unless spent. Whether they changed state.
    pub fn step(&mut self, now: f64, fighting: bool) -> bool {

        if self.state == RocketBoostersState::NotRunning {
            if !fighting {
                return false;
            }
            self.enter(RocketBoostersState::Deploying, now, Some(self.def.deploy_time));
            return true;
        }

        if self.until.is_none_or(|until| now < until) {
            return false;
        }

        match self.state {
            RocketBoostersState::Deploying |
            RocketBoostersState::Preparing => self.enter(RocketBoostersState::Ready, now, None),
            RocketBoostersState::Active if self.uses == Some(0) => self.enter(RocketBoostersState::Empty, now, None),
            RocketBoostersState::Active => self.enter(RocketBoostersState::Preparing, now, Some(self.def.reload_time)),
            _ => return false,
        }
        true

    }

    /// Enter a state at game time `now`, lasting this many seconds, if it ends.
    fn enter(&mut self, state: RocketBoostersState, now: f64, time: Option<f32>) {
        self.state = state;
        self.since = now;
        self.until = time.map(|time| now + f64::from(time));
    }

    /// Light them at game time `now`, if they are ready: they burn their definition's
    /// duration, one use fewer. Whether they lit.
    pub fn light(&mut self, now: f64) -> bool {

        if self.state != RocketBoostersState::Ready {
            return false;
        }

        self.uses = self.uses.map(|uses| uses.saturating_sub(1));
        self.enter(RocketBoostersState::Active, now, Some(self.def.duration));
        true

    }

    /// Which of their rockets burn.
    pub fn sides(&self) -> JetBoostersSides {
        self.sides
    }

    /// Have staged ones' rockets burn as its driver drives it, by its movement flags:
    /// the right one as it turns left, the left one as it turns right, both as it goes
    /// forward, none as it backs or stands, nor while they don't burn. Whether that
    /// changed.
    pub fn steer(&mut self, flags: MovementFlags) -> bool {

        let sides = if !self.def.staged || !self.burning() || flags.contains(MovementFlags::BACKWARD) {
            JetBoostersSides::None
        } else if flags.contains(MovementFlags::ROTATE_LEFT) {
            JetBoostersSides::Right
        } else if flags.contains(MovementFlags::ROTATE_RIGHT) {
            JetBoostersSides::Left
        } else if flags.contains(MovementFlags::FORWARD) {
            JetBoostersSides::Both
        } else {
            JetBoostersSides::None
        };

        let changed = sides != self.sides;
        self.sides = sides;
        changed

    }

    /// Put them out of use at game time `now`, their vehicle destroyed. Whether they
    /// changed state.
    pub fn disable(&mut self, now: f64) -> bool {

        if self.state == RocketBoostersState::Disabled {
            return false;
        }

        self.enter(RocketBoostersState::Disabled, now, None);
        true

    }

    /// Where they are as the clients see it: their state, the time it ends at and how
    /// long it lasts, and how many times they light still.
    pub fn status(&self) -> schema::RocketAccelerationStateStatus {
        let time = self.until.map_or(0.0, |until| until - self.since);
        schema::RocketAccelerationStateStatus {
            status: self.state as u8,
            endTime: self.until.unwrap_or(0.0) as f32,
            timeLeft: time.round() as u16,
            reuseCount: self.uses.map_or(-1, |uses| uses.min(i8::MAX as u8) as i8),
        }
    }

}


#[cfg(test)]
mod tests {

    use glam::Vec3;

    use crate::game::item_defs::{BoosterMobilityDef, RocketPushDef};

    use super::*;

    /// A BZ-75's boosters: deployed in 5 s, burning 10 s twice, 4 s apart.
    fn boosters() -> RocketBoosters {
        RocketBoosters::new(RocketAccelerationDef {
            staged: false,
            deploy_time: 5.0,
            reload_time: 4.0,
            uses: Some(2),
            duration: 10.0,
            push_def: RocketPushDef {
                force: 70_000.0,
                point: Vec3::new(0.0, -1.7, -2.1),
                duration: 0.5,
                speed_limits: None,
            },
            boost_def: BoosterMobilityDef {
                engine_power: 2.5,
                speed_forward: 1.5,
                speed_backward: 0.1,
                rotation_speed: 0.15,
            },
            prefab: None,
        })
    }

    #[test]
    fn they_deploy_burn_reload_then_are_spent() {

        let mut boosters = boosters();
        assert!(!boosters.step(1.0, false));
        assert!(!boosters.light(1.0));

        // Deployed 5 s into the battle.
        assert!(boosters.step(10.0, true));
        assert_eq!(boosters.state(), RocketBoostersState::Deploying);
        assert!(!boosters.light(12.0));
        assert!(boosters.step(15.0, true));
        assert_eq!(boosters.state(), RocketBoostersState::Ready);

        // Lit, they push half a second and burn ten, then reload four.
        assert!(boosters.light(20.0));
        assert!(boosters.pushing(20.4) && !boosters.pushing(20.5));
        assert!(boosters.burning() && !boosters.light(21.0));
        assert_eq!(boosters.status().reuseCount, 1);
        assert!(!boosters.step(29.9, true));
        assert!(boosters.step(30.0, true));
        assert_eq!(boosters.state(), RocketBoostersState::Preparing);
        assert_eq!(boosters.status().timeLeft, 4);
        assert!(boosters.step(34.0, true));

        // The last use spends them.
        assert!(boosters.light(40.0));
        assert!(boosters.step(50.0, true));
        assert_eq!(boosters.state(), RocketBoostersState::Empty);
        assert!(!boosters.step(100.0, true) && !boosters.light(100.0));

    }

    #[test]
    fn staged_ones_burn_as_driven() {

        let mut boosters = boosters();
        boosters.def.staged = true;
        assert!(boosters.step(10.0, true) && boosters.step(15.0, true));
        assert!(!boosters.steer(MovementFlags::FORWARD));

        // Burning: forward both, turning the other side, backing none.
        assert!(boosters.light(20.0));
        assert!(boosters.steer(MovementFlags::FORWARD));
        assert_eq!(boosters.sides(), JetBoostersSides::Both);
        assert!(boosters.steer(MovementFlags::FORWARD | MovementFlags::ROTATE_LEFT));
        assert_eq!(boosters.sides(), JetBoostersSides::Right);
        assert!(boosters.steer(MovementFlags::ROTATE_RIGHT));
        assert_eq!(boosters.sides(), JetBoostersSides::Left);
        assert!(boosters.steer(MovementFlags::BACKWARD | MovementFlags::ROTATE_RIGHT));
        assert_eq!(boosters.sides(), JetBoostersSides::None);

        // Burnt out, none.
        assert!(boosters.steer(MovementFlags::FORWARD));
        assert!(boosters.step(30.0, true));
        assert!(boosters.steer(MovementFlags::FORWARD));
        assert_eq!(boosters.sides(), JetBoostersSides::None);

    }

}
