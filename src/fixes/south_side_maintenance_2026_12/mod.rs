//! Fix 01. See docs/llm-specs/01-south-side-maintenance-2026-12.md

mod schedule;
mod shuttle;

use super::Applicability;
use crate::config::Config;
use crate::error::Result;
use crate::gtfs::Feed;
use crate::manifest::{Manifest, Report};

pub use schedule::{ParentMap, SSM_FIX_ID};

pub fn apply_schedule(
    feed: &mut Feed,
    cfg: &Config,
    manifest: &mut Manifest,
    report: &mut Report,
) -> Result<Applicability> {
    schedule::apply(feed, cfg, manifest, report)
}
