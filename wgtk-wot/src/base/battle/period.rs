//! Where a battle is in its periods: waiting for its clients to be ready, counting down,
//! fighting, then over for a while before its clients are sent back, as its clients'
//! arenas are told, see `ARENA_PERIOD`.
//!
//! ```text
//!   Waiting ── all ready, or READY_WAIT ──▶ Countdown ── PREBATTLE_LENGTH ──▶ Battle
//!   Battle ── a team exterminated ──▶ Exterminated ── EXTERMINATION_DELAY ──▶ AfterBattle
//!             or no client's vehicle    (that team's enemy wins, or a draw)
//!             left alive
//!   Battle ── BATTLE_LENGTH ────────▶ AfterBattle (a draw, timed out)
//!   AfterBattle ── AFTER_BATTLE_LENGTH ──▶ done: its clients go back to their garage
//! ```
//!
//! All the times are in seconds, those that aren't a length being game times, see
//! [`Ctx::game_time`], as the clients count them.
//!
//! [`Ctx::game_time`]: wgtk::app::base::Ctx::game_time

use std::io;

use flate2::write::ZlibEncoder;
use flate2::Compression;

use wgtk::pickle::{self, Value as PickleValue};
use wgtk::script::Bytes;

use super::team::Team;


/// The winner the clients are told of a draw: no team.
const NO_WINNER: u8 = 0;

/// `ARENA_PERIOD.PREBATTLE`, the countdown.
const ARENA_PERIOD_PREBATTLE: u8 = 2;
/// `ARENA_PERIOD.BATTLE`, the battle.
const ARENA_PERIOD_BATTLE: u8 = 3;
/// `ARENA_PERIOD.AFTERBATTLE`, once it is over.
const ARENA_PERIOD_AFTERBATTLE: u8 = 4;
/// `ARENA_UPDATE.PERIOD`.
const ARENA_UPDATE_PERIOD: u8 = 3;
/// How long the countdown before the battle lasts.
const PREBATTLE_LENGTH: f64 = 10.0;
/// How long the battle lasts at most.
const BATTLE_LENGTH: f64 = 900.0;
/// How long after a team is exterminated the battle is over, its clients told who won.
/// The user's choice.
const EXTERMINATION_DELAY: f64 = 5.0;
/// How long a battle stays over, showing who won, before its clients are sent back to
/// their garage. The user's choice.
const AFTER_BATTLE_LENGTH: f64 = 3.0;
/// How long a battle waits for its clients to be ready, done loading, before counting
/// down anyway. Our choice: a slow machine loading a map.
const READY_WAIT: f64 = 60.0;

/// Why a battle is over, numbered as the clients know it, `FINISH_REASON`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    /// A team has no vehicle left alive.
    Extermination = 1,
    /// Its time is up.
    Timeout = 3,
}

/// See the module's documentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArenaPeriod {
    /// Waiting for its clients to be ready, since when.
    Waiting(f64),
    /// Counting down, until when.
    Countdown(f64),
    /// Fighting, until when.
    Battle(f64),
    /// Still fighting, a team exterminated: over at `at`, won by `winner`, or a draw.
    Exterminated {
        /// The team left alive, none for a draw.
        winner: Option<Team>,
        /// When the battle is over, [`EXTERMINATION_DELAY`] after.
        at: f64,
    },
    /// Over: won by a team, or a draw, why, and until when its clients stay before they
    /// are sent back.
    AfterBattle {
        /// The team that won, none for a draw.
        winner: Option<Team>,
        /// Why it is over.
        reason: FinishReason,
        /// When its clients are sent back to their garage.
        until: f64,
    },
}

impl ArenaPeriod {

    /// Waiting from `now`.
    pub fn new(now: f64) -> Self {
        Self::Waiting(now)
    }

    /// The period it goes to at `now`, if due: the countdown once its clients are all
    /// `ready`, or after [`READY_WAIT`] whoever is; the battle once counted down; over
    /// [`EXTERMINATION_DELAY`] after a team is `exterminated` while fighting, its enemy
    /// the winner as given, or none for a draw, or once its time is up, a draw.
    pub fn next(self, now: f64, ready: bool, exterminated: Option<Option<Team>>) -> Option<Self> {
        match (self, exterminated) {
            (Self::Waiting(since), _) if ready || now >= since + READY_WAIT => Some(Self::Countdown(now + PREBATTLE_LENGTH)),
            (Self::Countdown(until), _) if now >= until => Some(Self::Battle(now + BATTLE_LENGTH)),
            (Self::Battle(_), Some(winner)) => Some(Self::Exterminated {
                winner,
                at: now + EXTERMINATION_DELAY,
            }),
            (Self::Battle(until), None) if now >= until => Some(Self::after_battle(None, FinishReason::Timeout, now)),
            (Self::Exterminated { winner, at }, _) if now >= at => Some(Self::after_battle(winner, FinishReason::Extermination, now)),
            _ => None,
        }
    }

    /// Over from `now`, won by this team for this reason.
    fn after_battle(winner: Option<Team>, reason: FinishReason, now: f64) -> Self {
        Self::AfterBattle {
            winner,
            reason,
            until: now + AFTER_BATTLE_LENGTH,
        }
    }

    /// Whether the battle is on: bots drive and fire, and players fire.
    pub fn fighting(self) -> bool {
        matches!(self, Self::Battle(_) | Self::Exterminated { .. })
    }

    /// Whether it has been over for long enough: its clients go back to their garage.
    pub fn done(self, now: f64) -> bool {
        matches!(self, Self::AfterBattle { until, .. } if now >= until)
    }

    /// Its `updateArena` of the `PERIOD` kind: `(period, end time, length, extra)`, pickled
    /// then compressed. The extra is empty, but once over it is `(winner, reason)`. There is
    /// none while waiting, nor once exterminated, which is still the battle for the clients.
    pub fn arena_update(self) -> io::Result<Option<(u8, Bytes)>> {

        let (period, until, length, extra) = match self {
            Self::Waiting(_) |
            Self::Exterminated { .. } => return Ok(None),
            Self::Countdown(until) => (ARENA_PERIOD_PREBATTLE, until, PREBATTLE_LENGTH, PickleValue::List(Vec::new())),
            Self::Battle(until) => (ARENA_PERIOD_BATTLE, until, BATTLE_LENGTH, PickleValue::List(Vec::new())),
            Self::AfterBattle { winner, reason, until } => {
                let extra = PickleValue::Tuple(vec![
                    PickleValue::I64(winner_wire(winner).into()),
                    PickleValue::I64(reason as i64),
                ]);
                (ARENA_PERIOD_AFTERBATTLE, until, AFTER_BATTLE_LENGTH, extra)
            }
        };

        let info = PickleValue::Tuple(vec![
            PickleValue::I64(period.into()),
            PickleValue::F64(until),
            PickleValue::I64(length as i64),
            extra,
        ]);
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        pickle::to_writer(&mut encoder, &info)?;
        Ok(Some((ARENA_UPDATE_PERIOD, Bytes(encoder.finish()?))))

    }

}

/// A battle's winner as its clients number it: its team, or [`NO_WINNER`] for a draw.
pub fn winner_wire(winner: Option<Team>) -> u8 {
    winner.map_or(NO_WINNER, |team| team as u8)
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn ends_on_extermination_or_timeout() {

        let now = 100.0;
        let ago = now - 1.0;
        let later = now + 60.0;

        // Fighting on, until a team is exterminated: still a while, then its enemy wins,
        // or nobody.
        assert_eq!(ArenaPeriod::Battle(later).next(now, true, None), None);
        let Some(exterminated @ ArenaPeriod::Exterminated { winner: Some(Team::Two), .. }) = ArenaPeriod::Battle(later).next(now, true, Some(Some(Team::Two))) else {
            panic!("not exterminated");
        };
        assert!(exterminated.fighting());
        assert_eq!(exterminated.next(now, true, Some(Some(Team::Two))), None);
        let due = ArenaPeriod::Exterminated {
            winner: Some(Team::Two),
            at: ago,
        };
        let Some(ArenaPeriod::AfterBattle { winner, reason, .. }) = due.next(now, true, Some(Some(Team::Two))) else {
            panic!("not over");
        };
        assert_eq!((winner, reason), (Some(Team::Two), FinishReason::Extermination));

        // Out of time, a draw.
        let Some(ArenaPeriod::AfterBattle { winner, reason, .. }) = ArenaPeriod::Battle(ago).next(now, true, None) else {
            panic!("not over");
        };
        assert_eq!((winner, reason), (None, FinishReason::Timeout));

        // Over, it stays so, done once its time is up.
        let over = ArenaPeriod::after_battle(Some(Team::One), FinishReason::Extermination, now);
        assert_eq!(over.next(now, true, Some(Some(Team::One))), None);
        assert!(!over.done(now) && !over.fighting());
        let done = ArenaPeriod::after_battle(Some(Team::One), FinishReason::Extermination, ago - AFTER_BATTLE_LENGTH);
        assert!(done.done(now));

    }

}
