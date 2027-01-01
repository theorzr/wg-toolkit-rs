//! Measuring how busy an app is.

use std::time::Duration;


/// How much available time each measure of a load covers. Our choice.
const LOAD_MEASURE: Duration = Duration::from_secs(1);


/// Measures how busy an app is, as a load: the time its work took, compared to the time it
/// should have taken at most.
///
/// The load is 0 when the app only waits, and 1 when it works all the time it has. Above 1,
/// it is late: the ticks of a base app take longer than the time between two of them, say.
#[derive(Debug, Clone, Default)]
pub struct LoadMeter {
    /// The load as last measured, 0 before the first measure.
    load: f32,
    /// The time worked during the current measure.
    worked: Duration,
    /// The time the app had during the current measure.
    available: Duration,
}

impl LoadMeter {

    /// The load of an app starting now, not measured yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The load as last measured, 0 before the first measure.
    pub fn load(&self) -> f32 {
        self.load
    }

    /// Count this time the app worked, not waiting, and this time it had to do so.
    pub fn update(&mut self, worked: Duration, available: Duration) {

        self.worked += worked;
        self.available += available;

        if self.available >= LOAD_MEASURE {
            self.load = self.worked.as_secs_f32() / self.available.as_secs_f32();
            self.worked = Duration::ZERO;
            self.available = Duration::ZERO;
        }

    }

}


#[cfg(test)]
mod tests {

    use super::*;

    /// The load is that of the last whole measure, above 1 when the work took too long.
    #[test]
    fn measures_work() {

        let mut meter = LoadMeter::new();

        meter.update(LOAD_MEASURE / 4, LOAD_MEASURE / 2);
        assert_eq!(meter.load(), 0.0);
        meter.update(LOAD_MEASURE / 2, LOAD_MEASURE / 2);
        assert_eq!(meter.load(), 0.75);

        meter.update(LOAD_MEASURE * 3 / 2, LOAD_MEASURE);
        assert_eq!(meter.load(), 1.5);
        meter.update(Duration::ZERO, LOAD_MEASURE);
        assert_eq!(meter.load(), 0.0);

    }

}
