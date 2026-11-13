//! Cron expressions (phase 5 M2 design 5.1): the set of the values each field
//! allows, read at load time so that a `cronexp` that cannot be read is
//! reported with the other diagnostics of the load.
//!
//! Nothing here reads a clock or knows a time zone: when a script is next due
//! is `rurge-script`'s (phase 5 M2 design 5.3, the phase 5 / M2a plan's task
//! 4), which needs the wall clock and cannot live in `rurge-config`.

/// A cron expression as read at load time (phase 5 M2 design 5.1). Each
/// field is the set of the values it allows, one bit each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    /// As written, its outer white space trimmed: `$cronexp` and
    /// `GET /v1/scripting` show it.
    pub source: String,
    /// Bits 0 to 59. A five-field expression has bit 0 only.
    pub seconds: u64,
    /// Bits 0 to 59.
    pub minutes: u64,
    /// Bits 0 to 23.
    pub hours: u32,
    /// Bits 1 to 31.
    pub days: u32,
    /// Bits 1 to 12.
    pub months: u16,
    /// Bits 0 to 6, 0 being Sunday; a 7 that was written is bit 0.
    pub weekdays: u8,
    /// The day field starts with `*`.
    pub any_day: bool,
    /// The weekday field starts with `*`.
    pub any_weekday: bool,
}

/// Reads `text`. `Err` is why it cannot be read, in the words of design 5.1;
/// it quotes the field and the item, never anything else of the line.
pub fn parse(text: &str) -> Result<CronSpec, String> {
    let source = text.trim();
    let all = split_fields(source);
    // five fields are minute, hour, day, month and weekday; six put the
    // second in front of them (design 5.1)
    let (seconds, rest) = match all.len() {
        5 => (1, &all[..]),
        6 => (read_field(&SECOND, all[0])?, &all[1..]),
        count => return Err(format!("expected 5 or 6 fields, found {count}")),
    };
    Ok(CronSpec {
        source: source.to_string(),
        seconds,
        minutes: read_field(&MINUTE, rest[0])?,
        hours: read_field(&HOUR, rest[1])? as u32,
        days: read_field(&DAY, rest[2])? as u32,
        months: read_field(&MONTH, rest[3])? as u16,
        weekdays: read_field(&WEEKDAY, rest[4])? as u8,
        // the field starts with a `*`: Vixie cron reads the two day fields
        // together by looking at their first character (design 5.1)
        any_day: rest[2].starts_with('*'),
        any_weekday: rest[4].starts_with('*'),
    })
}

impl CronSpec {
    /// How many times it fires in an hour in which it fires at all: the
    /// number of second bits times the number of minute bits (design 5.2).
    pub fn fires_per_hour(&self) -> u32 {
        self.seconds.count_ones() * self.minutes.count_ones()
    }

    /// Whether a day of a month and a day of the week satisfy the day and
    /// weekday fields together, the way Vixie cron reads them (design 5.1).
    ///
    /// When both fields are given (neither starts with `*`), either of them
    /// is enough; otherwise both have to hold. The month is not looked at
    /// here, and neither is whether the month has that day.
    pub fn day_matches(&self, day: u32, weekday: u32) -> bool {
        let day_in = (1..=31).contains(&day) && self.days & (1 << day) != 0;
        // a weekday of 7 is Sunday, as in the expression
        let weekday_in = (0..=7).contains(&weekday) && self.weekdays & (1 << (weekday % 7)) != 0;
        if self.any_day || self.any_weekday {
            day_in && weekday_in
        } else {
            day_in || weekday_in
        }
    }
}

/// One field of an expression: the range of the values it holds, the names it
/// takes besides numbers, and how the message names it (design 5.1).
struct Field {
    name: &'static str,
    min: u32,
    max: u32,
    names: &'static [(&'static str, u32)],
    /// The weekday field writes Sunday 0 or 7; the 7 is bit 0 as well.
    seven_is_sunday: bool,
}

const SECOND: Field = Field {
    name: "second",
    min: 0,
    max: 59,
    names: &[],
    seven_is_sunday: false,
};
const MINUTE: Field = Field {
    name: "minute",
    min: 0,
    max: 59,
    names: &[],
    seven_is_sunday: false,
};
const HOUR: Field = Field {
    name: "hour",
    min: 0,
    max: 23,
    names: &[],
    seven_is_sunday: false,
};
const DAY: Field = Field {
    name: "day",
    min: 1,
    max: 31,
    names: &[],
    seven_is_sunday: false,
};
const MONTH: Field = Field {
    name: "month",
    min: 1,
    max: 12,
    names: &MONTH_NAMES,
    seven_is_sunday: false,
};
const WEEKDAY: Field = Field {
    name: "weekday",
    min: 0,
    max: 7,
    names: &WEEKDAY_NAMES,
    seven_is_sunday: true,
};

/// The month names the manual writes, three letters each (design 5.1).
const MONTH_NAMES: [(&str, u32); 12] = [
    ("jan", 1),
    ("feb", 2),
    ("mar", 3),
    ("apr", 4),
    ("may", 5),
    ("jun", 6),
    ("jul", 7),
    ("aug", 8),
    ("sep", 9),
    ("oct", 10),
    ("nov", 11),
    ("dec", 12),
];

/// The weekday names, three letters each, Sunday being 0 (design 5.1).
const WEEKDAY_NAMES: [(&str, u32); 7] = [
    ("sun", 0),
    ("mon", 1),
    ("tue", 2),
    ("wed", 3),
    ("thu", 4),
    ("fri", 5),
    ("sat", 6),
];

/// The fields of an expression: separated by one or more spaces and tabs. No
/// other white space of Unicode separates them (the phase 5 / M2a plan's
/// P4 ①).
fn split_fields(text: &str) -> Vec<&str> {
    text.split([' ', '\t'])
        .filter(|field| !field.is_empty())
        .collect()
}

/// Reads one field into its bits, or says which item of it cannot be read.
fn read_field(field: &Field, text: &str) -> Result<u64, String> {
    let mut set = 0;
    for item in text.split(',') {
        let item = item.trim();
        set |= read_item(field, item)
            .ok_or_else(|| format!("invalid {} field `{item}`", field.name))?;
    }
    Ok(set)
}

/// Reads one item of a field into its bits: `None` when it cannot be read.
fn read_item(field: &Field, item: &str) -> Option<u64> {
    let (values, step) = match item.split_once('/') {
        Some((values, step)) => (values, Some(read_number(step)?)),
        None => (item, None),
    };
    if step == Some(0) {
        return None;
    }
    let (from, to) = match values {
        // `*` and `*/n`: the field's whole range, from its lowest value
        "*" => (field.min, field.max),
        // `a-b` and `a-b/n`
        _ if values.contains('-') => {
            let (from, to) = values.split_once('-')?;
            (read_value(field, from)?, read_value(field, to)?)
        }
        // `a/n` runs from `a` to the field's highest value; `a` alone is itself
        _ => {
            let value = read_value(field, values)?;
            match step {
                Some(_) => (value, field.max),
                None => (value, value),
            }
        }
    };
    if from > to {
        return None;
    }
    let step = step.unwrap_or(1);
    let mut set = 0;
    let mut value = from;
    while value <= to {
        set |= 1 << bit_of(field, value);
        value = value.saturating_add(step);
    }
    Some(set)
}

/// A value of a field: a number in its range, or one of its names.
fn read_value(field: &Field, text: &str) -> Option<u32> {
    if let Some(value) = read_number(text) {
        return (field.min..=field.max).contains(&value).then_some(value);
    }
    // the names are three letters, and they are read without regard to case;
    // a name of another field's is not a name of this one
    field
        .names
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(text))
        .map(|&(_, value)| value)
}

/// A number as the manual writes them: ASCII digits, no sign in front of
/// them and no outer space. `str::parse` alone would take a `+` (the phase 5
/// / M2a plan's execution record row 6).
fn read_number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Where a value of a field stands in its set: a weekday's 7 is Sunday, bit 0
/// (design 5.1).
fn bit_of(field: &Field, value: u32) -> u32 {
    if field.seven_is_sunday && value == 7 {
        0
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expression as it is read, or the panic saying why it is not.
    fn spec(text: &str) -> CronSpec {
        parse(text).unwrap_or_else(|why| panic!("{text:?} cannot be read: {why}"))
    }

    /// Why an expression cannot be read.
    fn why(text: &str) -> String {
        match parse(text) {
            Ok(read) => panic!("{text:?} is read as {read:?}"),
            Err(why) => why,
        }
    }

    /// The bits of these values, for a field that is a `u64`; the narrower
    /// fields take the same set cast to their width.
    fn bits(values: &[u32]) -> u64 {
        values.iter().fold(0, |set, &value| set | 1 << value)
    }

    /// Five fields and six, and what each of them becomes (design 5.1).
    #[test]
    fn five_and_six_fields() {
        let read = spec("0 9 * * 1-5");
        assert_eq!(read.source, "0 9 * * 1-5");
        assert_eq!(read.seconds, 1);
        assert_eq!(read.minutes, 1);
        assert_eq!(read.hours, 1 << 9);
        assert_eq!(read.days, bits(&(1..=31).collect::<Vec<_>>()) as u32);
        assert_eq!(read.months, bits(&(1..=12).collect::<Vec<_>>()) as u16);
        assert_eq!(read.weekdays, bits(&[1, 2, 3, 4, 5]) as u8);
        assert!(read.any_day);
        assert!(!read.any_weekday);
        assert_eq!(read.fires_per_hour(), 1);

        let read = spec("*/15 0 9 * * *");
        assert_eq!(read.seconds, bits(&[0, 15, 30, 45]));
        assert_eq!(read.minutes, 1);
        assert_eq!(read.hours, 1 << 9);
        assert_eq!(read.fires_per_hour(), 4);

        // the source is the text with its outer white space taken off, and
        // nothing else of it changed: the tab inside stays as written
        assert_eq!(spec("  0 9 * * *  ").source, "0 9 * * *");
        assert_eq!(spec("\t0\t9 * * *\t").source, "0\t9 * * *");

        // the fields are separated by one or more spaces and tabs
        let mut spaced = spec("0\t9  *   *\t1-5");
        spaced.source = "0 9 * * 1-5".to_string();
        assert_eq!(spaced, spec("0 9 * * 1-5"));
    }

    /// Five fields or six, and nothing else (design 5.1).
    #[test]
    fn the_number_of_fields_is_five_or_six() {
        assert_eq!(why("0 9 * *"), "expected 5 or 6 fields, found 4");
        assert_eq!(why("0 0 9 * * * *"), "expected 5 or 6 fields, found 7");
        assert_eq!(why(""), "expected 5 or 6 fields, found 0");
        assert_eq!(why("   "), "expected 5 or 6 fields, found 0");
        assert_eq!(why("\t \t "), "expected 5 or 6 fields, found 0");
        // a macro is one field, so not an expression (the plan's P4 ①)
        assert_eq!(why("@daily"), "expected 5 or 6 fields, found 1");
    }

    /// Every field has its range (design 5.1); Sunday is written 0 or 7.
    #[test]
    fn each_field_has_its_range() {
        assert_eq!(why("60 0 9 * * *"), "invalid second field `60`");
        assert_eq!(why("60 9 * * *"), "invalid minute field `60`");
        assert_eq!(why("0 24 * * *"), "invalid hour field `24`");
        assert_eq!(why("0 0 0 * *"), "invalid day field `0`");
        assert_eq!(why("0 0 32 * *"), "invalid day field `32`");
        assert_eq!(why("0 0 1 0 *"), "invalid month field `0`");
        assert_eq!(why("0 0 1 13 *"), "invalid month field `13`");
        assert_eq!(why("0 0 * * 8"), "invalid weekday field `8`");
        // 0 and 7 are both Sunday, bit 0; a range through 7 keeps its order
        assert_eq!(spec("0 0 * * 0").weekdays, 1);
        assert_eq!(spec("0 0 * * 7").weekdays, 1);
        assert_eq!(spec("0 0 * * 5-7").weekdays, bits(&[5, 6, 0]) as u8);
    }

    /// Names, steps and ranges (design 5.1).
    #[test]
    fn names_steps_and_ranges() {
        // the month names, in the month field, in any case
        assert_eq!(spec("0 0 1 jan *").months, 1 << 1);
        assert_eq!(spec("0 0 1 JAN *").months, 1 << 1);
        assert_eq!(spec("0 0 1 Dec *").months, 1 << 12);
        // the weekday names, and used in a range
        assert_eq!(spec("0 0 * * sun").weekdays, 1);
        assert_eq!(spec("0 0 * * sat").weekdays, 1 << 6);
        assert_eq!(
            spec("0 0 * * mon-fri").weekdays,
            spec("0 0 * * 1-5").weekdays
        );
        assert_eq!(spec("0 0 * * MON-FRI").weekdays, 0b0011_1110);
        // a-b/n: every n-th value inside the range, both ends kept
        assert_eq!(spec("10-20/5 * * * *").minutes, bits(&[10, 15, 20]));
        // */n starts at the field's lowest value; the day field starts at 1
        assert_eq!(spec("0 0 */10 * *").days, bits(&[1, 11, 21, 31]) as u32);
        // a/n is a-max/n
        assert_eq!(spec("5/20 * * * *").minutes, bits(&[5, 25, 45]));
        // the items of a field are a union
        assert_eq!(spec("1,3-4,*/30 * * * *").minutes, bits(&[0, 1, 3, 4, 30]));
    }

    /// The items that cannot be read, and what the message says of them
    /// (design 5.1, the plan's P4 ①).
    #[test]
    fn items_that_cannot_be_read() {
        for (text, said) in [
            // a range that runs backwards
            ("5-1 * * * *", "invalid minute field `5-1`"),
            // an empty item
            ("1,,2 * * * *", "invalid minute field ``"),
            ("1, * * * *", "invalid minute field ``"),
            // a step that is 0, is not a number, or is not there
            ("*/0 * * * *", "invalid minute field `*/0`"),
            ("*/x * * * *", "invalid minute field `*/x`"),
            ("*/ * * * *", "invalid minute field `*/`"),
            // a value that is not a number of the field
            ("-1 * * * *", "invalid minute field `-1`"),
            ("1- * * * *", "invalid minute field `1-`"),
            ("foo * * * *", "invalid minute field `foo`"),
            ("+5 * * * *", "invalid minute field `+5`"),
            ("0 */+2 * * *", "invalid hour field `*/+2`"),
            // a name written in the wrong field
            ("0 0 * * jan", "invalid weekday field `jan`"),
            ("0 0 1 mon *", "invalid month field `mon`"),
            // and what other cron dialects write
            ("0 0 ? * *", "invalid day field `?`"),
            ("0 0 L * *", "invalid day field `L`"),
            ("0 0 1W * *", "invalid day field `1W`"),
            ("0 0 * * 1#2", "invalid weekday field `1#2`"),
            // the first item that cannot be read is the one reported
            ("foo,bar * * * *", "invalid minute field `foo`"),
        ] {
            assert_eq!(why(text), said, "{text:?}");
        }
    }

    /// The day and the weekday together, the way Vixie cron reads them
    /// (design 5.1, the plan's P4 ③).
    #[test]
    fn day_and_weekday_are_read_the_vixie_way() {
        // both are given: either of them is enough
        let either = spec("0 0 1 * 1");
        assert!(!either.any_day);
        assert!(!either.any_weekday);
        // the 1st, whatever weekday it falls on, and every Monday
        assert!(either.day_matches(1, 0));
        assert!(either.day_matches(1, 3));
        assert!(either.day_matches(2, 1));
        assert!(!either.day_matches(2, 2));
        assert!(!either.day_matches(2, 3));

        // the weekday field is `*`: only the day decides
        let day_only = spec("0 0 1 * *");
        assert!(!day_only.any_day);
        assert!(day_only.any_weekday);
        assert!(day_only.day_matches(1, 0));
        assert!(day_only.day_matches(1, 5));
        assert!(!day_only.day_matches(2, 1));

        // and the day field is `*`: only the weekday decides
        let weekday_only = spec("0 0 * * 1");
        assert!(weekday_only.any_day);
        assert!(!weekday_only.any_weekday);
        assert!(weekday_only.day_matches(2, 1));
        assert!(weekday_only.day_matches(31, 1));
        assert!(!weekday_only.day_matches(2, 0));

        // both are `*`: every day
        let every = spec("0 0 * * *");
        for day in 1..=31 {
            for weekday in 0..=6 {
                assert!(every.day_matches(day, weekday), "{day} {weekday}");
            }
        }

        // the day field starts with `*` and the weekday field does not:
        // both have to hold
        let both = spec("0 0 */2 * 1");
        assert!(both.any_day);
        assert!(both.day_matches(3, 1));
        assert!(!both.day_matches(3, 2));
        assert!(!both.day_matches(2, 1));
    }

    /// An hour's worth of runs: the second bits times the minute bits
    /// (design 5.2).
    #[test]
    fn fires_per_hour_counts_seconds_and_minutes() {
        for (text, fires) in [
            ("* * * * *", 60),
            ("0 * * * *", 1),
            ("*/6 * * * *", 10),
            ("*/5 * * * *", 12),
            ("0 9 * * *", 1),
            ("*/30 * * * * *", 120),
            // this one never comes; the count looks at seconds and minutes
            ("0 0 31 2 *", 1),
        ] {
            assert_eq!(spec(text).fires_per_hour(), fires, "{text:?}");
        }
    }

    /// A date that never comes is read, and nothing says it is wrong
    /// (design 5.1; task 2 of the plan gives it no diagnostic).
    #[test]
    fn a_date_that_never_comes_is_read() {
        let read = spec("0 0 31 2 *");
        assert_eq!(read.days, 1 << 31);
        assert_eq!(read.months, 1 << 2);
        assert_eq!(spec("0 0 30 2 *").days, 1 << 30);
    }
}
