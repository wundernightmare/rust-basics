use std::collections::HashSet;

use regex::Regex;
use serde_json::Value;
use std::hash::BuildHasher;
use std::sync::LazyLock;

pub const REDACTED: &str = "[redacted]";
pub const TRUNCATED: &str = "[truncated]";

static SECRET_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(password|passwd|pwd|secret|token|api[_-]?key|private[_.-]?key|credential|dsn|auth|cert|key[_.-]?pem|keystore|passphrase|cookie|extra[_-]?properties)")
        .expect("valid secret-key pattern")
});
static URL_USERINFO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)([a-z][a-z0-9+.-]*://[^\s:@/?#]*):([^\s/?#]*)@")
        .expect("valid URL-userinfo pattern")
});
static SECRET_PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)((?:^|[?&])[^=&#\s]*(?:password|passwd|pwd|secret|token|api[_-]?key|private[_-]?key|credential|sslkey|auth))=([^&#\s]*)")
        .expect("valid secret-query pattern")
});
static DSN_PAIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(password|passwd|pwd|sslpassword)=('(?:[^'\\]|\\.)*'|[^\s&;]+)")
        .expect("valid DSN-password pattern")
});

pub fn is_secret_key(key: &str) -> bool {
    SECRET_KEY.is_match(key)
}

pub fn redact_text(text: &str) -> String {
    let masked = URL_USERINFO.replace_all(text, "$1:xxxxx@");
    let masked = DSN_PAIR.replace_all(&masked, "$1=[redacted]");
    SECRET_PARAM
        .replace_all(&masked, "$1=[redacted]")
        .into_owned()
}

pub fn redact<S: BuildHasher>(value: &Value, extra_keys: &HashSet<String, S>) -> Value {
    walk(value, extra_keys, false, false, 0)
}

pub(crate) fn redact_named(key: &str, value: &Value, extra_keys: &HashSet<String>) -> Value {
    walk(
        value,
        extra_keys,
        is_secret_key(key),
        extra_keys.contains(&key.to_lowercase()),
        0,
    )
}

fn walk<S: BuildHasher>(
    value: &Value,
    extra_keys: &HashSet<String, S>,
    secret: bool,
    listed: bool,
    depth: usize,
) -> Value {
    if listed {
        return match value {
            Value::String(text) if text.is_empty() => Value::String(String::new()),
            Value::Number(number) if number.as_f64() == Some(0.0) => value.clone(),
            Value::Bool(false) | Value::Null => value.clone(),
            _ => Value::String(REDACTED.to_owned()),
        };
    }

    match value {
        Value::String(text) if secret && !text.is_empty() => Value::String(REDACTED.to_owned()),
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(values) if depth < 8 => Value::Array(
            values
                .iter()
                .map(|value| walk(value, extra_keys, secret, false, depth + 1))
                .collect(),
        ),
        Value::Object(values) if depth < 8 => Value::Object(
            values
                .iter()
                .map(|(key, value)| {
                    let lower = key.to_lowercase();
                    let listed = extra_keys.contains(&lower);
                    let masked = walk(
                        value,
                        extra_keys,
                        secret || is_secret_key(key),
                        listed,
                        depth + 1,
                    );
                    (key.clone(), masked)
                })
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::String(TRUNCATED.to_owned()),
        _ => value.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn masks_nested_objects_and_credentials_in_strings() {
        let extra = HashSet::from(["email".to_owned()]);
        let masked = redact(
            &json!({
                "credentials": {"user": "alice", "password": "secret", "retries": 3},
                "upstream": "postgres://alice:secret@db/tasks?sslmode=require&token=abc",
                "email": "alice@example.com",
                "headers": [{"authorization": "Bearer abc", "x-request-id": "r1"}],
                "empty": "",
            }),
            &extra,
        );
        assert_eq!(masked["credentials"]["user"], REDACTED);
        assert_eq!(masked["credentials"]["password"], REDACTED);
        assert_eq!(masked["credentials"]["retries"], 3);
        assert_eq!(masked["email"], REDACTED);
        assert_eq!(masked["headers"][0]["authorization"], REDACTED);
        assert_eq!(masked["headers"][0]["x-request-id"], "r1");
        assert_eq!(
            masked["upstream"],
            "postgres://alice:xxxxx@db/tasks?sslmode=require&token=[redacted]"
        );
        assert_eq!(masked["empty"], "");
        assert!(!masked.to_string().contains("alice@example.com"));
    }

    #[test]
    fn limits_recursive_depth_instead_of_passing_values_through() {
        let mut value = json!({"secret": "too-deep"});
        for _ in 0..10 {
            value = json!({"nested": value});
        }
        assert!(redact(&value, &HashSet::new())
            .to_string()
            .contains(TRUNCATED));
        assert!(!redact(&value, &HashSet::new())
            .to_string()
            .contains("too-deep"));
    }
}
