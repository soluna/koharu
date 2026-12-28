//! Language models for Koharu, local and hosted, named, described, and
//! connected with rig's own types: a `prefix/id` reference, its `ModelSpec`,
//! and a `DynModel`.

mod context;
mod hosted;
mod local;
mod model;
pub mod reasoning;
mod reply;

use anyhow::{Context as _, Result};
use rig_core::{driver::DynModel, operation::Completion};

pub use context::{Context, compaction};
pub use hosted::{
    DiscoveredModel, EndpointDraft, ModelEndpoint, ModelProfile, PingResult, PresetCategory,
    ProfileDraft, ProviderPreset, Providers, SUBSCRIPTIONS, SessionKeyLocation, SessionKeyMapping,
    SignInPrompt, StructuredOutputMode, WireProtocol, connected, credential_scope, discover_models,
    endpoint_secret_key, ping_model, presets, sign_in, sign_out,
};
pub use local::{Local, Quantization, Sampling, Size, local, local_downloaded};
pub use model::answers;
pub use rig_agent::{agent::AgentBuilder, completion::PromptError};
/// rig, whose requests and streams every model here takes and gives.
pub use rig_core as rig;

/// The vendor of the models Koharu runs itself, on llama.cpp.
pub const KOHARU: &str = "koharu";

/// The reference prefix for user-configured model profiles (`profile/<id>`).
pub const PROFILE: &str = "profile";

/// The `details.kind` of a model trained only to translate, as Hugging Face's
/// pipeline tag names one. rig keeps models.dev's kinds there, such as
/// `image` and `embedding`.
pub const TRANSLATION: &str = "translation";

/// The `details.kind` of a model trained only to read the text in an image.
const OCR: &str = "ocr";

/// Where a selectable model originates.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelSource {
    Configured,
    Subscription,
    Local,
}

/// A model the translator or the agent can use.
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
pub struct Model {
    /// A `prefix/id` reference (`profile/<id>`, `chatgpt/<id>`, `copilot/<id>`,
    /// `grok/<id>`, `antigravity/<id>`, or `koharu/<id>`).
    pub reference: String,
    pub name: String,
    pub vendor: String,
    pub group: String,
    pub source: ModelSource,
    /// Configured endpoint ID for `ModelSource::Configured` models.
    pub endpoint_id: Option<String>,
    /// Configured profile ID for `ModelSource::Configured` models.
    pub profile_id: Option<String>,
    /// Whether it reads images, as the translator's vision needs.
    pub images: bool,
    /// Whether it calls tools, as the agent needs.
    pub tools: bool,
}

/// The model `reference` names: `koharu/<id>` (with optional quantization after
/// a colon, as Ollama's tags do), `profile/<id>`, or a subscription
/// (`chatgpt/<id>`, `copilot/<id>`, `grok/<id>`, `antigravity/<id>`). It loads
/// with `size`, which a hosted model doesn't use.
pub async fn connect(reference: &str, size: Size) -> Result<DynModel<Completion>> {
    let (prefix, id) = reference
        .split_once('/')
        .with_context(|| format!("`{reference}` names no model: expected `prefix/id`"))?;
    match prefix {
        KOHARU => local::connect(id, size).await,
        PROFILE => hosted::connect_profile(id).await,
        _ => hosted::connect_subscription(prefix, id).await,
    }
}

/// Built-in local GGUF models, regardless of `providers.show_local_models`.
#[must_use]
pub fn local_models() -> Vec<Model> {
    local::specs()
        .into_iter()
        .map(|spec| Model {
            reference: spec.reference(),
            name: spec.display_name,
            vendor: KOHARU.to_owned(),
            group: "Koharu".to_owned(),
            source: ModelSource::Local,
            endpoint_id: None,
            profile_id: None,
            images: spec.input.image,
            tools: spec.tools,
        })
        .collect()
}

/// Builds the list of selectable models from `[providers]`, subscriptions, and
/// optionally built-in local models, preserving the Configured -> Subscription -> Local order.
fn assemble_models(
    providers: &Providers,
    subscriptions: Vec<Model>,
    local: Vec<Model>,
) -> Vec<Model> {
    let mut models = Vec::new();
    for profile in &providers.profiles {
        if !profile.enabled || profile.model.trim().is_empty() {
            continue;
        }
        let Some(endpoint) = providers
            .endpoints
            .iter()
            .find(|endpoint| endpoint.id == profile.endpoint_id && endpoint.enabled)
        else {
            continue;
        };
        let (images, tools) = match hosted::profile_spec(endpoint, profile) {
            Ok(spec) => (spec.input.image, spec.tools),
            Err(error) => {
                tracing::warn!("skipping invalid model profile `{}`: {error:#}", profile.id);
                continue;
            }
        };
        let name = if profile.name.trim().is_empty() {
            profile.model.clone()
        } else {
            profile.name.clone()
        };
        let group = if endpoint.name.trim().is_empty() {
            endpoint.id.clone()
        } else {
            endpoint.name.clone()
        };
        let vendor = endpoint
            .preset
            .clone()
            .unwrap_or_else(|| "custom".to_owned());
        models.push(Model {
            reference: format!("{PROFILE}/{}", profile.id),
            name,
            vendor,
            group,
            source: ModelSource::Configured,
            endpoint_id: Some(endpoint.id.clone()),
            profile_id: Some(profile.id.clone()),
            images,
            tools,
        });
    }
    models.extend(subscriptions);
    if providers.show_local_models {
        models.extend(local);
    }
    models
}

/// Every model the user can pick, ordered Configured -> Subscription -> Local.
/// A subscription whose list fails is left out, with the failure logged.
pub async fn models() -> Vec<Model> {
    let providers = match koharu_config::get::<Providers>() {
        Ok(providers) => providers,
        Err(error) => {
            tracing::warn!("couldn't read [providers]: {error:#}");
            Providers::default()
        }
    };
    let listed = futures::future::join_all(
        SUBSCRIPTIONS
            .iter()
            .map(|&vendor| async move { (vendor, hosted::subscription_models(vendor).await) }),
    )
    .await;
    let mut subscriptions = Vec::new();
    for (vendor, listed) in listed {
        match listed {
            Ok(specs) => {
                let group = hosted::subscription_group(vendor);
                for spec in specs {
                    subscriptions.push(Model {
                        reference: spec.reference(),
                        name: spec.display_name,
                        vendor: spec.provider.vendor().to_owned(),
                        group: group.clone(),
                        source: ModelSource::Subscription,
                        endpoint_id: None,
                        profile_id: None,
                        images: spec.input.image,
                        tools: spec.tools,
                    });
                }
            }
            Err(error) => tracing::warn!("couldn't list {vendor}'s models: {error:#}"),
        }
    }
    assemble_models(&providers, subscriptions, local_models())
}

#[cfg(test)]
mod tests {
    use rig_core::{
        completion::CompletionRequest,
        providers::{anthropic::wire::AnthropicConfig, openai::OpenAIConfig},
        wire::{Body, Encoded, Mode, Wire},
    };
    use serde_json::{Value, json};

    use super::*;

    fn body(encoded: Encoded) -> Value {
        let Body::Bytes(bytes) = encoded.request.body() else {
            panic!("a JSON body");
        };
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn assemble_models_orders_and_filters_correctly() {
        let providers = Providers {
            endpoints: vec![
                ModelEndpoint {
                    id: "ep1".to_owned(),
                    name: "Relay One".to_owned(),
                    enabled: true,
                    preset: Some("openrouter".to_owned()),
                    ..Default::default()
                },
                ModelEndpoint {
                    id: "ep-off".to_owned(),
                    name: "Disabled".to_owned(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            profiles: vec![
                ModelProfile {
                    id: "p1".to_owned(),
                    name: "First".to_owned(),
                    enabled: true,
                    endpoint_id: "ep1".to_owned(),
                    model: "m1".to_owned(),
                    ..Default::default()
                },
                ModelProfile {
                    id: "p-off".to_owned(),
                    name: "Off".to_owned(),
                    enabled: false,
                    endpoint_id: "ep1".to_owned(),
                    model: "m2".to_owned(),
                    ..Default::default()
                },
                ModelProfile {
                    id: "p-ep-off".to_owned(),
                    name: "EpOff".to_owned(),
                    enabled: true,
                    endpoint_id: "ep-off".to_owned(),
                    model: "m3".to_owned(),
                    ..Default::default()
                },
                ModelProfile {
                    id: "p-empty".to_owned(),
                    name: "Empty".to_owned(),
                    enabled: true,
                    endpoint_id: "ep1".to_owned(),
                    model: "   ".to_owned(),
                    ..Default::default()
                },
            ],
            show_local_models: false,
        };
        let sub = vec![Model {
            reference: "chatgpt/gpt-5".to_owned(),
            name: "GPT-5".to_owned(),
            vendor: "chatgpt".to_owned(),
            group: "ChatGPT".to_owned(),
            source: ModelSource::Subscription,
            endpoint_id: None,
            profile_id: None,
            images: true,
            tools: true,
        }];
        let local = local_models();
        let assembled = assemble_models(&providers, sub.clone(), local.clone());
        assert_eq!(assembled.len(), 2);
        assert_eq!(assembled[0].source, ModelSource::Configured);
        assert_eq!(assembled[0].reference, "profile/p1");
        assert_eq!(assembled[0].group, "Relay One");
        assert_eq!(assembled[0].endpoint_id.as_deref(), Some("ep1"));
        assert_eq!(assembled[0].profile_id.as_deref(), Some("p1"));
        assert_eq!(assembled[1].source, ModelSource::Subscription);

        let with_local = Providers {
            show_local_models: true,
            ..providers
        };
        let assembled = assemble_models(&with_local, sub, local);
        assert!(assembled.len() > 2);
        assert_eq!(assembled[0].source, ModelSource::Configured);
        assert_eq!(assembled[1].source, ModelSource::Subscription);
        assert_eq!(assembled[2].source, ModelSource::Local);
    }

    /// rig rewrites a schema toward strict mode for OpenAI and Claude.
    /// Koharu's schemas are written that way, with every property required,
    /// no `oneOf`, nothing beside a `$ref`, and no numeric bounds, so the
    /// rewrite must leave them as they are; a rig release that rewrites more
    /// fails here.
    #[test]
    fn rig_sends_a_strict_schema_as_it_is() {
        let text = json!({
            "type": "object",
            "properties": {
                "first": {"type": "integer"},
                "last": {"type": "integer"},
                "text": {"type": "string"},
            },
            "required": ["first", "last", "text"],
            "additionalProperties": false,
        });
        let schema = json!({
            "type": "object",
            "properties": {"texts": {"type": "array", "items": text}},
            "required": ["texts"],
            "additionalProperties": false,
        });
        let request = || {
            CompletionRequest::new("hi")
                .output_schema(schemars::Schema::try_from(schema.clone()).unwrap())
        };
        let http = rig_reqwest::ReqwestClient::from(reqwest::Client::new());
        let openai = OpenAIConfig::new("key")
            .connect(http)
            .responses("gpt-5.5")
            .wire;
        let openai = body(openai.encode(request(), Mode::Unary).unwrap());
        assert_eq!(openai.pointer("/text/format/schema"), Some(&schema));
        let claude = AnthropicConfig::new("key").completion("claude-opus-5-5");
        let claude = body(claude.encode(request(), Mode::Unary).unwrap());
        assert_eq!(
            claude.pointer("/output_config/format/schema"),
            Some(&schema)
        );
    }
}
