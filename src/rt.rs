//! GTFS-RT remapping: put CTA's trips and vehicles on the fixed schedule.
//! Position and upcoming stops outrank the trip ID CTA sent (see the spec).

use crate::gtfs::time::{fmt_hms, instant, parse_date};
use crate::manifest::{FixedTrip, Manifest, TripMap};
use gtfs_realtime::{
    FeedMessage,
    trip_update::{StopTimeEvent, StopTimeUpdate},
};
use jiff::tz::TimeZone;
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub struct RtContext {
    trips: HashMap<String, TripMap>,
    parents: HashMap<String, String>,
    tz: TimeZone,
}

impl RtContext {
    pub fn from_manifest(m: &Manifest) -> RtContext {
        let mut trips = HashMap::new();
        for f in m.fixes.values() {
            for t in &f.trips {
                trips.insert(t.original_trip_id.clone(), t.clone());
            }
        }
        RtContext {
            trips,
            parents: m.stop_parents.clone().into_iter().collect(),
            tz: TimeZone::get("America/Chicago").expect("tz"),
        }
    }
    fn parent<'a>(&'a self, s: &'a str) -> &'a str {
        self.parents.get(s).map(String::as_str).unwrap_or(s)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RtStats {
    pub passthrough: usize,
    pub matched: usize,
    pub rematched_against_cta_id: usize,
    pub dropped: usize,
}

pub struct RtFixer {
    ctx: RtContext,
    /// vehicle id -> (original trip id, fixed trip id)
    assign: HashMap<String, (String, String)>,
    pub stats: RtStats,
    pub log_assignments: bool,
}

/// Stateless convenience wrapper.
pub fn fix_gtfs_rt(rt: FeedMessage, ctx: &RtContext) -> FeedMessage {
    RtFixer::new(ctx.clone()).process(rt)
}

impl RtFixer {
    pub fn new(ctx: RtContext) -> Self {
        RtFixer {
            ctx,
            assign: HashMap::new(),
            stats: RtStats::default(),
            log_assignments: false,
        }
    }

    fn lookup(&self, trip_id: &str, start_date: &str) -> Option<&TripMap> {
        self.ctx
            .trips
            .get(trip_id)
            .filter(|t| t.dates.iter().any(|d| d == start_date))
    }

    /// Pick the fixed trip a vehicle is on from the stops it is heading to (in order).
    fn choose(
        &self,
        cands: &[FixedTrip],
        evidence: &[&str],
        sticky: Option<&str>,
    ) -> Option<usize> {
        let pick = |hits: Vec<usize>| -> Option<usize> {
            match hits.len() {
                0 => None,
                1 => Some(hits[0]),
                _ => hits
                    .iter()
                    .copied()
                    .find(|&i| Some(cands[i].trip_id.as_str()) == sticky)
                    .or(Some(hits[0])),
            }
        };
        for e in evidence {
            let exact: Vec<usize> = (0..cands.len())
                .filter(|&i| cands[i].stops.iter().any(|s| s.0 == *e))
                .collect();
            if let Some(i) = pick(exact) {
                return Some(i);
            }
            let pe = self.ctx.parent(e);
            let par: Vec<usize> = (0..cands.len())
                .filter(|&i| cands[i].stops.iter().any(|s| self.ctx.parent(&s.0) == pe))
                .collect();
            if let Some(i) = pick(par) {
                return Some(i);
            }
        }
        None
    }

    pub fn process(&mut self, mut rt: FeedMessage) -> FeedMessage {
        // Phase 1: trip updates.
        let mut decisions: Vec<(usize, String, i64)> = vec![]; // (entity idx, fixed trip id, deviation)
        let mut keep: Vec<bool> = vec![true; rt.entity.len()];
        for (ei, e) in rt.entity.iter_mut().enumerate() {
            let Some(tu) = e.trip_update.as_mut() else {
                continue;
            };
            let (tid, date) = (
                tu.trip.trip_id.clone().unwrap_or_default(),
                tu.trip.start_date.clone().unwrap_or_default(),
            );
            let Some(tm) = self.lookup(&tid, &date).cloned() else {
                self.stats.passthrough += 1;
                continue;
            };
            let vid = tu.vehicle.as_ref().and_then(|v| v.id.clone());
            let sticky = vid
                .as_ref()
                .and_then(|v| self.assign.get(v))
                .filter(|a| a.0 == tid)
                .map(|a| a.1.clone());
            let ev: Vec<&str> = tu
                .stop_time_update
                .iter()
                .filter_map(|u| u.stop_id.as_deref())
                .collect();
            let Some(ci) = self.choose(&tm.fixed, &ev, sticky.as_deref()) else {
                self.stats.dropped += 1;
                keep[ei] = false;
                continue;
            };
            let f = &tm.fixed[ci];
            let Some((ups, dev)) = self.rewrite(&tm, f, &date, &tu.stop_time_update) else {
                self.stats.dropped += 1;
                keep[ei] = false;
                continue;
            };
            if self.log_assignments {
                tracing::info!(vehicle = ?vid, cta_trip = %tid, fixed_trip = %f.trip_id, "assigned");
            }
            tu.stop_time_update = ups;
            tu.trip.trip_id = Some(f.trip_id.clone());
            tu.trip.start_time = Some(fmt_hms(f.stops[0].2));
            tu.trip.route_id = Some(f.route_id.clone());
            tu.trip.direction_id = f.direction_id;
            if let Some(v) = vid {
                self.assign.insert(v, (tid, f.trip_id.clone()));
            }
            decisions.push((ei, f.trip_id.clone(), dev));
        }
        // Two vehicles may not share a fixed trip: the better fit keeps it.
        let mut best: HashMap<&str, (i64, usize)> = HashMap::new();
        for (ei, fid, dev) in &decisions {
            let b = best.entry(fid.as_str()).or_insert((*dev, *ei));
            if *dev < b.0 {
                *b = (*dev, *ei);
            }
        }
        for (ei, fid, _) in &decisions {
            if best[fid.as_str()].1 != *ei {
                keep[*ei] = false;
                self.stats.dropped += 1;
                if let Some(v) = rt.entity[*ei]
                    .trip_update
                    .as_ref()
                    .and_then(|t| t.vehicle.as_ref())
                    .and_then(|v| v.id.clone())
                {
                    self.assign.remove(&v);
                }
            } else {
                self.stats.matched += 1;
            }
        }
        // Phase 2: vehicle positions.
        for e in rt.entity.iter_mut() {
            let Some(vp) = e.vehicle.as_mut() else {
                continue;
            };
            let Some(trip) = vp.trip.as_mut() else {
                continue;
            };
            let (tid, date) = (
                trip.trip_id.clone().unwrap_or_default(),
                trip.start_date.clone().unwrap_or_default(),
            );
            let Some(tm) = self.lookup(&tid, &date).cloned() else {
                continue;
            };
            let vid = vp.vehicle.as_ref().and_then(|v| v.id.clone());
            let sticky = vid
                .as_ref()
                .and_then(|v| self.assign.get(v))
                .filter(|a| a.0 == tid)
                .map(|a| a.1.clone());
            let ev: Vec<&str> = vp.stop_id.iter().map(String::as_str).collect();
            let ci = self.choose(&tm.fixed, &ev, sticky.as_deref()).or_else(|| {
                sticky
                    .as_ref()
                    .and_then(|s| tm.fixed.iter().position(|f| &f.trip_id == s))
            });
            match ci {
                Some(ci) => {
                    let f = &tm.fixed[ci];
                    trip.trip_id = Some(f.trip_id.clone());
                    trip.start_time = Some(fmt_hms(f.stops[0].2));
                    trip.route_id = Some(f.route_id.clone());
                    trip.direction_id = f.direction_id;
                    let idx = vp.stop_id.as_deref().and_then(|s| {
                        f.stops.iter().position(|x| x.0 == s).or_else(|| {
                            f.stops
                                .iter()
                                .position(|x| self.ctx.parent(&x.0) == self.ctx.parent(s))
                        })
                    });
                    vp.stop_id = idx.map(|i| f.stops[i].0.clone());
                    vp.current_stop_sequence = idx.map(|i| i as u32 + 1);
                    self.stats.matched += 1;
                }
                None => {
                    vp.trip = None;
                    vp.stop_id = None;
                    vp.current_stop_sequence = None;
                    self.stats.dropped += 1;
                }
            }
        }
        let mut i = 0;
        rt.entity.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        rt
    }

    /// Rewrite a vehicle's predictions onto fixed trip `f`. Returns the updates and the
    /// vehicle's absolute deviation (s) from the fixed schedule at its first stop.
    fn rewrite(
        &self,
        tm: &TripMap,
        f: &FixedTrip,
        date: &str,
        ups: &[StopTimeUpdate],
    ) -> Option<(Vec<StopTimeUpdate>, i64)> {
        let d = parse_date(date).ok()?;
        let abs = |secs: i32| instant(d, secs, &self.ctx.tz).map(|t| t.as_second()).ok();
        let first_idx = |u: &StopTimeUpdate| -> Option<usize> {
            let s = u.stop_id.as_deref()?;
            f.stops.iter().position(|x| x.0 == s).or_else(|| {
                f.stops
                    .iter()
                    .position(|x| self.ctx.parent(&x.0) == self.ctx.parent(s))
            })
        };
        let (u0, s) = ups.iter().find_map(|u| first_idx(u).map(|i| (u, i)))?;
        let t0 = u0
            .arrival
            .as_ref()
            .and_then(|a| a.time)
            .or_else(|| u0.departure.as_ref().and_then(|a| a.time))?;
        // Delay relative to the schedule CTA predicted against (the original trip).
        let orig = tm
            .original_stops
            .iter()
            .find(|x| Some(x.0.as_str()) == u0.stop_id.as_deref())
            .map(|x| x.1)
            .unwrap_or(f.stops[s].1);
        let mut delay = t0 - abs(orig)?;
        let dev = (t0 - abs(f.stops[s].1)?).abs();
        let exact: HashMap<&str, i64> = ups
            .iter()
            .filter_map(|u| {
                Some((
                    u.stop_id.as_deref()?,
                    u.arrival
                        .as_ref()
                        .and_then(|a| a.time)
                        .or_else(|| u.departure.as_ref().and_then(|a| a.time))?,
                ))
            })
            .collect();
        let seen: HashSet<&str> = HashSet::new();
        let _ = seen;
        let mut prev = i64::MIN;
        let mut out = vec![];
        for (j, st) in f.stops.iter().enumerate().skip(s) {
            let sched = abs(st.1)?;
            let t = match exact.get(st.0.as_str()) {
                Some(&t) => {
                    delay = t - sched;
                    t
                }
                None => sched + delay,
            }
            .max(prev);
            prev = t;
            out.push(StopTimeUpdate {
                stop_sequence: Some(j as u32 + 1),
                stop_id: Some(st.0.clone()),
                arrival: Some(StopTimeEvent {
                    time: Some(t),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        Some((out, dev))
    }
}
