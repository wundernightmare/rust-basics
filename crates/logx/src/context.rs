use opentelemetry::trace::TraceContextExt as _;
use tracing::span::Id;
use tracing::Subscriber;
use tracing_opentelemetry::OpenTelemetrySpanExt as _;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

#[derive(Clone, Debug)]
pub(crate) struct TraceIds {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: bool,
}

pub(crate) struct TraceContextLayer;

impl<S> Layer<S> for TraceContextLayer
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
{
    fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
        let context = tracing::Span::current().context();
        let span = context.span().span_context().clone();
        if !span.is_valid() {
            return;
        }
        if let Some(span_ref) = ctx.span(id) {
            span_ref.extensions_mut().replace(TraceIds {
                trace_id: span.trace_id().to_string(),
                span_id: span.span_id().to_string(),
                sampled: span.is_sampled(),
            });
        }
    }
}
