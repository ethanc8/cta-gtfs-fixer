//! Standalone realtime service: polls CTA's GTFS-RT feeds and serves them remapped onto the
//! fixed schedule. The static schedule is fixed in GitHub Actions and published as a release
//! (see `.github/workflows/publish.yml`); this service only needs that release's manifest.
//! Catenary just consumes URLs, so changing a fix never requires rebuilding catenary-backend.
//!
//! Endpoints: `/gtfs-rt/{TripUpdates,VehiclePositions,ServiceAlerts}.pb`, `/health`.
//! API keys are passed in by the caller (the `f-dp3-cta~official~rt` key as `key`, the
//! `f-dp3-cta~rt` Train Tracker key as `tt_key`); this service never reads Catenary's key store.

use crate::manifest::Manifest;
use crate::rt::{RtContext, RtFixer};
use gtfs_realtime::FeedMessage;
use prost::Message;
use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::RwLock;

const BASE: &str = "https://transitdata.transitchicago.com/GtfsRealtime";
pub const DEFAULT_MANIFEST_URL: &str =
    "https://github.com/ethanc8/cta-gtfs-fixer/releases/download/latest/manifest.json";
const MANIFEST_REFRESH: Duration = Duration::from_secs(30 * 60);
const FEEDS: [&str; 3] = ["TripUpdates", "VehiclePositions", "ServiceAlerts"];

/// Read the first password from a Catenary-format key file without logging it.
pub fn read_key(path: &std::path::Path) -> Result<String, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(path)?;
    let v: ron::Value = ron::from_str(&text)?;
    let s = format!("{v:?}");
    // The key is a long hex token; the other quoted strings in the file are emails.
    s.split('"')
        .find(|t| t.len() >= 20 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| "no key found in key file".into())
}

/// Where the manifest of the fixed schedule comes from.
pub enum ManifestSource {
    /// A manifest from `fix-gtfs`; never refreshed.
    File(PathBuf),
    /// The published release asset; re-checked every 30 minutes.
    Url(String),
}

impl ManifestSource {
    async fn load(&self, client: &reqwest::Client) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
        match self {
            ManifestSource::File(p) => Ok(tokio::fs::read(p).await?),
            ManifestSource::Url(u) => Ok(client
                .get(u)
                .timeout(Duration::from_secs(120))
                .send()
                .await
                .map_err(|e| e.without_url())?
                .error_for_status()
                .map_err(|e| e.without_url())?
                .bytes()
                .await
                .map_err(|e| e.without_url())?
                .to_vec()),
        }
    }
}

pub async fn run(
    manifest: ManifestSource,
    bind: &str,
    key: String,
    tt_key: Option<String>,
    poll_secs: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    if tt_key.is_none() {
        tracing::warn!("no Train Tracker key; using the public tmTrains endpoint");
    }
    let state: Arc<RwLock<HashMap<&'static str, Vec<u8>>>> = Arc::default();
    let st = state.clone();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let mut fixer: Option<RtFixer> = None;
        let mut loaded: Vec<u8> = vec![];
        let mut refresh_at = tokio::time::Instant::now();
        loop {
            if tokio::time::Instant::now() >= refresh_at {
                refresh_at = tokio::time::Instant::now() + MANIFEST_REFRESH;
                match manifest.load(&client).await {
                    // Keep the fixer (and its vehicle assignments) when the manifest is unchanged.
                    Ok(bytes) if bytes == loaded => {}
                    Ok(bytes) => match serde_json::from_slice::<Manifest>(&bytes) {
                        Ok(m) => {
                            fixer = Some(RtFixer::new(RtContext::from_manifest(&m)));
                            loaded = bytes;
                            tracing::info!("loaded fixed-schedule manifest");
                        }
                        Err(e) => {
                            tracing::warn!("manifest invalid: {e}");
                            refresh_at = tokio::time::Instant::now() + Duration::from_secs(300);
                        }
                    },
                    Err(e) => {
                        tracing::warn!("manifest load failed: {e}");
                        refresh_at = tokio::time::Instant::now() + Duration::from_secs(300);
                    }
                }
            }
            let Some(fixer) = fixer.as_mut() else {
                tokio::time::sleep(Duration::from_secs(poll_secs)).await;
                continue;
            };
            // Train Tracker gives each train's destination, which tells the Green branches apart.
            let reqs: Vec<reqwest::RequestBuilder> = match &tt_key {
                Some(k) => vec![client.get("https://www.transitchicago.com/api/1.0/ttpositions.aspx").query(&[("key", k.as_str()), ("rt", "G,Org"), ("outputType", "JSON")])],
                None => ["G", "Org"].iter().map(|l| client.get("https://www.transitchicago.com/traintracker/PredictionMap/tmTrains.aspx").query(&[("line", *l), ("MaxPredictions", "1")])).collect(),
            };
            for req in reqs {
                match req.send().await {
                    Ok(r) => match r.json::<serde_json::Value>().await {
                        Ok(v) => fixer.set_train_tracker(&v),
                        Err(e) => tracing::warn!("train tracker: {}", e.without_url()),
                    },
                    Err(e) => tracing::warn!("train tracker: {}", e.without_url()),
                }
            }
            for name in FEEDS {
                let url = format!("{BASE}/{name}.pb");
                match client
                    .get(&url)
                    .query(&[("key", key.as_str())])
                    .send()
                    .await
                    .and_then(|r| r.error_for_status())
                {
                    Ok(resp) => {
                        match resp.bytes().await.map_err(|e| e.to_string()).and_then(|b| {
                            FeedMessage::decode(b.as_ref()).map_err(|e| e.to_string())
                        }) {
                            Ok(msg) => {
                                let out = fixer.process(msg).encode_to_vec();
                                st.write().await.insert(name, out);
                            }
                            Err(e) => tracing::warn!("{name}: decode failed: {e}"),
                        }
                    }
                    Err(e) => tracing::warn!("{name}: fetch failed: {}", e.without_url()),
                }
            }
            tracing::info!(?fixer.stats, "polled");
            tokio::time::sleep(Duration::from_secs(poll_secs)).await;
        }
    });
    let app = axum::Router::new()
        .route("/health", axum::routing::get(|| async { "ok" }))
        .route(
            "/gtfs-rt/{name}",
            axum::routing::get(
                move |axum::extract::Path(name): axum::extract::Path<String>| {
                    let state = state.clone();
                    async move {
                        let key = FEEDS
                            .iter()
                            .find(|f| format!("{}.pb", f.to_lowercase()) == name.to_lowercase());
                        match key {
                            Some(k) => match state.read().await.get(k) {
                                Some(b) => {
                                    Ok(([("content-type", "application/x-protobuf")], b.clone()))
                                }
                                None => Err(axum::http::StatusCode::SERVICE_UNAVAILABLE),
                            },
                            None => Err(axum::http::StatusCode::NOT_FOUND),
                        }
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind(bind).await?;
    tracing::info!("serving /gtfs-rt/{{TripUpdates,VehiclePositions,ServiceAlerts}}.pb on {bind}");
    axum::serve(listener, app).await?;
    Ok(())
}
