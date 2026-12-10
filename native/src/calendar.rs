// The game clock: a signed hour count from a fixed epoch over a 365-day year without leap days.
// The epoch and the text hour convention (hours shown 1..=24) were measured on the current builds.
use crate::error::{Error, Result};
use serde::Serialize;
const EPOCH: i64 = 43_800_000;
const HOURS_PER_DAY: i64 = 24;
const DAYS_PER_YEAR: i64 = 365;
/// Day of the year (0-based) on which each month begins, followed by the year's length.
/// Month `m` (1-based) covers days `MONTH_START[m - 1]..MONTH_START[m]`.
const MONTH_START: [i64; 13] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365];
/// Number of days in month `m` (1..=12).
fn month_days(m: usize) -> i64 {
    MONTH_START[m] - MONTH_START[m - 1]
}
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Date {
    pub raw: i32,
    pub year: i64,
    pub month: usize,
    pub day: i64,
    pub display_hour: i64,
    pub text: String,
}
pub fn decode(raw: i32) -> Result<Date> {
    let since_epoch = i64::from(raw) - EPOCH;
    let days = since_epoch.div_euclid(HOURS_PER_DAY);
    let display_hour = since_epoch.rem_euclid(HOURS_PER_DAY) + 1;
    let year = days.div_euclid(DAYS_PER_YEAR);
    if !(1936..=2000).contains(&year) {
        return Err(Error::new(
            "invalid_date",
            "Outside verified campaign calendar",
        ));
    }
    let day_of_year = days.rem_euclid(DAYS_PER_YEAR);
    // The month is the last one whose first day is not after `day_of_year`.
    let month = MONTH_START[..12].partition_point(|&first| first <= day_of_year);
    let day = day_of_year - MONTH_START[month - 1] + 1;
    Ok(Date {
        raw,
        year,
        month,
        day,
        display_hour,
        text: format!("{year:04}.{month:02}.{day:02}.{display_hour:02}"),
    })
}
pub fn encode(year: i64, month: usize, day: i64) -> Result<i32> {
    if !(1936..=2000).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=month_days(month)).contains(&day)
    {
        return Err(Error::new(
            "invalid_date",
            "Expected a date in the verified 365-day calendar",
        ));
    }
    let days = year * DAYS_PER_YEAR + MONTH_START[month - 1] + (day - 1);
    Ok((EPOCH + days * HOURS_PER_DAY) as i32)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_initial_clock() {
        assert_eq!(decode(60_759_371).unwrap().text, "1936.01.01.12");
    }
    #[test]
    fn every_day_of_a_year_round_trips_and_follows_the_last() {
        let lengths = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let mut previous = encode(1939, 1, 1).unwrap() - 24;
        for (index, length) in lengths.into_iter().enumerate() {
            let month = index + 1;
            assert_eq!(month_days(month), length);
            for day in 1..=length {
                let raw = encode(1939, month, day).unwrap();
                assert_eq!(raw - previous, 24);
                previous = raw;
                let date = decode(raw + 23).unwrap();
                assert_eq!((date.year, date.month, date.day), (1939, month, day));
                assert_eq!(date.text, format!("1939.{month:02}.{day:02}.24"));
            }
            assert!(encode(1939, month, length + 1).is_err());
        }
        assert_eq!(decode(previous + 24).unwrap().text, "1940.01.01.01");
    }
    #[test]
    fn calendar_boundaries() {
        assert!(encode(1936, 2, 29).is_err());
        assert!(encode(1936, 0, 1).is_err());
        assert!(encode(1936, 13, 1).is_err());
        assert!(encode(1935, 12, 31).is_err());
        assert_eq!(
            decode(encode(1936, 3, 1).unwrap() - 1).unwrap().text,
            "1936.02.28.24"
        );
        assert_eq!(
            decode(encode(1937, 1, 1).unwrap() - 1).unwrap().text,
            "1936.12.31.24"
        );
    }
}
