//! Invariant checks on a fixed feed (see the fix spec). Returns human-readable violations.

use crate::config::{Config, SSM_ID};
use crate::error::Result;
use crate::gtfs::Feed;
use crate::gtfs::calendar::Calendar;
use crate::gtfs::time::*;
use crate::manifest::Manifest;
use jiff::{Timestamp, tz::TimeZone};
use std::collections::{HashMap, HashSet};

pub fn run(feed: &mut Feed, manifest: &Manifest, cfg: &Config) -> Result<Vec<String>> {
    let mut bad = vec![];
    let c = &cfg.ssm;
    let Some(fm) = manifest.fixes.get(SSM_ID) else {
        return Ok(bad);
    };
    let tz = TimeZone::get(&c.timezone)?;
    let (ws, we): (Timestamp, Timestamp) = (c.window_start.parse()?, c.window_end.parse()?);
    let cal = Calendar::load(
        feed.tables.get("calendar.txt"),
        feed.tables.get("calendar_dates.txt"),
    )?;
    let (d0, d1) = (
        ws.to_zoned(tz.clone()).date().yesterday()?,
        we.to_zoned(tz.clone()).date(),
    );
    let mut dates = vec![];
    let mut d = d0;
    while d <= d1 {
        dates.push(d);
        d = d.tomorrow()?;
    }
    let trips = feed.table("trips.txt")?.clone();
    let (ti, ri, si) = (
        trips.must_col("trip_id")?,
        trips.must_col("route_id")?,
        trips.must_col("service_id")?,
    );
    let routes: HashSet<&String> = [
        &c.orange.route_id,
        &c.green.route_id,
        &c.shuttle.orange.route_id,
        &c.shuttle.green.route_id,
    ]
    .into_iter()
    .collect();
    let want: HashSet<String> = trips
        .rows
        .iter()
        .filter(|r| routes.contains(&r[ri]))
        .map(|r| r[ti].clone())
        .collect();
    let stops: HashSet<String> = feed
        .table("stops.txt")?
        .rows
        .iter()
        .map(|r| r[feed.table("stops.txt").unwrap().col("stop_id").unwrap()].clone())
        .collect();
    let svc_known: HashSet<&String> = cal.rows.keys().chain(cal.dates.keys()).collect();
    let st = feed.all_stop_times_for(&want)?;
    let h = feed.stop_times_headers.clone();
    let col = |n: &str| h.iter().position(|x| x == n).unwrap();
    let (cs, cq, ca, cd) = (
        col("stop_id"),
        col("stop_sequence"),
        col("arrival_time"),
        col("departure_time"),
    );
    for r in &trips.rows {
        if !want.contains(&r[ti]) {
            continue;
        }
        let tid = &r[ti];
        if !svc_known.contains(&r[si]) {
            bad.push(format!("{tid}: unknown service {}", r[si]));
        }
        let Some(rows) = st.get(tid) else {
            bad.push(format!("{tid}: no stop_times"));
            continue;
        };
        let mut prev = -1;
        for (i, s) in rows.iter().enumerate() {
            if s[cq] != (i + 1).to_string() {
                bad.push(format!("{tid}: stop_sequence not contiguous at {}", s[cq]));
                break;
            }
            if !stops.contains(&s[cs]) {
                bad.push(format!("{tid}: unknown stop {}", s[cs]));
            }
            let (a, d) = (parse_hms(&s[ca])?, parse_hms(&s[cd])?);
            if a < prev || d < a {
                bad.push(format!("{tid}: time goes backwards at stop {}", s[cs]));
                break;
            }
            prev = d;
        }
        // Closed trackage.
        let forbidden = if r[ri] == c.orange.route_id {
            Some(&c.orange.forbidden)
        } else if r[ri] == c.green.route_id {
            Some(&c.green.forbidden)
        } else {
            None
        };
        if let Some(fb) = forbidden {
            'o: for &d in &dates {
                if !cal.active(&r[si], d) {
                    continue;
                }
                for s in rows {
                    let t = instant(d, parse_hms(&s[ca])?, &tz)?;
                    if t >= ws && t < we && fb.contains(&s[cs]) {
                        bad.push(format!(
                            "{tid}: runs through closed stop {} at {} on {}",
                            s[cs],
                            s[ca],
                            fmt_date(d)
                        ));
                        break 'o;
                    }
                }
            }
        }
        // Shuttle run times.
        for sr in [&c.shuttle.orange, &c.shuttle.green] {
            if r[ri] == sr.route_id {
                let (a, b) = (
                    parse_hms(&rows[0][cd])?,
                    parse_hms(&rows.last().unwrap()[ca])?,
                );
                if (b - a) as f64 != sr.offsets.last().unwrap() * 60.0
                    || rows.len() != sr.stops.len()
                {
                    bad.push(format!("{tid}: shuttle run time/stops differ from config"));
                }
            }
        }
    }
    // Loop order and manifest coverage.
    let present: HashSet<&String> = trips.rows.iter().map(|r| &r[ti]).collect();
    let loop_ids: Vec<&String> = c.loop_timing.iter().map(|l| &l.stop).collect();
    for t in &fm.trips {
        for f in &t.fixed {
            if !present.contains(&f.trip_id) {
                bad.push(format!(
                    "manifest trip {} missing from trips.txt",
                    f.trip_id
                ));
            }
            if f.role == "N" {
                let seq: Vec<&String> = f
                    .stops
                    .iter()
                    .map(|s| &s.0)
                    .filter(|s| loop_ids.contains(s))
                    .collect();
                if seq != loop_ids {
                    bad.push(format!("{}: Loop order wrong", f.trip_id));
                }
            }
        }
    }
    let _: HashMap<u8, u8> = HashMap::new();
    Ok(bad)
}
