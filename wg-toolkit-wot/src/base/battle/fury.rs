//! A vehicle's semi-automatic loading, a T803's, see [`BattleFury`].

use crate::game::item_defs::BattleFuryDef;
use crate::game::schema;


/// A vehicle's semi-automatic loading, see [`BattleFuryDef`]: each enemy it hits raises
/// its level, each it destroys more, up to its highest, each level reloading its gun
/// faster; it loses a level each time its definition's duration passes without a hit.
#[derive(Debug, Clone)]
pub struct BattleFury {
    /// How it gains, keeps and uses its levels.
    def: BattleFuryDef,
    /// Its level, from 0 to its definition's highest.
    level: u8,
    /// The game time it last gained or lost a level at, its level lasting its
    /// definition's duration from then.
    since: f64,
}

impl BattleFury {

    /// One of this definition, at level 0.
    pub fn new(def: BattleFuryDef) -> Self {
        Self { def, level: 0, since: 0.0 }
    }

    /// Its vehicle hit an enemy at game time `now`, destroying it if `killed`: it gains
    /// its definition's levels for a hit, and for a kill, up to its highest, its level
    /// lasting from now.
    pub fn hit(&mut self, now: f64, killed: bool) {
        let kill_gain = if killed { self.def.gain_per_kill } else { 0 };
        let gain = self.def.gain_per_hit.saturating_add(kill_gain);
        self.level = self.level.saturating_add(gain).min(self.def.max_level);
        self.since = now;
    }

    /// Step it at game time `now`: it loses a level once its level's duration ends, the
    /// next lasting from then. Whether its level changed.
    pub fn step(&mut self, now: f64) -> bool {

        if self.level == 0 || now < self.ends_at() {
            return false;
        }

        self.since = self.ends_at();
        self.level -= 1;
        true

    }

    /// The game time its level ends at, without a hit.
    fn ends_at(&self) -> f64 {
        self.since + f64::from(self.def.duration)
    }

    /// The factor of its gun's reload time at its level, its definition's bonus taken
    /// off for each.
    pub fn reload_factor(&self) -> f32 {
        1.0 - self.def.reload_bonus * f32::from(self.level)
    }

    /// Where it is, as its clients show it: its level, and when it ends.
    pub fn status(&self) -> schema::BattleFuryState {
        schema::BattleFuryState {
            currentLevel: self.level,
            maxLevel: self.def.max_level,
            timeInterval: schema::TimeInterval {
                startTime: self.since as f32,
                endTime: self.ends_at() as f32,
            },
        }
    }

}
