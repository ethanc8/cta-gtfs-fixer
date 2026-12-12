use crate::error::{FixError, Result};
use jiff::{Timestamp, civil::Date, tz::TimeZone};

/// "HH:MM:SS" (HH may exceed 24) to seconds.
pub fn parse_hms(s: &str) -> Result<i32> {
    let mut it = s.trim().split(':');
    let mut n = || -> Result<i32> {
        it.next()
            .and_then(|x| x.parse().ok())
            .ok_or_else(|| FixError::Other(format!("bad time {s:?}")))
    };
    let (h, m, sec) = (n()?, n()?, n()?);
    Ok(h * 3600 + m * 60 + sec)
}

pub fn fmt_hms(secs: i32) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

pub fn parse_date(s: &str) -> Result<Date> {
    Ok(Date::strptime("%Y%m%d", s)?)
}

pub fn fmt_date(d: Date) -> String {
    format!("{:04}{:02}{:02}", d.year(), d.month(), d.day())
}

/// Instant of `secs` after the start of GTFS service day `date` (noon minus 12 hours).
pub fn instant(date: Date, secs: i32, tz: &TimeZone) -> Result<Timestamp> {
    let noon = date.at(12, 0, 0, 0).to_zoned(tz.clone())?;
    let start = noon.checked_sub(jiff::Span::new().hours(12))?;
    Ok(start
        .timestamp()
        .checked_add(jiff::Span::new().seconds(secs as i64))?)
}
