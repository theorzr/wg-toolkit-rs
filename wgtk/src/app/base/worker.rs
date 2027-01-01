//! The threads doing what may block or take long for an app, see [`WorkerPool`].

use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::{fmt, io, thread};
use std::time::Duration;
use std::any::Any;

use tracing::warn;
use mio::Waker;

use crate::app::entity::EntityId;
use crate::app::db::AccountId;

use super::App;


/// How many threads a pool has at most. Our choice: enough for the logins not to wait while several battles load their maps.
const WORKERS_MOST: usize = 16;


/// The threads of an app doing what may block or take long, such as reading the database or loading a map, while its loop goes
/// on.
///
/// Each job is queued in a [`WorkerLane`]. The jobs of a lane are done one after the other, in the order they were asked, while
/// those of different lanes are done at the same time:
///
/// ```text
///   Account(7)   save ─▶ save ─▶ leave ─▶ load      one at a time, in this order
///   Account(9)   load
///   Entity(15)   load, which takes 20 s             the other lanes don't wait for it
/// ```
///
/// The pool starts with a single thread, which it always keeps. Another one is started when a job is ready and every thread is
/// busy, up to [`WORKERS_MOST`], and stops once it has had nothing to do for a while.
///
/// Once a job is done, the app is woken and handles its result on its own loop. A job that panics is logged, and its result
/// is then a [`JobPanic`]: neither its thread nor its lane stops.
///
/// When the pool is dropped, all the jobs already asked are done first.
pub struct WorkerPool<S> {
    /// The jobs to do, shared with the threads.
    queue: Arc<JobQueue<S>>,
    /// What the app has to do for each job done.
    results: mpsc::Receiver<JobResult<S>>,
    /// Where the threads send that, given to each one as it starts.
    results_sender: ResultSender<S>,
    /// The threads, by the number in their name, with those that stopped since the last one started.
    threads: BTreeMap<usize, thread::JoinHandle<()>>,
}

/// Which jobs wait for each other, see [`WorkerPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkerLane {
    /// The jobs about an account, whichever entity asks for them: it is only read once everything was written.
    Account(AccountId),
    /// The jobs of an entity that isn't played by an account.
    Entity(EntityId),
}

/// The error of a job that panicked, with the message of its panic.
#[derive(Debug)]
pub struct JobPanic(String);

/// Something to do on a thread, returning what the app has to do next.
type Job<S> = Box<dyn FnOnce() -> JobResult<S> + Send>;

/// What the app has to do once a job is done, on its loop.
type JobResult<S> = Box<dyn FnOnce(&mut App<S>) + Send>;

/// The jobs to do, shared between the app and the threads.
struct JobQueue<S> {
    /// The jobs, by lane.
    lanes: Mutex<JobLanes<S>>,
    /// Notified when a lane becomes ready, and when the pool closes.
    changed: Condvar,
    /// How long a thread waits for a job before it stops, unless it is the last one.
    idle_wait: Duration,
}

/// The jobs to do, by lane.
struct JobLanes<S> {
    /// The next job of each lane that no thread is working on.
    ready: VecDeque<(WorkerLane, Job<S>)>,
    /// The jobs that come after the one that is ready or being done, for each lane having such a job.
    waiting: HashMap<WorkerLane, VecDeque<Job<S>>>,
    /// How many threads there are.
    threads: usize,
    /// How many of them aren't doing a job: they wait for one, or are about to take one.
    idle: usize,
    /// Whether no more jobs will come: the threads stop once everything is done.
    closed: bool,
}

/// Where a thread sends what the app has to do.
struct ResultSender<S> {
    /// The channel to the app.
    results: mpsc::Sender<JobResult<S>>,
    /// Wakes the app, which may be waiting for packets.
    waker: Arc<Waker>,
}

impl<S: 'static> WorkerPool<S> {

    /// Start a pool, whose threads wake the app when they have something for it, and stop once idle for this long.
    pub fn start(waker: Arc<Waker>, idle_wait: Duration) -> io::Result<Self> {

        let (results_sender, results) = mpsc::channel();
        let mut pool = Self {
            queue: Arc::new(JobQueue::new(idle_wait)),
            results,
            results_sender: ResultSender { results: results_sender, waker },
            threads: BTreeMap::new(),
        };

        pool.start_thread()?;
        Ok(pool)

    }

    /// Start a thread, already counted in the queue.
    fn start_thread(&mut self) -> io::Result<()> {

        self.threads.retain(|_, thread| !thread.is_finished());
        let number = (0..)
            .find(|number| !self.threads.contains_key(number))
            .unwrap_or_default();

        let queue = Arc::clone(&self.queue);
        let results = self.results_sender.clone();
        let thread = thread::Builder::new()
            .name(format!("base-worker-{number}"))
            .spawn(move || Self::work(&queue, &results))?;

        self.threads.insert(number, thread);
        Ok(())

    }

    /// Do the jobs as they come, until this thread is no longer needed.
    fn work(queue: &JobQueue<S>, results: &ResultSender<S>) {
        while let Some((lane, job)) = queue.next() {
            // Before the next job of the lane can start, so that their results stay in order.
            results.send(job());
            queue.end(lane);
        }
    }

    /// Queue a job in this lane, then have the app handle its result.
    pub fn run_then<Done: Send + 'static>(
        &mut self,
        lane: WorkerLane,
        job: impl FnOnce() -> Done + Send + 'static,
        then: impl FnOnce(&mut App<S>, Result<Done, JobPanic>) + Send + 'static,
    ) {

        let needs_thread = self.queue.add(lane, Box::new(move || {
            let result = panic::catch_unwind(AssertUnwindSafe(job))
                .map_err(|payload| JobPanic::new(&*payload))
                .inspect_err(|e| warn!(?lane, "Failed to do a job: {e}"));

            Box::new(move |app: &mut App<S>| then(app, result))
        }));

        if needs_thread {
            if let Err(e) = self.start_thread() {
                warn!("Failed to start a worker thread, its job waiting for another one: {e}");
                self.queue.forget_thread();
            }
        }

    }

    /// What the app has to do for the next job done, if there is one, without blocking.
    pub fn result(&self) -> Option<JobResult<S>> {
        self.results.try_recv().ok()
    }

}

impl<S> WorkerPool<S> {

    /// Wait until every job asked is done. No job can be asked afterwards.
    pub fn finish(&mut self) {
        self.queue.close();
        while let Some((_, thread)) = self.threads.pop_first() {
            if thread.join().is_err() {
                warn!("Failed to finish the jobs of a thread: it panicked");
            }
        }
    }

}

impl<S> Drop for WorkerPool<S> {
    fn drop(&mut self) {
        self.finish();
    }
}

impl<S> fmt::Debug for WorkerPool<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkerPool").finish_non_exhaustive()
    }
}

impl<S> JobQueue<S> {

    /// A queue without any job, for a pool about to start its first thread.
    fn new(idle_wait: Duration) -> Self {
        Self {
            lanes: Mutex::new(JobLanes {
                ready: VecDeque::new(),
                waiting: HashMap::new(),
                threads: 1,
                idle: 1,
                closed: false,
            }),
            changed: Condvar::new(),
            idle_wait,
        }
    }

    /// Add a job at the end of its lane. Returns whether a thread has to be started for it, which is then counted already.
    fn add(&self, lane: WorkerLane, job: Job<S>) -> bool {

        let mut lanes = self.lock();
        if lanes.closed {
            warn!(?lane, "Refused a job: the app is stopping");
            return false;
        }

        if let Some(waiting) = lanes.waiting.get_mut(&lane) {
            waiting.push_back(job);
            return false;
        }

        lanes.waiting.insert(lane, VecDeque::new());
        lanes.ready.push_back((lane, job));
        self.changed.notify_one();

        let needs_thread = lanes.ready.len() > lanes.idle && lanes.threads < WORKERS_MOST;
        if needs_thread {
            lanes.threads += 1;
            lanes.idle += 1;
        }
        needs_thread

    }

    /// A thread that was counted could not start.
    fn forget_thread(&self) {
        let mut lanes = self.lock();
        lanes.threads -= 1;
        lanes.idle -= 1;
    }

    /// Wait for the next job to do. There is none once the queue is closed and empty, or if the calling thread was idle for too
    /// long and isn't the last one: it has to stop, and is no longer counted.
    fn next(&self) -> Option<(WorkerLane, Job<S>)> {

        let mut lanes = self.lock();
        let mut idle_too_long = false;
        loop {

            if let Some(ready) = lanes.ready.pop_front() {
                lanes.idle -= 1;
                return Some(ready);
            } else if lanes.closed || (idle_too_long && lanes.threads > 1) {
                lanes.threads -= 1;
                lanes.idle -= 1;
                return None;
            }

            let (relocked, waited) = self.changed.wait_timeout(lanes, self.idle_wait)
                .unwrap_or_else(PoisonError::into_inner);
            lanes = relocked;
            idle_too_long = waited.timed_out();

        }

    }

    /// The job being done in this lane has ended, its thread being idle again: the next one of the lane, if any, becomes ready.
    fn end(&self, lane: WorkerLane) {
        let mut lanes = self.lock();
        lanes.idle += 1;
        if let Some(job) = lanes.waiting.get_mut(&lane).and_then(VecDeque::pop_front) {
            lanes.ready.push_back((lane, job));
            self.changed.notify_one();
        } else {
            lanes.waiting.remove(&lane);
        }
    }

    /// No more jobs will come: wake the threads that wait for one.
    fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    /// The lanes, for one thread at a time. No job runs while they are locked.
    fn lock(&self) -> MutexGuard<'_, JobLanes<S>> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }

}

impl<S> ResultSender<S> {

    /// Have the app do this, unless it is gone.
    fn send(&self, result: JobResult<S>) {
        if self.results.send(result).is_ok() {
            if let Err(e) = self.waker.wake() {
                warn!("Failed to wake the base app: {e}");
            }
        }
    }

}

impl<S> Clone for ResultSender<S> {
    fn clone(&self) -> Self {
        Self { results: self.results.clone(), waker: Arc::clone(&self.waker) }
    }
}

impl JobPanic {

    /// The error of a panic that has this payload.
    fn new(payload: &(dyn Any + Send)) -> Self {
        let message = payload.downcast_ref::<&str>()
            .map(|message| message.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".to_string());

        Self(message)
    }

}

impl fmt::Display for JobPanic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it panicked: {}", self.0)
    }
}

impl std::error::Error for JobPanic {}

impl From<JobPanic> for io::Error {
    fn from(panic: JobPanic) -> Self {
        Self::other(panic)
    }
}


#[cfg(test)]
mod tests {

    use std::time::Instant;

    use mio::{Poll, Token};

    use super::*;

    /// How long the threads of the tests stay idle.
    const IDLE_WAIT: Duration = Duration::from_millis(50);

    /// Wait until the pool has this many threads.
    #[track_caller]
    fn wait_threads(pool: &WorkerPool<()>, count: usize) {
        let start = Instant::now();
        while pool.queue.lock().threads != count {
            assert!(start.elapsed() < Duration::from_secs(5), "still {} threads", pool.queue.lock().threads);
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// The pool has as many threads as jobs to do at once, up to its limit, then only one once they are idle. No job is lost
    /// meanwhile, nor as it finishes.
    #[test]
    fn grows_and_shrinks() {

        let poll = Poll::new().unwrap();
        let waker = Arc::new(Waker::new(poll.registry(), Token(0)).unwrap());
        let mut pool = WorkerPool::<()>::start(waker, IDLE_WAIT).unwrap();
        let (done_sender, done) = mpsc::channel();

        // One after the other, in a single lane or once the thread is free: no other thread is needed.
        for id in 0..3 {
            let done_sender = done_sender.clone();
            pool.run_then(WorkerLane::Entity(EntityId(0)), move || done_sender.send(id).unwrap(), |_, _| {});
        }
        assert_eq!([(); 3].map(|()| done.recv().unwrap()), [0, 1, 2]);
        assert_eq!(pool.queue.lock().threads, 1);

        for _ in 0..2 {

            let (release, released) = mpsc::channel::<()>();
            let released = Arc::new(Mutex::new(released));
            let count = WORKERS_MOST as u32 + 3;
            for id in 0..count {
                let done_sender = done_sender.clone();
                let released = Arc::clone(&released);
                pool.run_then(WorkerLane::Entity(EntityId(id)), move || {
                    let _ = released.lock().unwrap().recv();
                    done_sender.send(id).unwrap();
                }, |_, _| {});
            }

            assert_eq!(pool.queue.lock().threads, WORKERS_MOST);
            drop(release);
            let mut ids = (0..count).map(|_| done.recv().unwrap()).collect::<Vec<_>>();
            ids.sort();
            assert_eq!(ids, (0..count).collect::<Vec<_>>());
            wait_threads(&pool, 1);

        }

        // The last thread still works, and finishes what was asked.
        thread::sleep(IDLE_WAIT * 2);
        pool.run_then(WorkerLane::Entity(EntityId(1)), move || done_sender.send(7).unwrap(), |_, _| {});
        pool.finish();
        assert_eq!((done.try_recv(), pool.queue.lock().threads), (Ok(7), 0));

    }

}
