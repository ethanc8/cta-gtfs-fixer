use crate::error::{FixError, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

pub const SSM_ID: &str = "south-side-maintenance-2026-12";
const DEFAULT: &str = include_str!("../config/default.toml");
const SSM: &str = include_str!("../config/fixes/south-side-maintenance-2026-12.toml");

#[derive(Clone, Debug, Deserialize)]
pub struct General {
    pub enabled: Vec<String>,
    #[serde(default = "yes")]
    pub strict: bool,
}
fn yes() -> bool {
    true
}

#[derive(Clone, Debug)]
pub struct Config {
    pub general: General,
    pub ssm: Ssm,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Ssm {
    pub window_start: String,
    pub window_end: String,
    pub timezone: String,
    pub agency_id: String,
    pub reference_stops: Vec<String>,
    pub orange: Orange,
    pub green: Green,
    pub loop_timing: Vec<LoopStop>,
    pub shuttle: Shuttle,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Orange {
    pub route_id: String,
    pub in_halsted: String,
    pub out_halsted: String,
    pub forbidden: Vec<String>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Green {
    pub route_id: String,
    pub sb_roosevelt: String,
    pub nb_roosevelt: String,
    pub harlem_sb: String,
    pub harlem_nb: String,
    pub clinton_in: String,
    pub clinton_out: String,
    pub south_sb_start: String,
    pub south_nb_end: String,
    pub library_stop: String,
    pub forbidden: Vec<String>,
    pub layover_minutes: f64,
}
#[derive(Clone, Debug, Deserialize)]
pub struct LoopStop {
    pub stop: String,
    pub minutes: f64,
}
#[derive(Clone, Debug, Deserialize)]
pub struct Shuttle {
    pub bus_wait_minutes: f64,
    pub connection_margin_minutes: f64,
    pub stops: BTreeMap<String, ShuttleStop>,
    pub orange: ShuttleRoute,
    pub green: ShuttleRoute,
}
#[derive(Clone, Debug, Deserialize)]
pub struct ShuttleStop {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub parent: String,
    #[serde(default, deserialize_with = "num_or_str")]
    pub lat: Option<f64>,
    #[serde(default, deserialize_with = "num_or_str")]
    pub lon: Option<f64>,
}
#[derive(Clone, Debug, Deserialize)]
pub struct ShuttleRoute {
    pub route_id: String,
    pub short_name: String,
    pub long_name: String,
    pub color: String,
    pub text_color: String,
    pub stops: Vec<String>,
    pub offsets: Vec<f64>,
}

impl Config {
    pub fn embedded() -> Config {
        Self::parse(DEFAULT, SSM).expect("embedded config is valid")
    }
    /// `dir` holds default.toml and fixes/<id>.toml.
    pub fn from_dir(dir: &Path) -> Result<Config> {
        let d = std::fs::read_to_string(dir.join("default.toml"))?;
        let s = std::fs::read_to_string(dir.join("fixes").join(format!("{SSM_ID}.toml")))?;
        Self::parse(&d, &s)
    }
    fn parse(d: &str, s: &str) -> Result<Config> {
        let c = Config {
            general: toml::from_str(d).map_err(|e| FixError::Config(e.to_string()))?,
            ssm: toml::from_str(s).map_err(|e| FixError::Config(e.to_string()))?,
        };
        for r in [&c.ssm.shuttle.orange, &c.ssm.shuttle.green] {
            if r.stops.len() != r.offsets.len()
                || r.stops.iter().any(|k| !c.ssm.shuttle.stops.contains_key(k))
            {
                return Err(FixError::Config(format!(
                    "shuttle route {}: stops/offsets mismatch",
                    r.route_id
                )));
            }
        }
        Ok(c)
    }
    pub fn is_enabled(&self, id: &str) -> bool {
        self.general.enabled.iter().any(|e| e == id)
    }
}

/// Accept `41.87` or `"41.87"` (people write coordinates both ways).
fn num_or_str<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<f64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum V {
        N(f64),
        S(String),
    }
    match Option::<V>::deserialize(d)? {
        None => Ok(None),
        Some(V::N(n)) => Ok(Some(n)),
        Some(V::S(t)) => t.trim().parse().map(Some).map_err(serde::de::Error::custom),
    }
}
