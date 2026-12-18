//! Export SDK and HTTP server spans through OTLP/gRPC and read them back from `VictoriaTraces`.

use std::time::Duration;
use tokio::sync::Mutex;

static TELEMETRY_TEST_LOCK: Mutex<()> = Mutex::const_new(());

async fn start_store() -> Option<(Option<ContainerAsync<GenericImage>>, String, String)> {
    if let (Ok(endpoint), Ok(query)) = (
        std::env::var("OTELX_TEST_OTLP_GRPC"),
        std::env::var("OTELX_TEST_QUERY_URL"),
    ) {
        return Some((None, endpoint, query));
    }

    let container = GenericImage::new("victoriametrics/victoria-traces", "v0.13.0")
        .with_exposed_port(4317.tcp())
        .with_exposed_port(10428.tcp())
        .with_cmd([
            "-otlpGRPCListenAddr=:4317",
            "-insert.indexFlushInterval=1s",
            "-search.latencyOffset=1s",
        ])
        .with_health_check(
            Healthcheck::cmd([
                "/victoria-traces-prod",
                "-healthcheck",
                "-httpListenAddr=:10428",
            ])
            .with_interval(Duration::from_secs(1))
            .with_timeout(Duration::from_secs(2))
            .with_retries(20),
        )
        .start()
        .await;
    let container = match container {
        Ok(c) => c,
        Err(e) if std::env::var_os("CI").is_some() => {
            panic!("victoria-traces did not start on a healthy container runtime: {e}")
        }
        Err(e) => {
            eprintln!("skipping victoria-traces integration test (docker unavailable?): {e}");
            return None;
        }
    };
    let grpc = container.get_host_port_ipv4(4317).await.expect("OTLP port");
    let query = container
        .get_host_port_ipv4(10428)
        .await
        .expect("query port");
    Some((
        Some(container),
        format!("http://127.0.0.1:{grpc}"),
        format!("http://127.0.0.1:{query}/select/jaeger"),
    ))
}

use testcontainers::core::{Healthcheck, IntoContainerPort};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

#[tokio::test(flavor = "multi_thread")]
async fn exports_sdk_and_http_server_spans() {
    let _lock = TELEMETRY_TEST_LOCK.lock().await;
    let Some((_container, endpoint, query)) = start_store().await else {
        return;
    };
    let service = "otelx-integration";
    tokio::time::sleep(Duration::from_millis(250)).await;
    let cfg = otelx::Config {
        otel_enabled: true,
        otel_service_name: service.to_owned(),
        otel_endpoint: endpoint,
        ..Default::default()
    };
    let guard = otelx::init(&cfg, &logx::Config::default()).expect("init telemetry");
    tracing::info_span!("otelx-export").in_scope(|| {});

    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("free port");
    let addr = listener.local_addr().expect("local addr");
    drop(listener);
    let server = httpx::Server::new(httpx::Config {
        addr: addr.to_string(),
        shutdown_timeout_secs: 1,
        log_level: "info".to_owned(),
        log_format: "json".to_owned(),
        admin_addr: "127.0.0.1:0".to_owned(),
        ..httpx::Config::default()
    })
    .with_routes(axum::Router::new().route("/ping", axum::routing::get(|| async { "pong" })));
    let running = tokio::spawn(server.run());

    let client = reqwest::Client::new();
    let status = client
        .get(format!("http://{addr}/ping"))
        .send()
        .await
        .expect("request")
        .status();
    assert_eq!(status, reqwest::StatusCode::OK);
    running.abort();
    drop(guard);

    let mut services = String::new();
    for _ in 0..30 {
        services = client
            .get(format!("{query}/api/services"))
            .send()
            .await
            .expect("query services")
            .text()
            .await
            .expect("services body");
        if services.contains(service) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(services.contains(service), "service not stored: {services}");

    let traces = client
        .get(format!("{query}/api/traces?service={service}"))
        .send()
        .await
        .expect("query traces")
        .text()
        .await
        .expect("traces body");
    assert!(traces.contains("otelx-export"), "{traces}");
    assert!(traces.contains("http.request"), "{traces}");
    assert!(traces.contains("http.request.method"), "{traces}");
    assert!(traces.contains("http.route"), "{traces}");
    assert!(traces.contains("/ping"), "{traces}");
}
