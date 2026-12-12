#![allow(dead_code)]
use cta_gtfs_fixer::gtfs::{Feed, Table};
use std::collections::BTreeMap;

fn t(h: &[&str], rows: &[&[&str]]) -> Table {
    Table {
        headers: h.iter().map(|s| s.to_string()).collect(),
        rows: rows
            .iter()
            .map(|r| r.iter().map(|s| s.to_string()).collect())
            .collect(),
    }
}

/// (trip_id, route, direction_id, [(stop, "HH:MM:SS")]) on service SAT.
pub type TripSpec = (
    &'static str,
    &'static str,
    &'static str,
    Vec<(&'static str, &'static str)>,
);

pub fn trips() -> Vec<TripSpec> {
    vec![
        // Green SB, Roosevelt 04:50 Sat: affected.
        (
            "gsb1",
            "G",
            "0",
            vec![
                ("30003", "04:10:00"),
                ("30221", "04:30:00"),
                ("30074", "04:32:00"),
                ("30081", "04:50:00"),
                ("30382", "04:53:00"),
                ("30214", "04:57:00"),
                ("30057", "05:10:00"),
            ],
        ),
        // Green SB, Roosevelt 03:40 Sat: not affected.
        (
            "gsb0",
            "G",
            "0",
            vec![
                ("30003", "03:00:00"),
                ("30221", "03:20:00"),
                ("30074", "03:22:00"),
                ("30081", "03:40:00"),
                ("30382", "03:43:00"),
                ("30214", "03:47:00"),
                ("30057", "04:00:00"),
            ],
        ),
        // Green NB, Roosevelt 05:20: affected.
        (
            "gnb1",
            "G",
            "1",
            vec![
                ("30056", "05:00:00"),
                ("30213", "05:15:00"),
                ("30080", "05:20:00"),
                ("30222", "05:35:00"),
                ("30296", "05:37:00"),
                ("30004", "06:00:00"),
            ],
        ),
        // Orange loop trip, Roosevelt in at 05:10: affected.
        (
            "org1",
            "Org",
            "1",
            vec![
                ("30181", "04:40:00"),
                ("30215", "05:00:00"),
                ("30080", "05:10:00"),
                ("30166", "05:15:00"),
                ("30081", "05:28:00"),
                ("30216", "05:33:00"),
                ("30182", "05:55:00"),
            ],
        ),
    ]
}

pub fn mini_feed() -> Feed {
    build(trips())
}

/// Adds a Cottage Grove SB trip identical to gsb1 except for its terminus, so only the destination tells them apart.
pub fn mini_feed_two_branches() -> Feed {
    let mut t = trips();
    t.push((
        "gsb2",
        "G",
        "0",
        vec![
            ("30003", "04:10:00"),
            ("30221", "04:30:00"),
            ("30074", "04:32:00"),
            ("30081", "04:50:00"),
            ("30382", "04:53:00"),
            ("30214", "04:57:00"),
            ("30139", "05:10:00"),
        ],
    ));
    build(t)
}

fn build(trips_in: Vec<TripSpec>) -> Feed {
    let mut tb = BTreeMap::new();
    let mut tr = vec![];
    for (id, route, dir, _) in trips_in.clone() {
        tr.push(vec![
            route.to_string(),
            "SAT".into(),
            id.to_string(),
            dir.to_string(),
            format!("blk-{id}"),
            "shp".into(),
            "x".into(),
            "1".into(),
            "s".into(),
        ]);
    }
    tb.insert("trips.txt".into(), Table { headers: "route_id,service_id,trip_id,direction_id,block_id,shape_id,direction,wheelchair_accessible,schd_trip_id".split(',').map(String::from).collect(), rows: tr });
    tb.insert(
        "routes.txt".into(),
        t(
            &[
                "agency_id",
                "route_id",
                "route_short_name",
                "route_long_name",
                "route_type",
                "route_url",
                "route_color",
                "route_text_color",
            ],
            &[
                &["50066", "G", "", "Green", "1", "", "009B3A", "FFFFFF"],
                &["50066", "Org", "", "Orange", "1", "", "F9461C", "FFFFFF"],
            ],
        ),
    );
    tb.insert(
        "calendar.txt".into(),
        t(
            &[
                "service_id",
                "monday",
                "tuesday",
                "wednesday",
                "thursday",
                "friday",
                "saturday",
                "sunday",
                "start_date",
                "end_date",
            ],
            &[&[
                "SAT", "0", "0", "0", "0", "0", "1", "0", "20261029", "20261231",
            ]],
        ),
    );
    tb.insert(
        "calendar_dates.txt".into(),
        t(
            &["service_id", "date", "exception_type"],
            &[&["SAT", "20261225", "2"]],
        ),
    );
    let mut stops: Vec<Vec<String>> = vec![];
    let mut seen = std::collections::BTreeSet::new();
    for (_, _, _, st) in trips_in.clone() {
        for (s, _) in st {
            if seen.insert(s) {
                // parent = stop with the last digit pair collapsed: pair platforms by hand below
                stops.push(vec![
                    s.to_string(),
                    s.to_string(),
                    s.to_string(),
                    "".into(),
                    "41.8".into(),
                    "-87.6".into(),
                    "0".into(),
                    parent(s).into(),
                    "1".into(),
                ]);
            }
        }
    }
    for s in [
        "30142", "30008", "30030", "30165", "30131", "30383", "30075",
    ] {
        stops.push(vec![
            s.to_string(),
            s.to_string(),
            s.to_string(),
            "".into(),
            "41.8".into(),
            "-87.6".into(),
            "0".into(),
            parent(s).into(),
            "1".into(),
        ]);
    }
    for s in ["40850", "41400", "41130", "41690", "41120"] {
        stops.push(vec![
            s.into(),
            s.into(),
            s.into(),
            "".into(),
            "41.87".into(),
            "-87.63".into(),
            "1".into(),
            "".into(),
            "1".into(),
        ]);
    }
    tb.insert("stops.txt".into(), Table { headers: "stop_id,stop_code,stop_name,stop_desc,stop_lat,stop_lon,location_type,parent_station,wheelchair_boarding".split(',').map(String::from).collect(), rows: stops });
    let mut rows = vec![];
    for (id, _, _, st) in trips_in.clone() {
        for (i, (s, tm)) in st.iter().enumerate() {
            rows.push(vec![
                id.to_string(),
                tm.to_string(),
                tm.to_string(),
                s.to_string(),
                (i + 1).to_string(),
                // CTA gives southbound Green trips the branch as headsign.
                match st.last().map(|x| x.0) {
                    Some("30057") => "Ashland/63rd".to_string(),
                    Some("30139") => "Cottage Grove".to_string(),
                    _ => String::new(),
                },
                "0".into(),
                "100".into(),
            ]);
        }
    }
    let stt = Table { headers: "trip_id,arrival_time,departure_time,stop_id,stop_sequence,stop_headsign,pickup_type,shape_dist_traveled".split(',').map(String::from).collect(), rows };
    Feed::from_tables(tb, stt)
}

/// Platform pairs share a station, as in CTA's feed.
pub fn parent(s: &str) -> &'static str {
    match s {
        "30221" | "30222" => "41160",
        "30074" | "30075" => "40380",
        "30080" | "30081" => "41400",
        "30381" | "30382" => "41690",
        "30213" | "30214" => "41120",
        "30215" | "30216" => "41130",
        "30056" | "30057" => "40290",
        "30139" | "30140" => "40720",
        "30003" | "30004" => "40020",
        _ => "",
    }
}
