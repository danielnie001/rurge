//! Authenticated Prometheus text exposition. This is not a script JSON route.

use axum::http::header;
use axum::response::IntoResponse;
use rurge_engine::compatibility::{CORE_VERSION, surge_version_for};
use rurge_engine::{Engine, TrafficTotals};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::Arc;

fn gauge(out: &mut String, name: &str, help: &str, value: impl std::fmt::Display) {
    writeln!(
        out,
        "# HELP {name} {help}\n# TYPE {name} gauge\n{name} {value}"
    )
    .unwrap();
}

fn counters(out: &mut String, dimension: &str, rows: &BTreeMap<String, TrafficTotals>) {
    for (direction, help) in [("in", "Downloaded"), ("out", "Uploaded")] {
        let name = format!("surge_{dimension}_{direction}_bytes_total");
        writeln!(
            out,
            "# HELP {name} {help} bytes by {dimension}.\n# TYPE {name} counter"
        )
        .unwrap();
        for (label, bytes) in rows {
            let value = if direction == "in" {
                bytes.down
            } else {
                bytes.up
            };
            let label = label
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('"', "\\\"");
            writeln!(out, "{name}{{{dimension}=\"{label}\"}} {value}").unwrap();
        }
    }
}

pub async fn metrics(engine: Arc<Engine>, active_bans: usize) -> impl IntoResponse {
    // Reading RSS may scan /proc/self/smaps. Do not block a network worker.
    let memory = tokio::task::spawn_blocking(memory_stats::memory_stats)
        .await
        .ok()
        .flatten()
        .map_or(f64::NAN, |m| m.physical_mem as f64);
    let version = surge_version_for(CORE_VERSION).expect("known core version");
    let mut out = String::new();
    out.push_str("# HELP surge_build_info Surge compatibility version and operating system.\n");
    out.push_str("# TYPE surge_build_info gauge\n");
    writeln!(
        out,
        "surge_build_info{{version=\"{}\",build=\"{}\",system=\"{}\"}} 1",
        version.version,
        version.build,
        std::env::consts::OS
    )
    .unwrap();
    gauge(
        &mut out,
        "surge_uptime_seconds",
        "Engine uptime in seconds.",
        engine.uptime().as_secs_f64(),
    );
    gauge(
        &mut out,
        "surge_memory_bytes",
        "Resident memory of the engine process in bytes.",
        memory,
    );
    let (active, traffic) = engine.request_log().snapshot_traffic(engine.traffic());
    gauge(
        &mut out,
        "surge_active_requests",
        "Requests in flight.",
        active,
    );
    gauge(
        &mut out,
        "surge_dns_cache_entries",
        "Entries in the DNS cache.",
        engine.resolver().cache_entries(),
    );
    gauge(
        &mut out,
        "surge_active_bans",
        "Active API access bans.",
        active_bans,
    );
    counters(&mut out, "interface", &traffic.interface);
    counters(&mut out, "policy", &traffic.policy);
    (
        [
            (
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        out,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_names_are_escaped_as_a_single_label_value() {
        let rows = BTreeMap::from([("亚洲\"\\a\nb".to_string(), TrafficTotals { up: 3, down: 7 })]);
        let mut output = String::new();
        counters(&mut output, "policy", &rows);
        assert_eq!(
            output
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect::<Vec<_>>(),
            [
                r#"surge_policy_in_bytes_total{policy="亚洲\"\\a\nb"} 7"#,
                r#"surge_policy_out_bytes_total{policy="亚洲\"\\a\nb"} 3"#,
            ]
        );
    }
}
