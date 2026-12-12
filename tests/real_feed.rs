//! Runs on the real CTA feed in data/ (pixi run fetch). `pixi run test-real`.
use cta_gtfs_fixer::{Config, Feed, checks, fix_gtfs};
use std::path::Path;

#[test]
#[ignore]
fn real_feed_fixes_and_passes_checks() {
    let p = Path::new("data/google_transit.zip");
    assert!(p.exists(), "run `pixi run fetch` first");
    let cfg = Config::embedded();
    let mut f = fix_gtfs(Feed::open(p).unwrap(), &cfg).unwrap();
    assert_eq!(f.report.applied.len(), 1, "{:?}", f.report);
    let bad = checks::run(&mut f.feed, &f.manifest, &cfg).unwrap();
    assert!(bad.is_empty(), "{bad:?}");
}
