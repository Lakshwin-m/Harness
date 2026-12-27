use std::fmt;

use serde_json::Value;

const MIN_SECRET_LEN: usize = 8;

#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Vec<String>,
}

impl Redactor {
    pub fn new<I, S>(secrets: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut secrets: Vec<String> = secrets
            .into_iter()
            .map(|secret| secret.as_ref().trim().to_string())
            .filter(|secret| secret.len() >= MIN_SECRET_LEN)
            .collect();
        secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        secrets.dedup();
        Self { secrets }
    }

    pub fn redact(&self, text: &str) -> String {
        if self.secrets.is_empty() || text.is_empty() {
            return text.to_string();
        }
        let mut output = text.to_string();
        for secret in &self.secrets {
            if output.contains(secret) {
                output = output.replace(secret, "[REDACTED]");
            }
        }
        output
    }

    pub fn redact_value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.redact(text),
            Value::Array(items) => {
                for item in items {
                    self.redact_value(item);
                }
            }
            Value::Object(map) => {
                let entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
                for (key, mut item) in entries {
                    self.redact_value(&mut item);
                    map.insert(self.redact(&key), item);
                }
            }
            _ => {}
        }
    }
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("secrets", &self.secrets.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_longer_secret_first() {
        let redactor = Redactor::new(["secret-value", "secret-value-extended"]);
        assert_eq!(
            redactor.redact("a secret-value-extended b secret-value"),
            "a [REDACTED] b [REDACTED]"
        );
    }

    #[test]
    fn ignores_short_values() {
        let redactor = Redactor::new(["short"]);
        assert_eq!(redactor.redact("short"), "short");
    }

    #[test]
    fn redacts_nested_json_strings_and_keys() {
        let redactor = Redactor::new(["sk-or-v1-1234567890"]);
        let mut value = json!({
            "key": "sk-or-v1-1234567890",
            "nested": ["prefix sk-or-v1-1234567890 suffix", 7],
            "sk-or-v1-1234567890": true
        });
        redactor.redact_value(&mut value);
        let encoded = value.to_string();
        assert!(!encoded.contains("sk-or-v1-1234567890"));
        assert!(encoded.contains("[REDACTED]"));
    }

    #[test]
    fn debug_does_not_print_secrets() {
        let redactor = Redactor::new(["sk-or-v1-1234567890"]);
        assert!(!format!("{redactor:?}").contains("sk-or-v1-1234567890"));
    }
}
