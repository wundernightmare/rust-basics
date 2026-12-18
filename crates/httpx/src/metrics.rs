use prometheus::{
    Encoder, HistogramOpts, HistogramVec, IntCounterVec, IntGauge, Opts, Registry, TextEncoder,
};

/// A private registry shared by the server's HTTP and log-sampling metrics.
/// Cloning shares its collectors; each server has its own HTTP series.
#[derive(Clone)]
pub struct Metrics {
    pub registry: Registry,
    req_total: IntCounterVec,
    req_duration: HistogramVec,
    in_flight: IntGauge,
}

impl Metrics {
    /// # Panics
    /// Panics only for an invalid built-in metric descriptor or a conflicting
    /// application collector registered under a built-in name.
    pub fn new() -> Self {
        let registry = Registry::new();
        let req_total = IntCounterVec::new(
            Opts::new(
                "http_requests_total",
                "HTTP requests handled, by method, route template and status.",
            ),
            &["method", "route", "status"],
        )
        .expect("valid counter opts");
        let req_duration = HistogramVec::new(
            HistogramOpts::new(
                "http_request_duration_seconds",
                "HTTP request latency in seconds, by method and route template.",
            )
            .buckets(vec![
                0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
            ]),
            &["method", "route"],
        )
        .expect("valid histogram opts");
        let in_flight = IntGauge::new(
            "http_requests_in_flight",
            "HTTP requests currently being handled.",
        )
        .expect("valid in-flight gauge");

        // Keep metric families visible before the first request without observing one.
        req_total
            .with_label_values(&["GET", "unmatched", "404"])
            .reset();
        let _ = req_duration.with_label_values(&["GET", "unmatched"]);

        registry
            .register(Box::new(req_total.clone()))
            .expect("register http_requests_total");
        registry
            .register(Box::new(req_duration.clone()))
            .expect("register http_request_duration_seconds");
        registry
            .register(Box::new(in_flight.clone()))
            .expect("register http_requests_in_flight");
        if let Some(logs) = logx::LogControl::current() {
            match logs.register_metrics(&registry) {
                Ok(()) | Err(prometheus::Error::AlreadyReg) => {}
                Err(error) => panic!("register log_dropped_total: {error}"),
            }
        }

        #[cfg(target_os = "linux")]
        let _ = registry.register(Box::new(
            prometheus::process_collector::ProcessCollector::for_self(),
        ));

        Self {
            registry,
            req_total,
            req_duration,
            in_flight,
        }
    }

    /// Observe one request. Raw URI paths must be replaced with matched route
    /// templates by the caller; method labels are bounded here.
    pub fn record(&self, method: &str, route: &str, status: u16, elapsed_secs: f64) {
        let status = status.to_string();
        self.req_total
            .with_label_values(&[method_label(method), route, &status])
            .inc();
        self.req_duration
            .with_label_values(&[method_label(method), route])
            .observe(elapsed_secs);
    }

    pub(crate) fn request_started(&self) -> InFlightGuard {
        self.in_flight.inc();
        InFlightGuard(self.in_flight.clone())
    }

    /// Render the registry in the Prometheus text exposition format.
    ///
    /// # Panics
    /// Panics if the Prometheus encoder violates its UTF-8/output contract.
    pub fn render(&self) -> String {
        let mut buf = Vec::new();
        TextEncoder::new()
            .encode(&self.registry.gather(), &mut buf)
            .expect("encode metrics");
        String::from_utf8(buf).expect("metrics are valid UTF-8")
    }
}

pub(crate) struct InFlightGuard(IntGauge);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.dec();
    }
}

fn method_label(method: &str) -> &str {
    match method {
        "GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "CONNECT" | "OPTIONS" | "TRACE" | "PATCH" => {
            method
        }
        _ => "_OTHER",
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_methods_and_keeps_status_out_of_latency() {
        let metrics = Metrics::new();
        metrics.record("BREW", "/tasks/{id}", 201, 0.01);
        let text = metrics.render();
        assert!(text.contains(
            r#"http_requests_total{method="_OTHER",route="/tasks/{id}",status="201"} 1"#
        ));
        assert!(text.contains(
            r#"http_request_duration_seconds_count{method="_OTHER",route="/tasks/{id}"} 1"#
        ));
        assert!(!text.lines().any(|line| {
            line.starts_with("http_request_duration_seconds") && line.contains("status=")
        }));
    }
}
