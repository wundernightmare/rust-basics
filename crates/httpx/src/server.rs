use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::{
    extract::{MatchedPath, Request, State},
    middleware::{self, Next},
    response::Response,
    Router,
};
use tracing::Instrument as _;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;

use crate::request::{request_context, DebugTrace, RequestId};
use crate::{admin, Config, Health, Metrics};

/// Shared API middleware plus a separately bound operations listener.
pub struct Server {
    config: Config,
    routes: Router,
    pub metrics: Metrics,
    pub health: Health,
}

impl Server {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            routes: Router::new(),
            metrics: Metrics::new(),
            health: Health::new(),
        }
    }

    #[must_use]
    pub fn with_routes(mut self, routes: Router) -> Self {
        self.routes = self.routes.merge(routes);
        self
    }

    /// API routes, request budgets, tracing, access logs and request metrics.
    pub fn router(&self) -> Router {
        // Axum fallbacks do not satisfy route_layer's non-empty router requirement.
        let routes = if self.routes.has_routes() {
            self.routes.clone()
        } else {
            Router::new().route(
                "/{*path}",
                axum::routing::any(|| async { axum::http::StatusCode::NOT_FOUND }),
            )
        };
        routes
            .route_layer(middleware::from_fn_with_state(
                self.metrics.clone(),
                track_metrics,
            ))
            .route_layer(middleware::from_fn_with_state(
                self.config.clone(),
                trace_request,
            ))
            .layer(middleware::from_fn_with_state(
                Arc::new(self.config.clone()),
                request_context,
            ))
    }

    /// Health, metrics and authenticated runtime controls for the admin listener.
    pub fn admin_router(&self) -> Router {
        admin::router(
            self.metrics.clone(),
            self.health.clone(),
            Arc::new(self.config.clone()),
        )
    }

    /// Bind both listeners synchronously before opening readiness, then drain
    /// them on SIGINT/SIGTERM. Invalid security configuration fails before bind.
    pub async fn run(self) -> anyhow::Result<()> {
        self.config.validate()?;
        let app = self.router();
        let admin = self.admin_router();
        let addr = parse_addr("API", &self.config.addr)?;
        let admin_addr = parse_addr("admin", &self.config.admin_addr)?;
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let admin_listener = tokio::net::TcpListener::bind(admin_addr).await?;
        tracing::info!(%addr, %admin_addr, "HTTP listeners started");
        self.health.set_ready(true);

        let (shutdown, stopped) = tokio::sync::watch::channel(false);
        self.health.clone().start(
            std::time::Duration::from_millis(self.config.health_check_interval_ms),
            stopped.clone(),
        );
        let health = self.health.clone();
        let signal = tokio::spawn(shutdown_signal(health, shutdown));
        let api =
            axum::serve(listener, app).with_graceful_shutdown(wait_for_shutdown(stopped.clone()));
        let operations =
            axum::serve(admin_listener, admin).with_graceful_shutdown(wait_for_shutdown(stopped));
        let result = tokio::try_join!(async { api.await.map_err(anyhow::Error::from) }, async {
            operations.await.map_err(anyhow::Error::from)
        });
        signal.abort();
        result?;
        tracing::info!("HTTP listeners stopped cleanly");
        Ok(())
    }
}

fn parse_addr(kind: &str, value: &str) -> anyhow::Result<SocketAddr> {
    value
        .parse()
        .map_err(|error| anyhow::anyhow!("invalid {kind} listen addr {value:?}: {error}"))
}

async fn wait_for_shutdown(mut shutdown: tokio::sync::watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        if shutdown.changed().await.is_err() {
            break;
        }
    }
}

struct HeaderExtractor<'a>(&'a axum::http::HeaderMap);

impl opentelemetry::propagation::Extractor for HeaderExtractor<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|value| value.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(axum::http::HeaderName::as_str).collect()
    }
}

async fn trace_request(
    axum::extract::State(config): axum::extract::State<Config>,
    req: Request,
    next: Next,
) -> Response {
    use opentelemetry::trace::TraceContextExt as _;

    let method = req.method().as_str().to_owned();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |path| path.as_str().to_owned());
    let path = req.uri().path().to_owned();
    let request_id = req
        .extensions()
        .get::<RequestId>()
        .map_or_else(String::new, |id| id.0.clone());
    let local_debug = req
        .extensions()
        .get::<DebugTrace>()
        .is_some_and(|debug| debug.0);
    let parent = opentelemetry::global::get_text_map_propagator(|propagator| {
        propagator.extract(&HeaderExtractor(req.headers()))
    });
    let remote_debug = parent
        .span()
        .span_context()
        .trace_state()
        .get("dbg")
        .is_some_and(|value| value == "1");
    let debug = local_debug || (config.debug_trace_trust_remote && remote_debug);
    let span = tracing::info_span!(
        "http.request",
        "otel.kind" = "server",
        "http.request.method" = %method,
        "http.route" = %route,
        "url.path" = %path,
        "http.request.id" = %request_id,
        "http.response.status_code" = tracing::field::Empty,
    );
    let parent = otelx::prepare_parent(
        parent,
        debug,
        config.debug_trace_trust_remote,
        config.otel_traces_redraw_remote_parent,
    );
    if parent.span().span_context().is_valid() {
        let _ = span.set_parent(parent);
    }
    logx::set_request_id(&span, request_id.clone());
    if debug {
        span.set_attribute("debug.trace", true);
        logx::enable_debug(&span);
    }

    let started = Instant::now();
    let response = next.run(req).instrument(span.clone()).await;
    let status = response.status().as_u16();
    span.record("http.response.status_code", status);
    tracing::info!(
        parent: &span,
        request_id,
        method,
        route,
        status,
        duration_ms = started.elapsed().as_secs_f64() * 1_000.0,
        "http.request.complete"
    );
    response
}

async fn track_metrics(State(metrics): State<Metrics>, req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |path| path.as_str().to_owned());
    let method = req.method().as_str().to_owned();
    let started = Instant::now();
    let _in_flight = metrics.request_started();
    let response = next.run(req).await;
    metrics.record(
        &method,
        &route,
        response.status().as_u16(),
        started.elapsed().as_secs_f64(),
    );
    response
}

async fn shutdown_signal(health: Health, shutdown: tokio::sync::watch::Sender<bool>) {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("install ctrl_c handler");
    };
    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    health.set_ready(false);
    tracing::info!("shutdown signal received, draining");
    let _ = shutdown.send(true);
}
