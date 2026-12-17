//! When a cron script is next due and the schedule of a generation (phase 5 M2
//! design 5.3, 5.4).
//!
//! Everything here is pure: the time comes from the caller and the time zone
//! is a parameter, so a test can give both. Nothing reads a clock or starts a
//! thread; the wall clock itself (`chrono::Local`) is M2b's.

use std::sync::Arc;
use std::time::Duration;

use chrono::{
    DateTime, Datelike, MappedLocalTime, Months, NaiveDate, NaiveDateTime, TimeDelta, TimeZone,
    Timelike, Utc,
};
use rurge_config::cron::CronSpec;

/// How late a due script may be found and still run (phase 5 M2 design 5.4):
/// a script that should have run while the machine slept does not catch up.
pub const LATE_LIMIT: Duration = Duration::from_secs(60);

/// How far ahead of the local time the search starts from it looks (design
/// 5.3). The longest gap between two runs is the one between the 29 Februaries
/// on either side of a century that is not a leap year, which is all but eight
/// years.
const LOOKAHEAD_MONTHS: u32 = 9 * 12;

/// When `spec` is next due after `after`, on the wall clock of `zone`
/// (design 5.3); `None` when it is not due within nine years.
pub fn next_after<Tz: TimeZone>(
    spec: &CronSpec,
    after: DateTime<Utc>,
    zone: &Tz,
) -> Option<DateTime<Utc>> {
    let after_local = after.with_timezone(zone).naive_local();
    let limit = after_local
        .checked_add_months(Months::new(LOOKAHEAD_MONTHS))
        .unwrap_or(NaiveDateTime::MAX);
    let step = step_of(spec);
    let mut from = start_of_search(spec, after_local);
    loop {
        let candidate = next_matching(spec, from, limit)?;
        let found = match zone.from_local_datetime(&candidate) {
            // the hour the clock skips when it goes forward never happens
            MappedLocalTime::None => None,
            MappedLocalTime::Single(at) => Some(at),
            // the hour it repeats when it goes back runs the first time only
            MappedLocalTime::Ambiguous(first, _) => Some(first),
        };
        if let Some(at) = found
            && at > after
        {
            return Some(at.with_timezone(&Utc));
        }
        // a local time that does not exist, or that is not after `after`:
        // look on from just after it
        from = candidate + step;
    }
}

/// The local time the search starts at (design 5.3): the second after
/// `after`, or, when only the first second of a minute is due, the first
/// second of the next minute.
fn start_of_search(spec: &CronSpec, after: NaiveDateTime) -> NaiveDateTime {
    let whole = after.with_nanosecond(0).unwrap_or(after);
    if spec.seconds == 1 {
        let minute = whole.with_second(0).unwrap_or(whole);
        minute + TimeDelta::minutes(1)
    } else {
        whole + TimeDelta::seconds(1)
    }
}

/// The smallest step between two local times the search looks at: a minute
/// when only the first second of a minute is due, a second otherwise.
fn step_of(spec: &CronSpec) -> TimeDelta {
    if spec.seconds == 1 {
        TimeDelta::minutes(1)
    } else {
        TimeDelta::seconds(1)
    }
}

/// The first local time at or after `at` that `spec` allows, or `None` past
/// `limit` (design 5.3). Each step advances at least a day, a minute or a
/// second, so the search never walks a second at a time.
fn next_matching(
    spec: &CronSpec,
    mut at: NaiveDateTime,
    limit: NaiveDateTime,
) -> Option<NaiveDateTime> {
    while at <= limit {
        if spec.months & (1 << at.month()) == 0 {
            let (year, month) = next_month(spec.months, at.year(), at.month());
            at = NaiveDate::from_ymd_opt(year, month, 1)?.and_hms_opt(0, 0, 0)?;
            continue;
        }
        if !spec.day_matches(at.day(), at.weekday().num_days_from_sunday()) {
            at = at.date().succ_opt()?.and_hms_opt(0, 0, 0)?;
            continue;
        }
        if spec.hours & (1 << at.hour()) == 0 {
            at = match bit_at_or_after(spec.hours as u64, at.hour(), 24) {
                Some(hour) => at.date().and_hms_opt(hour, 0, 0)?,
                None => at.date().succ_opt()?.and_hms_opt(0, 0, 0)?,
            };
            continue;
        }
        if spec.minutes & (1 << at.minute()) == 0 {
            at = match bit_at_or_after(spec.minutes, at.minute(), 60) {
                Some(minute) => at.date().and_hms_opt(at.hour(), minute, 0)?,
                None => next_hour(at)?,
            };
            continue;
        }
        if spec.seconds & (1 << at.second()) == 0 {
            at = match bit_at_or_after(spec.seconds, at.second(), 60) {
                Some(second) => at.date().and_hms_opt(at.hour(), at.minute(), second)?,
                None => next_minute(at)?,
            };
            continue;
        }
        return Some(at);
    }
    None
}

/// The first value at or after `from` that `mask` holds, below `upto`; the
/// caller asks only when `from` itself is not one.
fn bit_at_or_after(mask: u64, from: u32, upto: u32) -> Option<u32> {
    (from..upto).find(|value| mask & (1 << value) != 0)
}

/// The month after `month` of `year` that `mask` holds, this year or the next.
fn next_month(mask: u16, year: i32, month: u32) -> (i32, u32) {
    for later in month..=12 {
        if mask & (1 << later) != 0 {
            return (year, later);
        }
    }
    for later in 1..=12 {
        if mask & (1 << later) != 0 {
            return (year + 1, later);
        }
    }
    // a month field always holds a month: an empty one cannot be read
    (year + 1, 1)
}

/// The first second of the hour after `at`'s.
fn next_hour(at: NaiveDateTime) -> Option<NaiveDateTime> {
    let later = at + TimeDelta::hours(1);
    later.date().and_hms_opt(later.hour(), 0, 0)
}

/// The first second of the minute after `at`'s.
fn next_minute(at: NaiveDateTime) -> Option<NaiveDateTime> {
    (at + TimeDelta::minutes(1)).with_second(0)
}

/// The cron scripts of a generation and when each is next due (design 5.4):
/// pure — the caller gives the time; nothing here reads a clock.
pub struct Schedule<Tz: TimeZone> {
    entries: Vec<(Arc<str>, CronSpec, Option<DateTime<Utc>>)>,
    zone: Tz,
}

impl<Tz: TimeZone> Schedule<Tz> {
    /// Builds the schedule of `entries`, each next due after `now`.
    pub fn new(entries: Vec<(Arc<str>, CronSpec)>, now: DateTime<Utc>, zone: Tz) -> Self {
        let entries = entries
            .into_iter()
            .map(|(name, spec)| {
                let next = next_after(&spec, now, &zone);
                (name, spec, next)
            })
            .collect();
        Schedule { entries, zone }
    }

    /// The earliest of the times the entries are next due, if any is.
    pub fn next_wake(&self) -> Option<DateTime<Utc>> {
        self.entries.iter().filter_map(|(_, _, next)| *next).min()
    }

    /// The entries due at `now`, in the order of `entries`, and when each of
    /// them is next due after `now`.
    pub fn due(&mut self, now: DateTime<Utc>) -> Due {
        let late_by = TimeDelta::from_std(LATE_LIMIT).unwrap_or(TimeDelta::MAX);
        let mut due = Due::default();
        for (name, spec, next) in &mut self.entries {
            let Some(when) = *next else {
                continue;
            };
            if when > now {
                continue;
            }
            if now.signed_duration_since(when) <= late_by {
                due.run.push(Arc::clone(name));
            } else {
                due.late.push(Arc::clone(name));
            }
            *next = next_after(spec, now, &self.zone);
        }
        due
    }

    /// The entries of this schedule that have no upcoming run within nine years.
    pub fn never_due(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter(|(_, _, next)| next.is_none())
            .map(|(name, _, _)| name.as_ref())
    }
}

fn build_cron_schedule(entries: Vec<(Arc<str>, CronSpec)>) -> Schedule<chrono::Local> {
    let schedule = Schedule::new(entries, Utc::now(), chrono::Local);
    for name in schedule.never_due() {
        tracing::debug!("cron script `{name}` has no upcoming run within 9 years");
    }
    schedule
}

/// Drives cron execution on the local wall clock (`chrono::Local`, design 5.4
/// and 11.5), sleeping at most 60 s at a time to notice clock jumps and
/// rebuilding the schedule when `rx` yields a new generation.
pub async fn run_cron_driver<F>(
    mut rx: tokio::sync::watch::Receiver<Vec<(Arc<str>, CronSpec)>>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
    mut on_due: F,
) where
    F: FnMut(&str) + Send,
{
    let mut schedule = build_cron_schedule(rx.borrow_and_update().clone());
    loop {
        match schedule.next_wake() {
            None => {
                tokio::select! {
                    biased;
                    _ = &mut stop => break,
                    res = rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        schedule = build_cron_schedule(rx.borrow_and_update().clone());
                    }
                }
            }
            Some(at) => {
                let now = Utc::now();
                let delay = if at <= now {
                    Duration::ZERO
                } else {
                    let raw = (at - now).to_std().unwrap_or(Duration::ZERO);
                    raw.max(Duration::from_millis(1))
                        .min(Duration::from_secs(60))
                };
                tokio::select! {
                    biased;
                    _ = &mut stop => break,
                    res = rx.changed() => {
                        if res.is_err() {
                            break;
                        }
                        schedule = build_cron_schedule(rx.borrow_and_update().clone());
                    }
                    _ = tokio::time::sleep(delay) => {
                        let due = schedule.due(Utc::now());
                        for name in due.late {
                            tracing::debug!(
                                "cron script `{name}` skipped: overdue by more than 60 s"
                            );
                        }
                        for name in due.run {
                            on_due(&name);
                        }
                    }
                }
            }
        }
    }
}

/// The entries a wake found due (design 5.4).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Due {
    /// Due no more than `LATE_LIMIT` ago: run them now.
    pub run: Vec<Arc<str>>,
    /// Due longer ago: skip them, there is no catching up.
    pub late: Vec<Arc<str>>,
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, MappedLocalTime, NaiveDate, NaiveDateTime};

    use super::*;

    /// The time zone the tests run in (the phase 5 / M2a plan's P4 ⑤): UTC+1
    /// all year, and in 2027 the two changes it has — 02:00 becoming 03:00 on
    /// 28 March, after which UTC+2 holds until 03:00 becoming 02:00 on
    /// 31 October. The rules are fixed rather than looked up, so a test does
    /// not depend on the machine's own time zone or its summer time.
    #[derive(Clone)]
    struct TestZone;

    const WINTER: i32 = 3600;
    const SUMMER: i32 = 7200;

    fn offset(seconds: i32) -> FixedOffset {
        FixedOffset::east_opt(seconds).expect("an offset east of UTC")
    }

    fn naive(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|date| date.and_hms_opt(hour, minute, second))
            .expect("a date and a time of day that exist")
    }

    impl TimeZone for TestZone {
        type Offset = FixedOffset;

        fn from_offset(_offset: &FixedOffset) -> TestZone {
            TestZone
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> MappedLocalTime<FixedOffset> {
            self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).expect("midnight"))
        }

        // The hour 02:00 to 02:59 on 28 March 2027 is the one the clock skips,
        // and the same hour on 31 October 2027 is the one it runs twice.
        fn offset_from_local_datetime(
            &self,
            local: &NaiveDateTime,
        ) -> MappedLocalTime<FixedOffset> {
            let skipped = naive(2027, 3, 28, 2, 0, 0);
            let summer_from = naive(2027, 3, 28, 3, 0, 0);
            let repeated = naive(2027, 10, 31, 2, 0, 0);
            let winter_from = naive(2027, 10, 31, 3, 0, 0);
            if *local >= skipped && *local < summer_from {
                MappedLocalTime::None
            } else if *local >= repeated && *local < winter_from {
                MappedLocalTime::Ambiguous(offset(SUMMER), offset(WINTER))
            } else if *local >= summer_from && *local < winter_from {
                MappedLocalTime::Single(offset(SUMMER))
            } else {
                MappedLocalTime::Single(offset(WINTER))
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).expect("midnight"))
        }

        // 01:00 UTC is 02:00 local on both days: the clock goes forward then
        // and back then, so the two instants decide which side is summer.
        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> FixedOffset {
            let summer_from = naive(2027, 3, 28, 1, 0, 0);
            let winter_from = naive(2027, 10, 31, 1, 0, 0);
            if *utc >= summer_from && *utc < winter_from {
                offset(SUMMER)
            } else {
                offset(WINTER)
            }
        }
    }

    /// A local time of `TestZone` as the instant it names; it has to exist
    /// once, so a test that writes a wall clock that is skipped or repeated
    /// fails here rather than silently.
    fn local(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> DateTime<Utc> {
        let at = naive(year, month, day, hour, minute, second);
        TestZone
            .from_local_datetime(&at)
            .single()
            .expect("a local time that exists once")
            .with_timezone(&Utc)
    }

    fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.from_utc_datetime(&naive(year, month, day, hour, minute, second))
    }

    fn spec(text: &str) -> CronSpec {
        rurge_config::cron::parse(text).expect("a cron expression that can be read")
    }

    /// The next `count` times `spec` is due after `from`, one after the other.
    fn times(spec: &CronSpec, from: DateTime<Utc>, count: usize) -> Vec<DateTime<Utc>> {
        let mut at = from;
        let mut times = Vec::new();
        for _ in 0..count {
            let next = next_after(spec, at, &TestZone).expect("a next run within nine years");
            times.push(next);
            at = next;
        }
        times
    }

    #[test]
    fn next_after_five_and_six_fields() {
        let quarter = spec("*/15 * * * *");
        assert_eq!(
            next_after(&quarter, local(2028, 1, 5, 10, 7, 30), &TestZone),
            Some(local(2028, 1, 5, 10, 15, 0))
        );
        // strictly after: a run at the time asked for is not the answer
        assert_eq!(
            next_after(&quarter, local(2028, 1, 5, 10, 15, 0), &TestZone),
            Some(local(2028, 1, 5, 10, 30, 0))
        );
        assert_eq!(
            next_after(
                &spec("*/20 * * * * *"),
                local(2028, 1, 5, 10, 7, 30),
                &TestZone
            ),
            Some(local(2028, 1, 5, 10, 7, 40))
        );
        assert_eq!(
            next_after(
                &spec("0 9 * * mon-fri"),
                local(2028, 1, 7, 10, 0, 0),
                &TestZone
            ),
            Some(local(2028, 1, 10, 9, 0, 0))
        );
    }

    #[test]
    fn next_after_crosses_months_and_years() {
        assert_eq!(
            next_after(&spec("0 0 31 * *"), local(2028, 4, 1, 0, 0, 0), &TestZone),
            Some(local(2028, 5, 31, 0, 0, 0))
        );
        assert_eq!(
            next_after(&spec("0 12 1 1 *"), local(2028, 6, 1, 0, 0, 0), &TestZone),
            Some(local(2029, 1, 1, 12, 0, 0))
        );
    }

    #[test]
    fn february_29_across_2100() {
        // 2100 is not a leap year, so the gap is all but eight years -- still
        // inside the nine the search allows.
        assert_eq!(
            next_after(&spec("0 0 29 2 *"), local(2096, 3, 1, 0, 0, 0), &TestZone),
            Some(local(2104, 2, 29, 0, 0, 0))
        );
    }

    #[test]
    fn a_time_that_never_comes_is_none() {
        let from = local(2028, 1, 1, 0, 0, 0);
        assert_eq!(next_after(&spec("0 0 30 2 *"), from, &TestZone), None);
        assert_eq!(next_after(&spec("0 0 31 4 *"), from, &TestZone), None);
    }

    #[test]
    fn a_day_and_a_weekday_are_either_or() {
        // Vixie cron: with both fields given, either of them is enough; with
        // one of them a `*`, both have to hold.
        let from = local(2028, 1, 1, 0, 0, 0);
        assert_eq!(
            times(&spec("0 0 13 * 5"), from, 4),
            vec![
                local(2028, 1, 7, 0, 0, 0),
                local(2028, 1, 13, 0, 0, 0),
                local(2028, 1, 14, 0, 0, 0),
                local(2028, 1, 21, 0, 0, 0),
            ]
        );
        assert_eq!(
            times(&spec("0 0 13 * *"), from, 2),
            vec![local(2028, 1, 13, 0, 0, 0), local(2028, 2, 13, 0, 0, 0)]
        );
        assert_eq!(
            times(&spec("0 0 * * 5"), from, 2),
            vec![local(2028, 1, 7, 0, 0, 0), local(2028, 1, 14, 0, 0, 0)]
        );
    }

    #[test]
    fn the_skipped_hour_is_skipped() {
        // 02:30 on 28 March 2027 never happens: the clock goes from 02:00 to
        // 03:00, so that day's run is passed over.
        assert_eq!(
            next_after(&spec("30 2 * * *"), utc(2027, 3, 27, 12, 0, 0), &TestZone),
            Some(utc(2027, 3, 29, 0, 30, 0))
        );
        // the quarter hours of the hour that is skipped give the first one
        // after it
        assert_eq!(
            next_after(
                &spec("*/15 * * * *"),
                local(2027, 3, 28, 1, 50, 0),
                &TestZone
            ),
            Some(utc(2027, 3, 28, 1, 0, 0))
        );
    }

    #[test]
    fn the_repeated_hour_runs_once() {
        // 02:30 on 31 October 2027 happens twice; the first pass is the run.
        assert_eq!(
            next_after(&spec("30 2 * * *"), utc(2027, 10, 30, 12, 0, 0), &TestZone),
            Some(utc(2027, 10, 31, 0, 30, 0))
        );
        // once the first pass has run, the second one is passed over and the
        // next run is the next day's.
        assert_eq!(
            next_after(&spec("30 2 * * *"), utc(2027, 10, 31, 0, 30, 0), &TestZone),
            Some(utc(2027, 11, 1, 1, 30, 0))
        );
        // nothing runs a second time round in the hour that is repeated
        assert_eq!(
            next_after(&spec("*/5 * * * *"), utc(2027, 10, 31, 0, 57, 0), &TestZone),
            Some(utc(2027, 10, 31, 2, 0, 0))
        );
    }

    fn entries(names_and_specs: &[(&str, &str)]) -> Vec<(Arc<str>, CronSpec)> {
        names_and_specs
            .iter()
            .map(|(name, text)| (Arc::from(*name), spec(text)))
            .collect()
    }

    #[test]
    fn due_runs_in_order_and_recomputes() {
        let now = utc(2028, 1, 10, 10, 10, 0);
        let mut schedule = Schedule::new(
            entries(&[("a", "0 * * * *"), ("b", "30 * * * *"), ("c", "0 0 30 2 *")]),
            now,
            TestZone,
        );
        assert_eq!(schedule.next_wake(), Some(utc(2028, 1, 10, 10, 30, 0)));
        assert_eq!(
            schedule.due(utc(2028, 1, 10, 10, 30, 0)),
            Due {
                run: vec![Arc::from("b")],
                late: Vec::new()
            }
        );
        // the one that ran is next due an hour after the time it was found due
        assert_eq!(schedule.next_wake(), Some(utc(2028, 1, 10, 11, 0, 0)));
        assert_eq!(
            schedule.due(utc(2028, 1, 10, 11, 0, 59)).run,
            vec![Arc::from("a")]
        );

        // two due at once come out in the order of the entries
        let mut both = Schedule::new(
            entries(&[("x", "0 * * * *"), ("y", "0 * * * *")]),
            now,
            TestZone,
        );
        assert_eq!(
            both.due(utc(2028, 1, 10, 11, 0, 0)),
            Due {
                run: vec![Arc::from("x"), Arc::from("y")],
                late: Vec::new()
            }
        );

        // one that is never due is never woken for and never run
        let mut never = Schedule::new(entries(&[("c", "0 0 30 2 *")]), now, TestZone);
        assert_eq!(never.next_wake(), None);
        assert_eq!(never.due(utc(2030, 1, 1, 0, 0, 0)), Due::default());
    }

    #[test]
    fn a_run_more_than_a_minute_late_is_late() {
        let now = utc(2028, 1, 10, 10, 10, 0);
        let mut in_time = Schedule::new(entries(&[("a", "0 * * * *")]), now, TestZone);
        assert_eq!(
            in_time.due(utc(2028, 1, 10, 11, 1, 0)).run,
            vec![Arc::from("a")]
        );

        // one second later the run is too late to be made up
        let mut too_late = Schedule::new(entries(&[("a", "0 * * * *")]), now, TestZone);
        assert_eq!(
            too_late.due(utc(2028, 1, 10, 11, 1, 1)),
            Due {
                run: Vec::new(),
                late: vec![Arc::from("a")]
            }
        );
        // and the next run is counted from now, not from the one passed over
        assert_eq!(too_late.next_wake(), Some(utc(2028, 1, 10, 12, 0, 0)));
    }

    #[tokio::test]
    async fn cron_driver_rebuilds_on_watch_and_exits_on_stop() {
        let (tx, rx) = tokio::sync::watch::channel(entries(&[("never", "0 0 30 2 *")]));
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
        let (hit_tx, mut hit_rx) = tokio::sync::mpsc::unbounded_channel();
        let driver = tokio::spawn(run_cron_driver(rx, stop_rx, move |name| {
            let _ = hit_tx.send(name.to_string());
        }));
        tx.send(entries(&[("tick", "* * * * * *")])).unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(4), hit_rx.recv())
            .await
            .expect("cron driver must fire within 4s")
            .expect("channel must stay open");
        assert_eq!(fired, "tick");
        let _ = stop_tx.send(());
        tokio::time::timeout(Duration::from_secs(1), driver)
            .await
            .expect("cron driver must stop promptly")
            .expect("driver task must not panic");
    }
}
