//! ISO 8601 timestamps in UTC with millisecond precision, written and read
//! by hand.
//!
//! The protocol's times are strings such as `"2026-10-03T09:35:02.413Z"`
//! (PROTOCOL.md §2). The runner writes that one form, and reads it, with or
//! without its fraction, where a request names an instant: two functions,
//! written here rather than pulled in with a date crate.

use std::time::Duration;

use petritype::SystemTime;

/// `time` as `YYYY-MM-DDTHH:MM:SS.mmmZ`, in UTC.
///
/// A time before the Unix epoch is printed as the epoch: no clock the runner
/// is handed should be there, and a wire string must still parse.
pub(crate) fn iso8601(time: SystemTime) -> String {
    let millis = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or(0);
    let millis = u64::try_from(millis).unwrap_or(u64::MAX);
    let (days, rest) = (millis / 86_400_000, millis % 86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, rest) = (rest / 3_600_000, rest % 3_600_000);
    let (minute, rest) = (rest / 60_000, rest % 60_000);
    let (second, milli) = (rest / 1000, rest % 1000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{milli:03}Z")
}

/// The instant `text` writes, in the one form the wire writes,
/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, or without its fraction,
/// `YYYY-MM-DDTHH:MM:SSZ`: `None` for any other text, a date or time that
/// does not exist, and an instant before 1970, which the wire does not
/// write.
pub(crate) fn parse_iso8601(text: &str) -> Option<SystemTime> {
    let bytes = text.as_bytes();
    let digits = |from: usize, to: usize| -> Option<u64> {
        let part = bytes.get(from..to)?;
        part.iter().all(u8::is_ascii_digit).then(|| {
            part.iter()
                .fold(0, |sum, &d| sum * 10 + u64::from(d - b'0'))
        })
    };
    let at = |index: usize, byte: u8| bytes.get(index) == Some(&byte);
    if !(at(4, b'-') && at(7, b'-') && at(10, b'T') && at(13, b':') && at(16, b':')) {
        return None;
    }
    let milli = match bytes.len() {
        20 if at(19, b'Z') => 0,
        24 if at(19, b'.') && at(23, b'Z') => digits(20, 23)?,
        _ => return None,
    };
    let (year, month, day) = (digits(0, 4)?, digits(5, 7)?, digits(8, 10)?);
    let (hour, minute, second) = (digits(11, 13)?, digits(14, 16)?, digits(17, 19)?);
    if year < 1970
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let millis = ((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + milli;
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(millis))
}

/// How many days month `month` of year `year` has.
fn days_in_month(year: u64, month: u64) -> u64 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The days from 1970-01-01 to `year`-`month`-`day`, a date on or after
/// it: Howard Hinnant's `days_from_civil`, the inverse of
/// [`civil_from_days`].
fn days_from_civil(year: u64, month: u64, day: u64) -> u64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year / 400;
    let yoe = year - era * 400; // 0..=399
    let mp = (month + 9) % 12; // month counted from March, 0..=11
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date `days` after 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`, restricted to days on or after the
/// epoch: the calendar is counted in 400-year eras of 146 097 days, each
/// starting on 1 March so that the leap day is the last day of its year.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    // Shift the origin from 1970-01-01 to 0000-03-01.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097; // day of era, 0..=146_096
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // 0..=399
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of the March year
    let mp = (5 * doy + 2) / 153; // month counted from March, 0..=11
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::{iso8601, parse_iso8601};
    use petritype::SystemTime;
    use std::time::Duration;

    fn at(millis: u64) -> String {
        iso8601(SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
    }

    #[test]
    fn the_epoch() {
        assert_eq!(at(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn known_instants() {
        // Each checked against `date -u` and Python's `datetime`.
        assert_eq!(at(1_791_020_102_413), "2026-10-03T09:35:02.413Z");
        assert_eq!(at(1_759_486_502_413), "2025-10-03T10:15:02.413Z");
        assert_eq!(at(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(at(1_709_251_199_999), "2024-02-29T23:59:59.999Z");
        assert_eq!(at(1_709_251_200_000), "2024-03-01T00:00:00.000Z");
        assert_eq!(at(4_107_542_400_000), "2100-03-01T00:00:00.000Z");
        assert_eq!(at(1_735_689_599_001), "2024-12-31T23:59:59.001Z");
    }

    #[test]
    fn an_instant_written_is_read_back() {
        for millis in [
            0,
            1_791_020_102_413,
            951_782_400_000,
            1_709_251_199_999,
            1_709_251_200_000,
            4_107_542_400_000,
            1_735_689_599_001,
        ] {
            let time = SystemTime::UNIX_EPOCH + Duration::from_millis(millis);
            assert_eq!(parse_iso8601(&iso8601(time)), Some(time), "{millis}");
        }
    }

    #[test]
    fn an_instant_is_read_without_its_fraction() {
        assert_eq!(
            parse_iso8601("2026-10-03T09:35:02Z"),
            Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_791_020_102_000))
        );
    }

    #[test]
    fn nothing_else_is_an_instant() {
        for text in [
            "",
            "2026-10-03",
            "2026-10-03T09:35:02",
            "2026-10-03T09:35:02.413",
            "2026-10-03T09:35:02.41Z",
            "2026-10-03T09:35:02.4130Z",
            "2026-10-03T09:35:02,413Z",
            "2026-10-03 09:35:02.413Z",
            "2026-10-03T09:35:02.413+00:00",
            "2026-10-03t09:35:02.413z",
            "+2026-10-03T09:35:02.413Z",
            "2026-13-03T09:35:02.413Z",
            "2026-02-29T09:35:02.413Z",
            "2026-10-00T09:35:02.413Z",
            "2026-10-03T24:00:00.000Z",
            "2026-10-03T09:60:02.413Z",
            "2026-10-03T09:35:60.000Z",
            "1969-12-31T23:59:59.999Z",
            "２026-10-03T09:35:02.413Z",
        ] {
            assert_eq!(parse_iso8601(text), None, "{text:?}");
        }
        assert!(
            parse_iso8601("2024-02-29T00:00:00Z").is_some(),
            "a leap day"
        );
    }

    #[test]
    fn before_the_epoch_is_the_epoch() {
        assert_eq!(
            iso8601(SystemTime::UNIX_EPOCH - Duration::from_secs(5)),
            "1970-01-01T00:00:00.000Z"
        );
    }
}
