mod common;
use cta_gtfs_fixer::{Config, RtContext, fix_gtfs, rt::RtFixer};
use gtfs_realtime::{
    trip_update::{StopTimeEvent, StopTimeUpdate},
    *,
};

/// 2026-12-12 00:00 CST (America/Chicago), verified by `midnight_constant_is_correct`.
const MIDNIGHT: i64 = 1_797_055_200;

fn secs(h: i64, m: i64) -> i64 {
    MIDNIGHT + h * 3600 + m * 60
}

fn tu(trip: &str, vid: &str, ups: &[(&str, i64)], date: &str) -> FeedEntity {
    FeedEntity {
        id: vid.into(),
        trip_update: Some(TripUpdate {
            trip: TripDescriptor {
                trip_id: Some(trip.into()),
                start_date: Some(date.into()),
                route_id: Some("G".into()),
                ..Default::default()
            },
            vehicle: Some(VehicleDescriptor {
                id: Some(vid.into()),
                label: Some(format!("#{vid}")),
                ..Default::default()
            }),
            stop_time_update: ups
                .iter()
                .map(|(s, t)| StopTimeUpdate {
                    stop_id: Some(s.to_string()),
                    arrival: Some(StopTimeEvent {
                        time: Some(*t),
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn vp(trip: &str, vid: &str, stop: &str, date: &str) -> FeedEntity {
    FeedEntity {
        id: format!("vp{vid}"),
        vehicle: Some(VehiclePosition {
            trip: Some(TripDescriptor {
                trip_id: Some(trip.into()),
                start_date: Some(date.into()),
                ..Default::default()
            }),
            vehicle: Some(VehicleDescriptor {
                id: Some(vid.into()),
                ..Default::default()
            }),
            stop_id: Some(stop.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn msg(e: Vec<FeedEntity>) -> FeedMessage {
    FeedMessage {
        header: FeedHeader {
            gtfs_realtime_version: "2.0".into(),
            ..Default::default()
        },
        entity: e,
    }
}

fn fixer() -> RtFixer {
    let f = fix_gtfs(common::mini_feed(), &Config::embedded()).unwrap();
    RtFixer::new(RtContext::from_manifest(&f.manifest))
}

fn trip_of(e: &FeedEntity) -> String {
    e.trip_update
        .as_ref()
        .unwrap()
        .trip
        .trip_id
        .clone()
        .unwrap()
}

#[test]
fn midnight_constant_is_correct() {
    use jiff::{civil::date, tz::TimeZone};
    let z = date(2026, 12, 12)
        .at(0, 0, 0, 0)
        .to_zoned(TimeZone::get("America/Chicago").unwrap())
        .unwrap();
    assert_eq!(z.timestamp().as_second(), MIDNIGHT);
}

#[test]
fn green_vehicle_in_the_loop_goes_to_the_north_half_and_keeps_its_delay() {
    let mut f = fixer();
    // At Clark/Lake (30074, the old SB platform) 3 min late relative to the 04:32 schedule.
    let out = f.process(msg(vec![tu(
        "gsb1",
        "018",
        &[("30074", secs(4, 35)), ("30081", secs(4, 53))],
        "20261212",
    )]));
    let e = &out.entity[0];
    assert_eq!(trip_of(e), "gsb1~N");
    let ups = &e.trip_update.as_ref().unwrap().stop_time_update;
    assert_eq!(ups[0].stop_id.as_deref(), Some("30075")); // the platform where the vehicle is, on the new trip
    // New Loop stops get scheduled time + 3 min delay: Clark/Lake is scheduled 04:42 on the new trip.
    assert_eq!(ups[0].arrival.as_ref().unwrap().time, Some(secs(4, 45)));
    assert!(
        ups.windows(2)
            .all(|w| w[0].arrival.as_ref().unwrap().time <= w[1].arrival.as_ref().unwrap().time)
    );
    assert_eq!(ups.last().unwrap().stop_id.as_deref(), Some("30004"));
}

#[test]
fn green_vehicle_south_of_roosevelt_goes_to_the_south_half() {
    let mut f = fixer();
    let out = f.process(msg(vec![tu(
        "gsb1",
        "019",
        &[("30214", secs(4, 58)), ("30057", secs(5, 11))],
        "20261212",
    )]));
    assert_eq!(trip_of(&out.entity[0]), "gsb1~S");
}

#[test]
fn orange_vehicle_picks_in_or_out_from_its_position() {
    let mut f = fixer();
    let a = f.process(msg(vec![tu(
        "org1",
        "401",
        &[
            ("30215", secs(5, 1)),
            ("30080", secs(5, 11)),
            ("30216", secs(5, 34)),
        ],
        "20261212",
    )]));
    assert_eq!(trip_of(&a.entity[0]), "org1~in");
    let ups = &a.entity[0].trip_update.as_ref().unwrap().stop_time_update;
    assert_eq!(ups.len(), 1); // only Halsted remains on the truncated trip
    let mut f = fixer();
    let b = f.process(msg(vec![tu(
        "org1",
        "401",
        &[("30216", secs(5, 34)), ("30182", secs(5, 56))],
        "20261212",
    )]));
    assert_eq!(trip_of(&b.entity[0]), "org1~out");
}

#[test]
fn unaffected_dates_and_trips_pass_through() {
    let mut f = fixer();
    let out = f.process(msg(vec![
        tu("gsb1", "018", &[("30074", secs(4, 35))], "20261219"),
        tu("gsb0", "020", &[("30074", secs(3, 25))], "20261212"),
    ]));
    assert_eq!(out.entity.len(), 2);
    assert_eq!(trip_of(&out.entity[0]), "gsb1");
    assert_eq!(trip_of(&out.entity[1]), "gsb0");
}

#[test]
fn nothing_matches_means_the_trip_is_dropped_but_the_vehicle_stays() {
    let mut f = fixer();
    // A northbound Green train already north of 35th: no train runs there any more.
    let out = f.process(msg(vec![
        tu(
            "gnb1",
            "030",
            &[("30080", secs(5, 21)), ("30222", secs(5, 36))],
            "20261212",
        ),
        vp("gnb1", "030", "30080", "20261212"),
    ]));
    assert_eq!(out.entity.len(), 1);
    assert!(out.entity[0].vehicle.as_ref().unwrap().trip.is_none());
}

#[test]
fn vehicle_positions_follow_the_trip_update_assignment() {
    let mut f = fixer();
    let out = f.process(msg(vec![
        tu("gsb1", "018", &[("30074", secs(4, 35))], "20261212"),
        vp("gsb1", "018", "30074", "20261212"),
    ]));
    let v = out.entity[1].vehicle.as_ref().unwrap();
    assert_eq!(v.trip.as_ref().unwrap().trip_id.as_deref(), Some("gsb1~N"));
    assert_eq!(v.stop_id.as_deref(), Some("30075"));
    assert!(v.current_stop_sequence.is_some());
}

#[test]
fn two_vehicles_never_share_a_fixed_trip() {
    let mut f = fixer();
    let out = f.process(msg(vec![
        tu("gsb1", "018", &[("30074", secs(4, 33))], "20261212"),
        tu("gsb1", "019", &[("30074", secs(4, 55))], "20261212"),
    ]));
    assert_eq!(out.entity.len(), 1);
    assert_eq!(out.entity[0].id, "018"); // the closer fit keeps the trip
}

#[test]
fn trip_ids_that_do_not_fit_are_rematched_by_stops_and_time() {
    let mut f = fixer();
    // CTA sends an ID that is not scheduled on this date (as it did with weekday IDs on a Saturday).
    let out = f.process(msg(vec![
        tu(
            "weekday-trip",
            "601",
            &[("30214", secs(4, 58)), ("30057", secs(5, 11))],
            "20261212",
        ),
        vp("weekday-trip", "601", "30214", "20261212"),
    ]));
    assert_eq!(trip_of(&out.entity[0]), "gsb1~S");
    assert_eq!(
        out.entity[1]
            .vehicle
            .as_ref()
            .unwrap()
            .trip
            .as_ref()
            .unwrap()
            .trip_id
            .as_deref(),
        Some("gsb1~S")
    );
    // A manifest trip whose ID does not match where the vehicle is: Green 'NB' trip, vehicle already on the Lake Street side.
    let out = f.process(msg(vec![tu(
        "gnb1",
        "005",
        &[("30296", secs(4, 47)), ("30004", secs(5, 10))],
        "20261212",
    )]));
    assert_eq!(trip_of(&out.entity[0]), "gsb1~N");
}

#[test]
fn a_scheduled_unaffected_trip_is_never_rematched() {
    let mut f = fixer();
    let out = f.process(msg(vec![tu(
        "gsb0",
        "020",
        &[("30214", secs(3, 47))],
        "20261212",
    )]));
    assert_eq!(trip_of(&out.entity[0]), "gsb0");
}

#[test]
fn a_run_keeps_its_fixed_trip_when_cta_changes_the_trip_and_vehicle_id() {
    let mut f = fixer();
    let mut a = tu("gsb1", "018", &[("30221", secs(4, 31))], "20261212");
    a.trip_update
        .as_mut()
        .unwrap()
        .vehicle
        .as_mut()
        .unwrap()
        .label = Some("Green Line #018".into());
    assert_eq!(trip_of(&f.process(msg(vec![a])).entity[0]), "gsb1~N");
    // Past the Loop: CTA now reports an original NB trip under a new vehicle id, same run number.
    let mut b = tu(
        "gnb1",
        "910",
        &[("30222", secs(4, 45)), ("30296", secs(4, 47))],
        "20261212",
    );
    b.trip_update
        .as_mut()
        .unwrap()
        .vehicle
        .as_mut()
        .unwrap()
        .label = Some("Green Line #018".into());
    let out = f.process(msg(vec![b]));
    assert_eq!(trip_of(&out.entity[0]), "gsb1~N");
    assert_eq!(
        out.entity[0]
            .trip_update
            .as_ref()
            .unwrap()
            .vehicle
            .as_ref()
            .unwrap()
            .id
            .as_deref(),
        Some("910")
    );
}

fn tracker(dest: &str) -> serde_json::Value {
    // Official ttpositions shape; a single train is a bare object, not an array.
    serde_json::json!({"ctatt":{"route":[{"@name":"g","train":{"rn":"604","destNm":dest}}]}})
}

#[test]
fn train_tracker_destination_breaks_a_branch_tie() {
    // Only the shared 35th stop is predicted: the stops cannot tell Ashland/63rd from Cottage Grove.
    let ups = [("30214", secs(4, 57))];
    let run = |hint: serde_json::Value| {
        let f = fix_gtfs(common::mini_feed_two_branches(), &Config::embedded()).unwrap();
        let mut fx = RtFixer::new(RtContext::from_manifest(&f.manifest));
        fx.set_train_tracker(&hint);
        let mut e = tu("gsb1", "604", &ups, "20261212");
        e.trip_update
            .as_mut()
            .unwrap()
            .vehicle
            .as_mut()
            .unwrap()
            .label = Some("Green Line #604".into());
        fx.process(msg(vec![e]))
    };
    assert_eq!(trip_of(&run(tracker("Cottage Grove")).entity[0]), "gsb2~S");
    assert_eq!(trip_of(&run(tracker("Ashland/63rd")).entity[0]), "gsb1~S");
    // The public tmTrains shape works too.
    let tm = serde_json::json!({"dataObject":[{"Markers":[{"RunNumber":"604","DestName":"Cottage Grove"}]}]});
    assert_eq!(trip_of(&run(tm).entity[0]), "gsb2~S");
    // A destination that matches nothing is ignored rather than dropping the train.
    assert_eq!(run(tracker("Nowhere")).entity.len(), 1);
}

#[test]
fn cancel_notices_pass_through_unless_they_name_a_replaced_trip() {
    let mut f = fixer();
    let cancel = |trip: &str| {
        let mut e = tu(trip, "x", &[], "20261212");
        e.trip_update.as_mut().unwrap().trip.schedule_relationship = Some(3);
        e.trip_update.as_mut().unwrap().vehicle = None;
        e
    };
    let out = f.process(msg(vec![cancel("not-ours"), cancel("gsb1")]));
    assert_eq!(out.entity.len(), 1);
    assert_eq!(trip_of(&out.entity[0]), "not-ours");
}
