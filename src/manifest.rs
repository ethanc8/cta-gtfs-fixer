use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// (stop_id, arrival secs, departure secs)
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SchedStop(pub String, pub i32, pub i32);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FixedTrip {
    pub trip_id: String,
    /// "in", "out" (Orange), "N", "S" (Green)
    pub role: String,
    pub route_id: String,
    pub direction_id: Option<u32>,
    /// Headsign shown at the last stop (the destination), e.g. "Cottage Grove".
    #[serde(default)]
    pub dest: String,
    pub stops: Vec<SchedStop>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TripMap {
    pub original_trip_id: String,
    pub route_id: String,
    /// Service dates (YYYYMMDD) on which the original is replaced.
    pub dates: Vec<String>,
    pub original_stops: Vec<SchedStop>,
    pub fixed: Vec<FixedTrip>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServiceMap {
    pub original: String,
    pub keep: String,
    pub fix: String,
    pub dates: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FixManifest {
    pub trips: Vec<TripMap>,
    pub services: Vec<ServiceMap>,
    pub shuttle_trips: Vec<String>,
    /// Every Green/Orange trip in the original feed -> the candidate dates (YYYYMMDD) on which its service runs.
    #[serde(default)]
    pub rail_active: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub fixes: BTreeMap<String, FixManifest>,
    /// stop_id -> parent station id, for stops referenced above.
    pub stop_parents: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Report {
    pub applied: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
    pub counts: BTreeMap<String, usize>,
}

impl Report {
    pub fn count(&mut self, k: &str, n: usize) {
        *self.counts.entry(k.to_string()).or_default() += n;
    }
}
