# cta-gtfs-fixer

Fixes the CTA static GTFS and GTFS-RT feeds. Specs: [`docs/llm-specs/`](docs/llm-specs/).

```bash
pixi run fetch      # download the CTA GTFS into data/
pixi run fix        # data/fixed.zip + data/manifest.json
pixi run check      # invariants on the fixed feed
pixi run test       # unit and synthetic-feed tests
pixi run test-real  # same invariants on the real feed in data/
pixi run serve      # realtime service on :8080, see "Running with Catenary"
```

Library: `fix_gtfs(Feed, &Config) -> FixedFeed` and `RtFixer::process(FeedMessage)`; see `src/lib.rs`.
Fixes live in `src/fixes/<id>/` with config in `config/fixes/<id>.toml`; the enabled list is `config/default.toml`.
Cargo's home is `.cargo-home/` (set by pixi) so builds work in a read-only `~/.cargo` sandbox.

Currently enabled: `south-side-maintenance-2026-12` (Orange truncated at Halsted, Green split, shuttle buses, 2026-12-12 04:00 to 2026-12-14 02:00).
Set the Library bus stop locations in `config/fixes/south-side-maintenance-2026-12.toml` (`[shuttle.stops.org_library]`, `[shuttle.stops.g_library]`: add `lat`/`lon`).

## Running with Catenary

Nothing here requires rebuilding catenary-backend (same model as Irvine Connect).

**Static schedule.** `.github/workflows/publish.yml` fixes the official CTA zip every 4 hours (and on push) and publishes it to the `latest` release:

- `https://github.com/ethanc8/cta-gtfs-fixer/releases/download/latest/fixed.zip`: set this as the `f-dp3-cta` source URL in the feed registry.
- `.../manifest.json`: the trip mapping the realtime service uses.

**Realtime.** `serve` polls CTA, remaps trips onto the published schedule, and serves `/gtfs-rt/{TripUpdates,VehiclePositions,ServiceAlerts}.pb` and `/health`. It reloads the manifest every 30 minutes. Pass the keys as arguments (or env vars):

```bash
cta-gtfs-fixer serve --key <f-dp3-cta~official~rt key> --tt-key <f-dp3-cta~rt Train Tracker key>
# or CTA_RT_KEY / CTA_TT_KEY in the environment (keeps them out of `ps`)
```

`--manifest <file>` pins a local manifest; `--manifest-url` overrides the release URL. For local development `--key-file`/`--tt-key-file` read the `secrets/*.ron` files when the keys are not given. The service never reads Catenary's key store: whatever starts it supplies the keys that were entered in tulip. Then set `override_realtime_*` for `f-dp3-cta~official~rt` (in tulip) to the service's `/gtfs-rt/*.pb` URLs.

The library crate still works for embedding (`default-features = false` drops the server).
