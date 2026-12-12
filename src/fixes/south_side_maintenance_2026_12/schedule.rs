use super::shuttle::{self, BusRun};
use crate::config::Config;
use crate::error::{FixError, Result};
use crate::fixes::Applicability;
use crate::gtfs::calendar::Calendar;
use crate::gtfs::time::*;
use crate::gtfs::{Feed, Table};
use crate::manifest::*;
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const SSM_FIX_ID: &str = crate::config::SSM_ID;
pub type ParentMap = HashMap<String, String>;

fn violated(detail: impl Into<String>) -> FixError {
    FixError::AssumptionViolated {
        fix: SSM_FIX_ID.into(),
        detail: detail.into(),
    }
}

#[derive(Clone, Copy)]
struct Cols {
    trip: usize,
    arr: usize,
    dep: usize,
    stop: usize,
    seq: usize,
    head: Option<usize>,
    pickup: Option<usize>,
    dist: Option<usize>,
    n: usize,
}

impl Cols {
    fn new(h: &[String]) -> Result<Cols> {
        let f = |n: &str| h.iter().position(|x| x == n);
        let m = |n: &str| f(n).ok_or_else(|| FixError::Other(format!("stop_times.txt lacks {n}")));
        Ok(Cols {
            trip: m("trip_id")?,
            arr: m("arrival_time")?,
            dep: m("departure_time")?,
            stop: m("stop_id")?,
            seq: m("stop_sequence")?,
            head: f("stop_headsign"),
            pickup: f("pickup_type"),
            dist: f("shape_dist_traveled"),
            n: h.len(),
        })
    }
    fn arr_s(&self, r: &[String]) -> Result<i32> {
        parse_hms(&r[self.arr])
    }
    fn dep_s(&self, r: &[String]) -> Result<i32> {
        parse_hms(&r[self.dep])
    }
    fn blank(&self, trip: &str, stop: &str, t: i32, head: &str) -> Vec<String> {
        let mut r = vec![String::new(); self.n];
        r[self.trip] = trip.into();
        r[self.stop] = stop.into();
        r[self.arr] = fmt_hms(t);
        r[self.dep] = fmt_hms(t);
        if let Some(i) = self.head {
            r[i] = head.into();
        }
        if let Some(i) = self.pickup {
            r[i] = "0".into();
        }
        r
    }
    /// Renumber, retarget and drop shape distances.
    fn finish(&self, rows: &mut [Vec<String>], trip: &str) {
        for (i, r) in rows.iter_mut().enumerate() {
            r[self.trip] = trip.into();
            r[self.seq] = (i + 1).to_string();
            if let Some(d) = self.dist {
                r[d] = String::new();
            }
        }
        // CTA leaves stop_headsign blank on the last stops of some trips; fill from the neighbours.
        if let Some(h) = self.head {
            let mut last = String::new();
            for r in rows.iter_mut() {
                if r[h].is_empty() {
                    r[h] = last.clone();
                } else {
                    last = r[h].clone();
                }
            }
            let mut next = String::new();
            for r in rows.iter_mut().rev() {
                if r[h].is_empty() {
                    r[h] = next.clone();
                } else {
                    next = r[h].clone();
                }
            }
        }
    }
    fn set_head(&self, rows: &mut [Vec<String>], head: &str) {
        if let Some(h) = self.head {
            rows.iter_mut().for_each(|r| r[h] = head.into());
        }
    }
    fn sched(&self, rows: &[Vec<String>]) -> Result<Vec<SchedStop>> {
        rows.iter()
            .map(|r| {
                Ok(SchedStop(
                    r[self.stop].clone(),
                    self.arr_s(r)?,
                    self.dep_s(r)?,
                ))
            })
            .collect()
    }
}

struct Orig {
    trip_id: String,
    row: usize,
    service: String,
    rows: Vec<Vec<String>>,
    affected: Vec<Date>,
    active: Vec<Date>,
}

struct NewTrip {
    trip_id: String,
    orig: usize, // index into Orig list
    service: String,
    role: &'static str,
    route: String,
    block: String,
    direction_id: String,
    direction: String,
    rows: Vec<Vec<String>>,
}

struct Plan {
    originals: Vec<Orig>,
    news: Vec<NewTrip>,
    keep_service: HashMap<String, String>,
    services: Vec<ServiceMap>,
    shuttle_trips: Vec<(String, String, String, BusRun, String, u32)>, // (trip_id, route_id, service, run, last-stop name key, direction)
    warnings: Vec<String>,
}

pub fn apply(
    feed: &mut Feed,
    cfg: &Config,
    manifest: &mut Manifest,
    report: &mut Report,
) -> Result<Applicability> {
    let c = &cfg.ssm;
    let routes = feed.table("routes.txt")?;
    let rid = routes.must_col("route_id")?;
    if routes
        .rows
        .iter()
        .any(|r| r[rid] == c.shuttle.orange.route_id || r[rid] == c.shuttle.green.route_id)
    {
        return Ok(Applicability::Skip(
            "feed already contains the shuttle routes (CTA published its own fix?)".into(),
        ));
    }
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
    let mut cand = vec![];
    let mut d = d0;
    while d <= d1 {
        cand.push(d);
        d = d.tomorrow()?;
    }
    if !cal.rows.values().any(|r| r.start <= d1 && r.end >= d0) && cal.dates.is_empty() {
        return Ok(Applicability::Skip(
            "window is outside the feed's calendar".into(),
        ));
    }
    let cols = Cols::new(&feed.stop_times_headers)?;
    let plan = plan(feed, cfg, &cal, &cols, &tz, (ws, we), &cand)?;
    if plan.originals.iter().all(|o| o.affected.is_empty()) {
        return Ok(Applicability::Skip(
            "no Green/Orange trip falls in the window".into(),
        ));
    }
    commit(feed, cfg, &cols, plan, manifest, report)?;
    Ok(Applicability::Apply)
}

fn plan(
    feed: &mut Feed,
    cfg: &Config,
    cal: &Calendar,
    cols: &Cols,
    tz: &TimeZone,
    (ws, we): (Timestamp, Timestamp),
    cand: &[Date],
) -> Result<Plan> {
    let c = &cfg.ssm;
    let trips = feed.table("trips.txt")?.clone();
    let (t_id, t_route, t_svc) = (
        trips.must_col("trip_id")?,
        trips.must_col("route_id")?,
        trips.must_col("service_id")?,
    );
    let (t_dir, t_dirname) = (trips.must_col("direction_id")?, trips.col("direction"));
    let mut want = HashSet::new();
    let mut meta: Vec<(usize, String)> = vec![];
    for (i, r) in trips.rows.iter().enumerate() {
        if r[t_route] == c.orange.route_id || r[t_route] == c.green.route_id {
            want.insert(r[t_id].clone());
            meta.push((i, r[t_id].clone()));
        }
    }
    let mut st = feed.all_stop_times_for(&want)?;
    let in_window = |t: Timestamp| t >= ws && t < we;
    let closed: HashSet<&String> = c
        .orange
        .forbidden
        .iter()
        .chain(c.green.forbidden.iter())
        .collect();
    let mut warnings = vec![];
    let mut originals: Vec<Orig> = vec![];
    for (row, tid) in meta {
        let Some(rows) = st.remove(&tid) else {
            continue;
        };
        let svc = trips.rows[row][t_svc].clone();
        let ref_row = rows
            .iter()
            .find(|r| c.reference_stops.contains(&r[cols.stop]));
        let mut affected = vec![];
        if let Some(rr) = ref_row {
            let rs = cols.arr_s(rr)?;
            for &d in cand {
                if cal.active(&svc, d) && in_window(instant(d, rs, tz)?) {
                    affected.push(d);
                }
            }
        }
        // Straddlers: not transformed on a date but touching closed trackage inside the window.
        for &d in cand {
            if cal.active(&svc, d) && !affected.contains(&d) {
                for r in &rows {
                    if closed.contains(&r[cols.stop]) && in_window(instant(d, cols.arr_s(r)?, tz)?)
                    {
                        warnings.push(format!(
                            "straddler: trip {tid} on {} stops at {} at {}",
                            fmt_date(d),
                            r[cols.stop],
                            r[cols.arr]
                        ));
                        break;
                    }
                }
            }
        }
        let active = cand
            .iter()
            .copied()
            .filter(|&d| cal.active(&svc, d))
            .collect();
        originals.push(Orig {
            trip_id: tid,
            row,
            service: svc,
            rows,
            affected,
            active,
        });
    }
    // Service groups.
    let mut groups: BTreeMap<(String, Vec<Date>), usize> = BTreeMap::new();
    let mut per_service: HashMap<String, usize> = HashMap::new();
    for o in originals.iter().filter(|o| !o.affected.is_empty()) {
        let key = (o.service.clone(), o.affected.clone());
        if let std::collections::btree_map::Entry::Vacant(e) = groups.entry(key) {
            let k = per_service.entry(o.service.clone()).or_default();
            e.insert(*k);
            *k += 1;
        }
    }
    let mut services = vec![];
    let mut keep_service = HashMap::new();
    for ((s, dates), k) in &groups {
        services.push(ServiceMap {
            original: s.clone(),
            keep: format!("{s}~keep-{k}"),
            fix: format!("{s}~fix-{k}"),
            dates: dates.iter().map(|d| fmt_date(*d)).collect(),
        });
    }
    let svc_of = |o: &Orig| {
        services
            .iter()
            .find(|m| {
                m.original == o.service
                    && m.dates == o.affected.iter().map(|d| fmt_date(*d)).collect::<Vec<_>>()
            })
            .cloned()
    };
    for o in originals.iter().filter(|o| !o.affected.is_empty()) {
        keep_service.insert(o.trip_id.clone(), svc_of(o).unwrap().keep);
    }

    // Westbound (Green NB) interstation deltas from Clinton out, per service.
    struct Nb {
        t: i32,
        tail: Vec<(String, i32, i32)>,
    }
    let mut nb: HashMap<String, Vec<Nb>> = HashMap::new();
    for o in &originals {
        let dirid = &trips.rows[o.row][t_dir];
        if trips.rows[o.row][t_route] != c.green.route_id || dirid != "1" {
            continue;
        }
        let Some(ci) = o
            .rows
            .iter()
            .position(|r| r[cols.stop] == c.green.clinton_out)
        else {
            continue;
        };
        let t = cols.arr_s(&o.rows[ci])?;
        let tail = o.rows[ci + 1..]
            .iter()
            .map(|r| Ok((r[cols.stop].clone(), cols.arr_s(r)? - t, cols.dep_s(r)? - t)))
            .collect::<Result<Vec<_>>>()?;
        if tail.last().map(|x| x.0.as_str()) == Some(c.green.harlem_nb.as_str()) {
            nb.entry(o.service.clone())
                .or_default()
                .push(Nb { t, tail });
        }
    }

    let pos = |rows: &[Vec<String>], s: &str| rows.iter().position(|r| r[cols.stop] == s);
    let mut news: Vec<NewTrip> = vec![];
    for (oi, o) in originals.iter().enumerate() {
        if o.affected.is_empty() {
            continue;
        }
        let sm = svc_of(o).unwrap();
        let trow = &trips.rows[o.row];
        let orig_block = trow
            .get(trips.col("block_id").unwrap_or(usize::MAX))
            .cloned()
            .unwrap_or_default();
        let (dirid, dirname) = (
            trow[t_dir].clone(),
            t_dirname.map(|i| trow[i].clone()).unwrap_or_default(),
        );
        let mut push = |role: &'static str,
                        mut rows: Vec<Vec<String>>,
                        head: &[(&str, usize)],
                        block: String,
                        dirid: String,
                        dirname: String| {
            let id = format!("{}~{}", o.trip_id, role);
            cols.finish(&mut rows, &id);
            let _ = head;
            news.push(NewTrip {
                trip_id: id,
                orig: oi,
                service: sm.fix.clone(),
                role,
                route: trow[t_route].clone(),
                block,
                direction_id: dirid,
                direction: dirname,
                rows,
            });
        };
        if trow[t_route] == c.orange.route_id {
            let (i_in, i_out) = (
                pos(&o.rows, &c.orange.in_halsted),
                pos(&o.rows, &c.orange.out_halsted),
            );
            if i_in.is_none() && i_out.is_none() {
                return Err(violated(format!(
                    "Orange trip {} reaches Roosevelt but neither Halsted platform",
                    o.trip_id
                )));
            }
            if let Some(i) = i_in {
                let mut rows = o.rows[..=i].to_vec();
                cols.set_head(&mut rows, "Halsted");
                push(
                    "in",
                    rows,
                    &[],
                    orig_block.clone(),
                    dirid.clone(),
                    dirname.clone(),
                );
            }
            if let Some(i) = i_out {
                let mut rows = o.rows[i..].to_vec();
                cols.set_head(&mut rows, "Midway");
                push(
                    "out",
                    rows,
                    &[],
                    orig_block.clone(),
                    dirid.clone(),
                    dirname.clone(),
                );
            }
        } else if o.rows.iter().any(|r| r[cols.stop] == c.green.sb_roosevelt) {
            let ci = pos(&o.rows, &c.green.clinton_in).ok_or_else(|| {
                violated(format!(
                    "Green SB trip {} lacks Clinton {}",
                    o.trip_id, c.green.clinton_in
                ))
            })?;
            let si = pos(&o.rows, &c.green.south_sb_start).ok_or_else(|| {
                violated(format!(
                    "Green SB trip {} lacks {}",
                    o.trip_id, c.green.south_sb_start
                ))
            })?;
            // North half: original to Clinton, Loop ccw, back out on the nearest westbound trip's deltas.
            let mut rows = o.rows[..=ci].to_vec();
            cols.set_head(&mut rows, "Loop");
            let t0 = cols.dep_s(&o.rows[ci])?;
            let mut t_out = t0;
            for ls in &c.loop_timing {
                t_out = t0 + (ls.minutes * 60.0).round() as i32;
                rows.push(cols.blank("", &ls.stop, t_out, "Harlem/Lake"));
            }
            let cands = nb
                .get(&o.service)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| {
                    violated(format!(
                        "no westbound Green trips in service {} to supply Clinton->Harlem times",
                        o.service
                    ))
                })?;
            let best = cands
                .iter()
                .min_by_key(|n| ((n.t - t_out).abs(), n.t))
                .unwrap();
            for (s, a, d) in &best.tail {
                let mut r = cols.blank("", s, t_out + a, "Harlem/Lake");
                r[cols.dep] = fmt_hms(t_out + d);
                rows.push(r);
            }
            push("N", rows, &[], String::new(), "0".into(), "Loop".into());
            // South half.
            push(
                "S",
                o.rows[si..].to_vec(),
                &[],
                String::new(),
                dirid.clone(),
                dirname.clone(),
            );
        } else if let Some(i) = pos(&o.rows, &c.green.south_nb_end)
            .filter(|_| o.rows.iter().any(|r| r[cols.stop] == c.green.nb_roosevelt))
        {
            let mut rows = o.rows[..=i].to_vec();
            cols.set_head(&mut rows, "35th-Bronzeville-IIT");
            push(
                "S",
                rows,
                &[],
                String::new(),
                dirid.clone(),
                dirname.clone(),
            );
        } else {
            return Err(violated(format!(
                "Green trip {} has Roosevelt but not {}",
                o.trip_id, c.green.south_nb_end
            )));
        }
    }

    // Blocks for the new Green trips.
    let parents = parents_of(feed)?;
    assign_blocks(
        &mut news,
        cols,
        &parents,
        (c.green.layover_minutes * 60.0).round() as i32,
        &c.green.route_id,
    )?;

    // Shuttles.
    let mut shuttle_trips = vec![];
    let mut seen: HashSet<(String, u32, String, i32)> = HashSet::new();
    let (wait, marg) = (shuttle::bus_wait(cfg), shuttle::margin(cfg));
    let mut add = |route: &crate::config::ShuttleRoute,
                   tag: &str,
                   anchor: &str,
                   dir: u32,
                   svc: &str,
                   run: BusRun,
                   st: &mut Vec<_>| {
        let key = (route.route_id.clone(), dir, svc.to_string(), run[0].1);
        if seen.insert(key) {
            st.push((
                format!(
                    "shuttle~{tag}~{}~{anchor}",
                    if dir == 0 { "out" } else { "in" }
                ),
                route.route_id.clone(),
                svc.to_string(),
                run,
                String::new(),
                dir,
            ));
        }
    };
    for n in &news {
        let svc = &n.service;
        if n.route == c.orange.route_id {
            if n.role == "in" {
                let t = cols.arr_s(n.rows.last().unwrap())?; // arrival at Halsted
                add(
                    &c.shuttle.orange,
                    "org",
                    &n.trip_id,
                    1,
                    svc,
                    shuttle::reverse(&c.shuttle.orange, t + wait),
                    &mut shuttle_trips,
                );
            } else if n.role == "out" {
                let dep = cols.dep_s(&n.rows[0])?;
                add(
                    &c.shuttle.orange,
                    "org",
                    &n.trip_id,
                    0,
                    svc,
                    shuttle::forward(
                        &c.shuttle.orange,
                        dep - marg - shuttle::total(&c.shuttle.orange),
                    ),
                    &mut shuttle_trips,
                );
            }
        } else if n.role == "N" {
            let r = n
                .rows
                .iter()
                .find(|r| r[cols.stop] == c.green.library_stop)
                .ok_or_else(|| violated("Green N trip lacks Library"))?;
            add(
                &c.shuttle.green,
                "g",
                &n.trip_id,
                0,
                svc,
                shuttle::forward(&c.shuttle.green, cols.arr_s(r)? + wait),
                &mut shuttle_trips,
            );
        } else if n.role == "S" && n.rows.last().unwrap()[cols.stop] == c.green.south_nb_end {
            let t = cols.arr_s(n.rows.last().unwrap())?;
            add(
                &c.shuttle.green,
                "g",
                &n.trip_id,
                1,
                svc,
                shuttle::reverse(&c.shuttle.green, t + wait),
                &mut shuttle_trips,
            );
        }
    }
    Ok(Plan {
        originals,
        news,
        keep_service,
        services,
        shuttle_trips,
        warnings,
    })
}

pub fn parents_of(feed: &Feed) -> Result<ParentMap> {
    let t = feed.table("stops.txt")?;
    let (i, p) = (t.must_col("stop_id")?, t.must_col("parent_station")?);
    Ok(t.rows
        .iter()
        .map(|r| {
            (
                r[i].clone(),
                if r[p].is_empty() {
                    r[i].clone()
                } else {
                    r[p].clone()
                },
            )
        })
        .collect())
}

fn assign_blocks(
    news: &mut [NewTrip],
    cols: &Cols,
    parents: &ParentMap,
    layover: i32,
    green: &str,
) -> Result<()> {
    struct Veh {
        id: String,
        station: String,
        free: i32,
    }
    let mut idx: Vec<usize> = (0..news.len())
        .filter(|&i| news[i].route == green)
        .collect();
    let mut keyed = vec![];
    for &i in &idx {
        let n = &news[i];
        keyed.push((n.service.clone(), cols.dep_s(&n.rows[0])?, i));
    }
    keyed.sort();
    idx.clear();
    let mut fleets: HashMap<String, Vec<Veh>> = HashMap::new();
    for (svc, start, i) in keyed {
        let fleet = fleets.entry(svc.clone()).or_default();
        let first = &news[i].rows[0][cols.stop];
        let st = parents.get(first).cloned().unwrap_or_else(|| first.clone());
        let last = news[i].rows.last().unwrap();
        let end = cols.arr_s(last)?;
        let end_st = parents
            .get(&last[cols.stop])
            .cloned()
            .unwrap_or_else(|| last[cols.stop].clone());
        let k = fleet
            .iter()
            .enumerate()
            .filter(|(_, v)| v.station == st && v.free + layover <= start)
            .min_by_key(|(_, v)| (v.free, v.id.clone()))
            .map(|(k, _)| k);
        let k = k.unwrap_or_else(|| {
            fleet.push(Veh {
                id: format!("{green}~{svc}~{}", fleet.len() + 1),
                station: st.clone(),
                free: i32::MIN / 2,
            });
            fleet.len() - 1
        });
        fleet[k].station = end_st;
        fleet[k].free = end;
        news[i].block = fleet[k].id.clone();
    }
    Ok(())
}

fn commit(
    feed: &mut Feed,
    cfg: &Config,
    cols: &Cols,
    plan: Plan,
    manifest: &mut Manifest,
    report: &mut Report,
) -> Result<()> {
    let c = &cfg.ssm;
    let parents = parents_of(feed)?;
    // trips.txt
    {
        let t = feed.table_mut("trips.txt")?;
        let (id, svc) = (t.must_col("trip_id")?, t.must_col("service_id")?);
        for r in t.rows.iter_mut() {
            if let Some(k) = plan.keep_service.get(&r[id]) {
                r[svc] = k.clone();
            }
        }
        let (b, sh, dn, di, dr) = (
            t.col("block_id"),
            t.col("shape_id"),
            t.col("direction"),
            t.must_col("direction_id")?,
            t.must_col("route_id")?,
        );
        let _ = dr;
        for n in &plan.news {
            let mut row = t.rows[plan.originals[n.orig].row].clone();
            row[id] = n.trip_id.clone();
            row[svc] = n.service.clone();
            row[di] = n.direction_id.clone();
            if let Some(i) = b {
                row[i] = n.block.clone();
            }
            if let Some(i) = sh {
                row[i] = String::new();
            }
            if let Some(i) = dn {
                row[i] = n.direction.clone();
            }
            t.rows.push(row);
        }
        for (tid, rid, svcid, run, _, dir) in &plan.shuttle_trips {
            let (to, name) = if *rid == c.shuttle.orange.route_id {
                ("Halsted", "Library")
            } else {
                ("35th-Bronzeville-IIT", "Library")
            };
            t.push(&[
                ("route_id", rid.clone()),
                ("service_id", svcid.clone()),
                ("trip_id", tid.clone()),
                ("direction_id", dir.to_string()),
                ("block_id", format!("{tid}~blk")),
                (
                    "direction",
                    if *dir == 0 {
                        format!("To {to}")
                    } else {
                        format!("To {name}")
                    },
                ),
                ("wheelchair_accessible", "1".into()),
            ]);
            let _ = run;
        }
    }
    // calendar / calendar_dates
    {
        let cal = feed.table_mut("calendar.txt")?;
        let (sid, sd, ed) = (
            cal.must_col("service_id")?,
            cal.must_col("start_date")?,
            cal.must_col("end_date")?,
        );
        let days: Vec<usize> = [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ]
        .iter()
        .map(|d| cal.must_col(d))
        .collect::<Result<_>>()?;
        for s in &plan.services {
            let base = cal
                .rows
                .iter()
                .find(|r| r[sid] == s.original)
                .cloned()
                .ok_or_else(|| {
                    violated(format!("service {} has no calendar.txt row", s.original))
                })?;
            let mut keep = base.clone();
            keep[sid] = s.keep.clone();
            let mut fix = base;
            fix[sid] = s.fix.clone();
            days.iter().for_each(|&i| fix[i] = "0".into());
            fix[sd] = s.dates.first().unwrap().clone();
            fix[ed] = s.dates.last().unwrap().clone();
            cal.rows.push(keep);
            cal.rows.push(fix);
        }
    }
    {
        let cd = feed
            .tables
            .entry("calendar_dates.txt".into())
            .or_insert_with(|| Table {
                headers: vec!["service_id".into(), "date".into(), "exception_type".into()],
                rows: vec![],
            });
        let (sid, dt) = (cd.must_col("service_id")?, cd.must_col("date")?);
        let mut add = vec![];
        for s in &plan.services {
            for r in cd
                .rows
                .iter()
                .filter(|r| r[sid] == s.original && !s.dates.contains(&r[dt]))
            {
                let mut r = r.clone();
                r[sid] = s.keep.clone();
                add.push(r);
            }
            for d in &s.dates {
                add.push(row_for(
                    cd,
                    &[
                        ("service_id", s.keep.clone()),
                        ("date", d.clone()),
                        ("exception_type", "2".into()),
                    ],
                ));
                add.push(row_for(
                    cd,
                    &[
                        ("service_id", s.fix.clone()),
                        ("date", d.clone()),
                        ("exception_type", "1".into()),
                    ],
                ));
            }
        }
        cd.rows.extend(add);
    }
    // stops and routes for the shuttles
    {
        let st = feed.table_mut("stops.txt")?;
        let (si, la, lo) = (
            st.must_col("stop_id")?,
            st.must_col("stop_lat")?,
            st.must_col("stop_lon")?,
        );
        for s in c.shuttle.stops.values() {
            let (lat, lon) = match (s.lat, s.lon) {
                (Some(a), Some(b)) => (a.to_string(), b.to_string()),
                _ => {
                    let p = st.rows.iter().find(|r| r[si] == s.parent).ok_or_else(|| {
                        violated(format!(
                            "shuttle stop {}: parent {} not in stops.txt and no lat/lon",
                            s.id, s.parent
                        ))
                    })?;
                    (p[la].clone(), p[lo].clone())
                }
            };
            st.push(&[
                ("stop_id", s.id.clone()),
                ("stop_code", String::new()),
                ("stop_name", s.name.clone()),
                ("stop_desc", s.name.clone()),
                ("stop_lat", lat),
                ("stop_lon", lon),
                ("location_type", "0".into()),
                ("parent_station", s.parent.clone()),
                ("wheelchair_boarding", "1".into()),
            ]);
        }
        let rt = feed.table_mut("routes.txt")?;
        for r in [&c.shuttle.orange, &c.shuttle.green] {
            rt.push(&[
                ("agency_id", c.agency_id.clone()),
                ("route_id", r.route_id.clone()),
                ("route_short_name", r.short_name.clone()),
                ("route_long_name", r.long_name.clone()),
                ("route_type", "3".into()),
                ("route_color", r.color.clone()),
                ("route_text_color", r.text_color.clone()),
            ]);
        }
    }
    // stop_times
    let mut fm = FixManifest::default();
    for n in &plan.news {
        feed.extra_stop_times.extend(n.rows.iter().cloned());
    }
    for (tid, rid, _, run, _, dir) in &plan.shuttle_trips {
        let route = if *rid == c.shuttle.orange.route_id {
            &c.shuttle.orange
        } else {
            &c.shuttle.green
        };
        let last = &c.shuttle.stops[&run.last().unwrap().0];
        // Headsign = the destination, without the "(Shuttle Bus)" qualifier of the stop name.
        let head = last
            .name
            .split(" (")
            .next()
            .unwrap_or(&last.name)
            .to_string();
        for (i, (key, t)) in run.iter().enumerate() {
            let mut r = cols.blank(tid, &c.shuttle.stops[key].id, *t, &head);
            r[cols.seq] = (i + 1).to_string();
            feed.extra_stop_times.push(r);
        }
        let _ = (route, dir);
        fm.shuttle_trips.push(tid.clone());
    }
    // manifest
    for (oi, o) in plan
        .originals
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.affected.is_empty())
    {
        let fixed: Vec<FixedTrip> = plan
            .news
            .iter()
            .filter(|n| n.orig == oi)
            .map(|n| {
                Ok(FixedTrip {
                    trip_id: n.trip_id.clone(),
                    role: n.role.into(),
                    route_id: n.route.clone(),
                    direction_id: n.direction_id.parse().ok(),
                    dest: cols
                        .head
                        .and_then(|h| n.rows.last().map(|r| r[h].clone()))
                        .unwrap_or_default(),
                    stops: cols.sched(&n.rows)?,
                })
            })
            .collect::<Result<_>>()?;
        for f in &fixed {
            for s in &f.stops {
                manifest.stop_parents.insert(
                    s.0.clone(),
                    parents.get(&s.0).cloned().unwrap_or_else(|| s.0.clone()),
                );
            }
        }
        for s in cols.sched(&o.rows)? {
            manifest.stop_parents.insert(
                s.0.clone(),
                parents.get(&s.0).cloned().unwrap_or_else(|| s.0.clone()),
            );
        }
        fm.trips.push(TripMap {
            original_trip_id: o.trip_id.clone(),
            route_id: plan
                .news
                .iter()
                .find(|n| n.orig == oi)
                .map(|n| n.route.clone())
                .unwrap_or_default(),
            dates: o.affected.iter().map(|d| fmt_date(*d)).collect(),
            original_stops: cols.sched(&o.rows)?,
            fixed,
        });
    }
    fm.services = plan.services.clone();
    for o in &plan.originals {
        fm.rail_active.insert(
            o.trip_id.clone(),
            o.active.iter().map(|d| fmt_date(*d)).collect(),
        );
    }
    report.count("trips_replaced", fm.trips.len());
    report.count("fixed_trips", plan.news.len());
    report.count("shuttle_trips", plan.shuttle_trips.len());
    report.count("services_forked", plan.services.len());
    let nw = plan.warnings.len();
    report.warnings.extend(plan.warnings.into_iter().take(25));
    if nw > 25 {
        report
            .warnings
            .push(format!("... and {} more straddler warnings", nw - 25));
    }
    manifest.fixes.insert(SSM_FIX_ID.into(), fm);
    let _ = BTreeSet::<u8>::new();
    Ok(())
}

fn row_for(t: &Table, f: &[(&str, String)]) -> Vec<String> {
    let mut r = vec![String::new(); t.headers.len()];
    for (k, v) in f {
        if let Some(i) = t.col(k) {
            r[i] = v.clone();
        }
    }
    r
}
