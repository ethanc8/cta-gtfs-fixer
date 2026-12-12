# Fix 01: south-side maintenance, 2026-12-12 to 2026-12-14

Fix id: `south-side-maintenance-2026-12`. Architecture: [`00-architecture.md`](00-architecture.md).

## Requirement

From **Saturday 2026-12-12 04:00 to Monday 2026-12-14 02:00** (America/Chicago, CST, no DST change in the window), trackage south of the Loop is closed:

- **Orange** is truncated at Halsted. It does not run Halsted→Roosevelt→Loop.
- **Green** is split in two.
  - **North half (Lake Street Elevated).** Harlem/Lake → Clinton → counterclockwise around the Loop (same direction as Brown, opposite to Pink) → Clark/Lake → Clinton → Harlem/Lake.
  - **South half (South Side Elevated).** Ashland/63rd and Cottage Grove branches ↔ 35th-Bronzeville-IIT, terminating at 35th in both directions.
- **Shuttle buses**: Orange (Library, Roosevelt, Halsted) and Green (Library, Roosevelt, Cermak-McCormick Place, 35th), both ways. These are scheduled-only; there is no RT for them.
- The RT feed must be remapped so that trips and vehicles refer to the new schedule.

The window is a continuous time interval, not a set of service dates. Service dates Friday (trips after 24:00), Saturday, Sunday and Monday are all relevant.

## Stop IDs (verified against the 2026-11-05 feed)

Station (parent) IDs are in brackets. All are platform stop IDs.

| Place | Stop IDs |
|---|---|
| Harlem-Green [40020] | `30003` SB origin, `30004` NB terminus |
| Clinton-Green [41160] | `30221` eastbound into the Loop, `30222` westbound out |
| Clark/Lake [40380] | `30074` (Pink/Orange/Green SB), `30075` (Green NB, Brown) |
| Washington/Wabash [41700] | `30384` (Pink/Orange/Green SB), `30383` (Green NB, Brown) |
| Adams/Wabash [40680] | `30132` (Pink/Orange/Green SB), `30131` (Green NB, Brown) |
| Library [40850] | `30166` (Pink/Orange), `30165` (Brown) |
| LaSalle/Van Buren [40160] | `30031` (Pink/Orange), `30030` (Brown) |
| Quincy [40040] | `30007` (Pink/Orange), `30008` (Brown) |
| Washington/Wells [40730] | `30141` (Pink/Orange), `30142` (Brown) |
| Roosevelt [41400] | `30080` NB/inbound, `30081` SB/outbound |
| Cermak-McCormick Place [41690] | `30381` NB, `30382` SB |
| 35th-Bronzeville-IIT [41120] | `30213` NB, `30214` SB |
| Halsted-Orange [41130] | `30215` inbound, `30216` outbound |
| Halsted-Green [40940] | `30183` NB, `30184` SB |
| Ashland/63rd [40290] | `30056` origin NB, `30057` terminus SB |
| E 63rd-Cottage Grove [40720] | `30140` origin NB, `30139` terminus SB |

These live in the fix's TOML config, not in code, so they can be changed if CTA renumbers.

## Existing patterns this fix transforms

- **Green** (route `G`): 28-stop trips, SB `Harlem→Cottage Grove` (shape 309200012) and `Harlem→Ashland/63rd` (309200011), NB the reverse, one set per service. SB passes Roosevelt at `30081`, NB at `30080`. Both branches share Harlem→Garfield.
- **Orange** (`Org`): 23-stop `Midway→Midway` trips (`30181` ... `30215` Halsted in, `30080` Roosevelt, Loop on the Pink/Orange platforms, `30081`, `30216` Halsted out ... `30182`), plus 8-stop `Midway→Roosevelt` (ends `30080`) and `Roosevelt→Midway` (starts `30081`).
- **Pink, Brown**: unchanged. Pink's Loop leg (`30221→30074→30384→30132→30166→30031→30007→30141→30222`) is the timing source for the Green Loop.

## Algorithm: schedule

### 1. Which trips are affected, and on which dates

For each original trip *T* of route `G` or `Org`:

- `ref(T)` = scheduled time at the **first stop_time of T at `30080` or `30081`** (Roosevelt). Roosevelt is the boundary of the closed trackage for both lines. This is configurable (`reference_stops`).
- `A(T)` = the service dates *d* in {2026-12-11 … 2026-12-14} on which `T`'s service is active (calendar plus calendar_dates) and `d@00:00 + ref(T)` is in `[window_start, window_end)`.
- If `A(T)` is empty, `T` is untouched. Otherwise `T` is split by date.

Trips on the window edges follow this rule consistently. A Green SB trip whose Roosevelt time is 03:58 Saturday runs normally, and one at 04:01 is transformed. Trips whose ref is after 02:00 Monday are normal. The report lists any trip with an affected stop that falls on the other side of the boundary ("straddlers"), so someone can review them.

### 2. Service forking

For each distinct `(service_id S, A)` group, create:

- `S~keep-<k>`: the same `calendar` row as `S`, plus `calendar_dates` type-2 exceptions for every date in `A`. The original (unmodified) trips in this group are re-pointed to it.
- `S~fix-<k>`: a `calendar` row with all weekdays 0 and `start_date = end_date = min(A)`, plus `calendar_dates` type-1 exceptions for each date in `A`. All fixed trips and shuttle trips derived from this group use it.

Untouched trips keep `S`. The mapping is in the manifest. Add the new service IDs to `calendar.txt`/`calendar_dates.txt`, sorted.

### 3. Orange

For an affected full trip `T` (Midway→Midway):

1. **Inbound part** `T~in`: stops from `30181` through `30215` (Halsted inbound), original times. `stop_headsign` = `Halsted`.
2. **Outbound part** `T~out`: stops from `30216` through `30182`. All times are the **original times, unchanged**: Orange simply follows the original timetable, truncated at Halsted. The train sits at Halsted between the `30215` arrival and the `30216` departure for as long as the original schedule has it (about 27 min), and the report lists the layover lengths. `stop_headsign` = `Midway`.
3. Both parts keep the original `block_id`, `direction_id`, `direction` and `wheelchair_accessible`, and have no `shape_id`.
4. Removed: stops `30080` through `30081` (Roosevelt and the Loop).

For the 8-stop trips:

- `Midway→Roosevelt` becomes `Midway→Halsted(30215)` (first 7 stops).
- `Roosevelt→Midway` becomes `Halsted(30216)→Midway` (drop the first stop; the departure at Halsted is the original arrival at `30216`, which already includes the original Roosevelt→Halsted travel time).

Because no times change, the original blocks stay valid as they are.

### 4. Green north half (Lake Street)

For each affected **SB** trip `T` (both branches), create exactly one new trip `T~N` (route `G`, `direction_id` 0, `direction` `Loop`, service `S~fix-<k>`, no shape):

1. Harlem → Clinton: stops `30003 … 30221` with original times.
2. Loop, counterclockwise, using **Brown's platforms**, with offsets from the departure from `30221` (see the table below): `30142` Wells, `30008` Quincy, `30030` LaSalle/Van Buren, `30165` Library, `30131` Adams/Wabash, `30383` Washington/Wabash, `30075` Clark/Lake.
3. Clinton `30222`, then back to Harlem `30004`, with the interstation times of the **nearest NB original trip** in the same service. "Nearest" is by that trip's time at `30222` compared with this trip's computed arrival at `30222`. The NB trip supplies only the deltas.
4. `stop_headsign` = `Loop` up to and including Clinton `30221`, then `Harlem/Lake` from `30142` onward (as Pink does).
5. Both branches collapse into one pattern, one `T~N` per SB original, so the combined Harlem headway is preserved.

Loop timing is derived from Pink's Loop leg reversed (Pink: Clinton→Clark/Lake 2.5, →Wash/Wabash 2.5, →Adams 1, →Library 2, →LaSalle 0.5, →Quincy 1.5, →Wells 1.5, →Clinton 3.0). Green runs it counterclockwise using the reverse of each leg:

| Stop | Offset from dep. `30221` (min) |
|---|---|
| Clinton `30221` | 0 |
| Wells `30142` | 3.0 |
| Quincy `30008` | 4.5 |
| LaSalle/Van Buren `30030` | 6.0 |
| Library `30165` | 6.5 |
| Adams/Wabash `30131` | 8.5 |
| Washington/Wabash `30383` | 9.5 |
| Clark/Lake `30075` | 12.0 |
| Clinton `30222` | 14.5 |

Arrival = departure at every Loop stop (no dwell, as in CTA's own Loop data). The table lives in the TOML config under `[loop_timing]`. `scripts/derive_loop_timing.py` recomputes it from the Pink trips in a feed, and a test warns if the config disagrees by more than 1 minute.

### 5. Green south half

- Each affected **SB** trip `T` gives `T~S`: the stops from `30214` (35th SB) through the branch terminus (`30057` or `30139`), original times. `stop_headsign` as original (`Ashland/63rd` / `Cottage Grove`).
- Each affected **NB** trip `T` gives `T~S`: stops from the 63rd origin through `30213` (35th NB), original times. `stop_headsign` = `35th-Bronzeville-IIT` (replacing `Harlem/Lake`).
- The NB trip's Harlem→Clinton portion is dropped; its function is covered by `T~N`. `direction_id` and `direction` are copied from the original.

### 6. Blocks

Original blocks mix trips that become different vehicles, so new blocks are generated for Green. Orange keeps the original `block_id`.

- Green south: link each NB `T~S` (terminating at `30213`) to the next SB `T~S` departing `30214` at least `green.south_layover` (default 4 min) later. FIFO and deterministic.
- Green north: link each `T~N` (ending at Harlem `30004`) to the next `T~N` starting at `30003` at least `green.north_layover` (default 4 min) later. FIFO.
- `block_id` format `G~<fixid>~<N|S>~<k>~<date>`. Unlinkable trips get their own singleton block, and the report lists the count.

### 7. Shuttle buses

New routes (agency `50066`, `route_type=3`, no shape):

| route_id | short name | long name | color |
|---|---|---|---|
| `OrgShuttle` | `Org Shuttle` | Orange Line Shuttle Bus | `F9461C` |
| `GShuttle` | `G Shuttle` | Green Line Shuttle Bus | `009B3A` |

(Text color `FFFFFF`; the names are in the config.)

New stops, `location_type=0`. Roosevelt, Halsted-Orange, Cermak-McCormick Place and 35th-Bronzeville-IIT each get one bus stop shared by the shuttles that serve it, with `parent_station` = the station ID and coordinates defaulting to the station's. **Harold Washington Library has two bus stops, one for the Orange shuttle (`SHUTTLE-ORG-LIB`) and one for the Green shuttle (`SHUTTLE-G-LIB`).** Their real locations are not known yet, so they default to the Library station coordinates and the owner will set `lat`/`lon` in the config. Everything about the shuttle stops (id, name, parent, coordinates) is in `[shuttle.stops.*]` in the config. Using the station as `parent_station` gives trip planners a free transfer.

Run times are config values, editable without code (`[shuttle.orange]`, `[shuttle.green]`):

| Route | Stop sequence | Total | Default offsets (min, from first stop) |
|---|---|---|---|
| Orange | Library → Roosevelt → Halsted | 15 | 0, 4, 15 |
| Green | Library → Roosevelt → Cermak → 35th | 10 | 0, 2, 5, 10 |

The reverse direction visits the stops in reverse order, and the offsets are measured from the other end. Intermediate values are interpolated by great-circle distance between the stations and rounded to whole minutes. They are overridable per stop in config.

Departures. `bus_wait` = **2 min** (config). Each shuttle trip is generated from a rail trip, anchored as follows.

| Shuttle trip | Departs at | Anchor rail event |
|---|---|---|
| Orange Halsted→Library | arrival at Halsted + 2 | `T~in` arrival at `30215` for each Orange trip that reaches Halsted in the window (including 7-stop pieces) |
| Orange Library→Halsted | **arrives** at Halsted `connection_margin` (2 min) before the departure | the departure of `T~out` from `30216` (Halsted outbound), so riders can catch that train. Departure from Library = that arrival − the 15 min run time. One bus per `T~out` (and per `Roosevelt→Midway` piece). |
| Green Library→35th | arrival at Library + 2 | arrival of `T~N` at `30165` |
| Green 35th→Library | arrival at 35th + 2 | arrival of NB `T~S` at `30213` |

Notes on the table:
- Orange Library→Halsted is timed backwards from the train departure. All other rows are timed forwards from a train arrival plus `bus_wait`. The margin is `shuttle.connection_margin_minutes`.
- Anchors are deduplicated: two anchors giving the same departure time on the same route and direction make one bus trip.
- Shuttle trips use `S~fix-<k>` and their own block per trip. Their IDs are `shuttle~<org|g>~<dir>~<anchor trip id>`. `wheelchair_accessible=1`.
- Arrival = departure at intermediate stops. Buses get no `shape_id`.

## Algorithm: realtime

Input: CTA TripUpdates/VehiclePositions/Alerts. Output: same feeds with trips and vehicles on fixed trips. Machinery is in `00-architecture.md`. The specifics:

1. **Which entities are touched.** Route `G` or `Org` with `(trip_id, start_date)` in the manifest. Everything else is untouched. Shuttle trips never appear in the output RT, and an entity that references them is an error.
2. **Candidate fixed trips.**
   - Orange full trip: `{T~in, T~out}`. Partial trips map to the single fixed trip they became.
   - Green SB: `{T~N, T~S}`. Green NB: `{T~S}`.
3. **Disambiguation.** Position and upcoming stops outrank the CTA trip ID when they disagree.
   - Orange: if any retained inbound stop (`30215` or earlier) is still ahead of the vehicle, then `T~in`. Otherwise `T~out`. A vehicle at Halsted is `T~in` until it has arrived at `30215`, then `T~out`.
   - Green SB: a vehicle that has not yet passed Clinton `30221` (by `stop_id` or earliest update) is `T~N`. Once past it, if the vehicle's next update stops are in the Loop, then `T~N`. If they are south of Roosevelt (`30081`, `30382`, `30214`), then `T~S`. That vehicle is physically one of the old SB trains; the south-half train is a different vehicle in reality. Matching this to the schedule is a best effort. Use `vehicle.id` stickiness from the history. The matcher must never assign two vehicles to the same fixed trip. On a clash the vehicle with the smaller `|Δ|` keeps it.
4. **Prediction rewrite.** Per the shared rules. Specific details:
   - Orange: times are unchanged, so predictions at retained stops pass through as they are. Drop updates for the removed stops.
   - New Loop stops of `T~N` have no CTA prediction. Use `delay(Clinton 30221)` (or the last retained earlier stop) plus the fixed schedule.
   - Clamp negative propagated delays so predicted times stay non-decreasing along the trip.
5. **Vehicle positions.** Rewrite `trip`; recompute `stop_id` mapping only if the old `stop_id` is no longer on the trip (set it to the nearest retained stop); drop `current_stop_sequence` (CTA doesn't send it) or fill it from the fixed trip.
6. **Alerts.** Passed through. A hand-authored detour/shuttle alert is optional follow-up work, not needed for the first delivery.
7. **Time-based gating.** The RT fix applies to an entity only if the entity's `(trip_id, start_date)` is in the manifest. There is no separate "is the window active" check; the manifest already encodes it.

An unmatched vehicle on `G`/`Org` inside the window (trip not in manifest, or no candidate scores) keeps its position, loses its trip descriptor, and is logged. This should be rare, because it means CTA is publishing something we did not predict (see open question 3).

## Invariants checked by `cta-gtfs-fixer check` and tests

On the fixed feed, for all service dates 2026-12-11..14:

1. **No train in closed trackage.** For stop_times inside the window, Orange stop_times ⊂ {Midway … Halsted} (`30181…30215` and `30216…30182`). Green stop_times ⊂ the north set {Harlem … Clinton, the Loop stops listed above, Clinton `30222` … Harlem} or the south set {63rd branches … 35th}. In particular, no `G`/`Org` stop_time at Roosevelt (`30080`/`30081`) or Cermak-McCormick Place (`30381`/`30382`), and no Orange stop_time at any Loop platform.
2. **Outside the window, nothing changes.** The set of `(trip_id, stop_id, times)` for dates/times outside the window equals the original (the `~keep` services just rename the service).
3. **Headway preserved.** Per direction and per half, the multiset of departure times from Harlem (north half) and from 35th SB / the 63rd branches NB (south half) equals the original multiset of those events for affected trips.
4. **Structure.** Times monotone non-decreasing within every trip; `stop_sequence` contiguous from 1; every `stop_id`, `trip_id`, `service_id`, `route_id`, `block_id` referenced exists; no `shape_id` that is missing from `shapes.txt`; first/last stop of each fixed pattern as specified.
5. **Loop direction.** The Loop stops on `T~N` appear in the order Wells, Quincy, LaSalle/Van Buren, Library, Adams/Wabash, Washington/Wabash, Clark/Lake, and use Brown's platform IDs.
6. **Blocks.** No block overlaps in time; consecutive trips in a block meet at the same station; layover ≥ configured minimum.
7. **Shuttle.** Each shuttle trip's anchor exists. Departure − anchor arrival = `bus_wait` (Orange Library→Halsted instead: anchor departure − bus arrival at Halsted = `connection_margin`). Total run time equals the config. Trips sort strictly by time per route and direction.
8. **Manifest.** Every fixed trip is in the manifest. Every original trip with non-empty `A` is in the manifest with its `A`.

## Config sketch (`config/fixes/south-side-maintenance-2026-12.toml`)

```toml
window_start = "2026-12-12T04:00:00-06:00"
window_end   = "2026-12-14T02:00:00-06:00"
reference_stops = ["30080", "30081"]

[orange]
inbound_halsted = "30215"
outbound_halsted = "30216"

[green]
north_layover_minutes = 4
south_layover_minutes = 4
loop_stops_ccw = ["30142","30008","30030","30165","30131","30383","30075"]

[loop_timing]            # minutes from departure at 30221
30142 = 3.0   # ... table above

[shuttle]
bus_wait_minutes = 2
connection_margin_minutes = 2   # Orange Library->Halsted bus arrives this long before T~out leaves Halsted
[shuttle.orange]  stops = ["40850","41400","41130"]            offsets = [0, 4, 15]
[shuttle.green]   stops = ["40850","41400","41690","41120"]    offsets = [0, 2, 5, 10]
# optional per-stop lat/lon overrides
```

## Delivery order

The window starts 2026-12-12 04:00, so deliver in this order, each step shippable:

1. GTFS: service forking plus Orange truncation plus Green split (with the Loop) plus the invariant checks. Run in CI against the live feed.
2. GTFS: shuttle routes and trips.
3. RT: the deterministic ID remap with prediction rewrite. Then matcher disambiguation and stickiness. Then the `serve` command.
4. Optional: alerts.

## Open questions (defaults chosen, please confirm)

1. **Green shuttle timing.** Green Library→35th is still timed forwards from the arrival of `T~N` at Library + 2 min, as you originally described. Say if you want it timed backwards from the south-half SB departure at 35th (as Orange now is), so riders can catch that train.
2. **Orange layover.** Orange keeps the original timetable, so trains wait about 27 min at Halsted. Nothing to decide, but it makes the trains' dwell at Halsted look long to riders.
3. **What CTA's RT will do.** CTA will probably keep sending the original trip IDs, but the ID may not make sense for where the train actually is (for example a Green train on the south half still carrying a Lake Street trip). So the trip ID is only a prior. The matcher decides mainly from the vehicle's position and its upcoming stops, and may override the ID. We can't know the real behaviour until trains run, so log raw and fixed assignments side by side (`--log-assignments`) for the first hours and tune.
4. **Boundary rule.** Roosevelt time decides whether a trip is transformed. Straddling trips are listed, not special-cased.
5. **Green at Clark/Lake (confirmed).** Green continues through Clark/Lake `30075` to Clinton. No reversing on the Loop.
6. **Shuttle stop locations (confirmed).** The Library has separate Orange and Green bus stops, locations to come from the owner. Other stations share their stops.
7. **Loop timing.** Takes Pink's Loop leg from a weekday-peak trip. Pink Loop times are constant in the trips inspected, but not checked for all periods. The check script in `scripts/` will report differences.
