//! When the ticks of an app are due, see [`TickClock`].

use std::time::{Duration, Instant};

use super::TICK;


/// How late the ticks may be before those missed are dropped. Our choice: a shorter stall is caught up without the players
/// losing any game time.
const LATENESS_MOST: Duration = Duration::from_secs(1);


/// Counts the ticks of an app, one every [`TICK`], and tells its game time from them.
///
/// When a tick comes late, the next ones are due right after each other until the clock has caught up. Past
/// [`LATENESS_MOST`], the app gives up on the ticks it missed: its game time stands still for as long, instead of falling ever
/// further behind.
///
/// ```text
///   real time    0    100   200   300   400   500
///   on time      │ 1   │ 2   │ 3   │ 4   │ 5   │
///   a bit late   │ 1   │ 2  ······  │3│4│ 5   │      caught up
///   too late     │ 1   │ 2  ·······(over 1 s)······· │ 3   │ 4   │
/// ```
#[derive(Debug)]
pub struct TickClock {
    /// How many ticks ended, wrapping around.
    ended: u32,
    /// When the tick in progress is due to end.
    next: Instant,
}

impl TickClock {

    /// A clock whose first tick starts now.
    pub fn new(now: Instant) -> Self {
        Self { ended: 0, next: now + TICK }
    }

    /// How many ticks ended, wrapping around.
    pub fn ended(&self) -> u32 {
        self.ended
    }

    /// When the tick in progress is due to end.
    pub fn next(&self) -> Instant {
        self.next
    }

    /// Whether the tick in progress is due to end.
    pub fn is_due(&self, now: Instant) -> bool {
        now >= self.next
    }

    /// Give up on the ticks missed if they are too late, returning how long that was.
    pub fn drop_late(&mut self, now: Instant) -> Option<Duration> {
        let late = now.saturating_duration_since(self.next);
        if late > LATENESS_MOST {
            self.next = now;
            Some(late)
        } else {
            None
        }
    }

    /// The tick in progress ended, whenever that is: the next one is due [`TICK`] after it was.
    pub fn end_tick(&mut self) {
        self.ended = self.ended.wrapping_add(1);
        self.next += TICK;
    }

    /// The game time, in seconds: the ticks that ended, and what has passed of the one in progress. It stops at the end of
    /// that tick while it is late, and never goes back.
    pub fn game_time(&self, now: Instant) -> f64 {
        let left = self.next.saturating_duration_since(now).min(TICK);
        f64::from(self.ended) * TICK.as_secs_f64() + (TICK - left).as_secs_f64()
    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// The game time follows the real one, stops while a tick is late, and goes on from there.
    #[test]
    fn follows_ticks() {

        let start = Instant::now();
        let mut clock = TickClock::new(start);
        assert_eq!(clock.game_time(start), 0.0);
        assert!((clock.game_time(start + TICK / 2) - 0.05).abs() < 1e-9);
        assert!(!clock.is_due(start + TICK / 2) && clock.is_due(start + TICK));

        // The first tick ends two and a half ticks after the start: the second one is due already.
        let late = start + TICK * 5 / 2;
        assert!((clock.game_time(late) - 0.1).abs() < 1e-9);
        assert_eq!(clock.drop_late(late), None);
        clock.end_tick();
        assert!((clock.game_time(late) - 0.2).abs() < 1e-9 && clock.is_due(late));
        clock.end_tick();
        assert!((clock.game_time(late) - 0.25).abs() < 1e-9 && !clock.is_due(late));
        assert_eq!(clock.ended(), 2);

    }

    /// Ticks too late are dropped, but for the one in progress, and the game time doesn't jump.
    #[test]
    fn drops_late_ticks() {

        let start = Instant::now();
        let mut clock = TickClock::new(start);
        let late = start + TICK + LATENESS_MOST * 3;
        let before = clock.game_time(late);
        assert_eq!(clock.drop_late(late), Some(LATENESS_MOST * 3));
        assert_eq!(clock.game_time(late), before);

        assert!(clock.is_due(late));
        clock.end_tick();
        assert!(!clock.is_due(late));
        assert_eq!((clock.ended(), clock.next()), (1, late + TICK));

    }

}
