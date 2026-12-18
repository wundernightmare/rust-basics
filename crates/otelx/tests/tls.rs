use std::time::Duration;

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_server::{
    TraceService, TraceServiceServer,
};
use opentelemetry_proto::tonic::collector::trace::v1::{
    ExportTraceServiceRequest, ExportTraceServiceResponse,
};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, Server, ServerTlsConfig};
use tonic::{Request, Response, Status};

struct Collector {
    received: tokio::sync::mpsc::UnboundedSender<ExportTraceServiceRequest>,
}

#[tonic::async_trait]
impl TraceService for Collector {
    async fn export(
        &self,
        request: Request<ExportTraceServiceRequest>,
    ) -> Result<Response<ExportTraceServiceResponse>, Status> {
        self.received
            .send(request.into_inner())
            .map_err(|error| Status::internal(error.to_string()))?;
        Ok(Response::new(ExportTraceServiceResponse::default()))
    }
}

struct TestPki {
    ca: String,
    server_cert: String,
    server_key: String,
    client_cert: String,
    client_key: String,
}

impl TestPki {
    fn new() -> Self {
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).expect("CA params");
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = CertifiedIssuer::self_signed(ca_params, KeyPair::generate().expect("CA key"))
            .expect("CA certificate");
        let server_key = KeyPair::generate().expect("server key");
        let server_cert = CertificateParams::new(vec!["localhost".to_owned()])
            .expect("server params")
            .signed_by(&server_key, &ca)
            .expect("server certificate");
        let client_key = KeyPair::generate().expect("client key");
        let client_cert = CertificateParams::new(vec!["otlp-client".to_owned()])
            .expect("client params")
            .signed_by(&client_key, &ca)
            .expect("client certificate");
        Self {
            ca: ca.pem(),
            server_cert: server_cert.pem(),
            server_key: server_key.serialize_pem(),
            client_cert: client_cert.pem(),
            client_key: client_key.serialize_pem(),
        }
    }

    fn write(directory: &std::path::Path, name: &str, contents: &str) -> String {
        let path = directory.join(name);
        std::fs::write(&path, contents).expect("test certificate");
        path.to_string_lossy().into_owned()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn exports_over_tls_and_mtls_and_requires_client_identity() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let pki = TestPki::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind OTLP server");
    let port = listener.local_addr().expect("server addr").port();
    let (received, mut requests) = tokio::sync::mpsc::unbounded_channel();
    let tls = ServerTlsConfig::new()
        .identity(Identity::from_pem(&pki.server_cert, &pki.server_key))
        .client_ca_root(Certificate::from_pem(&pki.ca));
    let running = tokio::spawn(
        Server::builder()
            .tls_config(tls)
            .expect("server TLS")
            .add_service(TraceServiceServer::new(Collector { received }))
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );

    let files = tempfile::tempdir().expect("certificate directory");
    let ca = TestPki::write(files.path(), "ca.pem", &pki.ca);
    let client_cert = TestPki::write(files.path(), "client.pem", &pki.client_cert);
    let client_key = TestPki::write(files.path(), "client-key.pem", &pki.client_key);
    let config = otelx::Config {
        otel_enabled: true,
        otel_service_name: "otlp-mtls-contract".to_owned(),
        otel_environment: "test".to_owned(),
        otel_endpoint: format!("https://localhost:{port}"),
        otel_exporter_otlp_ca_file: Some(ca),
        otel_exporter_otlp_client_cert_file: Some(client_cert),
        otel_exporter_otlp_client_key_file: Some(client_key),
        otel_batch_delay_ms: 10,
        otel_export_timeout_secs: 2,
        ..otelx::Config::default()
    };
    let guard = otelx::init(&config, &logx::Config::default()).expect("mTLS telemetry");
    tracing::info_span!("otlp-mtls-export").in_scope(|| {});
    tokio::task::spawn_blocking(move || drop(guard))
        .await
        .expect("flush worker");

    let request = tokio::time::timeout(Duration::from_secs(10), requests.recv())
        .await
        .expect("OTLP request timeout")
        .expect("OTLP request");
    let spans = request
        .resource_spans
        .iter()
        .flat_map(|resource| &resource.scope_spans)
        .flat_map(|scope| &scope.spans)
        .collect::<Vec<_>>();
    assert!(spans.iter().any(|span| span.name == "otlp-mtls-export"));
    let service = request.resource_spans[0]
        .resource
        .as_ref()
        .expect("resource")
        .attributes
        .iter()
        .find(|attribute| attribute.key == "service.name")
        .expect("service.name");
    assert_eq!(
        service
            .value
            .as_ref()
            .and_then(|value| value.value.as_ref()),
        Some(
            &opentelemetry_proto::tonic::common::v1::any_value::Value::StringValue(
                "otlp-mtls-contract".to_owned()
            )
        )
    );

    let unauthenticated = Endpoint::from_shared(format!("https://localhost:{port}"))
        .expect("endpoint")
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(2))
        .tls_config(ClientTlsConfig::new().ca_certificate(Certificate::from_pem(pki.ca)))
        .expect("client TLS")
        .connect()
        .await;
    if let Ok(channel) = unauthenticated {
        let rejected = opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient::new(channel)
            .export(ExportTraceServiceRequest::default())
            .await;
        assert!(
            rejected.is_err(),
            "mTLS accepted an export without a client certificate"
        );
    }
    running.abort();
    let _ = running.await;
}
