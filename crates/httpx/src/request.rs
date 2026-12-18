use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::{Config, Problem};

#[derive(Clone, Debug)]
pub struct RequestId(pub String);

#[derive(Clone, Copy, Debug)]
pub struct RequestBudget {
    deadline: Instant,
}

impl RequestBudget {
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    pub fn is_expired(&self) -> bool {
        self.remaining().is_zero()
    }

    pub fn remaining_millis(&self) -> u64 {
        u64::try_from(self.remaining().as_millis()).unwrap_or(u64::MAX)
    }

    fn deadline(&self) -> tokio::time::Instant {
        self.deadline.into()
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DebugTrace(pub bool);

pub(crate) async fn request_context(
    State(config): State<Arc<Config>>,
    mut req: Request,
    next: Next,
) -> Response {
    let id = request_id(req.headers());
    let debug = req
        .headers()
        .get("x-debug-trace")
        .and_then(|value| value.to_str().ok())
        .zip(config.debug_trace_token.as_deref())
        .is_some_and(|(provided, expected)| tokens_equal(provided, expected));
    req.extensions_mut().insert(RequestId(id.clone()));
    req.extensions_mut().insert(DebugTrace(debug));

    let budget = match budget(req.headers(), &config) {
        Ok(budget) => budget,
        Err(detail) => {
            let mut response = Problem::new(StatusCode::BAD_REQUEST, detail).into_response();
            set_request_id(&mut response, &id);
            return response;
        }
    };
    let mut response = if let Some(budget) = budget {
        req.extensions_mut().insert(budget);
        match tokio::time::timeout_at(budget.deadline(), next.run(req)).await {
            Ok(response) => response,
            Err(_) => Problem::new(StatusCode::GATEWAY_TIMEOUT, "request budget exhausted")
                .into_response(),
        }
    } else {
        next.run(req).await
    };
    set_request_id(&mut response, &id);
    response
}

fn request_id(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|value| value.to_str().ok())
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 200
                && value.bytes().all(|byte| byte.is_ascii_graphic())
        })
        .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned)
}

fn budget(headers: &HeaderMap, config: &Config) -> Result<Option<RequestBudget>, String> {
    let configured = config.request_timeout_ms;
    let requested = headers
        .get("x-request-timeout-ms")
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|timeout| *timeout >= config.request_timeout_min_ms)
                .ok_or_else(|| {
                    format!(
                        "x-request-timeout-ms must be an integer of at least {} ms",
                        config.request_timeout_min_ms
                    )
                })
        })
        .transpose()?;
    let timeout = requested.map_or(configured, |requested| requested.min(configured));
    if timeout == 0 {
        return Ok(None);
    }
    Ok(Some(RequestBudget {
        deadline: Instant::now() + Duration::from_millis(timeout),
    }))
}

fn set_request_id(response: &mut Response, id: &str) {
    if let Ok(value) = HeaderValue::from_str(id) {
        response.headers_mut().insert("x-request-id", value);
    }
}

pub(crate) fn tokens_equal(provided: &str, expected: &str) -> bool {
    let provided = provided.as_bytes();
    let expected = expected.as_bytes();
    let mut different = provided.len() ^ expected.len();
    for index in 0..provided.len().max(expected.len()) {
        let left = provided.get(index).copied().unwrap_or_default();
        let right = expected.get(index).copied().unwrap_or_default();
        different |= usize::from(left ^ right);
    }
    different == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_can_only_shorten_the_deadline() {
        let mut headers = HeaderMap::new();
        headers.insert("x-request-timeout-ms", HeaderValue::from_static("1"));
        let config = Config {
            request_timeout_ms: 5_000,
            request_timeout_min_ms: 100,
            ..Config::default()
        };
        assert!(budget(&headers, &config).is_err());
        headers.insert("x-request-timeout-ms", HeaderValue::from_static("500"));
        assert!(
            budget(&headers, &config)
                .expect("budget")
                .expect("deadline")
                .remaining()
                <= Duration::from_millis(500)
        );
        headers.insert("x-request-timeout-ms", HeaderValue::from_static("9000"));
        assert!(
            budget(&headers, &config)
                .expect("budget")
                .expect("deadline")
                .remaining()
                <= Duration::from_millis(5_000)
        );
    }

    #[test]
    fn token_comparison_covers_lengths_and_empty_values() {
        assert!(tokens_equal("same", "same"));
        assert!(!tokens_equal("same", "sam"));
        assert!(!tokens_equal("", "not-empty"));
    }
}
