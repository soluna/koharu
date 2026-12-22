//! Serializable endpoint and model-profile configuration stored under `[providers]`.

use std::{collections::BTreeMap, num::NonZeroU32};

use serde::{Deserialize, Serialize};
use url::Url;

/// Wire protocol spoken by a configured API endpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum WireProtocol {
    #[default]
    OpenaiChat,
    OpenaiResponses,
    AnthropicMessages,
    GoogleGemini,
}

/// How structured JSON output is requested from a model or endpoint.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum StructuredOutputMode {
    #[default]
    Auto,
    Native,
    JsonObject,
    Prompted,
}

/// Where a process-stable session identifier is injected on outgoing requests.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum SessionKeyLocation {
    #[default]
    None,
    Header,
    Body,
}

/// Session-key injection rule for an endpoint.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(default)]
pub struct SessionKeyMapping {
    pub location: SessionKeyLocation,
    pub name: String,
}

/// `[providers]`: user-configured API endpoints, model profiles attached to them,
/// and whether built-in local GGUF models appear in pickers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(default)]
pub struct Providers {
    /// Configured API endpoints (multiple instances, any supported protocol).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub endpoints: Vec<ModelEndpoint>,
    /// Model profiles attached to endpoints (any manually entered model ID).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<ModelProfile>,
    /// Whether built-in local GGUF models are included in translator/agent pickers.
    pub show_local_models: bool,
}

impl Default for Providers {
    fn default() -> Self {
        Self {
            endpoints: Vec::new(),
            profiles: Vec::new(),
            show_local_models: true,
        }
    }
}

impl koharu_config::Section for Providers {
    const NAME: &'static str = "providers";
}

/// A user-configured API endpoint. Its API key lives encrypted in `secrets.age`
/// under [`endpoint_secret_key`].
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(default)]
pub struct ModelEndpoint {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_key: Option<SessionKeyMapping>,
    pub output_mode: StructuredOutputMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<NonZeroU32>,
}

impl Default for ModelEndpoint {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            preset: None,
            protocol: WireProtocol::OpenaiChat,
            base_url: String::new(),
            headers: BTreeMap::new(),
            session_key: None,
            output_mode: StructuredOutputMode::Auto,
            context_window: None,
        }
    }
}

/// A model profile referencing a [`ModelEndpoint`] and any remote model ID.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(default)]
pub struct ModelProfile {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub endpoint_id: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<NonZeroU32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_mode: Option<StructuredOutputMode>,
}

impl Default for ModelProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            endpoint_id: String::new(),
            model: String::new(),
            context_window: None,
            max_output_tokens: None,
            images: None,
            tools: None,
            output_mode: None,
        }
    }
}

/// Unsaved endpoint draft passed from the UI to model discovery and ping commands.
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
pub struct EndpointDraft {
    pub id: String,
    pub preset: Option<String>,
    pub protocol: WireProtocol,
    pub base_url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub session_key: Option<SessionKeyMapping>,
    pub output_mode: StructuredOutputMode,
    pub context_window: Option<NonZeroU32>,
    pub api_key: Option<String>,
}

impl EndpointDraft {
    pub(crate) fn to_endpoint(&self) -> ModelEndpoint {
        ModelEndpoint {
            id: self.id.clone(),
            name: self.id.clone(),
            enabled: true,
            preset: self.preset.clone(),
            protocol: self.protocol,
            base_url: self.base_url.clone(),
            headers: self.headers.clone(),
            session_key: self.session_key.clone(),
            output_mode: self.output_mode,
            context_window: self.context_window,
        }
    }
}

/// Unsaved model profile draft passed from the UI to `ping_model`.
#[derive(Clone, Debug, Deserialize, Serialize, specta::Type)]
pub struct ProfileDraft {
    pub id: String,
    pub model: String,
    pub context_window: Option<NonZeroU32>,
    pub max_output_tokens: Option<NonZeroU32>,
    pub images: Option<bool>,
    pub tools: Option<bool>,
    pub output_mode: Option<StructuredOutputMode>,
}

impl ProfileDraft {
    pub(crate) fn to_profile(&self, endpoint_id: &str) -> ModelProfile {
        ModelProfile {
            id: self.id.clone(),
            name: self.model.clone(),
            enabled: true,
            endpoint_id: endpoint_id.to_owned(),
            model: self.model.clone(),
            context_window: self.context_window,
            max_output_tokens: self.max_output_tokens,
            images: self.images,
            tools: self.tools,
            output_mode: self.output_mode,
        }
    }
}

/// A model suggestion returned by endpoint model discovery.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
pub struct DiscoveredModel {
    pub id: String,
    pub name: String,
    pub images: Option<bool>,
    pub tools: Option<bool>,
    pub context_window: Option<u32>,
}

/// Result of a live connectivity check against a model profile draft.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
pub struct PingResult {
    pub latency_ms: u32,
    pub reply: String,
}

/// Key name under which an endpoint's API key is stored in `secrets.age`.
pub fn endpoint_secret_key(endpoint_id: &str) -> String {
    format!("endpoint:{endpoint_id}")
}

/// Normalized `scheme://host[:port]` origin used to isolate stored credentials.
/// Returns `None` for missing, non-HTTP(S), or unparseable URLs so callers fail closed.
pub fn credential_scope(base_url: &str) -> Option<String> {
    let url = Url::parse(base_url.trim()).ok()?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    })
}

/// Whether `draft` may reuse the stored API key for `saved`.
/// Only an identical, valid `scheme://host[:port]` scope authorizes reuse.
pub(crate) fn can_reuse_stored_key(saved: &ModelEndpoint, draft_base_url: &str) -> bool {
    let Some(saved_scope) = credential_scope(&saved.base_url) else {
        return false;
    };
    let Some(draft_scope) = credential_scope(draft_base_url) else {
        return false;
    };
    saved_scope == draft_scope
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_round_trips_through_toml_like_koharu_config() {
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_owned(), "Koharu".to_owned());
        headers.insert("X-Custom".to_owned(), "value".to_owned());

        let original = Providers {
            endpoints: vec![
                ModelEndpoint {
                    id: "opencode".to_owned(),
                    name: "OpenCode Go".to_owned(),
                    enabled: true,
                    preset: Some("opencode-go".to_owned()),
                    protocol: WireProtocol::OpenaiChat,
                    base_url: "https://opencode.ai/inference/go/openai/v1".to_owned(),
                    headers,
                    session_key: Some(SessionKeyMapping {
                        location: SessionKeyLocation::Header,
                        name: "x-opencode-session".to_owned(),
                    }),
                    output_mode: StructuredOutputMode::Auto,
                    context_window: None,
                },
                ModelEndpoint {
                    id: "minimal".to_owned(),
                    name: "Minimal".to_owned(),
                    enabled: false,
                    preset: None,
                    protocol: WireProtocol::AnthropicMessages,
                    base_url: "https://api.anthropic.com".to_owned(),
                    headers: BTreeMap::new(),
                    session_key: None,
                    output_mode: StructuredOutputMode::Native,
                    context_window: NonZeroU32::new(200_000),
                },
            ],
            profiles: vec![
                ModelProfile {
                    id: "p1".to_owned(),
                    name: "Main".to_owned(),
                    enabled: true,
                    endpoint_id: "opencode".to_owned(),
                    model: "deepseek-v3".to_owned(),
                    context_window: None,
                    max_output_tokens: None,
                    images: None,
                    tools: None,
                    output_mode: None,
                },
                ModelProfile {
                    id: "p2".to_owned(),
                    name: "Override".to_owned(),
                    enabled: false,
                    endpoint_id: "minimal".to_owned(),
                    model: "claude-sonnet-4".to_owned(),
                    context_window: NonZeroU32::new(128_000),
                    max_output_tokens: NonZeroU32::new(8_192),
                    images: Some(true),
                    tools: Some(false),
                    output_mode: Some(StructuredOutputMode::JsonObject),
                },
            ],
            show_local_models: false,
        };

        let encoded = toml::to_string(&original).expect("serialize providers");
        let decoded: Providers = toml::from_str(&encoded).expect("deserialize providers");
        assert_eq!(decoded, original);
        assert_eq!(
            toml::Value::try_from(&decoded).unwrap(),
            toml::Value::try_from(&original).unwrap()
        );

        let empty: Providers = toml::from_str("").expect("empty table");
        assert_eq!(empty, Providers::default());
        assert!(empty.show_local_models);
    }

    #[test]
    fn credential_scope_isolates_origins_and_normalizes_default_ports() {
        assert_eq!(
            credential_scope("https://API.OpenAI.com:443/v1/chat"),
            Some("https://api.openai.com".to_owned())
        );
        assert_eq!(
            credential_scope("http://127.0.0.1:11434/v1"),
            Some("http://127.0.0.1:11434".to_owned())
        );
        assert_eq!(credential_scope("not-a-url"), None);
        assert_eq!(credential_scope("ftp://example.com/v1"), None);

        let saved = ModelEndpoint {
            base_url: "https://api.openai.com/v1".to_owned(),
            ..Default::default()
        };
        assert!(can_reuse_stored_key(
            &saved,
            "https://api.openai.com:443/other"
        ));
        assert!(!can_reuse_stored_key(&saved, "https://evil.example.com/v1"));
        assert!(!can_reuse_stored_key(&saved, "http://api.openai.com/v1"));
        assert!(!can_reuse_stored_key(
            &saved,
            "https://api.openai.com:8443/v1"
        ));
        assert!(!can_reuse_stored_key(&saved, ""));
    }
}
