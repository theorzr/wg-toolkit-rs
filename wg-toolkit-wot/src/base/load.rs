//! How busy the base app is, as it tells the app above in its status, see
//! `Message::Status`: the time it spends working over the time its ticks take at their
//! rate, measured over a second. Its wait for packets between ticks isn't work. Falling
//! behind, it runs fewer ticks than due in that second, and its load goes above 1.

use std::time::{Duration, Instant};

use super::TICK;


/// How long each measure lasts. Our choice: the app above is told at most once a second.
const MEASURE: Duration = Duration::from_secs(1);
/// How much the load changes before the app above is told again. Our choice.
const NOTICEABLE_CHANGE: f32 = 0.05;


/// The load of a base app, measured as it runs, see the module's documentation.
#[derive(Debug)]
pub struct TickLoad {
    /// When the current measure started.
    since: Instant,
    /// How long it waited for packets since.
    waited: Duration,
    /// How many ticks it ran since.
    ticks: u32,
    /// The last measure's load, 0 before the first.
    load: f32,
}

impl TickLoad {

    /// A load measured from now.
    pub fn new() -> Self {
        Self {
            since: Instant::now(),
            waited: Duration::ZERO,
            ticks: 0,
            load: 0.0,
        }
    }

    /// The base app ran a tick.
    pub fn ticked(&mut self) {
        self.ticks += 1;
    }

    /// The base app waited this long for packets.
    pub fn waited(&mut self, waited: Duration) {
        self.waited += waited;
    }

    /// End the current measure if it lasted long enough, starting the next.
    pub fn measure(&mut self) {

        let elapsed = self.since.elapsed();
        if elapsed < MEASURE || self.ticks == 0 {
            return;
        }

        let worked = elapsed.saturating_sub(self.waited);
        self.load = worked.as_secs_f32() / (self.ticks as f32 * TICK.as_secs_f32());

        self.since = Instant::now();
        self.waited = Duration::ZERO;
        self.ticks = 0;

    }

    /// The last measure's load.
    pub fn load(&self) -> f32 {
        self.load
    }

    /// Whether the load changed enough from this one, last told, to be told again.
    pub fn differs(&self, told_load: f32) -> bool {
        (self.load - told_load).abs() >= NOTICEABLE_CHANGE
    }

}
