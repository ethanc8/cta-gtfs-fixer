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
    /// (service date, route) -> every fixed trip running then.
    by_date_route: HashMap<(String, String), Vec<FixedTrip>>,
    fixed_by_id: HashMap<String, FixedTrip>,
    rail_active: HashMap<String, Vec<String>>,
    parents: HashMap<String, String>,
    tz: TimeZone,
}

impl RtContext {
    pub fn from_manifest(m: &Manifest) -> RtContext {
        let mut trips = HashMap::new();
        let mut by_date_route: HashMap<(String, String), Vec<FixedTrip>> = HashMap::new();
        let mut fixed_by_id = HashMap::new();
        let mut rail_active = HashMap::new();
        for f in m.fixes.values() {
            for t in &f.trips {
                trips.insert(t.original_trip_id.clone(), t.clone());
                for ft in &t.fixed {
                    fixed_by_id.insert(ft.trip_id.clone(), ft.clone());
                    for d in &t.dates {
                        by_date_route
                            .entry((d.clone(), ft.route_id.clone()))
                            .or_default()
                            .push(ft.clone());
                    }
                }
            }
            rail_active.extend(f.rail_active.clone());
        }
        RtContext {
            trips,
            by_date_route,
            fixed_by_id,
            rail_active,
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
    pub rematched_by_time: usize,
    pub dropped: usize,
}

pub struct RtFixer {
    ctx: RtContext,
    /// vehicle id -> (original trip id, fixed trip id)
    assign: HashMap<String, (String, String)>,
    pub stats: RtStats,
    pub log_assignments: bool,
    /// Train Tracker destination per run number ("604" -> "Cottage Grove"), used to break branch ties.
    hints: HashMap<String, String>,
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
            hints: HashMap::new(),
        }
    }

    /// Feed in a Train Tracker response: either the official `ttpositions.aspx?outputType=JSON`
    /// (`ctatt.route[].train[]` with `rn`/`destNm`) or the public map endpoint `tmTrains.aspx`
    /// (`dataObject[].Markers[]` with `RunNumber`/`DestName`). Hints are per run number, newest wins;
    /// a destination of "See train" carries no information.
    pub fn set_train_tracker(&mut self, v: &serde_json::Value) {
        let mut put = |rn: Option<&str>, dest: Option<&str>| {
            let Some(rn) = rn.map(str::trim).filter(|r| !r.is_empty()) else {
                return;
            };
            match dest.map(str::trim) {
                Some(d) if !d.is_empty() && d != "See train" => {
                    self.hints.insert(rn.to_string(), d.to_string());
                }
                _ => {
                    self.hints.remove(rn);
                }
            }
        };
        for line in v["dataObject"].as_array().into_iter().flatten() {
            for m in line["Markers"].as_array().into_iter().flatten() {
                put(m["RunNumber"].as_str(), m["DestName"].as_str());
            }
        }
        // ttpositions: `route` and `train` are an array or, with one element, a bare object.
        let each = |x: &serde_json::Value| -> Vec<serde_json::Value> {
            match x {
                serde_json::Value::Array(a) => a.clone(),
                serde_json::Value::Object(_) => vec![x.clone()],
                _ => vec![],
            }
        };
        for r in each(&v["ctatt"]["route"]) {
            for t in each(&r["train"]) {
                put(t["rn"].as_str(), t["destNm"].as_str());
            }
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

    /// (hits, mean |predicted - scheduled| in seconds) over the updates whose stop is on `f`.
    fn fit(&self, f: &FixedTrip, date: &str, ups: &[StopTimeUpdate]) -> Option<(usize, f64)> {
        let d = parse_date(date).ok()?;
        let (mut n, mut sum) = (0usize, 0f64);
        for u in ups {
            let (Some(s), Some(t)) = (
                u.stop_id.as_deref(),
                u.arrival
                    .as_ref()
                    .and_then(|a| a.time)
                    .or_else(|| u.departure.as_ref().and_then(|a| a.time)),
            ) else {
                continue;
            };
            if let Some(st) = f.stops.iter().find(|x| x.0 == s) {
                let abs = instant(d, st.1, &self.ctx.tz).ok()?.as_second();
                sum += (t - abs).abs() as f64;
                n += 1;
            }
        }
        (n > 0).then(|| (n, sum / n as f64))
    }

    /// Ranked fixed-trip candidates for a rail vehicle: (trip, matched by time rather than by CTA's ID, score).
    /// CTA's trip ID is only a hint. Its children are preferred when they fit the vehicle's predictions;
    /// otherwise the best stop/time matches among all fixed trips of that date and route are offered.
    fn candidates(
        &self,
        cta_cands: &[FixedTrip],
        date: &str,
        route: &str,
        ups: &[StopTimeUpdate],
        sticky: Option<&str>,
        dest: Option<&str>,
    ) -> Vec<(FixedTrip, bool, f64)> {
        const GOOD: f64 = 6.0 * 60.0;
        const OK: f64 = 10.0 * 60.0;
        let ev: Vec<&str> = ups.iter().filter_map(|u| u.stop_id.as_deref()).collect();
        let mut out: Vec<(FixedTrip, bool, f64)> = vec![];
        if let Some(f) = sticky.and_then(|s| self.ctx.fixed_by_id.get(s)) {
            if let Some((_, m)) = self.fit(f, date, ups).filter(|x| x.1 <= OK) {
                out.push((f.clone(), false, m - 300.0));
            }
        }
        if let Some(c) = self
            .choose(cta_cands, &ev, sticky)
            .map(|i| &cta_cands[i])
            .filter(|c| !out.iter().any(|o| o.0.trip_id == c.trip_id))
        {
            // No exact stop in common (e.g. CTA still predicts the old Loop platforms): trust the position.
            let score = match self.fit(c, date, ups) {
                Some((_, m)) if m <= GOOD => m - 120.0,
                Some(_) => f64::MAX,
                None => 480.0,
            };
            if score != f64::MAX {
                out.push((c.clone(), false, score));
            }
        }
        if let Some(all) = self
            .ctx
            .by_date_route
            .get(&(date.to_string(), route.to_string()))
        {
            for f in all {
                if let Some((_, m)) = self.fit(f, date, ups).filter(|x| x.1 <= OK) {
                    if !out.iter().any(|o| o.0.trip_id == f.trip_id) {
                        out.push((f.clone(), true, m));
                    }
                }
            }
        }
        // Train Tracker knows where the train is going. Where a branch cannot be told from the stops
        // (shared Garfield..35th), drop candidates for the other destination, unless that leaves none.
        if let Some(d) = dest.filter(|_| route == "G") {
            let keep: Vec<_> = out
                .iter()
                .filter(|c| c.0.dest.is_empty() || c.0.dest.eq_ignore_ascii_case(d))
                .cloned()
                .collect();
            if !keep.is_empty() {
                out = keep;
            }
        }
        out.sort_by(|a, b| {
            a.2.partial_cmp(&b.2)
                .unwrap()
                .then(a.0.trip_id.cmp(&b.0.trip_id))
        });
        out
    }

    pub fn process(&mut self, mut rt: FeedMessage) -> FeedMessage {
        // Phase 1: trip updates. Gather ranked candidates per rail vehicle, then assign globally,
        // best fit first, so that two vehicles never share a fixed trip.
        struct Pending {
            tm: TripMap,
            date: String,
            tid: String,
            vid: Option<Vec<String>>,
            cands: Vec<(FixedTrip, bool, f64)>,
        }
        let mut pending: HashMap<usize, Pending> = HashMap::new();
        let mut keep: Vec<bool> = vec![true; rt.entity.len()];
        for (ei, e) in rt.entity.iter().enumerate() {
            let Some(tu) = e.trip_update.as_ref() else {
                continue;
            };
            let (tid, date) = (
                tu.trip.trip_id.clone().unwrap_or_default(),
                tu.trip.start_date.clone().unwrap_or_default(),
            );
            let route = tu.trip.route_id.clone().unwrap_or_default();
            let known = self.lookup(&tid, &date).cloned();
            let relevant = self
                .ctx
                .by_date_route
                .contains_key(&(date.clone(), route.clone()));
            // A trip CTA sends that is scheduled that day and not replaced is left alone.
            let scheduled_ok = self
                .ctx
                .rail_active
                .get(&tid)
                .is_some_and(|d| d.contains(&date));
            // CTA's cancel notices (no stops, no vehicle): keep them unless they name a trip we replaced,
            // which no longer runs on that date.
            if tu.trip.schedule_relationship == Some(3) {
                if known.is_some() {
                    keep[ei] = false;
                    self.stats.dropped += 1;
                } else {
                    self.stats.passthrough += 1;
                }
                continue;
            }
            if known.is_none() && (!relevant || scheduled_ok) {
                self.stats.passthrough += 1;
                continue;
            }
            let tm = known.unwrap_or_else(|| TripMap {
                original_trip_id: tid.clone(),
                route_id: route.clone(),
                dates: vec![date.clone()],
                original_stops: vec![],
                fixed: vec![],
            });
            let vid = tu
                .vehicle
                .as_ref()
                .map(vehicle_keys)
                .filter(|k| !k.is_empty());
            // Continuity by run number: the same run keeps its fixed trip even when CTA changes the
            // trip ID or vehicle ID (for example at the Loop). It must still fit the predictions.
            let sticky = vid
                .as_ref()
                .and_then(|ks| ks.iter().find_map(|k| self.assign.get(k)))
                .map(|a| a.1.clone());
            let dest = tu
                .vehicle
                .as_ref()
                .and_then(|v| v.label.as_deref())
                .and_then(|l| l.rsplit('#').next())
                .and_then(|rn| self.hints.get(rn.trim()))
                .map(String::as_str);
            let cands = self.candidates(
                &tm.fixed,
                &date,
                &route,
                &tu.stop_time_update,
                sticky.as_deref(),
                dest,
            );
            pending.insert(
                ei,
                Pending {
                    tm,
                    date,
                    tid,
                    vid,
                    cands,
                },
            );
        }
        let mut edges: Vec<(f64, usize, usize)> = vec![];
        for (ei, p) in &pending {
            for (ci, c) in p.cands.iter().enumerate() {
                edges.push((c.2, *ei, ci));
            }
        }
        edges.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap()
                .then(a.1.cmp(&b.1))
                .then(a.2.cmp(&b.2))
        });
        let (mut taken, mut chosen): (HashSet<String>, HashMap<usize, usize>) =
            (HashSet::new(), HashMap::new());
        for (_, ei, ci) in edges {
            let id = &pending[&ei].cands[ci].0.trip_id;
            if !chosen.contains_key(&ei) && !taken.contains(id) {
                taken.insert(id.clone());
                chosen.insert(ei, ci);
            }
        }
        for (ei, p) in &pending {
            let tu = rt.entity[*ei].trip_update.as_mut().unwrap();
            let Some(&ci) = chosen.get(ei) else {
                self.stats.dropped += 1;
                keep[*ei] = false;
                if let Some(ks) = &p.vid {
                    ks.iter().for_each(|k| {
                        self.assign.remove(k);
                    });
                }
                continue;
            };
            let (f, by_time, _) = &p.cands[ci];
            let Some((ups, _)) = self.rewrite(&p.tm, f, &p.date, &tu.stop_time_update) else {
                self.stats.dropped += 1;
                keep[*ei] = false;
                continue;
            };
            if *by_time {
                self.stats.rematched_by_time += 1;
            }
            self.stats.matched += 1;
            if self.log_assignments {
                tracing::info!(vehicle = ?p.vid, cta_trip = %p.tid, fixed_trip = %f.trip_id, by_time = *by_time, "assigned");
            }
            tu.stop_time_update = ups;
            tu.trip.trip_id = Some(f.trip_id.clone());
            tu.trip.start_time = Some(fmt_hms(f.stops[0].2));
            tu.trip.route_id = Some(f.route_id.clone());
            tu.trip.direction_id = f.direction_id;
            for k in p.vid.iter().flatten() {
                self.assign
                    .insert(k.clone(), (p.tid.clone(), f.trip_id.clone()));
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
            let vid = vp
                .vehicle
                .as_ref()
                .map(vehicle_keys)
                .filter(|k| !k.is_empty());
            let tm = match self.lookup(&tid, &date).cloned() {
                Some(tm) => tm,
                None => {
                    // CTA's trip is not one we replaced; use the vehicle's trip-update assignment if it has one.
                    let Some((_, fid)) = vid
                        .as_ref()
                        .and_then(|ks| ks.iter().find_map(|k| self.assign.get(k)))
                        .filter(|a| a.0 == tid)
                    else {
                        continue;
                    };
                    let Some(f) = self.ctx.fixed_by_id.get(fid).cloned() else {
                        continue;
                    };
                    TripMap {
                        original_trip_id: tid.clone(),
                        route_id: f.route_id.clone(),
                        dates: vec![date.clone()],
                        original_stops: vec![],
                        fixed: vec![f],
                    }
                }
            };
            let sticky = vid
                .as_ref()
                .and_then(|ks| ks.iter().find_map(|k| self.assign.get(k)))
                .filter(|a| a.0 == tid)
                .map(|a| a.1.clone());
            let ev: Vec<&str> = vp.stop_id.iter().map(String::as_str).collect();
            // The vehicle's trip-update assignment wins: both feeds must agree on the vehicle's trip.
            let mut tm = tm;
            if let Some(f) = sticky.as_ref().and_then(|s| self.ctx.fixed_by_id.get(s)) {
                if !tm.fixed.iter().any(|x| &x.trip_id == &f.trip_id) {
                    tm.fixed.push(f.clone());
                }
            }
            let ci = sticky
                .as_ref()
                .and_then(|s| tm.fixed.iter().position(|f| &f.trip_id == s))
                .or_else(|| self.choose(&tm.fixed, &ev, None));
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

/// Keys under which a train's assignment is remembered: its run number ("Green Line #018", which stays
/// the same when CTA changes the vehicle ID) and its vehicle ID.
fn vehicle_keys(v: &gtfs_realtime::VehicleDescriptor) -> Vec<String> {
    let mut k = vec![];
    if let Some(l) = v.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        k.push(format!("run:{l}"));
    }
    if let Some(id) = &v.id {
        k.push(format!("id:{id}"));
    }
    k
}
