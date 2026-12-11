//! Opt-in OpenAI-compatible chat transport shared by application tasks.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::VecDeque, fmt, sync::Mutex, time::Duration};
use tokio::{
    sync::{OnceCell, Semaphore},
    time::Instant,
};

pub const MAX_RESPONSE: usize = 64 * 1024;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub enabled: bool,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub base_url: String,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub model: String,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub send_tag_names: bool,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub api_key: String,
}
impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DjPromptSettings")
            .field("enabled", &self.enabled)
            .field("api_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}
impl Settings {
    pub fn endpoint(&self) -> Result<url::Url, Error> {
        let mut url = url::Url::parse(self.base_url.trim()).map_err(|_| Error::Configuration)?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Configuration);
        }
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if url.scheme() != "https" && !(url.scheme() == "http" && local) {
            return Err(Error::Https);
        }
        if url.host_str().is_none()
            || self.model.trim().is_empty()
            || self.model.len() > 200
            || self.model.chars().any(char::is_control)
        {
            return Err(Error::Configuration);
        }
        let path = format!("{}/chat/completions", url.path().trim_end_matches('/'));
        url.set_path(&path);
        Ok(url)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Disabled,
    Configuration,
    Https,
    Prompt,
    Busy,
    Budget,
    Network,
    Timeout,
    RateLimited,
    Provider,
    Redirect,
    Oversize,
    Invalid,
}

/// The default envelope contains the task instruction, schema and user-entered prompt.
/// Supply a strict wire type and check its domain constraints in the validator.
pub struct SchemaTask {
    pub name: &'static str,
    pub instruction: &'static str,
    pub schema: Value,
}

#[derive(Clone, Copy)]
enum Format {
    JsonObject,
    StrictSchema(&'static str),
}

pub(crate) struct Request<'a> {
    instruction: &'static str,
    schema: Value,
    prompt: &'a str,
    format: Format,
    context: Option<crate::smart_ai::Context>,
}

impl<'a> Request<'a> {
    pub(crate) fn json_object(instruction: &'static str, schema: Value, prompt: &'a str) -> Self {
        Self {
            instruction,
            schema,
            prompt,
            format: Format::JsonObject,
            context: None,
        }
    }

    pub(crate) fn body(mut self, model: &str) -> Result<Value, Error> {
        if !(1..=500).contains(&self.prompt.chars().count()) || self.prompt.trim().is_empty() {
            return Err(Error::Prompt);
        }
        // GPUI enables preserve_order. Both the embedded schema and body must stay canonical.
        self.schema.sort_all_objects();
        let system = format!("{}\n{}", self.instruction, self.schema);
        let (max_tokens, response_format) = match self.format {
            Format::JsonObject => (1024, json!({"type":"json_object"})),
            Format::StrictSchema(name) => (
                4096,
                json!({"type":"json_schema",
                "json_schema":{"name":name,"strict":true,"schema":self.schema}}),
            ),
        };
        let mut body = json!({"model":model, "messages":[{"role":"system","content":system},
            {"role":"user","content":self.prompt}], "max_tokens":max_tokens, "response_format":response_format});
        if let Some(context) = self.context {
            body["messages"].as_array_mut().expect("messages array").insert(1,
                json!({"role":"user","content":serde_json::to_string(&context).map_err(|_| Error::Invalid)?}));
        }
        body.sort_all_objects();
        Ok(body)
    }
}

impl Format {
    fn rejected(self, bytes: &[u8], model: &str) -> bool {
        let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
            return false;
        };
        let param = v.pointer("/error/param");
        let message = v
            .pointer("/error/message")
            .and_then(Value::as_str)
            .unwrap_or("");
        match self {
            // Preserve the DJ provider negotiation used before schema tasks existed.
            Self::JsonObject => {
                param.and_then(Value::as_str) == Some("response_format")
                    || (message.contains("response_format")
                        && (message.contains("unsupported") || message.contains("not support")))
            }
            Self::StrictSchema(_) => {
                let param = match param {
                    None | Some(Value::Null) => None,
                    Some(Value::String(name)) => Some(name.trim()).filter(|s| !s.is_empty()),
                    _ => return false,
                };
                let format_param =
                    matches!(param, Some("response_format" | "response_format.type"));
                let code = v.pointer("/error/code").and_then(Value::as_str);
                if (param.is_some() && !format_param)
                    || [code, v.pointer("/error/type").and_then(Value::as_str)]
                        .contains(&Some("invalid_json_schema"))
                    || v.pointer("/error/message")
                        .is_some_and(|m| !m.is_null() && !m.is_string())
                {
                    return false;
                }
                let message = message.trim().to_ascii_lowercase();
                let unsupported_code =
                    matches!(code, Some("unsupported_parameter" | "unsupported_value"));
                // A detailed diagnosis can locate an invalid keyword inside the root parameter.
                // Only rely on a coarse code when there is no more specific diagnosis.
                match message.trim_end_matches('.') {
                    "" | "bad request" | "invalid request" => format_param && unsupported_code,
                    "unsupported"
                    | "not supported"
                    | "unsupported value"
                    | "unsupported parameter" => format_param,
                    _ => unsupported_schema_format(&message, model),
                }
            }
        }
    }
}

fn unsupported_schema_format(message: &str, model: &str) -> bool {
    let diagnosis = message
        .split_once(". ")
        .filter(|(_, tail)| {
            tail.starts_with("learn more ")
                || tail.starts_with("see ")
                || tail.starts_with("for more information")
        })
        .map_or(message, |(first, _)| first);
    if let Some((field, detail)) = diagnosis.split_once(':')
        && field.trim().trim_matches(['\'', '"', '`']) == "response_format.type"
        && let Some(list) = detail
            .trim()
            .strip_prefix("value is not one of the allowed values ")
    {
        let list = list.trim_end_matches('.').replace('\'', "\"");
        return serde_json::from_str::<Vec<String>>(&list).is_ok_and(|values| {
            !values.is_empty()
                && values
                    .iter()
                    .all(|v| !v.trim().is_empty() && v.trim() != "json_schema")
        });
    }
    let reason = diagnosis.trim().trim_end_matches('.');
    let unsupported_heading =
        reason.starts_with("unsupported parameter: ") || reason.starts_with("unsupported value: ");
    let reason = [
        "invalid parameter: ",
        "unsupported parameter: ",
        "unsupported value: ",
    ]
    .iter()
    .find_map(|prefix| reason.strip_prefix(prefix))
    .unwrap_or(reason);
    let reason = [" for ", " with ", " by "]
        .iter()
        .find_map(|prefix| {
            reason
                .rsplit_once(prefix)
                .filter(|(_, source)| model_or_provider(source, model))
        })
        .map_or(reason, |(claim, _)| claim);
    let reason = reason.strip_suffix(" now").unwrap_or(reason);

    // Match the subject of the whole rejection. A schema keyword can itself be unsupported.
    let subject = reason
        .strip_prefix("unsupported ")
        .or_else(|| {
            let (source, format) = reason.split_once(" does not support ")?;
            model_or_provider(source, model).then_some(format)
        })
        .or_else(|| {
            [
                " is not supported",
                " is unsupported",
                " not supported",
                " is unavailable",
            ]
            .iter()
            .find_map(|suffix| reason.strip_suffix(suffix))
        })
        .or(unsupported_heading.then_some(reason));
    let Some(subject) = subject else { return false };
    let name = subject
        .strip_prefix("the ")
        .or_else(|| subject.strip_prefix("this "))
        .unwrap_or(subject)
        .replace(['\'', '"', '`'], "");
    matches!(
        name.as_str(),
        "response_format"
            | "response_format.type"
            | "response_format type"
            | "json_schema"
            | "json_schema response format"
            | "response format json_schema"
            | "response_format of type json_schema"
    )
}

fn model_or_provider(subject: &str, model: &str) -> bool {
    let subject = subject
        .strip_prefix("this ")
        .or_else(|| subject.strip_prefix("the "))
        .unwrap_or(subject);
    let Some((kind, id)) = subject.split_once(' ') else {
        return matches!(subject, "model" | "provider");
    };
    matches!(kind, "model" | "provider")
        && (id.eq_ignore_ascii_case(model)
            || ['\'', '"', '`'].iter().any(|&quote| {
                id.strip_prefix(quote)
                    .and_then(|s| s.strip_suffix(quote))
                    .is_some_and(|s| !s.is_empty() && !s.contains(quote))
            }))
}

pub struct Service {
    client: OnceCell<reqwest::Client>,
    busy: Semaphore,
    starts: Mutex<VecDeque<Instant>>,
    timeout: Duration,
}
impl Default for Service {
    fn default() -> Self {
        Self {
            client: OnceCell::new(),
            busy: Semaphore::new(1),
            starts: Mutex::default(),
            timeout: Duration::from_secs(20),
        }
    }
}
impl Service {
    fn budget(&self) -> Result<(), Error> {
        let now = Instant::now();
        let mut starts = self.starts.lock().map_err(|_| Error::Busy)?;
        while starts
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            starts.pop_front();
        }
        if starts.len() >= 10 {
            return Err(Error::Budget);
        }
        starts.push_back(now);
        Ok(())
    }

    pub async fn request_schema<Wire: DeserializeOwned, T>(
        &self,
        config: &Settings,
        task: SchemaTask,
        prompt: &str,
        validate: impl FnOnce(Wire) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.request_schema_context(config, task, prompt, None, validate)
            .await
    }

    pub(crate) async fn request_schema_context<Wire: DeserializeOwned, T>(
        &self,
        config: &Settings,
        task: SchemaTask,
        prompt: &str,
        context: Option<crate::smart_ai::Context>,
        validate: impl FnOnce(Wire) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let request = Request {
            context,
            instruction: task.instruction,
            schema: task.schema,
            prompt,
            format: Format::StrictSchema(task.name),
        };
        let result = self
            .complete(config, request, |content| {
                validate(serde_json::from_str(content).map_err(|_| Error::Invalid)?)
            })
            .await;
        tracing::info!(outcome = ?result.as_ref().err(), "AI schema request finished");
        result
    }

    pub(crate) async fn complete<T>(
        &self,
        config: &Settings,
        request: Request<'_>,
        validate: impl FnOnce(&str) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if !config.enabled {
            return Err(Error::Disabled);
        }
        let endpoint = config.endpoint()?;
        let format = request.format;
        let mut body = request.body(config.model.trim())?;
        let _permit = self.busy.try_acquire().map_err(|_| Error::Busy)?;
        let operation = async {
            // Lazy so manual playback and editing never initialize a provider client.
            let client = self
                .client
                .get_or_try_init(|| async {
                    reqwest::Client::builder()
                        .redirect(reqwest::redirect::Policy::none())
                        .retry(reqwest::retry::never())
                        .timeout(self.timeout)
                        .build()
                        .map_err(|_| Error::Network)
                })
                .await?;
            loop {
                let mut request = client
                    .post(endpoint.clone())
                    .header(reqwest::header::CONTENT_TYPE, "application/json");
                if !config.api_key.is_empty() {
                    let Ok(mut header) = reqwest::header::HeaderValue::from_str(&format!(
                        "Bearer {}",
                        config.api_key
                    )) else {
                        // Legacy DJ charged this attempt even when the configured key was invalid.
                        if matches!(format, Format::JsonObject) {
                            self.budget()?;
                        }
                        return Err(Error::Configuration);
                    };
                    header.set_sensitive(true);
                    request = request.header(reqwest::header::AUTHORIZATION, header);
                }
                let request = request
                    .body(body.to_string())
                    .build()
                    .map_err(|_| Error::Configuration)?;
                self.budget()?;
                let mut response = client.execute(request).await.map_err(network_error)?;
                let status = response.status();
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    return Err(Error::RateLimited);
                }
                if status.is_redirection() {
                    return Err(Error::Redirect);
                }
                if response
                    .content_length()
                    .is_some_and(|len| len > MAX_RESPONSE as u64)
                {
                    return Err(Error::Oversize);
                }
                let mut bytes = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(network_error)? {
                    if bytes.len() + chunk.len() > MAX_RESPONSE {
                        return Err(Error::Oversize);
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if !status.is_success() {
                    if matches!(status.as_u16(), 400 | 422)
                        && format.rejected(&bytes, config.model.trim())
                        && body
                            .as_object_mut()
                            .unwrap()
                            .remove("response_format")
                            .is_some()
                    {
                        continue;
                    }
                    return Err(Error::Provider);
                }
                let envelope: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                let content = envelope
                    .get("choices")
                    .and_then(|v| v.get(0))
                    .and_then(|v| v.get("message"))
                    .and_then(|v| v.get("content"))
                    .and_then(Value::as_str)
                    .ok_or(Error::Invalid)?;
                return validate(content);
            }
        };
        // Third-party HTTP diagnostics must not expose request URLs or payloads.
        use tracing::instrument::WithSubscriber;
        tokio::time::timeout(
            self.timeout,
            operation.with_subscriber(tracing::subscriber::NoSubscriber::default()),
        )
        .await
        .map_err(|_| Error::Timeout)?
    }
}
fn network_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout
    } else {
        Error::Network
    }
}

#[cfg(test)]
#[path = "ai_tests.rs"]
mod tests;
