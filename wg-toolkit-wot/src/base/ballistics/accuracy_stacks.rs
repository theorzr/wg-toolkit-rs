//! A gun more accurate the longer its vehicle stays slow, as the server runs it, see
//! [`GunAccuracyStacks`]: from its battle's start, it gains a level after each gain time
//! spent slow enough, each less dispersed, its top one stabilized too. Faster, its
//! progress pauses; a shot drops it back.
//!
//! ```text
//!   slow enough   a level after each gain time, until its top one
//!   too fast      its progress toward the next level kept, paused
//!   a shot        back to its level after a shot, its progress lost
//! ```

use crate::game::item_defs::AccuracyStacksDef;


/// A gun's accuracy levels, see the module's documentation.
#[derive(Debug, Clone)]
pub struct GunAccuracyStacks {
    /// Its levels, how they are gained, and what they do.
    def: AccuracyStacksDef,
    /// Its level.
    level: u8,
    /// Whether its battle fights: it gains levels only then.
    started: bool,
    /// Its progress toward its next level, in seconds, banked while paused.
    banked_time: f32,
    /// The game time it gains again since, while slow enough, none paused or at its top
    /// level.
    gaining_since: Option<f64>,
    /// Whether it changed since its clients were last told, see [`Self::take_changed`].
    changed: bool,
}

impl GunAccuracyStacks {

    /// Accuracy levels of this definition, at their initial level, gained once its
    /// battle fights, see [`Self::start`].
    pub fn new(def: AccuracyStacksDef) -> Self {
        Self {
            level: def.initial_level,
            def,
            started: false,
            banked_time: 0.0,
            gaining_since: None,
            changed: true,
        }
    }

    /// Its battle fights: it gains levels from its next settle on.
    pub fn start(&mut self) {
        self.started = true;
    }

    /// Bring it to game time `now`, its vehicle going this fast, in km/h: the levels due
    /// are gained, then it gains on while slow enough, its progress paused else.
    pub fn settle(&mut self, now: f64, speed_kmh: f32) {

        if !self.started || self.level >= self.def.max_level {
            return;
        }
        let slow = speed_kmh <= self.def.max_gain_speed;

        let Some(mut since) = self.gaining_since else {
            if slow {
                self.gaining_since = Some(now);
                self.changed = true;
            }
            return;
        };

        while now >= since + f64::from(self.def.gain_time - self.banked_time) {
            since += f64::from(self.def.gain_time - self.banked_time);
            self.level += 1;
            self.banked_time = 0.0;
            self.changed = true;
            if self.level >= self.def.max_level {
                self.gaining_since = None;
                return;
            }
        }

        if slow {
            self.gaining_since = Some(since);
        } else {
            self.banked_time += (now - since) as f32;
            self.gaining_since = None;
            self.changed = true;
        }

    }

    /// Its gun fired: back to its level after a shot, its progress lost, gaining again
    /// from its next settle.
    pub fn fired(&mut self) {
        self.level = self.def.level_after_shot;
        self.banked_time = 0.0;
        self.gaining_since = None;
        self.changed = true;
    }

    /// Its definition.
    pub fn def(&self) -> &AccuracyStacksDef {
        &self.def
    }

    /// Its level.
    pub fn level(&self) -> u8 {
        self.level
    }

    /// Whether it is at its top level: its gun is stabilized.
    pub fn stabilized(&self) -> bool {
        self.level >= self.def.max_level
    }

    /// What its gun's dispersion is multiplied by at its level.
    pub fn dispersion_factor(&self) -> f32 {
        self.def.dispersion_factor(self.level)
    }

    /// Its progress toward its next level banked while paused, in seconds.
    pub fn banked_time(&self) -> f32 {
        self.banked_time
    }

    /// The game times it gains again since and gains its next level at, while it gains.
    pub fn next_gain(&self) -> Option<(f64, f64)> {
        let since = self.gaining_since?;
        Some((since, since + f64::from(self.def.gain_time - self.banked_time)))
    }

    /// Whether it changed since last asked, which its clients are to be told.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// A Leopard 120 Verbessert's: 4 levels of 5 s each below 20 km/h.
    fn stacks() -> GunAccuracyStacks {
        GunAccuracyStacks::new(AccuracyStacksDef {
            max_level: 4,
            initial_level: 0,
            level_after_shot: 0,
            level_dispersion_bonus: 0.04,
            max_dispersion_bonus: 0.95,
            max_gain_speed: 20.0,
            gain_time: 5.0,
            stabilize_bonus: 0.7,
        })
    }

    #[test]
    fn gains_its_levels_while_slow() {

        let mut stacks = stacks();
        stacks.settle(0.0, 0.0);
        assert_eq!(stacks.next_gain(), None);

        stacks.start();
        stacks.settle(0.0, 0.0);
        stacks.settle(12.0, 10.0);
        assert_eq!(stacks.level(), 2);
        assert_eq!(stacks.next_gain(), Some((10.0, 15.0)));

        // Too fast: paused 2 s in, then on for the 3 s left.
        stacks.settle(12.0, 40.0);
        assert_eq!((stacks.level(), stacks.next_gain()), (2, None));
        stacks.settle(40.0, 0.0);
        assert_eq!(stacks.next_gain(), Some((40.0, 43.0)));
        stacks.settle(60.0, 0.0);
        assert!(stacks.stabilized());
        assert!((stacks.dispersion_factor() - 0.84).abs() < 1e-6);

        stacks.fired();
        assert_eq!((stacks.level(), stacks.banked_time()), (0, 0.0));

    }

}
