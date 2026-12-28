//! The runner: a queue, one worker thread per slot, the timeouts counted from
//! the moment a run is queued, the `scripting` switch, at most one run of a
//! name in flight, the ten outcomes and their counts (phase 5 M2 design 9).
//!
//! The runner knows nothing of JavaScript or of what a job is: it takes an
//! [`Executor`] and hands it the job and a [`RunControl`], and it only queues,
//! bounds a run by its timeout, counts how it ended and writes rurge's own log
//! lines. The workers are ordinary system threads, not tokio's: a script that
//! never yields would sit on a runtime's thread. `tokio::sync::oneshot` is the
//! one thing here from tokio, and only to hand the outcome back.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

/// Runs one job to its end (design 9.1). `run` is called on a worker thread,
/// never with the runner's own lock held; once `ctl.interrupted()` turns true
/// it returns soon: `Timeout` at the deadline, `Cancelled` when the runner is
/// closing.
pub trait Executor<J>: Send + Sync + 'static {
    fn run(&self, job: &J, ctl: &RunControl) -> Outcome;
}

/// One thing to run: a script of `name` of `kind`, bounded by `timeout` from
/// the moment it is queued (design 9.2).
pub struct Submission<J> {
    pub name: Arc<str>,
    pub kind: &'static str,
    pub timeout: Duration,
    pub job: J,
}

/// How a run ended (design 9.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Timeout,
    Exception,
    OutOfMemory,
    NoDone,
    Missing,
    Disabled,
    Skipped,
    Cancelled,
    Failed,
}

impl Outcome {
    /// `done`, `timeout`, `exception`, `out-of-memory`, `no-done`, `missing`,
    /// `disabled`, `skipped`, `cancelled`, `failed` (design 9.4).
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Timeout => "timeout",
            Outcome::Exception => "exception",
            Outcome::OutOfMemory => "out-of-memory",
            Outcome::NoDone => "no-done",
            Outcome::Missing => "missing",
            Outcome::Disabled => "disabled",
            Outcome::Skipped => "skipped",
            Outcome::Cancelled => "cancelled",
            Outcome::Failed => "failed",
        }
    }

    /// Whether rurge's log says it at WARN: `Timeout`, `Exception`,
    /// `OutOfMemory`, `NoDone` and `Failed`.
    pub fn warns(self) -> bool {
        matches!(
            self,
            Outcome::Timeout
                | Outcome::Exception
                | Outcome::OutOfMemory
                | Outcome::NoDone
                | Outcome::Failed
        )
    }
}

/// What one script name has done so far (design 9.4). Counts live as long as
/// the runner does; a reload keeps them, a restart clears them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// By `Outcome::name()`; an outcome that never happened is not here.
    pub outcomes: BTreeMap<&'static str, u64>,
    pub queued_ms: u64,
    pub ran_ms: u64,
}

/// The runner (design 9.1).
pub struct Runner<J> {
    shared: Arc<Shared<J>>,
    /// The `scripting` switch of the engine, looked at twice (design 9.3).
    enabled: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    /// The condition variable an executor's [`RunControl::wait`] sleeps on;
    /// `close` wakes it (design 9.2).
    signal: Arc<(Mutex<()>, Condvar)>,
    exited: Arc<Exited>,
    /// Never joined: a thread that did not leave within `close`'s wait is left
    /// to the process (design 9.5).
    workers: Mutex<Vec<JoinHandle<()>>>,
}

/// How many workers are left, of how many the runner started (plan P8 ⑧).
struct Exited {
    left: Mutex<usize>,
    cond: Condvar,
    total: usize,
}

impl<J: Send + 'static> Runner<J> {
    /// Starts `workers` worker threads named `rurge-script-{i}` with 8 MiB of
    /// stack each (design 9.2). Fails when the system gives no thread, having
    /// first closed the threads it did start.
    pub fn new(
        workers: NonZeroUsize,
        executor: Arc<dyn Executor<J>>,
        enabled: Arc<AtomicBool>,
    ) -> std::io::Result<Runner<J>> {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                queue: VecDeque::new(),
                closing: false,
                in_flight: HashMap::new(),
                counts: BTreeMap::new(),
            }),
            wake: Condvar::new(),
        });
        let closing = Arc::new(AtomicBool::new(false));
        let signal = Arc::new((Mutex::new(()), Condvar::new()));
        let exited = Arc::new(Exited {
            left: Mutex::new(0),
            cond: Condvar::new(),
            total: workers.get(),
        });
        let mut handles = Vec::with_capacity(workers.get());
        for i in 0..workers.get() {
            let worker = Worker {
                shared: shared.clone(),
                executor: executor.clone(),
                enabled: enabled.clone(),
                closing: closing.clone(),
                signal: signal.clone(),
                exited: exited.clone(),
            };
            let spawned = std::thread::Builder::new()
                .name(format!("rurge-script-{i}"))
                .stack_size(8 * 1024 * 1024)
                .spawn(move || worker.work());
            match spawned {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    let runner = Runner {
                        shared,
                        enabled,
                        closing,
                        signal,
                        exited,
                        workers: Mutex::new(handles),
                    };
                    runner.close(Duration::ZERO);
                    return Err(error);
                }
            }
        }
        Ok(Runner {
            shared,
            enabled,
            closing,
            signal,
            exited,
            workers: Mutex::new(handles),
        })
    }
}

// Everything but starting the threads holds for any `J`: closing the runner
// must work from `Drop`, which cannot ask for more than the struct's own
// bounds.
impl<J> Runner<J> {
    /// Queues one run; the outcome comes back through the [`RunHandle`]
    /// (design 9.1). Takes the lock once and does not wait.
    pub fn submit(&self, s: Submission<J>) -> RunHandle {
        self.queue(s, false)
    }

    /// Queues one run unless a run of the same name is queued or running, in
    /// which case this one is `Skipped` (design 9.3).
    pub fn submit_exclusive(&self, s: Submission<J>) -> RunHandle {
        self.queue(s, true)
    }

    fn queue(&self, s: Submission<J>, exclusive: bool) -> RunHandle {
        let (done, handle) = oneshot::channel();
        let name = s.name.clone();
        let kind = s.kind;
        let now = Instant::now();
        // A run that ends here never reached a worker: its counts are zero and
        // it holds no in-flight count (plan P8 ②).
        let refused = {
            let mut inner = lock(&self.shared.inner);
            if inner.closing {
                Some((Outcome::Cancelled, done))
            } else if !self.enabled.load(Ordering::Relaxed) {
                Some((Outcome::Disabled, done))
            } else if exclusive && inner.in_flight.contains_key(&s.name) {
                Some((Outcome::Skipped, done))
            } else {
                *inner.in_flight.entry(s.name.clone()).or_insert(0) += 1;
                // The timeout is counted from the moment the run is queued
                // (design 9.2); one too long to add is up at once.
                let deadline = now.checked_add(s.timeout).unwrap_or(now);
                inner.queue.push_back(Queued {
                    submission: s,
                    queued_at: now,
                    deadline,
                    done,
                });
                None
            }
        };
        match refused {
            Some((outcome, done)) => finish(
                &self.shared,
                &name,
                kind,
                outcome,
                Duration::ZERO,
                Duration::ZERO,
                false,
                done,
            ),
            None => self.shared.wake.notify_one(),
        }
        RunHandle(handle)
    }

    /// What every name has done so far (design 9.4).
    pub fn counts(&self) -> BTreeMap<Arc<str>, Counts> {
        lock(&self.shared.inner).counts.clone()
    }

    /// Stops taking runs, ends the queued ones as `Cancelled`, tells the ones
    /// running to stop and waits up to `wait` for the workers to leave
    /// (design 9.5). A second call returns at once.
    pub fn close(&self, wait: Duration) {
        let drained: Vec<Queued<J>> = {
            let mut inner = lock(&self.shared.inner);
            if inner.closing {
                return;
            }
            inner.closing = true;
            self.closing.store(true, Ordering::Relaxed);
            inner.queue.drain(..).collect()
        };
        // Wake the workers waiting for something to run and the executors
        // waiting in `RunControl::wait`; nothing long is done with the lock
        // held.
        self.shared.wake.notify_all();
        {
            // Taking the mutex the waiting executors sleep on keeps the
            // wake-up from falling between one's look at `closing` and its
            // wait (plan P8 ④).
            let _guard = lock(&self.signal.0);
            self.signal.1.notify_all();
        }
        for queued in drained {
            finish(
                &self.shared,
                &queued.submission.name,
                queued.submission.kind,
                Outcome::Cancelled,
                Duration::ZERO,
                Duration::ZERO,
                true,
                queued.done,
            );
        }
        let deadline = Instant::now().checked_add(wait);
        let mut left = lock(&self.exited.left);
        while *left < self.exited.total {
            let now = Instant::now();
            let Some(deadline) = deadline else { break };
            if now >= deadline {
                break;
            }
            left = self
                .exited
                .cond
                .wait_timeout(left, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let all_left = *left >= self.exited.total;
        drop(left);
        if all_left {
            // The threads have left on their own; letting go of the handles
            // does not join them.
            lock(&self.workers).clear();
        }
    }
}

impl<J> Drop for Runner<J> {
    fn drop(&mut self) {
        self.close(Duration::ZERO);
    }
}

/// The outcome of one submission: awaitable, or dropped without stopping the
/// run. A sender that went away reads as `Cancelled` (design 9.1).
pub struct RunHandle(oneshot::Receiver<Outcome>);

impl Future for RunHandle {
    type Output = Outcome;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Outcome> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Ready(Ok(outcome)) => Poll::Ready(outcome),
            Poll::Ready(Err(_)) => Poll::Ready(Outcome::Cancelled),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// What one run is told: when its deadline is, and whether it was interrupted
/// (design 9.1, 9.2). `interrupted` reads an atomic and the clock, so an
/// executor may call it as often as it likes.
#[derive(Clone)]
pub struct RunControl {
    deadline: Instant,
    closing: Arc<AtomicBool>,
    signal: Arc<(Mutex<()>, Condvar)>,
}

impl RunControl {
    #[cfg(test)]
    pub(crate) fn for_test(timeout: Duration) -> RunControl {
        let now = Instant::now();
        RunControl {
            deadline: now.checked_add(timeout).unwrap_or(now),
            closing: Arc::new(AtomicBool::new(false)),
            signal: Arc::new((Mutex::new(()), Condvar::new())),
        }
    }

    /// When the run's timeout is up, counted from the moment it was queued.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// True once the runner is closing.
    pub fn cancelled(&self) -> bool {
        self.closing.load(Ordering::Relaxed)
    }

    /// Clones the underlying closing flag for `'static` interrupt handlers.
    pub(crate) fn closing_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.closing)
    }

    /// True at the deadline and once the runner is closing.
    pub fn interrupted(&self) -> bool {
        self.closing.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }

    /// Waits until `until`, the deadline or the closing of the runner,
    /// whichever comes first (design 9.2).
    pub fn wait(&self, until: Instant) {
        self.wait_for(until, || false)
    }

    /// A host completion can race the worker going to sleep. Check its inbox
    /// under the same mutex that the sender takes after delivering the result.
    pub(crate) fn wake(&self) {
        let _guard = lock(&self.signal.0);
        self.signal.1.notify_all();
    }

    pub(crate) fn wait_for(&self, until: Instant, mut ready: impl FnMut() -> bool) {
        let (mutex, cond) = &*self.signal;
        let mut guard = lock(mutex);
        loop {
            if self.cancelled() || ready() {
                return;
            }
            let now = Instant::now();
            let target = until.min(self.deadline);
            if now >= target {
                return;
            }
            // A wake-up that is neither the deadline nor the closing is a
            // spurious one or another waiter's: look again.
            guard = cond
                .wait_timeout(guard, target - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// rurge's log line of a run that ended (design 9.4). The whole sentence is
/// the message: `argument`, the job and what the executor said are not in it.
pub(crate) fn ended_line(
    name: &str,
    kind: &str,
    outcome: Outcome,
    queued: Duration,
    ran: Duration,
) -> String {
    format!(
        "script `{name}` ({kind}) ended: {}, queued {} ms, ran {} ms",
        outcome.name(),
        millis(queued),
        millis(ran)
    )
}

/// rurge's log line of a run that ended without effect (design 9.4).
pub(crate) fn without_effect_line(name: &str, kind: &str, outcome: Outcome) -> String {
    format!(
        "script `{name}` ({kind}) ended without effect: {}",
        outcome.name()
    )
}

/// rurge's log line of a run that panicked (design 9.4).
pub(crate) fn failed_line(name: &str) -> String {
    format!("script `{name}` failed inside rurge")
}

/// Whole milliseconds, saturating: a duration longer than a `u64` of them is
/// not one a run can be counted in anyway.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// The queue, the in-flight counts and the counts, under one lock (plan P8 ②).
struct Inner<J> {
    queue: VecDeque<Queued<J>>,
    closing: bool,
    in_flight: HashMap<Arc<str>, usize>,
    counts: BTreeMap<Arc<str>, Counts>,
}

struct Queued<J> {
    submission: Submission<J>,
    queued_at: Instant,
    deadline: Instant,
    done: oneshot::Sender<Outcome>,
}

struct Shared<J> {
    inner: Mutex<Inner<J>>,
    wake: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one worker thread needs to keep running its loop (design 9.2).
struct Worker<J> {
    shared: Arc<Shared<J>>,
    executor: Arc<dyn Executor<J>>,
    enabled: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    signal: Arc<(Mutex<()>, Condvar)>,
    exited: Arc<Exited>,
}

impl<J: Send + 'static> Worker<J> {
    /// Takes one run at a time until the runner closes, then leaves (plan
    /// P8 ③).
    fn work(self) {
        loop {
            let queued = {
                let mut inner = lock(&self.shared.inner);
                loop {
                    if inner.closing {
                        break None;
                    }
                    if let Some(queued) = inner.queue.pop_front() {
                        break Some(queued);
                    }
                    inner = self
                        .shared
                        .wake
                        .wait(inner)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            let Some(queued) = queued else { break };
            let started = Instant::now();
            let mut ran = Duration::ZERO;
            // The switch is looked at once more when the run is taken, and a
            // run whose timeout passed while it waited is not run at all
            // (design 9.2, 9.3).
            let outcome = if !self.enabled.load(Ordering::Relaxed) {
                Outcome::Disabled
            } else if started >= queued.deadline {
                Outcome::Timeout
            } else {
                let ctl = RunControl {
                    deadline: queued.deadline,
                    closing: self.closing.clone(),
                    signal: self.signal.clone(),
                };
                let ran_from = Instant::now();
                // A panic inside a job is this run's `Failed`, not the
                // thread's end: the worker takes the next run (design 9.1).
                let result = catch_unwind(AssertUnwindSafe(|| {
                    self.executor.run(&queued.submission.job, &ctl)
                }));
                ran = ran_from.elapsed();
                result.unwrap_or(Outcome::Failed)
            };
            let waited = started.duration_since(queued.queued_at);
            finish(
                &self.shared,
                &queued.submission.name,
                queued.submission.kind,
                outcome,
                waited,
                ran,
                true,
                queued.done,
            );
        }
        let mut left = lock(&self.exited.left);
        *left += 1;
        self.exited.cond.notify_all();
    }
}

/// Writes down one run's end: its counts, rurge's log lines and the outcome
/// itself (plan P8 ⑥, ⑦). `held` says whether the run had an in-flight count
/// to give back: one that never reached a worker had none.
#[allow(clippy::too_many_arguments)]
fn finish<J>(
    shared: &Shared<J>,
    name: &Arc<str>,
    kind: &'static str,
    outcome: Outcome,
    queued: Duration,
    ran: Duration,
    held: bool,
    done: oneshot::Sender<Outcome>,
) {
    {
        let mut inner = lock(&shared.inner);
        let counts = inner.counts.entry(name.clone()).or_default();
        *counts.outcomes.entry(outcome.name()).or_insert(0) += 1;
        counts.queued_ms = counts.queued_ms.saturating_add(millis(queued));
        counts.ran_ms = counts.ran_ms.saturating_add(millis(ran));
        if held && let Some(left) = inner.in_flight.get_mut(name) {
            *left = left.saturating_sub(1);
            if *left == 0 {
                inner.in_flight.remove(name);
            }
        }
    }
    // The log lines come after the lock is let go, and they say the name, the
    // kind, the outcome and two counts of milliseconds and nothing else.
    let line = ended_line(name, kind, outcome, queued, ran);
    tracing::debug!("{line}");
    if outcome == Outcome::Failed {
        let line = failed_line(name);
        tracing::warn!("{line}");
    } else if outcome.warns() {
        let line = without_effect_line(name, kind, outcome);
        tracing::warn!("{line}");
    }
    // A handle the caller dropped is not an error: the run happened.
    let _ = done.send(outcome);
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// What a job is here: the executor hands it the run's control.
    type Job = Arc<dyn Fn(&RunControl) -> Outcome + Send + Sync>;

    /// The stand-in executor's numbers: how often it was asked to run, and the
    /// most runs it ever had going at once (plan P8 ⑨).
    #[derive(Default)]
    struct Double {
        calls: AtomicUsize,
        running: AtomicUsize,
        peak: AtomicUsize,
    }

    impl Double {
        fn new() -> Arc<Double> {
            Arc::new(Double::default())
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }
    }

    /// Counts each job out again even when it panics, so that a panicking run
    /// does not inflate the count of runs in flight afterwards.
    struct Left<'a>(&'a AtomicUsize);

    impl Drop for Left<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// The stand-in executor: it runs the job it is given and counts it.
    struct Counting(Arc<Double>);

    impl Executor<Job> for Counting {
        fn run(&self, job: &Job, ctl: &RunControl) -> Outcome {
            self.0.calls.fetch_add(1, Ordering::SeqCst);
            let running = self.0.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.0.peak.fetch_max(running, Ordering::SeqCst);
            let _left = Left(&self.0.running);
            job(ctl)
        }
    }

    /// A gate a job can be held on until the test opens it.
    #[derive(Default)]
    struct Gate {
        open: Mutex<bool>,
        cond: Condvar,
    }

    impl Gate {
        fn new() -> Arc<Gate> {
            Arc::new(Gate::default())
        }

        fn open(&self) {
            *lock(&self.open) = true;
            self.cond.notify_all();
        }

        /// Waits until the gate opens, at most ten seconds: a gate that never
        /// opened would hold a worker thread for good, and the test would wait
        /// on its own clock for a run that cannot end.
        fn wait(&self) -> bool {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut open = lock(&self.open);
            loop {
                if *open {
                    return true;
                }
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                open = self
                    .cond
                    .wait_timeout(open, deadline - now)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
    }

    fn job(f: impl Fn(&RunControl) -> Outcome + Send + Sync + 'static) -> Job {
        Arc::new(f)
    }

    fn sleeping(ms: u64) -> Job {
        job(move |_| {
            std::thread::sleep(Duration::from_millis(ms));
            Outcome::Done
        })
    }

    fn gated(gate: &Arc<Gate>) -> Job {
        let gate = gate.clone();
        job(move |_| {
            if gate.wait() {
                Outcome::Done
            } else {
                Outcome::Exception
            }
        })
    }

    fn submission(name: &str, timeout: Duration, job: Job) -> Submission<Job> {
        Submission {
            name: Arc::from(name),
            kind: "cron",
            timeout,
            job,
        }
    }

    fn switch(on: bool) -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(on))
    }

    fn start(d: &Arc<Double>, workers: usize, enabled: &Arc<AtomicBool>) -> Runner<Job> {
        Runner::new(
            NonZeroUsize::new(workers).expect("a runner has at least one worker"),
            Arc::new(Counting(d.clone())),
            enabled.clone(),
        )
        .expect("the system gives the test's threads")
    }

    /// The outcome of `handle`, at most `limit` from now (plan P8 ⑨).
    fn outcome_within(mut handle: RunHandle, limit: Duration) -> Outcome {
        let deadline = Instant::now() + limit;
        loop {
            match handle.0.try_recv() {
                Ok(outcome) => return outcome,
                Err(oneshot::error::TryRecvError::Closed) => return Outcome::Cancelled,
                Err(oneshot::error::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "the run had not ended after {limit:?}"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }

    /// Waits on the test's own clock for `ready`, at most `limit`.
    fn until(limit: Duration, mut ready: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            if ready() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn counts_of(runner: &Runner<Job>, name: &str) -> Counts {
        runner
            .counts()
            .get(name)
            .cloned()
            .expect("the name has counts")
    }

    #[test]
    fn a_run_ends_with_what_the_executor_says() {
        let d = Double::new();
        let runner = start(&d, 1, &switch(true));
        for outcome in [Outcome::Done, Outcome::Exception, Outcome::NoDone] {
            let handle = runner.submit(submission(
                "a",
                Duration::from_secs(2),
                job(move |_| outcome),
            ));
            assert_eq!(outcome_within(handle, Duration::from_secs(5)), outcome);
        }
        assert_eq!(
            counts_of(&runner, "a").outcomes,
            BTreeMap::from([("done", 1), ("exception", 1), ("no-done", 1)])
        );
    }

    #[test]
    fn no_more_run_at_once_than_workers() {
        for _ in 0..20 {
            let d = Double::new();
            let runner = start(&d, 2, &switch(true));
            let handles: Vec<RunHandle> = (0..6)
                .map(|_| runner.submit(submission("a", Duration::from_secs(10), sleeping(50))))
                .collect();
            for handle in handles {
                assert_eq!(
                    outcome_within(handle, Duration::from_secs(10)),
                    Outcome::Done
                );
            }
            assert_eq!(d.peak(), 2);
        }
    }

    #[test]
    fn a_queued_run_times_out_without_running() {
        for _ in 0..20 {
            let d = Double::new();
            let gate = Gate::new();
            let runner = start(&d, 1, &switch(true));
            let first = runner.submit(submission("a", Duration::from_secs(10), gated(&gate)));
            assert!(until(Duration::from_secs(5), || d.calls() == 1));
            let second = runner.submit(submission(
                "b",
                Duration::from_millis(100),
                job(|_| Outcome::Done),
            ));
            // The second run has to reach its deadline while it is still
            // queued: 300 ms is its 100 ms with 200 ms of margin, and what the
            // test waits for is the clock moving, not any work ending.
            std::thread::sleep(Duration::from_millis(300));
            gate.open();
            assert_eq!(outcome_within(first, Duration::from_secs(5)), Outcome::Done);
            assert_eq!(
                outcome_within(second, Duration::from_secs(5)),
                Outcome::Timeout
            );
            assert_eq!(d.calls(), 1, "the executor was not asked to run b");
            let b = counts_of(&runner, "b");
            assert!(b.queued_ms >= 100, "b was queued {} ms", b.queued_ms);
            assert_eq!(b.ran_ms, 0);
        }
    }

    #[test]
    fn a_running_run_is_interrupted_at_its_deadline() {
        let d = Double::new();
        let runner = start(&d, 1, &switch(true));
        let started = Instant::now();
        let handle = runner.submit(submission(
            "a",
            Duration::from_millis(100),
            job(|ctl| {
                loop {
                    if ctl.interrupted() {
                        return Outcome::Timeout;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }),
        ));
        assert_eq!(
            outcome_within(handle, Duration::from_secs(2)),
            Outcome::Timeout
        );
        assert!(started.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn wait_ends_at_until_or_the_deadline() {
        let d = Double::new();
        let runner = start(&d, 1, &switch(true));
        let waited = Arc::new(AtomicUsize::new(0));

        // `until` comes first: the run's 2 s timeout is far away.
        let record = waited.clone();
        let handle = runner.submit(submission(
            "a",
            Duration::from_secs(2),
            job(move |ctl| {
                let start = Instant::now();
                ctl.wait(start + Duration::from_millis(50));
                record.store(ms_of(start.elapsed()), Ordering::SeqCst);
                Outcome::Done
            }),
        ));
        assert_eq!(
            outcome_within(handle, Duration::from_secs(5)),
            Outcome::Done
        );
        let ms = waited.load(Ordering::SeqCst) as u64;
        assert!(ms >= 50, "wait(until) returned after {ms} ms");
        assert!(ms < 1000, "wait(until) returned after {ms} ms");

        // The deadline comes first: `until` is ten seconds away.
        let record = waited.clone();
        let handle = runner.submit(submission(
            "b",
            Duration::from_millis(100),
            job(move |ctl| {
                let start = Instant::now();
                ctl.wait(start + Duration::from_secs(10));
                record.store(ms_of(start.elapsed()), Ordering::SeqCst);
                Outcome::Timeout
            }),
        ));
        assert_eq!(
            outcome_within(handle, Duration::from_secs(2)),
            Outcome::Timeout
        );
        let ms = waited.load(Ordering::SeqCst) as u64;
        assert!(ms >= 100, "wait(deadline) returned after {ms} ms");
        assert!(ms < 2000, "wait(deadline) returned after {ms} ms");
    }

    /// How many whole milliseconds `duration` is, saturating.
    fn ms_of(duration: Duration) -> usize {
        usize::try_from(duration.as_millis()).unwrap_or(usize::MAX)
    }

    #[test]
    fn the_switch_at_three_times() {
        let d = Double::new();
        let enabled = switch(true);
        let runner = start(&d, 1, &enabled);

        // Off when submitted: `Disabled` at once, the executor never asked.
        enabled.store(false, Ordering::SeqCst);
        let off = runner.submit(submission("a", Duration::from_secs(2), sleeping(0)));
        assert_eq!(
            outcome_within(off, Duration::from_secs(1)),
            Outcome::Disabled
        );
        assert_eq!(d.calls(), 0);

        // Off while queued: the worker looks once more, so it is `Disabled`
        // and the executor is not asked.
        enabled.store(true, Ordering::SeqCst);
        let gate = Gate::new();
        let first = runner.submit(submission("b", Duration::from_secs(10), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() == 1));
        let queued = runner.submit(submission("c", Duration::from_secs(10), sleeping(0)));
        enabled.store(false, Ordering::SeqCst);
        gate.open();
        assert_eq!(outcome_within(first, Duration::from_secs(5)), Outcome::Done);
        assert_eq!(
            outcome_within(queued, Duration::from_secs(5)),
            Outcome::Disabled
        );
        assert_eq!(d.calls(), 1, "the executor was not asked to run c");

        // Off while running: the run that has started runs to its end.
        enabled.store(true, Ordering::SeqCst);
        let gate = Gate::new();
        let running = runner.submit(submission("d", Duration::from_secs(10), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() == 2));
        enabled.store(false, Ordering::SeqCst);
        gate.open();
        assert_eq!(
            outcome_within(running, Duration::from_secs(5)),
            Outcome::Done
        );
    }

    #[test]
    fn submit_exclusive_skips_while_one_is_in_flight() {
        let d = Double::new();
        let gate = Gate::new();
        let runner = start(&d, 1, &switch(true));

        // The one worker is taken by another name; `c` is queued.
        let other = runner.submit(submission("other", Duration::from_secs(10), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() == 1));
        let queued = runner.submit_exclusive(submission("c", Duration::from_secs(10), sleeping(0)));
        let skipped =
            runner.submit_exclusive(submission("c", Duration::from_secs(10), sleeping(0)));
        assert_eq!(
            outcome_within(skipped, Duration::from_secs(1)),
            Outcome::Skipped
        );
        gate.open();
        assert_eq!(outcome_within(other, Duration::from_secs(5)), Outcome::Done);
        assert_eq!(
            outcome_within(queued, Duration::from_secs(5)),
            Outcome::Done
        );

        // Nothing of `c` is in flight any more.
        let again = runner.submit_exclusive(submission("c", Duration::from_secs(10), sleeping(0)));
        assert_eq!(outcome_within(again, Duration::from_secs(5)), Outcome::Done);

        // `c` running: a second exclusive one is `Skipped`.
        let gate = Gate::new();
        let calls = d.calls();
        let running =
            runner.submit_exclusive(submission("c", Duration::from_secs(20), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() > calls));
        let skipped = runner.submit_exclusive(submission("c", Duration::from_secs(5), sleeping(0)));
        assert_eq!(
            outcome_within(skipped, Duration::from_secs(1)),
            Outcome::Skipped
        );
        gate.open();
        assert_eq!(
            outcome_within(running, Duration::from_secs(5)),
            Outcome::Done
        );

        // `submit` does not look at what is in flight.
        let gate = Gate::new();
        let calls = d.calls();
        let running = runner.submit(submission("c", Duration::from_secs(20), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() > calls));
        let queued = runner.submit(submission("c", Duration::from_secs(20), sleeping(0)));
        gate.open();
        assert_eq!(
            outcome_within(running, Duration::from_secs(5)),
            Outcome::Done
        );
        assert_eq!(
            outcome_within(queued, Duration::from_secs(5)),
            Outcome::Done
        );
    }

    #[test]
    fn a_panic_is_failed_and_the_worker_lives_on() {
        // One worker: the panic is `Failed`, the next run still runs.
        let d = Double::new();
        let runner = start(&d, 1, &switch(true));
        let panicked = runner.submit(submission(
            "a",
            Duration::from_secs(2),
            job(|_| panic!("the job of this test panics on purpose")),
        ));
        assert_eq!(
            outcome_within(panicked, Duration::from_secs(5)),
            Outcome::Failed
        );
        let after = runner.submit(submission("a", Duration::from_secs(2), sleeping(0)));
        assert_eq!(outcome_within(after, Duration::from_secs(5)), Outcome::Done);

        // Two workers: a panic does not quietly cost one of them.
        let d = Double::new();
        let runner = start(&d, 2, &switch(true));
        let panicked = runner.submit(submission(
            "p",
            Duration::from_secs(2),
            job(|_| panic!("the job of this test panics on purpose")),
        ));
        assert_eq!(
            outcome_within(panicked, Duration::from_secs(5)),
            Outcome::Failed
        );
        let one = runner.submit(submission("a", Duration::from_secs(10), sleeping(100)));
        let two = runner.submit(submission("b", Duration::from_secs(10), sleeping(100)));
        assert_eq!(outcome_within(one, Duration::from_secs(10)), Outcome::Done);
        assert_eq!(outcome_within(two, Duration::from_secs(10)), Outcome::Done);
        assert_eq!(d.peak(), 2);
    }

    #[test]
    fn close_cancels_and_returns_in_time() {
        for _ in 0..20 {
            let d = Double::new();
            let runner = start(&d, 1, &switch(true));
            let running = runner.submit(submission(
                "a",
                Duration::from_secs(60),
                job(|ctl| {
                    loop {
                        if ctl.interrupted() {
                            return Outcome::Cancelled;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }),
            ));
            assert!(until(Duration::from_secs(5), || d.calls() == 1));
            let one = runner.submit(submission("b", Duration::from_secs(60), sleeping(0)));
            let two = runner.submit(submission("b", Duration::from_secs(60), sleeping(0)));
            let three = runner.submit(submission("c", Duration::from_secs(60), sleeping(0)));

            let started = Instant::now();
            runner.close(Duration::from_millis(500));
            assert!(started.elapsed() < Duration::from_secs(2));

            assert_eq!(
                outcome_within(running, Duration::from_secs(2)),
                Outcome::Cancelled
            );
            for queued in [one, two, three] {
                assert_eq!(
                    outcome_within(queued, Duration::from_secs(2)),
                    Outcome::Cancelled
                );
            }
            assert_eq!(d.calls(), 1, "the executor was not asked to run the queue");

            // Closed: nothing new starts.
            let late = runner.submit(submission("d", Duration::from_secs(2), sleeping(0)));
            assert_eq!(
                outcome_within(late, Duration::from_secs(1)),
                Outcome::Cancelled
            );
        }

        // A worker that is held on a gate which does not ask about the runner
        // closing: `close` still returns within its own wait.
        let d = Double::new();
        let runner = start(&d, 1, &switch(true));
        let gate = Gate::new();
        let stuck = runner.submit(submission("e", Duration::from_secs(60), gated(&gate)));
        assert!(until(Duration::from_secs(5), || d.calls() == 1));
        let started = Instant::now();
        runner.close(Duration::from_millis(100));
        assert!(started.elapsed() < Duration::from_secs(1));
        gate.open();
        assert_eq!(outcome_within(stuck, Duration::from_secs(5)), Outcome::Done);

        // An executor waiting in `RunControl::wait` for a minute: `close`
        // wakes it (plan P8 ④), so the run ends long before its timeout.
        for _ in 0..20 {
            let d = Double::new();
            let runner = start(&d, 1, &switch(true));
            let waiting = runner.submit(submission(
                "f",
                Duration::from_secs(60),
                job(|ctl| {
                    ctl.wait(Instant::now() + Duration::from_secs(60));
                    if ctl.interrupted() {
                        Outcome::Cancelled
                    } else {
                        Outcome::Done
                    }
                }),
            ));
            assert!(until(Duration::from_secs(5), || d.calls() == 1));
            let started = Instant::now();
            runner.close(Duration::from_millis(500));
            assert!(started.elapsed() < Duration::from_secs(2));
            assert_eq!(
                outcome_within(waiting, Duration::from_secs(2)),
                Outcome::Cancelled
            );
        }
    }

    #[test]
    fn counts_are_kept_by_name() {
        let d = Double::new();
        let enabled = switch(true);
        let runner = start(&d, 1, &enabled);
        for _ in 0..2 {
            let handle = runner.submit(submission("a", Duration::from_secs(10), sleeping(30)));
            assert_eq!(
                outcome_within(handle, Duration::from_secs(5)),
                Outcome::Done
            );
        }
        enabled.store(false, Ordering::SeqCst);
        let off = runner.submit(submission("b", Duration::from_secs(10), sleeping(0)));
        assert_eq!(
            outcome_within(off, Duration::from_secs(1)),
            Outcome::Disabled
        );

        let counts = runner.counts();
        assert_eq!(counts.len(), 2);
        let a = counts_of(&runner, "a");
        assert_eq!(a.outcomes, BTreeMap::from([("done", 2)]));
        assert!(a.ran_ms >= 60, "a ran {} ms in two runs", a.ran_ms);
        let b = counts_of(&runner, "b");
        assert_eq!(b.outcomes, BTreeMap::from([("disabled", 1)]));
        assert_eq!(b.ran_ms, 0);
        assert_eq!(b.queued_ms, 0);
    }

    #[test]
    fn the_lines_rurge_logs() {
        for (outcome, name) in [
            (Outcome::Done, "done"),
            (Outcome::Timeout, "timeout"),
            (Outcome::Exception, "exception"),
            (Outcome::OutOfMemory, "out-of-memory"),
            (Outcome::NoDone, "no-done"),
            (Outcome::Missing, "missing"),
            (Outcome::Disabled, "disabled"),
            (Outcome::Skipped, "skipped"),
            (Outcome::Cancelled, "cancelled"),
            (Outcome::Failed, "failed"),
        ] {
            assert_eq!(outcome.name(), name);
        }
        for outcome in [
            Outcome::Timeout,
            Outcome::Exception,
            Outcome::OutOfMemory,
            Outcome::NoDone,
            Outcome::Failed,
        ] {
            assert!(outcome.warns(), "{outcome:?} is said at WARN");
        }
        for outcome in [
            Outcome::Done,
            Outcome::Missing,
            Outcome::Disabled,
            Outcome::Skipped,
            Outcome::Cancelled,
        ] {
            assert!(!outcome.warns(), "{outcome:?} is not said at WARN");
        }
        assert_eq!(
            ended_line(
                "job",
                "cron",
                Outcome::Timeout,
                Duration::from_millis(3),
                Duration::from_millis(5)
            ),
            "script `job` (cron) ended: timeout, queued 3 ms, ran 5 ms"
        );
        assert_eq!(
            without_effect_line("job", "cron", Outcome::Timeout),
            "script `job` (cron) ended without effect: timeout"
        );
        assert_eq!(failed_line("job"), "script `job` failed inside rurge");
    }

    #[test]
    fn a_dropped_handle_does_not_stop_the_run() {
        let d = Double::new();
        let gate = Gate::new();
        let runner = start(&d, 1, &switch(true));
        drop(runner.submit(submission("a", Duration::from_secs(10), gated(&gate))));
        assert!(until(Duration::from_secs(5), || d.calls() == 1));
        gate.open();
        assert!(until(Duration::from_secs(5), || {
            runner
                .counts()
                .get("a")
                .is_some_and(|counts| counts.outcomes.get("done") == Some(&1))
        }));
    }

    #[test]
    fn a_handle_can_be_awaited() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a runtime with its clock");
        runtime.block_on(async {
            let d = Double::new();
            let runner = start(&d, 1, &switch(true));
            let handle = runner.submit(submission("a", Duration::from_secs(2), sleeping(0)));
            let outcome = tokio::time::timeout(Duration::from_secs(2), handle)
                .await
                .expect("the run ends within two seconds");
            assert_eq!(outcome, Outcome::Done);

            // A sender that went away reads as `Cancelled`.
            let (sender, receiver) = oneshot::channel::<Outcome>();
            drop(sender);
            let gone = RunHandle(receiver);
            let outcome = tokio::time::timeout(Duration::from_secs(2), gone)
                .await
                .expect("a handle without a sender ends at once");
            assert_eq!(outcome, Outcome::Cancelled);
        });
    }
}
