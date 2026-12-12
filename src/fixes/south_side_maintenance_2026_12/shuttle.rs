use crate::config::{Config, ShuttleRoute};

/// One bus run: (config stop key, seconds) in travel order.
pub type BusRun = Vec<(String, i32)>;

fn secs(m: f64) -> i32 {
    (m * 60.0).round() as i32
}

pub fn total(r: &ShuttleRoute) -> i32 {
    secs(*r.offsets.last().unwrap())
}

/// Run that leaves the first (Library-end) stop at `dep`.
pub fn forward(r: &ShuttleRoute, dep: i32) -> BusRun {
    r.stops
        .iter()
        .zip(&r.offsets)
        .map(|(s, o)| (s.clone(), dep + secs(*o)))
        .collect()
}

/// Run that leaves the last stop at `dep`, visiting stops in reverse.
pub fn reverse(r: &ShuttleRoute, dep: i32) -> BusRun {
    let t = total(r);
    r.stops
        .iter()
        .zip(&r.offsets)
        .rev()
        .map(|(s, o)| (s.clone(), dep + (t - secs(*o))))
        .collect()
}

pub fn bus_wait(cfg: &Config) -> i32 {
    secs(cfg.ssm.shuttle.bus_wait_minutes)
}
pub fn margin(cfg: &Config) -> i32 {
    secs(cfg.ssm.shuttle.connection_margin_minutes)
}
