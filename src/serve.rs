//! Polls CTA's RT feeds with the key from the Catenary key file and serves the fixed .pb files.

use crate::rt::{RtContext, RtFixer};
use gtfs_realtime::FeedMessage;
use prost::Message;
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::sync::RwLock;

const BASE: &str = "https://transitdata.transitchicago.com/GtfsRealtime";
const FEEDS: [&str; 3] = ["TripUpdates", "VehiclePositions", "ServiceAlerts"];

/// Read the first password from the key file without logging it.
fn read_key(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let text = std::fs::read_to_string(path)?;
    let v: ron::Value = ron::from_str(&text)?;
    let s = format!("{v:?}");
    // Find the first quoted string inside `passwords` robustly: the key is a 32+ char hex token.
    s.split('"')
        .find(|t| t.len() >= 20 && t.chars().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_string)
        .ok_or_else(|| "no key found in key file".into())
}

pub async fn run(
    ctx: RtContext,
    bind: &str,
    key_file: &Path,
    poll_secs: u64,
) -> Result<(), Box<dyn std::error::Error>> {
    let key = read_key(key_file)?;
    let state: Arc<RwLock<HashMap<&'static str, Vec<u8>>>> = Arc::default();
    let st = state.clone();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let mut fixer = RtFixer::new(ctx);
        loop {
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
