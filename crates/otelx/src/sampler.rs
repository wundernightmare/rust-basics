use opentelemetry::trace::{
    Link, SpanContext, SpanId, SpanKind, TraceContextExt as _, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{Context, KeyValue};
use opentelemetry_sdk::trace::{Sampler, SamplingDecision, SamplingResult, ShouldSample};

#[derive(Clone, Debug)]
pub(crate) struct EdgeSampler {
    root: Sampler,
    parent: Sampler,
    redraw: bool,
}

impl EdgeSampler {
    pub fn new(ratio: f64, redraw: bool) -> Self {
        let root = Sampler::TraceIdRatioBased(ratio);
        Self {
            parent: Sampler::ParentBased(Box::new(root.clone())),
            root,
            redraw,
        }
    }
}

impl ShouldSample for EdgeSampler {
    fn should_sample(
        &self,
        parent_context: Option<&Context>,
        trace_id: TraceId,
        name: &str,
        span_kind: &SpanKind,
        attributes: &[KeyValue],
        links: &[Link],
    ) -> SamplingResult {
        let parent = parent_context.map(|context| context.span().span_context().clone());
        let remote = parent
            .as_ref()
            .is_some_and(|parent| parent.is_valid() && parent.is_remote() && self.redraw);
        if !remote {
            return self.parent.should_sample(
                parent_context,
                trace_id,
                name,
                span_kind,
                attributes,
                links,
            );
        }
        let parent = parent.expect("remote parent exists");
        if parent.trace_state().get("dbg") == Some("1") {
            return SamplingResult {
                decision: SamplingDecision::RecordAndSample,
                attributes: Vec::new(),
                trace_state: TraceState::default()
                    .insert("dbg", "1")
                    .expect("valid debug trace state"),
            };
        }
        let mut result =
            self.root
                .should_sample(None, random_trace_id(), name, span_kind, attributes, links);
        result.trace_state = TraceState::default();
        result
    }
}

/// Apply the locally authenticated debug decision before creating a server span.
/// A debug mark from an untrusted caller is discarded, even if sampling is trusted.
pub fn prepare_parent(
    context: Context,
    debug: bool,
    trust_remote_debug: bool,
    redraw: bool,
) -> Context {
    let span = context.span().span_context().clone();
    if !span.is_valid() {
        return if debug {
            let trace_id = random_trace_id();
            let id = uuid::Uuid::new_v4();
            let mut span_id = [0_u8; 8];
            span_id.copy_from_slice(&id.as_bytes()[..8]);
            let span_id = SpanId::from_bytes(span_id);
            context.with_remote_span_context(SpanContext::new(
                trace_id,
                span_id,
                TraceFlags::SAMPLED,
                true,
                debug_state(),
            ))
        } else {
            context
        };
    }
    if !span.is_remote() {
        return context;
    }
    if debug || (trust_remote_debug && span.trace_state().get("dbg") == Some("1")) {
        return context.with_remote_span_context(SpanContext::new(
            span.trace_id(),
            span.span_id(),
            TraceFlags::SAMPLED,
            true,
            debug_state(),
        ));
    }
    if redraw || span.trace_state().get("dbg").is_some() {
        return context.with_remote_span_context(SpanContext::new(
            span.trace_id(),
            span.span_id(),
            if redraw {
                TraceFlags::default()
            } else {
                span.trace_flags()
            },
            true,
            TraceState::default(),
        ));
    }
    context
}

fn debug_state() -> TraceState {
    TraceState::default()
        .insert("dbg", "1")
        .expect("valid debug trace state")
}

fn random_trace_id() -> TraceId {
    TraceId::from_bytes(uuid::Uuid::new_v4().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(flags: TraceFlags, state: TraceState) -> Context {
        Context::new().with_remote_span_context(SpanContext::new(
            TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").expect("trace ID"),
            SpanId::from_hex("0102030405060708").expect("span ID"),
            flags,
            true,
            state,
        ))
    }

    fn sample(sampler: &EdgeSampler, parent: &Context) -> SamplingResult {
        sampler.should_sample(
            Some(parent),
            TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").expect("trace ID"),
            "GET /tasks/{id}",
            &SpanKind::Server,
            &[],
            &[],
        )
    }

    #[test]
    fn untrusted_parent_gets_local_decision_and_loses_state() {
        let sampler = EdgeSampler::new(0.0, true);
        let result = sample(
            &sampler,
            &remote(TraceFlags::SAMPLED, TraceState::default()),
        );
        assert_eq!(result.decision, SamplingDecision::Drop);
        assert_eq!(result.trace_state, TraceState::default());
        let sampler = EdgeSampler::new(1.0, true);
        assert_eq!(
            sample(
                &sampler,
                &remote(TraceFlags::default(), TraceState::default())
            )
            .decision,
            SamplingDecision::RecordAndSample
        );
    }

    #[test]
    fn trusted_local_parent_decision_is_preserved() {
        let sampler = EdgeSampler::new(0.0, true);
        let parent = Context::new().with_remote_span_context(SpanContext::new(
            TraceId::from_hex("0102030405060708090a0b0c0d0e0f10").expect("trace ID"),
            SpanId::from_hex("0102030405060708").expect("span ID"),
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        ));
        assert_eq!(
            sample(&sampler, &parent).decision,
            SamplingDecision::RecordAndSample
        );
    }

    #[test]
    fn debug_is_explicit_and_not_inherited_from_untrusted_state() {
        let debug_parent = remote(TraceFlags::default(), debug_state());
        let prepared = prepare_parent(debug_parent.clone(), false, false, true);
        assert_eq!(
            prepared.span().span_context().trace_state(),
            &TraceState::default()
        );
        assert!(!prepared.span().span_context().is_sampled());
        assert!(prepare_parent(debug_parent, false, true, true)
            .span()
            .span_context()
            .is_sampled());
        let root = prepare_parent(Context::new(), true, false, true);
        assert!(root.span().span_context().is_sampled());
        assert_eq!(
            sample(&EdgeSampler::new(0.0, true), &root).decision,
            SamplingDecision::RecordAndSample
        );
    }
}
