//! The drive harness: how closely our hull follows the real server, on drives captured
//! from it, see `base::battle::physics::captured`, replayed through our physics in windows, each
//! starting from the real state. Each drive is replayed several ways, see
//! [`ReplayRun`]: the drives are replayed together, each its replays together, on
//! threads of their own taking turns on the CPU, see [`ThreadSlots`], and each drive's
//! report is printed whole once it is done.
//!
//! A drive's header may give the harness a guard against regressions:
//! `# max_median_error,<1 s>,<3 s>`, the median errors over the [`WINDOWS`] the hull
//! must stay under, in metres.

use std::time::{Duration, Instant};
use std::sync::{Condvar, Mutex};
use std::path::{Path, PathBuf};
use std::fmt::Write;
use std::thread;
use std::fs;

use wgtk::program::ProgramResult;
use wgtk::res::fs::ResFilesystem;

use crate::base::battle::physics::{wrap_angle, CapturedDrive, CapturedPose, CapturedReplay, Hull, Rubble, Vehicle, World};
use crate::DriveHarnessArgs;
use crate::base::TICK;


/// The delays the controls are swept over, in seconds after a drive's own, see
/// `captured::CONTROL_DELAY`. Our choice: two ticks' worth around it, in fifths of a
/// tick.
const DELAY_SWEEP: [f64; 6] = [-0.04, -0.02, 0.0, 0.02, 0.04, 0.06];

/// How long the windows the drives are replayed in last, in seconds, the first the delays
/// are swept over: `max_median_error` gives the median error each must stay under, in
/// this order. Our choice: 1 s shows how the hull answers its controls, 3 s how it drifts.
const WINDOWS: [f64; 2] = [1.0, 3.0];

/// The spans of a drive, in seconds of its capture, where its vehicle pushes the other
/// vehicles, whose errors are compared alone and with them. Our choice: the Pershing's
/// drive pushing two others.
const PUSH_SPANS: [(f64, f64); 3] = [
    (254.0, 258.0),
    (267.0, 271.0),
    (272.0, 282.0),
];

/// How far the real vehicle must move over a window for it to count, in metres. Our
/// choice: standing windows would count as perfect and hide the errors.
const MOVED: f32 = 0.5;

/// How long [`tilt_errors`] lets a hull rest, in seconds.
const REST_TIME: f32 = 3.0;

/// How many of a drive's positions [`tilt_errors`] lets a hull rest at: one in this
/// many. Our choice: a rest takes as long as 30 ticks of a replay.
const REST_EVERY: usize = 10;

/// How many parts a drive's rests, see [`tilt_errors`], are split into, each run as a
/// replay is. Our choice: resting the hull at a tenth of the positions takes as long as
/// about three replays, split so it ends with them.
const TILT_PARTS: usize = 8;

/// How often the harness says how far into a drive's replays it is, and about how long
/// it has left, see [`DriveProgress`]. Our choice: a drive on a large map takes minutes.
const PROGRESS_EVERY: Duration = Duration::from_secs(15);

/// How many of the windows ending furthest from the real server each guarded report
/// lists, see [`Errors::report_worst`]. Our choice.
const WORST_COUNT: usize = 6;


/// Replays the drives the arguments give, files or directories of them, and prints
/// each one's report: fails if one doesn't stay under its guard.
pub fn run(args: DriveHarnessArgs, game_dir: &Path) -> ProgramResult<()> {

    let res = ResFilesystem::new(game_dir.join("res"))
        .map_err(|e| format!("Failed to open resource filesystem: {e}"))?;
    let threads = args.threads
        .unwrap_or_else(|| thread::available_parallelism().map_or(1, |threads| threads.get()));
    let slots = ThreadSlots::new(threads);
    let paths = drive_paths(&args.drives)?;

    // The drives are replayed together, each printing its report once done; the medians
    // they had to stay under and didn't fail the run once they are all done.
    println!("Replaying {} drives on {threads} threads", paths.len());
    let failures = thread::scope(|scope| {
        let handles = paths.iter()
            .map(|path| scope.spawn(|| replay_drive(path, &res, &slots)))
            .collect::<Vec<_>>();
        handles.into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }

}

/// The drives among these paths, sorted: the files, and the `.csv` files of the
/// directories.
fn drive_paths(paths: &[PathBuf]) -> ProgramResult<Vec<PathBuf>> {

    let mut drives = Vec::new();
    for path in paths {
        if path.is_dir() {
            let entries = fs::read_dir(path)
                .map_err(|e| format!("Failed to read the directory {}: {e}", path.display()))?;
            for entry in entries {
                let entry = entry.map_err(|e| format!("Failed to read the directory {}: {e}", path.display()))?;
                if entry.path().extension().is_some_and(|extension| extension == "csv") {
                    drives.push(entry.path());
                }
            }
        } else {
            drives.push(path.clone());
        }
    }

    drives.sort();
    Ok(drives)

}

/// Replays the drive at `path` every way the harness does, its replays together as the
/// `slots` let them, and prints its report once done: returns the median errors it had
/// to stay under and didn't, or why it couldn't be replayed.
fn replay_drive(path: &Path, res: &ResFilesystem, slots: &ThreadSlots) -> Vec<String> {

    // The drive, and its vehicle set up as it was, on its map, among the others.
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    let csv = match fs::read_to_string(path) {
        Ok(csv) => csv,
        Err(e) => return vec![format!("{name}: Failed to read the drive: {e}")],
    };
    let drive = match CapturedDrive::parse(&csv) {
        Ok(drive) => drive,
        Err(e) => return vec![format!("{name}: Failed to read the drive: {e}")],
    };
    let replay = match CapturedReplay::new(&drive, res) {
        Ok(replay) => replay,
        Err(e) => return vec![format!("{name}: Failed to load the drive's vehicle or map: {e}")],
    };
    let guards = guards_of(&csv);

    // Every way it is replayed, once each: two ways wanting the same replay share it.
    let mut runs = Vec::<ReplayRun>::new();
    for run in ReplayRun::wanted(&drive, &guards) {
        if !runs.contains(&run) {
            runs.push(run);
        }
    }

    // All its replays at once, and the hull rested along it meanwhile.
    let progress = DriveProgress::new(name, &drive, runs.len());
    let replay = &replay;
    let progress = &progress;
    let mut tilt = None;
    let results = thread::scope(|scope| {
        let tilt_handle = drive.space.is_some()
            .then(|| scope.spawn(|| tilt_errors(replay, slots)));
        let handles = runs.iter()
            .enumerate()
            .map(|(index, &run)| scope.spawn(move || {
                (run, slots.run(|| replayed_errors(replay, run, index, progress)))
            }))
            .collect::<Vec<_>>();
        tilt = tilt_handle.map(|handle| handle.join().unwrap());
        handles.into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    // Its report, written whole before it is printed, so that the drives' reports don't
    // mix: how it rests, how its errors go with the delay, how the pushes go, and how it
    // does against its guard.
    let mut report = String::new();
    writeln!(
        report,
        "{name} ({}): {} controls, {} positions over {:.0} s, {:?}",
        replay.vehicle_def.name,
        drive.controls.len(),
        drive.poses.len(),
        drive.poses.last().unwrap().t - drive.poses[0].t,
        replay.vehicle_def.mobility_def,
    ).unwrap();

    if let Some([(pitch, pitch_90), (roll, roll_90)]) = tilt {
        writeln!(
            report,
            "  tilt settled: pitch {pitch:.2} / {pitch_90:.2}°, roll {roll:.2} / {roll_90:.2}° (median / 90%)",
        ).unwrap();
    }

    for offset in DELAY_SWEEP {
        let delay = drive.control_delay + offset;
        let run = ReplayRun { window: WINDOWS[0], delay, with_others: true };
        report += &run_errors(&results, run).report(&format!("  delay {delay}"));
    }

    let delay = drive.control_delay;
    if !drive.others.is_empty() {
        for window in WINDOWS {
            let alone = run_errors(&results, ReplayRun { window, delay, with_others: false });
            let with = run_errors(&results, ReplayRun { window, delay, with_others: true });
            for (from, to) in PUSH_SPANS {
                let (alone, alone_yaw, count) = alone.median_between(from, to);
                let (with, with_yaw, _) = with.median_between(from, to);
                writeln!(
                    report,
                    "  {window} s windows from {from} to {to} s: {alone:.2} m {alone_yaw:.1}° alone, {with:.2} m {with_yaw:.1}° with the others ({count})",
                ).unwrap();
            }
        }
    }

    let mut failures = Vec::new();
    for &(window, max) in &guards {
        let errors = run_errors(&results, ReplayRun { window, delay, with_others: true });
        report += &errors.report(&format!("  {window} s windows"));
        report += &errors.report_worst(WORST_COUNT);
        let median = errors.median_distance();
        if median > max {
            failures.push(format!("{name}: median error over {window} s windows: {median} m"));
        }
    }

    print!("{report}");
    failures

}

/// The guards a drive's header gives, its `# max_median_error,` line: the median
/// distance errors its replays must stay under, in metres, by the length of their
/// windows in seconds, see [`WINDOWS`].
fn guards_of(csv: &str) -> Vec<(f64, f32)> {
    csv.lines()
        .find_map(|line| line.strip_prefix("# max_median_error,"))
        .map(|values| {
            WINDOWS.into_iter()
                .zip(values.split(',').filter_map(|value| value.parse().ok()))
                .collect()
        })
        .unwrap_or_default()
}

/// The errors of the replay run so, among a drive's results.
fn run_errors(results: &[(ReplayRun, Errors)], run: ReplayRun) -> &Errors {
    results.iter()
        .find(|(result_run, _)| *result_run == run)
        .map(|(_, errors)| errors)
        .unwrap()
}

// -- The replays --

/// One way a drive is replayed, each on a thread of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ReplayRun {
    /// How long each window lasts, in seconds.
    window: f64,
    /// How long after the client sent them the controls apply, in seconds, see
    /// `captured::CONTROL_DELAY`.
    delay: f64,
    /// Whether the other vehicles of the drive are there to collide with.
    with_others: bool,
}

impl ReplayRun {

    /// Every way the harness replays the drive, some twice: over the first of the
    /// [`WINDOWS`] at each delay of the [`DELAY_SWEEP`], over each window alone and with
    /// the other vehicles if there are some, and over each window its `guards` are for.
    fn wanted(drive: &CapturedDrive, guards: &[(f64, f32)]) -> Vec<Self> {

        let delay = drive.control_delay;
        let mut runs = DELAY_SWEEP
            .map(|offset| Self { window: WINDOWS[0], delay: delay + offset, with_others: true })
            .to_vec();

        if !drive.others.is_empty() {
            for window in WINDOWS {
                runs.push(Self { window, delay, with_others: false });
                runs.push(Self { window, delay, with_others: true });
            }
        }

        for &(window, _) in guards {
            runs.push(Self { window, delay, with_others: true });
        }

        runs

    }

}

/// Replays the drive as `run` says, the replay of this index, see
/// [`CapturedReplay::window`]: in windows one after the other, what our hull broke kept
/// from a window to the next, and the errors at their ends, but for the windows its
/// vehicle collided with another in, see [`CapturedDrive::vehicle_contact_between`].
fn replayed_errors(replay: &CapturedReplay, run: ReplayRun, index: usize, progress: &DriveProgress) -> Errors {

    let poses = &replay.drive.poses;
    let mut errors = Errors::default();
    // A window that starts as the real vehicle drives through a house finds the walls it
    // already broke down.
    let mut rubble = Rubble::default();

    let mut start = 1;
    while start < poses.len() {
        progress.reached(index, poses[start].t);
        let window = replay.window(start, run.window, run.delay, run.with_others, &mut rubble, |_, _| {});
        let Some((end, vehicle)) = window else { break };
        if !replay.drive.vehicle_contact_between(poses[start].t, poses[end].t) {
            errors.add(poses[start], poses[end], &vehicle.hull);
        }
        start = end;
    }

    progress.replay_done(index);
    errors

}

// -- The rests --

/// How far the hull, left to rest on its suspension for [`REST_TIME`] where the real
/// vehicle was, tilts from it: the median and 90th percentile pitch and roll errors, in
/// degrees, over one in [`REST_EVERY`] positions, those it rests on the ground at. The
/// positions are split into [`TILT_PARTS`], run together as the `slots` let them.
fn tilt_errors(replay: &CapturedReplay, slots: &ThreadSlots) -> [(f32, f32); 2] {

    let poses = replay.drive.poses.iter()
        .step_by(REST_EVERY)
        .copied()
        .collect::<Vec<_>>();
    let part = poses.len().div_ceil(TILT_PARTS).max(1);
    let tilts = thread::scope(|scope| {
        let handles = poses.chunks(part)
            .map(|poses| scope.spawn(move || slots.run(|| {
                poses.iter()
                    .filter_map(|pose| settled_tilt_error(pose, replay))
                    .collect::<Vec<_>>()
            })))
            .collect::<Vec<_>>();
        handles.into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });

    let pitch = tilts.iter().map(|tilt| tilt[0]).collect::<Vec<_>>();
    let roll = tilts.iter().map(|tilt| tilt[1]).collect::<Vec<_>>();
    [pitch, roll].map(|errors| {
        let (median, p90, _) = Errors::stats(&errors);
        (median.to_degrees(), p90.to_degrees())
    })

}

/// How far the hull, left to rest on its suspension for [`REST_TIME`] where the real
/// vehicle was at this position, out of its siege mode, pitches and rolls from it, in
/// radians, if it rests on the ground.
fn settled_tilt_error(pose: &CapturedPose, replay: &CapturedReplay) -> Option<[f32; 2]> {

    let mut world = World::new(replay.space.clone(), None);
    let me = world.add(Vehicle::new(
        pose.position,
        pose.direction,
        replay.mobility_def.clone(),
        replay.vehicle_def.aiming_def.clone(),
    ));
    for _ in 0..(REST_TIME / TICK.as_secs_f32()) as usize {
        world.step(TICK.as_secs_f32());
    }
    let hull = &world.vehicle(me).hull;
    if hull.airborne {
        return None;
    }

    let direction = hull.direction();
    Some([
        wrap_angle(direction.y - pose.direction.y).abs(),
        wrap_angle(direction.x - pose.direction.x).abs(),
    ])

}

// -- The reports --

/// The errors at the end of a replay's windows, and when each window starts.
#[derive(Debug, Default)]
pub struct Errors {
    /// How far from the real vehicle it ends on the ground plane, in metres.
    distance: Vec<f32>,
    /// How far above or below the real vehicle it ends, in metres.
    height: Vec<f32>,
    /// How far its yaw ends from the real vehicle's, in radians.
    yaw: Vec<f32>,
    /// When each window starts, in seconds of the drive.
    starts: Vec<f64>,
}

impl Errors {

    /// Adds the errors of the hull at the end of the window starting `from`, against the
    /// `real` vehicle there, if the real vehicle moved far enough to count, see
    /// [`MOVED`].
    pub fn add(&mut self, from: CapturedPose, real: CapturedPose, hull: &Hull) {
        let moved = (real.position - from.position).with_y(0.0).length();
        if moved >= MOVED {
            self.distance.push((hull.position - real.position).with_y(0.0).length());
            self.height.push((hull.position.y - real.position.y).abs());
            self.yaw.push(wrap_angle(hull.yaw() - real.direction.z).abs());
            self.starts.push(from.t);
        }
    }

    /// The line saying its median, 90th percentile and largest errors, after `label`.
    pub fn report(&self, label: &str) -> String {

        let (d50, d90, dmax) = Self::stats(&self.distance);
        let (h50, h90, hmax) = Self::stats(&self.height);
        let (y50, y90, ymax) = Self::stats(&self.yaw);

        format!(
            "{label}: {} windows, distance {d50:.2} / {d90:.2} / {dmax:.2} m, height {h50:.2} / {h90:.2} / {hmax:.2} m, yaw {:.1} / {:.1} / {:.1}° (median / 90% / max)\n",
            self.distance.len(),
            y50.to_degrees(),
            y90.to_degrees(),
            ymax.to_degrees(),
        )

    }

    /// The median, the 90th percentile and the maximum, 0 without values.
    fn stats(values: &[f32]) -> (f32, f32, f32) {
        let mut sorted = values.to_vec();
        sorted.sort_by(f32::total_cmp);
        let Some(last) = sorted.len().checked_sub(1) else { return (0.0, 0.0, 0.0) };
        (sorted[last / 2], sorted[(last as f32 * 0.9) as usize], sorted[last])
    }

    /// The median distance error in metres and yaw error in degrees of the windows
    /// starting between two times, and how many.
    fn median_between(&self, from: f64, to: f64) -> (f32, f32, usize) {

        let within = (0..self.starts.len())
            .filter(|&index| (from..to).contains(&self.starts[index]))
            .collect::<Vec<_>>();
        if within.is_empty() {
            return (0.0, 0.0, 0);
        }

        let distances = within.iter().map(|&index| self.distance[index]).collect::<Vec<_>>();
        let yaws = within.iter().map(|&index| self.yaw[index]).collect::<Vec<_>>();
        (Self::stats(&distances).0, Self::stats(&yaws).0.to_degrees(), within.len())

    }

    /// The median distance error, in metres.
    fn median_distance(&self) -> f32 {
        Self::stats(&self.distance).0
    }

    /// The lines saying the windows ending furthest from the real server, and highest
    /// or lowest from it, to look into.
    pub fn report_worst(&self, count: usize) -> String {

        let mut furthest = (0..self.distance.len()).collect::<Vec<_>>();
        furthest.sort_by(|&a, &b| self.distance[b].total_cmp(&self.distance[a]));
        let furthest = furthest.iter()
            .take(count)
            .map(|&i| format!(
                "{:.1} s ({:.1} m, {:.0}°)",
                self.starts[i],
                self.distance[i],
                self.yaw[i].to_degrees(),
            ))
            .collect::<Vec<_>>();

        let mut highest = (0..self.height.len()).collect::<Vec<_>>();
        highest.sort_by(|&a, &b| self.height[b].total_cmp(&self.height[a]));
        let highest = highest.iter()
            .take(count)
            .map(|&i| format!("{:.1} s ({:.2} m)", self.starts[i], self.height[i]))
            .collect::<Vec<_>>();

        format!(
            "    worst from: {}\n    worst in height from: {}\n",
            furthest.join(", "),
            highest.join(", "),
        )

    }

}

/// How far the replays of a drive, run together, are, to say every [`PROGRESS_EVERY`]
/// where in the drive the slowest of them is, and about how long the drive has left.
struct DriveProgress {
    /// The drive's file name, as the drives are replayed together.
    name: String,
    /// When its replays started.
    started: Instant,
    /// The time of the drive's first position, in seconds.
    first: f64,
    /// How long the drive is, in seconds.
    length: f64,
    /// How far into the drive each replay is, in seconds from its first position.
    reached: Mutex<Vec<f64>>,
    /// When it last said how far they are.
    said: Mutex<Instant>,
}

impl DriveProgress {

    /// The drive's replays starting, this many of them.
    fn new(name: &str, drive: &CapturedDrive, replays: usize) -> Self {

        let first = drive.poses[0].t;
        let last = drive.poses.last().map_or(first, |pose| pose.t);

        Self {
            name: name.to_string(),
            started: Instant::now(),
            first,
            length: last - first,
            reached: Mutex::new(vec![0.0; replays]),
            said: Mutex::new(Instant::now()),
        }

    }

    /// The replay of this index reached `t` in the drive: says where the slowest replay
    /// is, and about how long the drive has left at the pace so far, unless it said it
    /// less than [`PROGRESS_EVERY`] ago.
    fn reached(&self, replay: usize, t: f64) {

        let mut reached = self.reached.lock().unwrap();
        reached[replay] = (t - self.first).max(0.0);
        let mut said = self.said.lock().unwrap();
        if said.elapsed() < PROGRESS_EVERY {
            return;
        }
        *said = Instant::now();

        // The share of all the replays done, and the time left at the pace so far.
        let length = self.length.max(f64::EPSILON);
        let slowest = reached.iter().copied().fold(f64::INFINITY, f64::min);
        let through = reached.iter().map(|reached| (reached / length).min(1.0)).sum::<f64>();
        let share = through / reached.len() as f64;
        let elapsed = self.started.elapsed().as_secs_f64();
        let left = (elapsed / share.max(f64::EPSILON) - elapsed) as u64;

        println!(
            "  {}: at {slowest:.0} of {:.0} s of the drive in the slowest of its {} replays, about {} min {:02} s left",
            self.name,
            self.length,
            reached.len(),
            left / 60,
            left % 60,
        );

    }

    /// The replay of this index is done.
    fn replay_done(&self, replay: usize) {
        self.reached.lock().unwrap()[replay] = self.length;
    }

}

/// The threads the harness lets run at once, its `--threads`: a replay, or a part of a
/// drive's rests, waits for one to be free.
struct ThreadSlots {
    /// How many are free.
    free: Mutex<usize>,
    /// Told as one is freed.
    freed: Condvar,
}

impl ThreadSlots {

    /// This many, at least one.
    fn new(count: usize) -> Self {
        Self {
            free: Mutex::new(count.max(1)),
            freed: Condvar::new(),
        }
    }

    /// Runs `job` once one of them is free, taking it until it is done.
    fn run<T>(&self, job: impl FnOnce() -> T) -> T {

        let free = self.free.lock().unwrap();
        let mut free = self.freed.wait_while(free, |free| *free == 0).unwrap();
        *free -= 1;
        drop(free);

        let result = job();

        *self.free.lock().unwrap() += 1;
        self.freed.notify_one();
        result

    }

}
