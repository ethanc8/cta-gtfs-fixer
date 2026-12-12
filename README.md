# cta-gtfs-fixer

Fixes the CTA static GTFS and GTFS-RT feeds. Specs: [`docs/llm-specs/`](docs/llm-specs/).

```bash
pixi run fetch      # download the CTA GTFS into data/
pixi run fix        # data/fixed.zip + data/manifest.json
pixi run check      # invariants on the fixed feed
pixi run test       # unit and synthetic-feed tests
pixi run test-real  # same invariants on the real feed in data/
pixi run serve      # poll CTA RT (needs secrets/gtfs-rt-key.ron) and serve fixed .pb on :8080
```

Library: `fix_gtfs(Feed, &Config) -> FixedFeed` and `RtFixer::process(FeedMessage)`; see `src/lib.rs`.
Fixes live in `src/fixes/<id>/` with config in `config/fixes/<id>.toml`; the enabled list is `config/default.toml`.
Cargo's home is `.cargo-home/` (set by pixi) so builds work in a read-only `~/.cargo` sandbox.

Currently enabled: `south-side-maintenance-2026-12` (Orange truncated at Halsted, Green split, shuttle buses, 2026-12-12 04:00 to 2026-12-14 02:00).
Set the Library bus stop locations in `config/fixes/south-side-maintenance-2026-12.toml` (`[shuttle.stops.org_library]`, `[shuttle.stops.g_library]`: add `lat`/`lon`).
