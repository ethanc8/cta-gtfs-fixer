mod common;
use cta_gtfs_fixer::{Config, checks, fix_gtfs};
use std::collections::HashSet;

fn fixed() -> cta_gtfs_fixer::FixedFeed {
    fix_gtfs(common::mini_feed(), &Config::embedded()).unwrap()
}

fn rows(f: &mut cta_gtfs_fixer::FixedFeed, id: &str) -> Vec<(String, String)> {
    let set: HashSet<String> = [id.to_string()].into();
    f.feed
        .all_stop_times_for(&set)
        .unwrap()
        .remove(id)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r[3].clone(), r[1].clone()))
        .collect()
}

#[test]
fn forks_services_and_only_touches_affected_trips() {
    let mut f = fixed();
    let fm = &f.manifest.fixes["south-side-maintenance-2026-12"];
    let ids: HashSet<&str> = fm
        .trips
        .iter()
        .map(|t| t.original_trip_id.as_str())
        .collect();
    assert_eq!(ids, ["gsb1", "gnb1", "org1"].into());
    assert_eq!(fm.services.len(), 1);
    assert_eq!(fm.services[0].dates, vec!["20261212"]);
    let tr = f.feed.table("trips.txt").unwrap();
    let svc = |id: &str| tr.rows.iter().find(|r| r[2] == id).unwrap()[1].clone();
    assert_eq!(svc("gsb0"), "SAT"); // unaffected keeps its service
    assert_eq!(svc("gsb1"), "SAT~keep-0");
    assert_eq!(svc("gsb1~N"), "SAT~fix-0");
    assert!(rows(&mut f, "gsb1").len() == 7, "original rows untouched");
}

#[test]
fn orange_is_the_original_timetable_truncated() {
    let mut f = fixed();
    assert_eq!(
        rows(&mut f, "org1~in").last().unwrap(),
        &("30215".to_string(), "05:00:00".to_string())
    );
    assert_eq!(
        rows(&mut f, "org1~out")[0],
        ("30216".to_string(), "05:33:00".to_string())
    );
    assert_eq!(rows(&mut f, "org1~out").len(), 2);
}

#[test]
fn green_splits_and_loops_counterclockwise() {
    let mut f = fixed();
    let n = rows(&mut f, "gsb1~N");
    let ids: Vec<&str> = n.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        ids,
        [
            "30003", "30221", "30142", "30008", "30030", "30165", "30131", "30383", "30075",
            "30222", "30296", "30004"
        ]
    );
    // Loop timing from Clinton departure 04:30.
    assert_eq!(n[2].1, "04:33:00"); // Wells +3
    assert_eq!(n[8].1, "04:42:00"); // Clark/Lake +12
    assert_eq!(n[9].1, "04:44:30"); // Clinton out +14.5
    assert_eq!(n.last().unwrap().1, "05:09:30"); // NB deltas: 30222@05:35 -> 30004@06:00 (+25 min) after 04:44:30
    assert_eq!(rows(&mut f, "gsb1~S")[0].0, "30214");
    assert_eq!(rows(&mut f, "gnb1~S").last().unwrap().0, "30213");
}

#[test]
fn shuttles_follow_the_anchor_rules() {
    let mut f = fixed();
    // Orange Halsted->Library: 2 min after the train reaches Halsted (05:00).
    let a = rows(&mut f, "shuttle~org~in~org1~in");
    assert_eq!(
        (a[0].1.as_str(), a.last().unwrap().1.as_str()),
        ("05:02:00", "05:17:00")
    );
    // Orange Library->Halsted: reaches Halsted 2 min before the 05:33 departure.
    let b = rows(&mut f, "shuttle~org~out~org1~out");
    assert_eq!(
        (b[0].1.as_str(), b.last().unwrap().1.as_str()),
        ("05:16:00", "05:31:00")
    );
    // Green Library->35th: 2 min after N reaches Library (04:30 + 6.5 min).
    let g = rows(&mut f, "shuttle~g~out~gsb1~N");
    assert_eq!(
        (g[0].1.as_str(), g.last().unwrap().1.as_str()),
        ("04:38:30", "04:48:30")
    );
    let g2 = rows(&mut f, "shuttle~g~in~gnb1~S");
    assert_eq!(
        (g2[0].1.as_str(), g2.last().unwrap().1.as_str()),
        ("05:17:00", "05:27:00")
    );
}

#[test]
fn invariants_hold_and_fix_is_idempotent() {
    let mut f = fixed();
    let bad = checks::run(&mut f.feed, &f.manifest, &Config::embedded()).unwrap();
    assert!(bad.is_empty(), "{bad:?}");
    // Running again on the fixed feed detects the shuttle routes and skips.
    let again = fix_gtfs(f.feed, &Config::embedded()).unwrap();
    assert!(
        again.report.applied.is_empty() && again.report.skipped.len() == 1,
        "{:?}",
        again.report
    );
}

#[test]
fn skips_when_window_has_no_service() {
    let mut cfg = Config::embedded();
    cfg.ssm.window_start = "2027-06-01T04:00:00-05:00".into();
    cfg.ssm.window_end = "2027-06-03T02:00:00-05:00".into();
    let f = fix_gtfs(common::mini_feed(), &cfg).unwrap();
    assert!(f.report.applied.is_empty());
}

#[test]
fn headsigns_are_filled_and_name_the_destination() {
    let mut f = fixed();
    let heads = |f: &mut cta_gtfs_fixer::FixedFeed, id: &str| {
        let set: HashSet<String> = [id.to_string()].into();
        f.feed
            .all_stop_times_for(&set)
            .unwrap()
            .remove(id)
            .unwrap()
            .into_iter()
            .map(|r| r[5].clone())
            .collect::<Vec<_>>()
    };
    // The fixture has blank source headsigns (like CTA on some last stops): no new trip with a headsign set may end up blank.
    for id in [
        "gsb1~N",
        "gnb1~S",
        "org1~in",
        "org1~out",
        "shuttle~org~in~org1~in",
        "shuttle~g~out~gsb1~N",
    ] {
        assert!(heads(&mut f, id).iter().all(|h| !h.is_empty()), "{id}");
    }
    assert_eq!(heads(&mut f, "org1~in").last().unwrap(), "Halsted");
    assert_eq!(heads(&mut f, "org1~out")[0], "Midway");
    assert_eq!(heads(&mut f, "gnb1~S")[0], "35th-Bronzeville-IIT");
    assert_eq!(
        heads(&mut f, "shuttle~org~in~org1~in")[0],
        "Harold Washington Library"
    );
    assert_eq!(
        heads(&mut f, "shuttle~g~out~gsb1~N")[0],
        "35th-Bronzeville-IIT"
    );
}
