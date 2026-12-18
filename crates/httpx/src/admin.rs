use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Extension, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, put};
use axum::Router;
use serde::Deserialize;
use serde_json::json;

use crate::request::tokens_equal;
use crate::{Config, Health, Metrics, Problem};

pub(crate) fn router(metrics: Metrics, health: Health, config: Arc<Config>) -> Router {
    let operations = Router::new()
        .route("/healthz", get(live))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics_handler))
        .layer(Extension(metrics))
        .layer(Extension(health));
    let admin = Router::new()
        .route("/admin/log-level", get(log_level))
        .route("/admin/log-level", put(set_log_level))
        .route("/admin/log-level", delete(reset_log_level))
        .route_layer(middleware::from_fn_with_state(config, authorize));
    operations.merge(admin)
}

async fn live() -> impl IntoResponse {
    Json(json!({ "status": "ok" }))
}

async fn ready(Extension(health): Extension<Health>) -> Response {
    if !health.is_ready() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "not_ready" })),
        )
            .into_response();
    }
    let snapshot = health.snapshot();
    let (status, label) = match (snapshot.ok, snapshot.degraded) {
        (true, false) => (StatusCode::OK, "ready"),
        (true, true) => (StatusCode::OK, "degraded"),
        (false, _) => (StatusCode::SERVICE_UNAVAILABLE, "degraded"),
    };
    (
        status,
        Json(json!({ "status": label, "checks": snapshot.checks })),
    )
        .into_response()
}

async fn metrics_handler(Extension(metrics): Extension<Metrics>) -> impl IntoResponse {
    metrics.render()
}

async fn authorize(State(config): State<Arc<Config>>, req: Request, next: Next) -> Response {
    if config.admin_insecure {
        return next.run(req).await;
    }
    let authorized = config.admin_token.as_deref().is_some_and(|expected| {
        req.headers()
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|provided| tokens_equal(provided, expected))
    });
    if authorized {
        next.run(req).await
    } else {
        Problem::new(
            StatusCode::UNAUTHORIZED,
            "a valid admin bearer token is required",
        )
        .into_response()
    }
}

async fn log_level() -> Response {
    match logx::LogControl::current() {
        Some(control) => Json(control.snapshot()).into_response(),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[derive(Deserialize)]
struct LevelChange {
    level: String,
    ttl_ms: Option<u64>,
}

async fn set_log_level(Json(change): Json<LevelChange>) -> Response {
    let Some(control) = logx::LogControl::current() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(level) = logx::LogLevel::parse(&change.level) else {
        return Problem::new(
            StatusCode::BAD_REQUEST,
            "level must be trace, debug, info, warn or error",
        )
        .into_response();
    };
    control.set_level(level, change.ttl_ms.map(Duration::from_millis));
    Json(control.snapshot()).into_response()
}

async fn reset_log_level() -> Response {
    match logx::LogControl::current() {
        Some(control) => {
            control.reset_level();
            Json(control.snapshot()).into_response()
        }
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
