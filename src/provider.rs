use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::time::sleep;

use crate::config::{
    OPENROUTER_FREE_ROUTER, ProviderConfig, ProviderFlavor, openrouter_model_is_free,
};

const VALIDATION_TIMEOUT: Duration = Duration::from_secs(30);
const COMPLETION_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self::text("system", content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::text("user", content)
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::text("assistant", content)
    }

    pub fn assistant_with_tools(content: Option<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".to_string(),
            content,
            tool_calls: Some(tool_calls),
            tool_call_id: None,
            name: None,
        }
    }

    pub fn tool(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
            name: None,
        }
    }

    fn text(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.to_string(),
            content: Some(content.into()),
            tool_calls: None,
            tool_call_id: None,
            name: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub r#type: String,
    pub function: FunctionDefinition,
}

impl ToolDefinition {
    pub fn function(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: Value,
    ) -> Self {
        Self {
            r#type: "function".to_string(),
            function: FunctionDefinition {
                name: name.into(),
                description: description.into(),
                parameters,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FunctionDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_tool_type")]
    pub r#type: String,
    pub function: FunctionCall,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    #[serde(deserialize_with = "deserialize_arguments")]
    pub arguments: String,
}

fn default_tool_type() -> String {
    "function".to_string()
}

fn deserialize_arguments<'de, D>(deserializer: D) -> std::result::Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(match value {
        Value::String(text) => text,
        Value::Null => "{}".to_string(),
        other => serde_json::to_string(&other).unwrap_or_else(|_| "{}".to_string()),
    })
}

#[derive(Clone, Debug, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolDefinition>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Usage {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

impl Usage {
    fn normalized(mut self) -> Self {
        if self.total_tokens == 0 && (self.prompt_tokens > 0 || self.completion_tokens > 0) {
            self.total_tokens = self.prompt_tokens.saturating_add(self.completion_tokens);
        }
        self
    }

    pub fn add(&mut self, other: Self) {
        self.prompt_tokens = self.prompt_tokens.saturating_add(other.prompt_tokens);
        self.completion_tokens = self
            .completion_tokens
            .saturating_add(other.completion_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: Usage,
    pub finish_reason: Option<String>,
}

impl ChatResponse {
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            content: Some(content.into()),
            tool_calls: Vec::new(),
            usage: Usage::default(),
            finish_reason: Some("stop".to_string()),
        }
    }

    pub fn tool_call(id: impl Into<String>, name: impl Into<String>, arguments: Value) -> Self {
        let arguments = match arguments {
            Value::String(text) => text,
            other => serde_json::to_string(&other).unwrap_or_else(|_| "{}".to_string()),
        };
        Self {
            content: None,
            tool_calls: vec![ToolCall {
                id: id.into(),
                r#type: "function".to_string(),
                function: FunctionCall {
                    name: name.into(),
                    arguments,
                },
            }],
            usage: Usage::default(),
            finish_reason: Some("tool_calls".to_string()),
        }
    }

    pub fn with_usage(mut self, usage: Usage) -> Self {
        self.usage = usage;
        self
    }
}

#[derive(Debug, Deserialize)]
struct ApiResponse {
    #[serde(default)]
    choices: Vec<ApiChoice>,
    #[serde(default)]
    usage: Option<ApiUsage>,
    #[serde(default)]
    error: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ApiChoice {
    message: ApiMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiMessage {
    #[serde(default, deserialize_with = "deserialize_content")]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCall>>,
}

#[derive(Debug, Default, Deserialize)]
struct ApiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
}

impl From<ApiUsage> for Usage {
    fn from(value: ApiUsage) -> Self {
        Self {
            prompt_tokens: value.prompt_tokens,
            completion_tokens: value.completion_tokens,
            total_tokens: value.total_tokens,
        }
        .normalized()
    }
}

fn deserialize_content<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(content_from_value(value))
}

fn content_from_value(value: Option<Value>) -> Option<String> {
    match value? {
        Value::Null => None,
        Value::String(text) => Some(text),
        Value::Array(parts) => {
            let mut output = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    output.push_str(text);
                } else if let Some(text) = part.get("content").and_then(Value::as_str) {
                    output.push_str(text);
                }
            }
            (!output.is_empty()).then_some(output)
        }
        other => Some(other.to_string()),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub max_retry_after: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(500),
            max_delay: Duration::from_secs(8),
            max_retry_after: Duration::from_secs(60),
        }
    }
}

#[derive(Default)]
struct StatsInner {
    requests: AtomicU64,
    retries: AtomicU64,
    prompt_tokens: AtomicU64,
    completion_tokens: AtomicU64,
    total_tokens: AtomicU64,
}

#[derive(Clone, Default)]
struct ProviderStats {
    inner: Arc<StatsInner>,
}

impl ProviderStats {
    fn record_attempt(&self, retry: bool) {
        self.inner.requests.fetch_add(1, Ordering::Relaxed);
        if retry {
            self.inner.retries.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn record_usage(&self, usage: Usage) {
        self.inner
            .prompt_tokens
            .fetch_add(usage.prompt_tokens, Ordering::Relaxed);
        self.inner
            .completion_tokens
            .fetch_add(usage.completion_tokens, Ordering::Relaxed);
        self.inner
            .total_tokens
            .fetch_add(usage.total_tokens, Ordering::Relaxed);
    }

    fn snapshot(&self) -> StatsSnapshot {
        StatsSnapshot {
            requests: self.inner.requests.load(Ordering::Relaxed),
            retries: self.inner.retries.load(Ordering::Relaxed),
            prompt_tokens: self.inner.prompt_tokens.load(Ordering::Relaxed),
            completion_tokens: self.inner.completion_tokens.load(Ordering::Relaxed),
            total_tokens: self.inner.total_tokens.load(Ordering::Relaxed),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
pub struct StatsSnapshot {
    pub requests: u64,
    pub retries: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Clone)]
pub struct HttpProvider {
    name: String,
    flavor: ProviderFlavor,
    base_url: String,
    model: String,
    key_env: String,
    api_key: String,
    client: reqwest::Client,
    retry: RetryPolicy,
    stats: ProviderStats,
}

#[derive(Clone, Copy)]
enum AuthMode {
    Bearer,
    GoogleApiKey,
}

impl HttpProvider {
    fn new(
        name: &str,
        config: &ProviderConfig,
        api_key: String,
        retry: RetryPolicy,
    ) -> Result<Self> {
        ensure!(
            !api_key.trim().is_empty(),
            "provider '{name}' API key is empty"
        );
        let flavor = ProviderFlavor::detect(name, &config.base_url);
        if flavor == ProviderFlavor::OpenRouter {
            ensure!(
                openrouter_model_is_free(&config.model),
                "OpenRouter model '{}' for provider '{name}' must end in ':free' or be '{}'",
                config.model,
                OPENROUTER_FREE_ROUTER
            );
        }
        let client = reqwest::Client::builder()
            .user_agent(format!("harness/{}", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(15))
            .timeout(COMPLETION_TIMEOUT)
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            name: name.to_string(),
            flavor,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            model: config.model.clone(),
            key_env: config.key_env.clone(),
            api_key,
            client,
            retry,
            stats: ProviderStats::default(),
        })
    }

    fn completions_url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    fn redact_key(&self, text: &str) -> String {
        if self.api_key.is_empty() {
            text.to_string()
        } else {
            text.replace(&self.api_key, "[REDACTED]")
        }
    }

    fn retry_delay(&self, attempt: u32, retry_after: Option<Duration>) -> Duration {
        if let Some(delay) = retry_after {
            return delay.min(self.retry.max_retry_after);
        }
        let exponent = attempt.min(20);
        self.retry
            .base_delay
            .saturating_mul(1u32 << exponent)
            .min(self.retry.max_delay)
    }

    async fn complete(
        &self,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolDefinition>,
    ) -> Result<ChatResponse> {
        let request = ChatRequest {
            model: self.model.clone(),
            messages,
            tools,
        };
        let mut attempt = 0u32;
        loop {
            self.stats.record_attempt(attempt > 0);
            let sent = self
                .client
                .post(self.completions_url())
                .bearer_auth(&self.api_key)
                .timeout(COMPLETION_TIMEOUT)
                .json(&request)
                .send()
                .await;

            match sent {
                Ok(response) => {
                    let status = response.status();
                    let retry_after = parse_retry_after(response.headers());
                    let body = response.text().await.unwrap_or_default();
                    if status.is_success() {
                        let parsed = self.parse_completion_body(&body).with_context(|| {
                            format!("{} returned an invalid completion", self.name)
                        })?;
                        self.stats.record_usage(parsed.usage);
                        return Ok(parsed);
                    }

                    let message = self.redact_key(&error_message_from_body(&body));
                    if is_retryable_status(status.as_u16()) && attempt < self.retry.max_retries {
                        sleep(self.retry_delay(attempt, retry_after)).await;
                        attempt += 1;
                        continue;
                    }
                    bail!(
                        "{} request failed (HTTP {}): {}",
                        self.name,
                        status.as_u16(),
                        message
                    );
                }
                Err(error) => {
                    let message = self.redact_key(&error.to_string());
                    if attempt < self.retry.max_retries {
                        sleep(self.retry_delay(attempt, None)).await;
                        attempt += 1;
                        continue;
                    }
                    bail!("{} request failed: {}", self.name, message);
                }
            }
        }
    }

    fn parse_completion_body(&self, body: &str) -> Result<ChatResponse> {
        let parsed: ApiResponse = serde_json::from_str(body)?;
        if let Some(error) = parsed.error {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| error.to_string());
            bail!("provider error: {}", self.redact_key(&message));
        }
        let choice = parsed
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("provider returned no choices"))?;
        Ok(ChatResponse {
            content: choice.message.content,
            tool_calls: choice.message.tool_calls.unwrap_or_default(),
            usage: parsed.usage.map(Usage::from).unwrap_or_default(),
            finish_reason: choice.finish_reason,
        })
    }

    async fn validate(&self) -> Result<()> {
        if self.flavor == ProviderFlavor::OpenRouter {
            ensure!(
                openrouter_model_is_free(&self.model),
                "OpenRouter model '{}' must end in ':free' or be '{}'",
                self.model,
                OPENROUTER_FREE_ROUTER
            );
            let url = format!("{}/models", self.base_url);
            let value = self.get_json_retry(&url, AuthMode::Bearer).await?;
            let models = value
                .get("data")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("{} returned an unexpected /models response", self.name))?;
            let found = models
                .iter()
                .find(|entry| entry.get("id").and_then(Value::as_str) == Some(self.model.as_str()));
            let Some(model) = found else {
                bail!(
                    "model '{}' was not found in the {} /models list",
                    self.model,
                    self.name
                );
            };
            if let Some(parameters) = model.get("supported_parameters").and_then(Value::as_array) {
                let supports_tools = parameters
                    .iter()
                    .any(|parameter| parameter.as_str() == Some("tools"));
                ensure!(
                    supports_tools,
                    "model '{}' on {} does not advertise tool calling support",
                    self.model,
                    self.name
                );
            }
            return Ok(());
        }

        if self.flavor == ProviderFlavor::Gemini {
            let native_base = self
                .base_url
                .strip_suffix("/openai")
                .unwrap_or(&self.base_url);
            let wanted_with_prefix = format!("models/{}", self.model);
            let mut page_token: Option<String> = None;
            for _ in 0..10 {
                let url = match &page_token {
                    Some(token) => format!("{native_base}/models?pageSize=1000&pageToken={token}"),
                    None => format!("{native_base}/models?pageSize=1000"),
                };
                let value = self.get_json_retry(&url, AuthMode::GoogleApiKey).await?;
                let models = value
                    .get("models")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        anyhow!("{} returned an unexpected models response", self.name)
                    })?;
                let found = models.iter().any(|entry| {
                    let name = entry
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    name == wanted_with_prefix || name == self.model
                });
                if found {
                    return Ok(());
                }
                page_token = value
                    .get("nextPageToken")
                    .and_then(Value::as_str)
                    .filter(|token| !token.is_empty())
                    .map(str::to_string);
                if page_token.is_none() {
                    break;
                }
            }
            bail!(
                "model '{}' was not found in the {} models list",
                self.model,
                self.name
            );
        }

        let url = format!("{}/models", self.base_url);
        let value = self.get_json_retry(&url, AuthMode::Bearer).await?;
        let models = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("{} returned an unexpected /models response", self.name))?;
        let found = models
            .iter()
            .any(|entry| entry.get("id").and_then(Value::as_str) == Some(self.model.as_str()));
        ensure!(
            found,
            "model '{}' was not found in the {} /models list",
            self.model,
            self.name
        );
        Ok(())
    }

    async fn get_json_retry(&self, url: &str, auth: AuthMode) -> Result<Value> {
        let mut attempt = 0u32;
        loop {
            let mut request = self.client.get(url).timeout(VALIDATION_TIMEOUT);
            request = match auth {
                AuthMode::Bearer => request.bearer_auth(&self.api_key),
                AuthMode::GoogleApiKey => request.header("x-goog-api-key", self.api_key.as_str()),
            };
            match request.send().await {
                Ok(response) => {
                    let status = response.status();
                    let retry_after = parse_retry_after(response.headers());
                    let body = response.text().await.unwrap_or_default();
                    if status.is_success() {
                        return serde_json::from_str(&body)
                            .with_context(|| format!("{} returned invalid JSON", self.name));
                    }
                    if is_retryable_status(status.as_u16()) && attempt < self.retry.max_retries {
                        sleep(self.retry_delay(attempt, retry_after)).await;
                        attempt += 1;
                        continue;
                    }
                    bail!(
                        "{} model validation failed (HTTP {}): {}",
                        self.name,
                        status.as_u16(),
                        self.redact_key(&error_message_from_body(&body))
                    );
                }
                Err(error) => {
                    if attempt < self.retry.max_retries {
                        sleep(self.retry_delay(attempt, None)).await;
                        attempt += 1;
                        continue;
                    }
                    bail!(
                        "{} model validation failed: {}",
                        self.name,
                        self.redact_key(&error.to_string())
                    );
                }
            }
        }
    }
}

#[derive(Clone)]
pub struct FakeProvider {
    inner: Arc<Mutex<FakeInner>>,
    stats: ProviderStats,
}

struct FakeInner {
    responses: VecDeque<std::result::Result<ChatResponse, String>>,
    requests: Vec<ChatRequest>,
}

impl FakeProvider {
    pub fn new<I>(responses: I) -> Self
    where
        I: IntoIterator<Item = ChatResponse>,
    {
        Self {
            inner: Arc::new(Mutex::new(FakeInner {
                responses: responses.into_iter().map(Ok).collect(),
                requests: Vec::new(),
            })),
            stats: ProviderStats::default(),
        }
    }

    pub fn from_results(responses: Vec<std::result::Result<ChatResponse, String>>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(FakeInner {
                responses: responses.into_iter().collect(),
                requests: Vec::new(),
            })),
            stats: ProviderStats::default(),
        }
    }

    pub fn push_response(&self, response: ChatResponse) {
        self.lock().responses.push_back(Ok(response));
    }

    pub fn push_error(&self, message: impl Into<String>) {
        self.lock().responses.push_back(Err(message.into()));
    }

    pub fn requests(&self) -> Vec<ChatRequest> {
        self.lock().requests.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, FakeInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn complete(
        &self,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolDefinition>,
    ) -> Result<ChatResponse> {
        self.stats.record_attempt(false);
        let response = {
            let mut inner = self.lock();
            inner.requests.push(ChatRequest {
                model: "fake-model".to_string(),
                messages,
                tools,
            });
            inner
                .responses
                .pop_front()
                .ok_or_else(|| anyhow!("fake provider ran out of scripted responses"))?
        };
        match response {
            Ok(response) => {
                self.stats.record_usage(response.usage);
                Ok(response)
            }
            Err(message) => bail!("{message}"),
        }
    }
}

#[derive(Clone)]
pub enum Provider {
    Http(HttpProvider),
    Fake(FakeProvider),
}

impl Provider {
    pub fn http(
        name: &str,
        config: &ProviderConfig,
        api_key: String,
        retry: RetryPolicy,
    ) -> Result<Self> {
        Ok(Self::Http(HttpProvider::new(name, config, api_key, retry)?))
    }

    pub fn fake<I>(responses: I) -> Self
    where
        I: IntoIterator<Item = ChatResponse>,
    {
        Self::Fake(FakeProvider::new(responses))
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Http(provider) => &provider.name,
            Self::Fake(_) => "fake",
        }
    }

    pub fn model(&self) -> &str {
        match self {
            Self::Http(provider) => &provider.model,
            Self::Fake(_) => "fake-model",
        }
    }

    pub fn key_env(&self) -> &str {
        match self {
            Self::Http(provider) => &provider.key_env,
            Self::Fake(_) => "",
        }
    }

    pub fn stats(&self) -> StatsSnapshot {
        match self {
            Self::Http(provider) => provider.stats.snapshot(),
            Self::Fake(provider) => provider.stats.snapshot(),
        }
    }

    pub async fn validate(&self) -> Result<()> {
        match self {
            Self::Http(provider) => provider.validate().await,
            Self::Fake(_) => Ok(()),
        }
    }

    pub async fn complete(
        &self,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolDefinition>,
    ) -> Result<ChatResponse> {
        match self {
            Self::Http(provider) => provider.complete(messages, tools).await,
            Self::Fake(provider) => provider.complete(messages, tools),
        }
    }
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds = value.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds))
}

fn error_message_from_body(body: &str) -> String {
    let trimmed = body.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        for pointer in ["/error/message", "/error", "/message"] {
            if let Some(message) = value.pointer(pointer).and_then(Value::as_str) {
                return clip_chars(message, 800);
            }
        }
    }
    if trimmed.is_empty() {
        "empty error response".to_string()
    } else {
        clip_chars(trimmed, 800)
    }
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let suffix = "...[truncated]";
    let keep = max_chars.saturating_sub(suffix.len());
    let mut clipped: String = text.chars().take(keep).collect();
    clipped.push_str(suffix);
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn config(base_url: &str, model: &str) -> ProviderConfig {
        ProviderConfig {
            enabled: true,
            base_url: base_url.to_string(),
            model: model.to_string(),
            key_env: "TEST_PROVIDER_KEY".to_string(),
        }
    }

    fn quick_retry() -> RetryPolicy {
        RetryPolicy {
            max_retries: 2,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
            max_retry_after: Duration::from_millis(5),
        }
    }

    struct MockReply {
        status: u16,
        headers: Vec<(&'static str, &'static str)>,
        body: String,
    }

    impl MockReply {
        fn json(status: u16, body: Value) -> Self {
            Self {
                status,
                headers: Vec::new(),
                body: body.to_string(),
            }
        }
    }

    async fn spawn_sequence(
        replies: Vec<MockReply>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let mut requests = Vec::new();
            for reply in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_start;
                let mut content_length = 0usize;
                loop {
                    let read = socket.read(&mut chunk).await.unwrap();
                    if read == 0 {
                        panic!("client closed before sending a complete request");
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if let Some(position) = find_bytes(&buffer, b"\r\n\r\n") {
                        let header_text = String::from_utf8_lossy(&buffer[..position]).to_string();
                        for line in header_text.lines() {
                            if let Some((name, value)) = line.split_once(':')
                                && name.eq_ignore_ascii_case("content-length")
                            {
                                content_length = value.trim().parse().unwrap_or(0);
                            }
                        }
                        body_start = position + 4;
                        if buffer.len() >= body_start + content_length {
                            break;
                        }
                    }
                }
                let request_text =
                    String::from_utf8_lossy(&buffer[..body_start + content_length]).to_string();
                requests.push(request_text);
                let reason = match reply.status {
                    200 => "OK",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    429 => "Too Many Requests",
                    _ => "Error",
                };
                let mut output = format!(
                    "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                    reply.status,
                    reason,
                    reply.body.len()
                );
                for (name, value) in reply.headers {
                    output.push_str(name);
                    output.push_str(": ");
                    output.push_str(value);
                    output.push_str("\r\n");
                }
                output.push_str("\r\n");
                output.push_str(&reply.body);
                socket.write_all(output.as_bytes()).await.unwrap();
                socket.shutdown().await.ok();
            }
            requests
        });
        (format!("http://{address}"), handle)
    }

    fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn completion_json(content: &str) -> Value {
        json!({
            "choices": [{
                "message": {"role": "assistant", "content": content},
                "finish_reason": "stop"
            }],
            "usage": {"prompt_tokens": 11, "completion_tokens": 7, "total_tokens": 18}
        })
    }

    #[test]
    fn parses_text_and_tool_call_responses() {
        let provider = HttpProvider::new(
            "test",
            &config("https://example.invalid/v1", "test-model"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();

        let response = provider
            .parse_completion_body(
                &json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": null,
                            "tool_calls": [{
                                "id": "call_1",
                                "type": "function",
                                "function": {"name": "read_file", "arguments": {"path": "a.txt"}}
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(response.content, None);
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].function.name, "read_file");
        assert_eq!(
            response.tool_calls[0].function.arguments,
            "{\"path\":\"a.txt\"}"
        );
        assert_eq!(response.usage.total_tokens, 15);

        let response = provider
            .parse_completion_body(&completion_json("hello").to_string())
            .unwrap();
        assert_eq!(response.content.as_deref(), Some("hello"));
        assert_eq!(response.usage.prompt_tokens, 11);
        assert_eq!(response.usage.total_tokens, 18);
    }

    #[test]
    fn parses_array_content_parts() {
        let provider = HttpProvider::new(
            "test",
            &config("https://example.invalid/v1", "test-model"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        let response = provider
            .parse_completion_body(
                &json!({
                    "choices": [{"message": {"role": "assistant", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]}}]
                })
                .to_string(),
            )
            .unwrap();
        assert_eq!(response.content.as_deref(), Some("ab"));
    }

    #[tokio::test]
    async fn retries_429_and_succeeds() {
        let (base_url, server) = spawn_sequence(vec![
            MockReply {
                status: 429,
                headers: vec![("Retry-After", "0")],
                body: json!({"error": {"message": "slow down"}}).to_string(),
            },
            MockReply::json(200, completion_json("recovered")),
        ])
        .await;
        let provider = Provider::http(
            "test",
            &config(&format!("{base_url}/v1"), "test-model"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();

        let response = provider
            .complete(
                vec![
                    ChatMessage::system("system prompt"),
                    ChatMessage::user("hello"),
                ],
                vec![ToolDefinition::function(
                    "read_file",
                    "read a file",
                    json!({"type": "object"}),
                )],
            )
            .await
            .unwrap();
        assert_eq!(response.content.as_deref(), Some("recovered"));
        assert_eq!(provider.stats().requests, 2);
        assert_eq!(provider.stats().retries, 1);
        assert_eq!(provider.stats().total_tokens, 18);

        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer test-secret-123")
        );
        assert!(requests[0].contains("\"model\":\"test-model\""));
        assert!(requests[0].contains("\"name\":\"read_file\""));
        assert!(requests[1].contains("\"role\":\"user\""));
    }

    #[tokio::test]
    async fn does_not_retry_400_and_redacts_key() {
        let (base_url, server) = spawn_sequence(vec![MockReply::json(
            400,
            json!({"error": {"message": "bad request for test-secret-123"}}),
        )])
        .await;
        let provider = Provider::http(
            "test",
            &config(&format!("{base_url}/v1"), "test-model"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        let error = provider
            .complete(vec![ChatMessage::user("hello")], Vec::new())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("HTTP 400"), "{error}");
        assert!(!error.contains("test-secret-123"), "{error}");
        assert!(error.contains("[REDACTED]"), "{error}");
        assert_eq!(provider.stats().requests, 1);
        assert_eq!(server.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn validates_openrouter_model_and_tool_support() {
        let (base_url, server) = spawn_sequence(vec![MockReply::json(
            200,
            json!({
                "data": [
                    {"id": "other:free", "supported_parameters": ["tools"]},
                    {"id": "good-model:free", "supported_parameters": ["tools", "temperature"]}
                ]
            }),
        )])
        .await;
        let provider = Provider::http(
            "openrouter",
            &config(&format!("{base_url}/v1"), "good-model:free"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        provider.validate().await.unwrap();
        let requests = server.await.unwrap();
        assert!(requests[0].starts_with("GET /v1/models "));

        let (base_url, server) = spawn_sequence(vec![MockReply::json(
            200,
            json!({"data": [{"id": "no-tools:free", "supported_parameters": ["temperature"]}]}),
        )])
        .await;
        let provider = Provider::http(
            "openrouter",
            &config(&format!("{base_url}/v1"), "no-tools:free"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        let error = provider.validate().await.unwrap_err().to_string();
        assert!(error.contains("tool calling"), "{error}");
        let _ = server.await;
    }

    #[tokio::test]
    async fn validates_gemini_model_list() {
        let (base_url, server) = spawn_sequence(vec![MockReply::json(
            200,
            json!({"models": [{"name": "models/gemini-test"}]}),
        )])
        .await;
        let provider = Provider::http(
            "gemini",
            &config(&format!("{base_url}/v1beta/openai/"), "gemini-test"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        provider.validate().await.unwrap();
        let requests = server.await.unwrap();
        assert!(
            requests[0].starts_with("GET /v1beta/models?pageSize=1000 "),
            "{}",
            requests[0]
        );
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("x-goog-api-key: test-secret-123")
        );
    }

    #[tokio::test]
    async fn rejects_missing_openrouter_model() {
        let (base_url, server) = spawn_sequence(vec![MockReply::json(
            200,
            json!({"data": [{"id": "other:free", "supported_parameters": ["tools"]}]}),
        )])
        .await;
        let provider = Provider::http(
            "openrouter",
            &config(&format!("{base_url}/v1"), "missing:free"),
            "test-secret-123".to_string(),
            quick_retry(),
        )
        .unwrap();
        let error = provider.validate().await.unwrap_err().to_string();
        assert!(error.contains("not found"), "{error}");
        let _ = server.await;
    }

    #[tokio::test]
    async fn fake_provider_is_scripted() {
        let fake = FakeProvider::new([ChatResponse::text("one").with_usage(Usage {
            prompt_tokens: 3,
            completion_tokens: 2,
            total_tokens: 5,
        })]);
        let provider = Provider::Fake(fake.clone());
        let response = provider
            .complete(vec![ChatMessage::user("hi")], Vec::new())
            .await
            .unwrap();
        assert_eq!(response.content.as_deref(), Some("one"));
        assert_eq!(provider.stats().requests, 1);
        assert_eq!(provider.stats().total_tokens, 5);
        assert_eq!(fake.requests().len(), 1);
        assert_eq!(
            fake.requests()[0].messages[0].content.as_deref(),
            Some("hi")
        );

        let error = provider
            .complete(vec![ChatMessage::user("again")], Vec::new())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("ran out"), "{error}");
    }
}
