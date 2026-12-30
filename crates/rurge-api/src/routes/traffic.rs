//! Traffic and speed history: `in` is bytes downloaded, `out` uploaded.

use crate::App;
use crate::routes::requests::listener_name;
use axum::Json;
use axum::extract::State;
use rurge_engine::TrafficTotals;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize)]
pub struct Bytes {
    #[serde(rename = "in")]
    pub down: u64,
    pub out: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Total {
    #[serde(rename = "in")]
    pub down: u64,
    pub out: u64,
    pub in_current_speed: u64,
    pub out_current_speed: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrafficJson {
    pub start_time: f64,
    pub total: Total,
    pub connector: BTreeMap<String, Bytes>,
    pub interface: BTreeMap<String, Bytes>,
    pub listener: BTreeMap<&'static str, Bytes>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeedJson {
    #[serde(rename = "in")]
    down: u64,
    out: u64,
    download_speed_history: Vec<u64>,
    upload_speed_history: Vec<u64>,
}

pub async fn speed(State(app): State<App>) -> Json<SpeedJson> {
    let samples = app.engine.traffic().rate_history();
    // The current rates must be the last sample even if a tick occurs while
    // the response is being assembled.
    let latest = samples.last().copied().unwrap_or_default();
    let (download_speed_history, upload_speed_history) =
        samples.into_iter().map(|s| (s.down, s.up)).unzip();
    Json(SpeedJson {
        down: latest.down,
        out: latest.up,
        download_speed_history,
        upload_speed_history,
    })
}

fn bytes_by_label(rows: BTreeMap<String, TrafficTotals>) -> BTreeMap<String, Bytes> {
    rows.into_iter()
        .map(|(name, TrafficTotals { up, down })| (name, Bytes { down, out: up }))
        .collect()
}

pub async fn traffic(State(app): State<App>) -> Json<TrafficJson> {
    let stats = app.engine.traffic();
    // `total` counts in-flight sessions too, so it stays consistent with the
    // speeds (which the sampler derives from the same `snapshot_bytes`); the
    // connector, interface and listener maps are finished sessions only.
    let (total_up, total_down) = app.engine.request_log().snapshot_bytes(stats);
    let (rate_up, rate_down) = stats.rate();
    let finished = stats.finished_breakdown();
    let listener = stats
        .by_listener()
        .into_iter()
        .map(|(kind, up, down)| (listener_name(kind), Bytes { down, out: up }))
        .collect::<BTreeMap<_, _>>();
    Json(TrafficJson {
        start_time: app.started_secs,
        total: Total {
            down: total_down,
            out: total_up,
            in_current_speed: rate_down,
            out_current_speed: rate_up,
        },
        connector: bytes_by_label(finished.policy),
        interface: bytes_by_label(finished.interface),
        listener,
    })
}
