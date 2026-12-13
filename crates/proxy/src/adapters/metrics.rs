//! Prometheus metrics, collected by decorating the request-log port: every
//! request the proxy handles passes through `insert_started` and then
//! `complete` or `fail`, which is exactly what the counters need.

use crate::application::errors::ProxyError;
use crate::application::ports::RequestLogPort;
use crate::domain::{RequestStart, RequestUsage};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

/// Upper bounds (seconds) of the request-duration histogram buckets.
const DURATION_BUCKETS: [f64; 10] = [0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0];

#[derive(Default)]
struct Histogram {
    /// Cumulative counts per bucket in `DURATION_BUCKETS` order.
    buckets: [u64; DURATION_BUCKETS.len()],
    count: u64,
    sum: f64,
}

#[derive(Default)]
struct State {
    /// `(provider, model, status)` → count.
    requests: BTreeMap<(String, String, String), u64>,
    /// `(provider, model, type)` → tokens.
    tokens: BTreeMap<(String, String, &'static str), u64>,
    /// `(provider, model)` → USD.
    cost: BTreeMap<(String, String), f64>,
    /// provider → durations.
    durations: BTreeMap<String, Histogram>,
    /// Request id → `(provider, model, started_at_ms)` for requests in flight.
    in_flight: HashMap<String, (String, String, i64)>,
}

/// Process-wide request metrics.
#[derive(Default)]
pub struct Metrics {
    state: Mutex<State>,
}

impl Metrics {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // Metrics must never take the proxy down: recover from a poisoned lock.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn started(&self, start: &RequestStart) {
        self.lock().in_flight.insert(
            start.id.clone(),
            (
                start.provider.clone(),
                start.model.clone(),
                start.started_at,
            ),
        );
    }

    fn finished(&self, id: &str, finished_at: i64, status: &str, usage: &RequestUsage) {
        let mut st = self.lock();
        let started = st.in_flight.remove(id);
        let provider = usage
            .provider
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        let model = usage
            .upstream_model
            .clone()
            .or_else(|| started.as_ref().map(|(_, m, _)| m.clone()))
            .unwrap_or_else(|| "unknown".to_string());

        *st.requests
            .entry((provider.clone(), model.clone(), status.to_string()))
            .or_default() += 1;
        for (kind, value) in [
            ("input", usage.input_tokens),
            ("output", usage.output_tokens),
            ("cache_read", usage.cache_read_tokens),
            ("cache_creation", usage.cache_creation_tokens),
        ] {
            if let Some(v) = value {
                *st.tokens
                    .entry((provider.clone(), model.clone(), kind))
                    .or_default() += v;
            }
        }
        if let Some(cost) = usage.cost_usd {
            *st.cost.entry((provider.clone(), model)).or_default() += cost;
        }
        if let Some((_, _, started_at)) = started {
            let secs = (finished_at - started_at).max(0) as f64 / 1000.0;
            let h = st.durations.entry(provider).or_default();
            h.count += 1;
            h.sum += secs;
            for (i, bound) in DURATION_BUCKETS.iter().enumerate() {
                if secs <= *bound {
                    h.buckets[i] += 1;
                }
            }
        }
    }

    fn prune(&self, cutoff_ms: i64) {
        self.lock()
            .in_flight
            .retain(|_, (_, _, started_at)| *started_at >= cutoff_ms);
    }

    /// Render all metrics in the Prometheus text exposition format.
    pub fn render(&self) -> String {
        use std::fmt::Write;
        let st = self.lock();
        let mut out = String::new();
        let header = |out: &mut String, name: &str, kind: &str, help: &str| {
            let _ = writeln!(out, "# HELP {name} {help}");
            let _ = writeln!(out, "# TYPE {name} {kind}");
        };

        header(
            &mut out,
            "cli_router_requests_total",
            "counter",
            "Finished proxy requests.",
        );
        for ((p, m, s), n) in &st.requests {
            let _ = writeln!(
                out,
                "cli_router_requests_total{{provider=\"{}\",model=\"{}\",status=\"{}\"}} {n}",
                esc(p),
                esc(m),
                esc(s)
            );
        }
        header(
            &mut out,
            "cli_router_tokens_total",
            "counter",
            "Tokens by type.",
        );
        for ((p, m, t), n) in &st.tokens {
            let _ = writeln!(
                out,
                "cli_router_tokens_total{{provider=\"{}\",model=\"{}\",type=\"{t}\"}} {n}",
                esc(p),
                esc(m)
            );
        }
        header(
            &mut out,
            "cli_router_cost_usd_total",
            "counter",
            "Estimated cost in USD.",
        );
        for ((p, m), c) in &st.cost {
            let _ = writeln!(
                out,
                "cli_router_cost_usd_total{{provider=\"{}\",model=\"{}\"}} {c}",
                esc(p),
                esc(m)
            );
        }
        header(
            &mut out,
            "cli_router_request_duration_seconds",
            "histogram",
            "Request duration from start to last byte.",
        );
        for (p, h) in &st.durations {
            let p = esc(p);
            for (bound, n) in DURATION_BUCKETS.iter().zip(h.buckets) {
                let _ = writeln!(
                    out,
                    "cli_router_request_duration_seconds_bucket{{provider=\"{p}\",le=\"{bound}\"}} {n}"
                );
            }
            let _ = writeln!(
                out,
                "cli_router_request_duration_seconds_bucket{{provider=\"{p}\",le=\"+Inf\"}} {}",
                h.count
            );
            let _ = writeln!(
                out,
                "cli_router_request_duration_seconds_sum{{provider=\"{p}\"}} {}",
                h.sum
            );
            let _ = writeln!(
                out,
                "cli_router_request_duration_seconds_count{{provider=\"{p}\"}} {}",
                h.count
            );
        }
        header(
            &mut out,
            "cli_router_requests_in_flight",
            "gauge",
            "Requests not yet finished.",
        );
        let _ = writeln!(out, "cli_router_requests_in_flight {}", st.in_flight.len());
        out
    }
}

/// Escape a Prometheus label value.
fn esc(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

/// `RequestLogPort` decorator that feeds [`Metrics`] and forwards every call.
pub struct MetricsRequestLog {
    inner: Arc<dyn RequestLogPort>,
    metrics: Arc<Metrics>,
}

impl MetricsRequestLog {
    pub fn new(inner: Arc<dyn RequestLogPort>, metrics: Arc<Metrics>) -> Self {
        Self { inner, metrics }
    }
}

impl RequestLogPort for MetricsRequestLog {
    fn insert_started(&self, start: &RequestStart) -> Result<(), ProxyError> {
        self.metrics.started(start);
        self.inner.insert_started(start)
    }

    fn complete(&self, id: &str, finished_at: i64, usage: &RequestUsage) -> Result<(), ProxyError> {
        self.metrics.finished(id, finished_at, "completed", usage);
        self.inner.complete(id, finished_at, usage)
    }

    fn fail(
        &self,
        id: &str,
        finished_at: i64,
        error_message: &str,
        usage: &RequestUsage,
    ) -> Result<(), ProxyError> {
        self.metrics.finished(id, finished_at, "errored", usage);
        self.inner.fail(id, finished_at, error_message, usage)
    }

    fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError> {
        self.metrics.prune(cutoff_ms);
        self.inner.sweep_stale(cutoff_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct NullLog;
    impl RequestLogPort for NullLog {
        fn insert_started(&self, _: &RequestStart) -> Result<(), ProxyError> {
            Ok(())
        }
        fn complete(&self, _: &str, _: i64, _: &RequestUsage) -> Result<(), ProxyError> {
            Ok(())
        }
        fn fail(&self, _: &str, _: i64, _: &str, _: &RequestUsage) -> Result<(), ProxyError> {
            Ok(())
        }
        fn sweep_stale(&self, _: i64) -> Result<u64, ProxyError> {
            Ok(7)
        }
    }

    fn setup() -> (Arc<Metrics>, MetricsRequestLog) {
        let metrics = Arc::new(Metrics::new());
        let log = MetricsRequestLog::new(Arc::new(NullLog), metrics.clone());
        (metrics, log)
    }

    fn start(log: &MetricsRequestLog, id: &str, model: &str, at: i64) {
        log.insert_started(&RequestStart {
            id: id.into(),
            user_id: 1,
            provider: "router".into(),
            model: model.into(),
            started_at: at,
        })
        .unwrap();
    }

    fn line<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
        text.lines().find(|l| l.starts_with(prefix))
    }

    #[test]
    fn completed_request_counts_tokens_cost_and_duration() {
        let (metrics, log) = setup();
        start(&log, "r1", "smart", 1_000);
        log.complete(
            "r1",
            2_500,
            &RequestUsage {
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_tokens: Some(5),
                cache_creation_tokens: None,
                cost_usd: Some(0.25),
                provider: Some("zai".into()),
                upstream_model: Some("glm-5".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let text = metrics.render();
        assert!(text.contains(
            "cli_router_requests_total{provider=\"zai\",model=\"glm-5\",status=\"completed\"} 1\n"
        ), "{text}");
        assert!(text.contains(
            "cli_router_tokens_total{provider=\"zai\",model=\"glm-5\",type=\"input\"} 100\n"
        ));
        assert!(text.contains(
            "cli_router_tokens_total{provider=\"zai\",model=\"glm-5\",type=\"output\"} 20\n"
        ));
        assert!(text.contains(
            "cli_router_tokens_total{provider=\"zai\",model=\"glm-5\",type=\"cache_read\"} 5\n"
        ));
        assert!(
            !text.contains("type=\"cache_creation\""),
            "absent usage is not a zero sample"
        );
        assert!(
            text.contains("cli_router_cost_usd_total{provider=\"zai\",model=\"glm-5\"} 0.25\n")
        );
        assert!(
            text.contains(
                "cli_router_request_duration_seconds_bucket{provider=\"zai\",le=\"1\"} 0\n"
            )
        );
        assert!(
            text.contains(
                "cli_router_request_duration_seconds_bucket{provider=\"zai\",le=\"2\"} 1\n"
            )
        );
        assert!(text.contains(
            "cli_router_request_duration_seconds_bucket{provider=\"zai\",le=\"+Inf\"} 1\n"
        ));
        assert!(text.contains("cli_router_request_duration_seconds_sum{provider=\"zai\"} 1.5\n"));
        assert!(text.contains("cli_router_request_duration_seconds_count{provider=\"zai\"} 1\n"));
        assert!(text.contains("cli_router_requests_in_flight 0\n"));
        assert!(text.contains("# TYPE cli_router_requests_total counter\n"));
        assert!(text.contains("# TYPE cli_router_request_duration_seconds histogram\n"));
        assert!(text.contains("# TYPE cli_router_requests_in_flight gauge\n"));
    }

    #[test]
    fn failed_request_without_attribution_uses_requested_model_and_unknown_provider() {
        let (metrics, log) = setup();
        start(&log, "r1", "smart", 0);
        log.fail("r1", 10, "boom", &RequestUsage::default())
            .unwrap();
        let text = metrics.render();
        assert!(text.contains(
            "cli_router_requests_total{provider=\"unknown\",model=\"smart\",status=\"errored\"} 1\n"
        ), "{text}");
    }

    #[test]
    fn in_flight_gauge_tracks_open_requests() {
        let (metrics, log) = setup();
        start(&log, "a", "m", 0);
        start(&log, "b", "m", 0);
        assert_eq!(
            line(&metrics.render(), "cli_router_requests_in_flight "),
            Some("cli_router_requests_in_flight 2")
        );
        log.complete("a", 1, &RequestUsage::default()).unwrap();
        assert_eq!(
            line(&metrics.render(), "cli_router_requests_in_flight "),
            Some("cli_router_requests_in_flight 1")
        );
    }

    #[test]
    fn sweep_prunes_stale_in_flight_entries_and_still_delegates() {
        let (metrics, log) = setup();
        start(&log, "old", "m", 100);
        start(&log, "new", "m", 10_000);
        assert_eq!(log.sweep_stale(5_000).unwrap(), 7);
        assert_eq!(
            line(&metrics.render(), "cli_router_requests_in_flight "),
            Some("cli_router_requests_in_flight 1")
        );
    }

    #[test]
    fn counters_accumulate_across_requests() {
        let (metrics, log) = setup();
        for (id, ms) in [("a", 100), ("b", 400_000)] {
            start(&log, id, "m", 0);
            log.complete(
                id,
                ms,
                &RequestUsage {
                    output_tokens: Some(3),
                    cost_usd: Some(0.5),
                    provider: Some("p".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let text = metrics.render();
        assert!(text.contains(
            "cli_router_requests_total{provider=\"p\",model=\"m\",status=\"completed\"} 2\n"
        ));
        assert!(
            text.contains(
                "cli_router_tokens_total{provider=\"p\",model=\"m\",type=\"output\"} 6\n"
            )
        );
        assert!(text.contains("cli_router_cost_usd_total{provider=\"p\",model=\"m\"} 1\n"));
        assert!(
            text.contains(
                "cli_router_request_duration_seconds_bucket{provider=\"p\",le=\"0.5\"} 1\n"
            )
        );
        assert!(
            text.contains(
                "cli_router_request_duration_seconds_bucket{provider=\"p\",le=\"300\"} 1\n"
            )
        );
        assert!(
            text.contains(
                "cli_router_request_duration_seconds_bucket{provider=\"p\",le=\"600\"} 2\n"
            )
        );
    }

    #[test]
    fn label_values_are_escaped() {
        let (metrics, log) = setup();
        start(&log, "r", "we\"ird\\model\nx", 0);
        log.complete("r", 1, &RequestUsage::default()).unwrap();
        assert!(metrics.render().contains(r#"model="we\"ird\\model\nx""#));
    }

    #[test]
    fn finish_without_start_is_ignored_for_duration_but_counted() {
        let (metrics, log) = setup();
        log.complete("ghost", 1, &RequestUsage::default()).unwrap();
        let text = metrics.render();
        assert!(text.contains(
            "cli_router_requests_total{provider=\"unknown\",model=\"unknown\",status=\"completed\"} 1\n"
        ), "{text}");
        assert!(!text.contains("cli_router_request_duration_seconds_count"));
    }
}
