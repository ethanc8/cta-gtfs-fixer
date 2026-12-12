//! Polls CTA's RT feeds with the key from the Catenary key file and serves the fixed .pb files.

use crate::rt::{RtContext, RtFixer};
use gtfs_realtime::FeedMessage;
use prost::Message;
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::sync::RwLock;

const BASE: &str = "https://transitdata.transitchicago.com/GtfsRealtime";
const FEEDS: [&str; 3] = ["TripUpdates", "VehiclePositions", "ServiceAlerts"];

/// Read the first password from a Catenary-format key file without logging it.
pub fn read_key(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(path)?;
    let v: ron::Value = ron::from_str(&text)?;
    let s = format!("{v:?}");
    // The key is a long hex token; the other quoted strings in the file are emails.
    s.split('"')
        .find(|t| t.len() >= 20 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| "no key found in key file".into())
}

pub async fn run(
    ctx: RtContext,
    bind: &str,
    key_file: &Path,
    tt_key_file: &Path,
    poll_secs: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let key = read_key(key_file)?;
    // Official Train Tracker API if its key file exists; otherwise the public map endpoint.
    let tt_key = read_key(tt_key_file).ok();
    if tt_key.is_none() {
        tracing::warn!(
            "no Train Tracker key at {}; using the public tmTrains endpoint",
            tt_key_file.display()
        );
    }
    let state: Arc<RwLock<HashMap<&'static str, Vec<u8>>>> = Arc::default();
    let st = state.clone();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let mut fixer = RtFixer::new(ctx);
        loop {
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
    let app = axum::Router::new().route(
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
