# cta-gtfs-fixer: architecture spec

Status: draft. First fix is specified in [`01-south-side-maintenance-2026-12.md`](01-south-side-maintenance-2026-12.md).

## Purpose

Take the CTA static GTFS feed and the CTA GTFS-RT feed (`f-dp3-cta~official~rt`) and produce versions that are correct when CTA's own data is wrong or does not reflect a known service change. Many fixes will be added over time, and each must be removable without touching the others.

Sources (from `transitland-atlas/feeds/transitchicago.com.dmfr.json`):

| Feed | URL |
|---|---|
| Static GTFS (`f-dp3-cta`) | `https://www.transitchicago.com/downloads/sch_data/google_transit.zip` |
| RT trip updates | `https://transitdata.transitchicago.com/GtfsRealtime/TripUpdates.pb` |
| RT vehicle positions | `https://transitdata.transitchicago.com/GtfsRealtime/VehiclePositions.pb` |
| RT alerts | `https://transitdata.transitchicago.com/GtfsRealtime/ServiceAlerts.pb` |

The RT URLs need a `key` query parameter. Without it they return a 200 with an XML error body (`errCd 100`). The key lives in `secrets/gtfs-rt-key.ron` (gitignored, Catenary key-file format: `key_formats: [UrlQuery("key")]`, `passwords: [...]`). Nothing may log or print the key.

## Facts about the CTA feed that the design relies on

Observed 2026-12-11 on a feed with `calendar` running to 2026-12-31.

- No `feed_info.txt`, `frequencies.txt` is empty, `stop_times.txt` is about 195 MB, and `calendar.txt`/`calendar_dates.txt` are both used.
- `stop_times.stop_id` values are platform-level 3xxxx IDs, one per direction (for example Halsted-Orange is `30215` inbound and `30216` outbound). They share coordinates and have `parent_station` set to the 4xxxx station ID.
- `trips.txt` columns: `route_id,service_id,trip_id,direction_id,block_id,shape_id,direction,wheelchair_accessible,schd_trip_id`. There is no `trip_headsign`. Headsigns are in `stop_times.stop_headsign`.
- `block_id` chains a vehicle's trips for the day (blocks of 12–17 trips are common).
- Pink and Orange are modelled as one trip per round trip through the Loop (for example Orange Midway→Midway, 23 stops, `direction_id=1`), plus short 8-stop trips (Midway→Roosevelt, Roosevelt→Midway) for pull-in and pull-out.
- RT: `trip_id` equals GTFS `trips.trip_id`. `start_date` and `start_time` are populated and `route_id` is the GTFS route (`G`, `Org`, `Pink`, `Brn`, ...). `vehicle.id` is the CTA run number (`"018"`, label `"Green Line #018"`). `stop_time_update`s carry `stop_id` and `arrival.time` but no `stop_sequence`. `VehiclePosition` carries `stop_id` and no `current_stop_sequence`.

## Public API (library crate `cta_gtfs_fixer`)

```rust
/// Schedule fix. Pure and deterministic: same input and config give byte-identical output.
pub fn fix_gtfs(input: Feed, cfg: &Config) -> Result<FixedFeed, FixError>;   // takes the Feed by value and edits it

pub struct FixedFeed {
    pub feed: Feed,            // the fixed GTFS tables
    pub manifest: Manifest,    // original<->fixed trip/stop/service mapping, per fix
    pub report: Report,        // warnings, counts, assumptions that were checked
}

/// Realtime fix. `original` and `fixed` are the pair produced by fix_gtfs (implemented: the context is built from the manifest alone).
pub fn fix_gtfs_rt(rt: FeedMessage, ctx: &RtContext) -> FeedMessage;
// RtContext::from_manifest(&Manifest): the manifest carries every original and fixed schedule the RT side
// needs, so the RT fixer does not load the full GTFS.

/// Stateful wrapper for the polling service (vehicle history for matching; see below).
pub struct RtFixer { /* ctx, cfg, per-vehicle history */ }
impl RtFixer {
    pub fn new(ctx: RtContext, cfg: Config) -> Self;
    pub fn process(&mut self, rt: FeedMessage, now: Timestamp) -> FeedMessage;
}
```

`fix_gtfs_rt` takes one `FeedMessage` at a time. Trip updates, vehicle positions and alerts are separate CTA feeds, so `RtFixer` also exposes `process_trip_updates`, `process_vehicle_positions` and `process_alerts`. These share the vehicle→fixed-trip assignment, so vehicle positions and trip updates always agree. Alerts are passed through unchanged until a fix needs otherwise.

This mirrors the three reference projects:
- `amtrak-schedule-fixer`: whole-feed in, whole-feed out, with a small untyped table layer.
- `chicago-gtfs-rt`: `async fn` that returns GTFS-RT built against the static feed.
- `irvine-connect-realtime-gtfs`: a stateful matcher with per-vehicle history behind an HTTP server.

## Fix plug-in model

```rust
pub trait Fix: Send + Sync {
    fn id(&self) -> &'static str;                       // "south-side-maintenance-2026-12"
    fn applies(&self, feed: &Feed, cfg: &Config) -> Applicability;   // Skip(reason) | Apply
    fn apply_schedule(&self, feed: &mut Feed, cfg: &Config, out: &mut FixOutput) -> Result<()>;
    fn apply_realtime(&self, rt: &mut RtEntities, ctx: &RtContext, state: &mut FixState) -> Result<()>;
}
```

- `fixes::REGISTRY` is an ordered list. Each fix sees the output of the previous one. Order is explicit, not alphabetical.
- Each fix has its own module `src/fixes/<id>/` and its own config `config/fixes/<id>.toml`. A fix is enabled by listing its id in `config/default.toml` (`enabled = [...]`) or by `--fix <id>` / `--no-fix <id>` on the CLI.
- **Self-expiry.** Date-bounded fixes must skip themselves when the feed contains no active service date in their window (`Skip("window not in feed horizon")`), and report it. Remove the module a few weeks after the window ends.
- **Self-obsolescence.** If CTA publishes the fix itself, the fix must detect that and skip. Each fix defines its own detector (for example "the feed already has a shuttle route for this closure"). Silently double-applying is the worst failure mode.
- **Assumption checks.** Every fix verifies what it relies on (stop IDs exist, patterns have the expected stop sequence). On violation it returns `FixError::AssumptionViolated { fix, detail }`. `--lenient` downgrades this to a warning plus skip of that fix only. The default is to fail loudly, because a wrong schedule is worse than no new schedule.
- **Trip IDs.** Unaffected trips keep their IDs. Fixed trips get new, derivable IDs. Never reuse an ID for a different trip.
- **Provenance.** Each fix records every change in the `Manifest` (see below). The RT side depends on it.

### Manifest

JSON sidecar (`<out>.manifest.json`), also held in memory.

```text
fixes[id].trips: [{ original_trip_id, dates: [YYYYMMDD...], fixed_trips: [{trip_id, role, first_stop, last_stop}] }]
fixes[id].services: { original_service_id -> { kept: id, fixed: id, dates: [...] } }
fixes[id].stops_added / routes_added / config_snapshot
```

The manifest is how `fix_gtfs_rt` learns "this (trip_id, start_date) was replaced by these trips".

## GTFS I/O layer

- Untyped tables like `amtrak-schedule-fixer/src/feed.rs` (`Row = HashMap<String,String>`, with column order kept) so unknown columns and files round-trip untouched. Do not round-trip through `gtfs-structures`; it drops columns. It may be used read-only in tests and validation.
- `stop_times.txt` is large. Load only the stop_times of trips that some fix touches (index by `trip_id` in a first streaming pass), stream everything else straight through to the output. Peak memory should stay well under 1 GB.
- Output is written as a directory and as a zip. Non-GTFS files (`developers_license_agreement.htm`) are copied. Output order is stable (sorted by `trip_id`, `stop_sequence`) so diffs between runs are meaningful.
- Time handling uses `jiff` (as in the Amtrak and Irvine projects). GTFS times can exceed 24:00:00. A stop time's absolute instant is `service_date 00:00 local + hh:mm:ss`, computed as noon minus 12 hours to be DST-safe. Agency time zone is `America/Chicago`.

## Repository layout

```
cta-gtfs-fixer/
  pixi.toml  pixi.lock  Cargo.toml  Cargo.lock  Makefile  README.md
  config/default.toml                 # enabled fixes, paths, feed URLs, tz
  config/fixes/south-side-maintenance-2026-12.toml
  docs/llm-specs/                     # these specs
  src/
    lib.rs                            # public API above
    main.rs                           # CLI (clap)
    gtfs/{table.rs,feed.rs,calendar.rs,time.rs,zip.rs}
    rt/{decode.rs,vehicles.rs,matcher.rs,server.rs}
    fixes/{mod.rs,south_side_maintenance_2026_12/{mod.rs,schedule.rs,loop_timing.rs,shuttle.rs,blocks.rs,realtime.rs}}
    manifest.rs  report.rs  error.rs  secrets.rs
  tests/{fixtures/mini-cta/,schedule_*.rs,realtime_*.rs,real_feed.rs}
  scripts/{fetch.sh,decode_rt.py,derive_loop_timing.py}
  secrets/                            # gitignored
```

CLI:

```
cta-gtfs-fixer fix-gtfs --in google_transit.zip --out fixed.zip [--manifest m.json] [--fix ID]... [--lenient]
cta-gtfs-fixer fix-rt   --original google_transit.zip --fixed fixed.zip --manifest m.json \
                        --trip-updates in.pb --vehicle-positions in.pb --out-dir out/
cta-gtfs-fixer serve    --gtfs-url ... --bind 0.0.0.0:8080     # polls CTA with the key, serves fixed .pb
cta-gtfs-fixer check    --fixed fixed.zip                       # runs the invariant checks from the fix specs
```

## Dependencies and tooling

Everything is installed by pixi (`pixi.toml`). Rust crates come from cargo, and pixi provides the toolchain.

- pixi packages: `rust` (conda-forge, includes `cargo` and `rustc`), `make`, `python` (3.12; scripts use only the stdlib plus `protobuf`), `protobuf` (for `protoc --decode_raw` when debugging), `zip`/`unzip`, `curl`. Optionally `openjdk` for MobilityData's `gtfs-validator` jar, fetched by a pixi task.
- Crates: `csv`, `zip`, `jiff` (with bundled tzdb), `serde`/`serde_json`/`toml`/`ron` (key file), `gtfs-realtime` and `prost`, `clap`, `thiserror`, `reqwest` with `rustls-tls` (no OpenSSL), `tokio`, `axum` (serve only), `tracing`. Dev: `gtfs-structures` (read-only validation), `insta` (snapshots).
- pixi tasks: `fetch` (download static and RT into `data/`, gitignored), `build`, `test`, `fix` (fetch plus `fix-gtfs`), `serve`, `validate`, `lint` (`cargo fmt --check`, `cargo clippy -D warnings`). The Makefile is a thin wrapper over those, for CI muscle memory.
- Shapes are out of scope: the backend runs pfaedle-rs. Fixed and new trips leave `shape_id` empty and `shape_dist_traveled` empty. Untouched trips keep their shapes. The fixer must not leave a dangling `shape_id`.

## Realtime matching (shared by all fixes)

Fixes that change trip structure need the RT side to answer "which fixed trip is this vehicle on?". Common machinery lives in `rt/`:

1. **ID remap (deterministic).** If `(trip_id, start_date)` is in the manifest, the candidate fixed trips are known.
2. **Disambiguation (when there is more than one candidate, or an `ADDED`/unknown trip).** Score each candidate by: overlap of the `stop_time_update` stop IDs with the candidate's remaining stops, agreement of the vehicle's `stop_id`/position with the candidate's stop sequence, and `|predicted − scheduled|` at shared stops. Prefer the previous assignment for the same `vehicle.id` (stickiness) unless the evidence clearly contradicts it. Keep the last N minutes of per-vehicle history in `RtFixer`.
3. **Prediction rewrite.** Drop `stop_time_update`s for stops that no longer exist on the assigned trip. Compute the delay at the earliest retained update (`predicted − fixed_scheduled`) and propagate it to all later stops of the fixed trip, including new stops. Emit explicit updates for every remaining stop, with correct `stop_sequence`, since CTA omits it.
4. **Identity.** `vehicle.id` and `vehicle.label` are preserved. `trip.trip_id`, `start_time`, `route_id` and `direction_id` are rewritten from the fixed trip. `start_date` stays the service date.
5. **Unmatched.** If nothing matches confidently, drop the `trip` descriptor and keep the vehicle position (an untripped vehicle is better than a wrongly tripped one) and log it. Counters go in the report (`matched`, `ambiguous`, `dropped`).

This is a lighter version of the Irvine Connect approach (Viterbi/min-cost-flow). CTA already gives a trip, a vehicle and a stop, so a full map-matcher is not justified yet. If measured mis-assignment is high, the matcher is the one place to upgrade.

## Testing strategy (all fixes)

- `tests/fixtures/mini-cta/`: a trimmed real feed (Green, Orange, Pink, Brown trips on the services active 2026-12-11..14, the stops they use, calendar files). Small enough to commit. A script regenerates it from a full download.
- Per-fix invariant tests (see each fix spec), snapshot tests (`insta`) on the fixed `stop_times` for a few representative trips, and idempotence (`fix(fix(x))` is a no-op, achieved by the self-obsolescence check).
- `tests/real_feed.rs` (`#[ignore]`, runs under `pixi run test-real`): runs on the live feed and asserts the invariants and that the zip loads with `gtfs-structures`. If the validator is available, no new errors versus the unfixed feed.
- RT tests use recorded `.pb` fixtures (decoded copies kept alongside) plus synthetic cases for each branch of the matcher.
