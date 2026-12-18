use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{self, Body};
use axum::http::{Request, StatusCode};
use axum::routing::get;
use axum::Router;
use tower::ServiceExt;

async fn json(response: axum::response::Response) -> serde_json::Value {
    let body = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&body).expect("JSON response")
}

#[tokio::test]
async fn request_budget_returns_504_and_preserves_request_id() {
    let server = httpx::Server::new(httpx::Config {
        request_timeout_ms: 500,
        request_timeout_min_ms: 10,
        ..httpx::Config::default()
    })
    .with_routes(Router::new().route(
        "/slow",
        get(|| async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            "too late"
        }),
    ));
    let response = server
        .router()
        .oneshot(
            Request::get("/slow")
                .header("x-request-id", "budget-request")
                .header("x-request-timeout-ms", "10")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(
        response.headers().get("x-request-id").expect("request ID"),
        "budget-request"
    );
    assert_eq!(json(response).await["status"], 504);
}

#[tokio::test]
async fn readiness_reads_cached_checks() {
    let server = httpx::Server::new(httpx::Config::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let probe = Arc::clone(&calls);
    server.health.register("database", move || {
        probe.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    server.health.set_ready(true);
    assert_eq!(calls.load(Ordering::Relaxed), 2);

    for _ in 0..5 {
        let response = server
            .admin_router()
            .oneshot(
                Request::get("/readyz")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    server.health.run_checks();
    assert_eq!(calls.load(Ordering::Relaxed), 3);
}

#[tokio::test]
async fn admin_requires_a_token_and_changes_level_with_ttl() {
    let buffer = Vec::new();
    let (_layer, control) = logx::layer_with_writer::<tracing_subscriber::Registry, _>(
        &logx::Config::default(),
        move || std::io::Cursor::new(buffer.clone()),
    );
    control.install();
    let server = httpx::Server::new(httpx::Config {
        admin_token: Some("admin-secret".to_owned()),
        ..httpx::Config::default()
    });
    let unauthorized = server
        .admin_router()
        .oneshot(
            Request::get("/admin/log-level")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let changed = server
        .admin_router()
        .oneshot(
            Request::put("/admin/log-level")
                .header("authorization", "Bearer admin-secret")
                .header("content-type", "application/json")
                .body(Body::from(r#"{"level":"debug","ttl_ms":60000}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(changed.status(), StatusCode::OK);
    let state = json(changed).await;
    assert_eq!(state["level"], "debug");
    assert!(state["expires_at_ms"].is_u64());

    let reset = server
        .admin_router()
        .oneshot(
            Request::delete("/admin/log-level")
                .header("authorization", "Bearer admin-secret")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(json(reset).await["level"], "info");
}
