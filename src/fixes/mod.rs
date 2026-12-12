//! Fix registry. Fixes run in the order of `Config::general.enabled`.

pub mod south_side_maintenance_2026_12;

use crate::config::{Config, SSM_ID};
use crate::error::{FixError, Result};
use crate::gtfs::Feed;
use crate::manifest::{Manifest, Report};

pub struct FixedFeed {
    pub feed: Feed,
    pub manifest: Manifest,
    pub report: Report,
}

pub enum Applicability {
    Apply,
    Skip(String),
}

/// Schedule fix: applies every enabled fix to `feed` in order.
pub fn fix_gtfs(mut feed: Feed, cfg: &Config) -> Result<FixedFeed> {
    let mut manifest = Manifest::default();
    let mut report = Report::default();
    for id in &cfg.general.enabled {
        let res = match id.as_str() {
            SSM_ID => south_side_maintenance_2026_12::apply_schedule(
                &mut feed,
                cfg,
                &mut manifest,
                &mut report,
            ),
            other => Err(FixError::Config(format!("unknown fix `{other}`"))),
        };
        match res {
            Ok(Applicability::Apply) => report.applied.push(id.clone()),
            Ok(Applicability::Skip(why)) => report.skipped.push(format!("{id}: {why}")),
            Err(e @ FixError::AssumptionViolated { .. }) if !cfg.general.strict => {
                report.warnings.push(format!("{e}; fix skipped (lenient)"));
                report.skipped.push(format!("{id}: assumption violated"));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(FixedFeed {
        feed,
        manifest,
        report,
    })
}
