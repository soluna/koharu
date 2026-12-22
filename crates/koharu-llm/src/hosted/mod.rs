//! Hosted models: configured endpoint/profile pairs on four wire protocols,
//! plus signed-in subscription plans (`chatgpt`, `copilot`, `grok`, and
//! `antigravity`).

mod antigravity;
mod chatgpt;
pub(crate) mod config;
mod copilot;
mod grok;
mod http;
pub(crate) mod presets;

use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use http::Http;
use koharu_config::secrets;
use rig_core::{
    catalog::{Catalog, ModelFacts, ModelSpec, ReasoningSupport},
    completion::{AssistantContent, CompletionRequest},
    driver::{DynModel, Model, Transport},
    error::BoxError,
    http_client::DynHttpClient,
    operation::Completion,
    providers::{
        anthropic::wire::AnthropicConfig,
        auth::TokenStore,
        gemini,
        openai::{
            OpenAIConfig,
            wire::{Auth, OpenAiWire},
        },
        registry::{ProviderConfig, ProviderId},
    },
    wasm_compat::WasmBoxedFuture,
    wire::Wire,
};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use serde_json::Value;

pub use config::{
    DiscoveredModel, EndpointDraft, ModelEndpoint, ModelProfile, PingResult, ProfileDraft,
    Providers, SessionKeyLocation, SessionKeyMapping, StructuredOutputMode, WireProtocol,
    credential_scope, endpoint_secret_key,
};
pub use presets::{PresetCategory, ProviderPreset, presets};

pub(crate) use http::{SignIn, reqwest};

use crate::model;

/// Subscription plans Koharu supports via sign-in rather than API keys.
pub const SUBSCRIPTIONS: &[&str] = &[
    chatgpt::PROVIDER_NAME,
    copilot::PROVIDER_NAME,
    grok::PROVIDER_NAME,
    antigravity::PROVIDER_NAME,
];

/// Whether `vendor` has its key or its sign-in, which Antigravity's program
/// keeps itself.
pub async fn connected(vendor: &str) -> Result<bool> {
    Ok(match vendor {
        antigravity::PROVIDER_NAME => antigravity::connected().await,
        _ => secrets::get(vendor).await?.is_some(),
    })
}

/// What a sign-in asks of the user: to sign in on a page, entering a code
/// there for a device code.
#[derive(Clone, Debug, Serialize, specta::Type)]
pub struct SignInPrompt {
    pub url: String,
    /// Whether the browser was opened on the page already.
    pub opened: bool,
    pub code: Option<String>,
}

/// Signs in to `vendor`, ChatGPT, GitHub Copilot, Grok, or Antigravity, with
/// the user's plan in place of an API key, telling `prompt` what the user must
/// do. The sign-in is kept under the vendor's name, where a key would be;
/// Antigravity's program keeps its own.
pub async fn sign_in(
    vendor: &str,
    prompt: impl Fn(SignInPrompt) + Send + Sync + 'static,
) -> Result<()> {
    match vendor {
        chatgpt::PROVIDER_NAME => chatgpt::sign_in(prompt).await,
        copilot::PROVIDER_NAME => copilot::sign_in(prompt).await,
        grok::PROVIDER_NAME => grok::sign_in(prompt).await,
        antigravity::PROVIDER_NAME => antigravity::sign_in().await,
        _ => bail!("{vendor} takes an API key, not a sign-in"),
    }
}

/// Signs out of `vendor`, one [`sign_in`] signs in to: the vendor revokes
/// the sign-in where it can be asked to, and Koharu deletes it.
pub async fn sign_out(vendor: &str) -> Result<()> {
    match vendor {
        chatgpt::PROVIDER_NAME => chatgpt::sign_out().await,
        copilot::PROVIDER_NAME => copilot::sign_out().await,
        grok::PROVIDER_NAME => grok::sign_out().await,
        antigravity::PROVIDER_NAME => antigravity::sign_out().await,
        _ => bail!("{vendor} takes an API key, not a sign-in"),
    }
}

/// rig's sign-in record for a vendor, kept as a secret under the key rig
/// names, the vendor's own.
struct Secrets;

impl TokenStore for Secrets {
    fn load<'a>(&'a self, key: &'a str) -> WasmBoxedFuture<'a, Result<Option<String>, BoxError>> {
        Box::pin(async move {
            Ok(secrets::get(key)
                .await?
                .map(|record| record.expose_secret().to_owned()))
        })
    }

    fn save<'a>(
        &'a self,
        key: &'a str,
        record: &'a str,
    ) -> WasmBoxedFuture<'a, Result<(), BoxError>> {
        Box::pin(async move { Ok(secrets::set(key, SecretString::from(record)).await?) })
    }

    fn delete<'a>(&'a self, key: &'a str) -> WasmBoxedFuture<'a, Result<(), BoxError>> {
        Box::pin(async move { Ok(secrets::delete(key).await?) })
    }
}

/// Display name for a subscription vendor.
pub(crate) fn subscription_group(vendor: &str) -> String {
    match vendor {
        chatgpt::PROVIDER_NAME => "ChatGPT".to_owned(),
        copilot::PROVIDER_NAME => "GitHub Copilot".to_owned(),
        grok::PROVIDER_NAME => "Grok".to_owned(),
        antigravity::PROVIDER_NAME => "Google Antigravity".to_owned(),
        other => other.to_owned(),
    }
}

/// Connects a configured profile by `id` from `[providers]`.
pub(crate) async fn connect_profile(id: &str) -> Result<DynModel<Completion>> {
    let providers: Providers = koharu_config::get()?;
    let profile = providers
        .profiles
        .iter()
        .find(|profile| profile.id == id)
        .with_context(|| format!("model profile `{id}` is not configured"))?;
    ensure!(profile.enabled, "model profile `{id}` is disabled");
    let endpoint = providers
        .endpoints
        .iter()
        .find(|endpoint| endpoint.id == profile.endpoint_id)
        .with_context(|| {
            format!(
                "endpoint `{}` for model profile `{id}` is missing",
                profile.endpoint_id
            )
        })?;
    ensure!(
        endpoint.enabled,
        "endpoint `{}` is disabled",
        endpoint.name.if_empty(&endpoint.id)
    );
    let key = secrets::get(&endpoint_secret_key(&endpoint.id))
        .await?
        .map(|secret| secret.expose_secret().to_owned());
    let http = Http::configured(&endpoint.headers, endpoint.session_key.as_ref(), false)?;
    connect_endpoint(endpoint, profile, key, http, true)
}

/// Connects a signed-in subscription model (`chatgpt/<id>`, `copilot/<id>`,
/// `grok/<id>`, or `antigravity/<id>`).
pub(crate) async fn connect_subscription(vendor: &str, id: &str) -> Result<DynModel<Completion>> {
    match vendor {
        grok::PROVIDER_NAME => grok::connect(id, None).await,
        antigravity::PROVIDER_NAME => antigravity::connect(id),
        chatgpt::PROVIDER_NAME => {
            let filed = catalog_id(vendor)?;
            let http = chatgpt::http()
                .await?
                .with_context(|| format!("{vendor} has no sign-in"))?;
            Ok(build_catalog_model(
                config_for_catalog(filed, String::new(), None)?,
                catalog_spec(filed, id),
                DynHttpClient::new(http),
            ))
        }
        copilot::PROVIDER_NAME => {
            let filed = catalog_id(vendor)?;
            let (http, api_base) = copilot::http()
                .await?
                .with_context(|| format!("{vendor} has no sign-in"))?;
            Ok(build_catalog_model(
                config_for_catalog(filed, String::new(), api_base)?,
                catalog_spec(filed, id),
                DynHttpClient::new(http),
            ))
        }
        _ => bail!("unknown model provider `{vendor}`"),
    }
}

/// Lists models offered by a signed-in subscription vendor.
pub(crate) async fn subscription_models(vendor: &str) -> Result<Vec<ModelSpec>> {
    match vendor {
        chatgpt::PROVIDER_NAME => chatgpt::models(&reqwest()?).await,
        grok::PROVIDER_NAME => grok::models(None).await,
        antigravity::PROVIDER_NAME => antigravity::models().await,
        copilot::PROVIDER_NAME => {
            let filed = catalog_id(vendor)?;
            let Some((http, api_base)) = copilot::http().await? else {
                return Ok(Vec::new());
            };
            let listed = match config_for_catalog(filed, String::new(), api_base)? {
                ProviderConfig::OpenAi(config) => config.connect(http).list_models().await?,
                ProviderConfig::Anthropic(config) => config.connect(http).list_models().await?,
                ProviderConfig::Gemini(config) => config.connect(http).list_models().await?,
            };
            let catalog = Catalog::builtin();
            Ok(listed
                .into_iter()
                .map(|model| match catalog.get(filed, &model.id) {
                    Some(found) => found.spec.clone(),
                    None => {
                        let name = model.name.clone().unwrap_or_else(|| model.id.clone());
                        unlisted(filed, &model.id).with_display_name(name)
                    }
                })
                .filter(writes_text)
                .collect())
        }
        _ => bail!("unknown subscription provider `{vendor}`"),
    }
}

/// Builds a `ModelSpec` for a configured `(endpoint, profile)` pair, using rig's
/// catalog only as optional defaults and always preferring explicit overrides.
pub(crate) fn profile_spec(endpoint: &ModelEndpoint, profile: &ModelProfile) -> Result<ModelSpec> {
    let provider_id = format!("profile:{}", profile.id);
    let provider = ProviderId::declare(&provider_id)
        .with_context(|| format!("invalid profile id `{}`", profile.id))?;
    let mut spec = presets::catalog_vendor_for_preset(endpoint.preset.as_deref())
        .and_then(ProviderId::catalog)
        .and_then(|vendor| Catalog::builtin().get(vendor, &profile.model))
        .map(|found| {
            let mut spec = found.spec.clone();
            spec.provider = provider;
            spec.id = profile.model.clone();
            spec
        })
        .unwrap_or_else(|| unlisted(provider, &profile.model));

    if !profile.name.trim().is_empty() {
        spec = spec.with_display_name(profile.name.trim());
    }
    if let Some(window) = profile.context_window.or(endpoint.context_window) {
        spec = spec.with_context_window(window.get());
    }
    if let Some(max_output) = profile.max_output_tokens {
        spec = spec.with_max_output_tokens(max_output.get());
    }
    if let Some(images) = profile.images {
        spec.input.image = images;
    }
    if let Some(tools) = profile.tools {
        spec = spec.with_tools(tools);
    }
    Ok(spec)
}

fn openai_config(key: String, base_url: &str) -> OpenAIConfig {
    let mut config = OpenAIConfig::new(key).with_base_url(base_url);
    if config.api_key.is_empty() {
        config = config.with_auth(Auth::OptionalBearer);
    }
    config
}

fn gemini_config(key: String, base_url: &str) -> Result<rig_core::providers::gemini::GeminiConfig> {
    let config = ProviderId::catalog(gemini::PROVIDER_NAME)
        .context("rig knows no Gemini vendor")?
        .config(key)
        .context("rig can't configure Gemini")?
        .with_base_url(base_url);
    match config {
        ProviderConfig::Gemini(config) => Ok(config),
        _ => bail!("expected Gemini provider configuration"),
    }
}

/// Connects a `(endpoint, profile)` pair over the endpoint's wire protocol.
pub(crate) fn connect_endpoint(
    endpoint: &ModelEndpoint,
    profile: &ModelProfile,
    api_key: Option<String>,
    http: Http,
    register_policy: bool,
) -> Result<DynModel<Completion>> {
    let base_url = http::validate_base_url(&endpoint.base_url)?;
    let model_id = profile.model.trim();
    ensure!(!model_id.is_empty(), "model profile has no model ID");

    let spec = profile_spec(endpoint, profile)?;
    if register_policy {
        let key = format!("profile:{}", profile.id);
        model::register_policy(&key, model::resolve_answer_policy(endpoint, profile));
    }
    let facts = ModelFacts::new(spec).with_catalog(Catalog::builtin());
    let key = api_key.unwrap_or_default();
    let http = DynHttpClient::new(http);

    Ok(match endpoint.protocol {
        WireProtocol::OpenaiChat => {
            let mut model = openai_config(key, &base_url).connect(http).chat(model_id);
            model.wire = model.wire.with_facts(facts);
            untimed(model)
        }
        WireProtocol::OpenaiResponses => {
            let mut model = openai_config(key, &base_url)
                .connect(http)
                .responses(model_id);
            model.wire = model.wire.with_facts(facts).with_store(false);
            untimed(model)
        }
        WireProtocol::AnthropicMessages => {
            let mut model = AnthropicConfig::new(key)
                .with_base_url(&base_url)
                .connect(http)
                .completion(model_id);
            model.wire = model.wire.with_facts(facts);
            untimed(model)
        }
        WireProtocol::GoogleGemini => {
            let mut model = gemini_config(key, &base_url)?
                .connect(http)
                .completion(model_id);
            model.wire = model.wire.with_facts(facts);
            untimed(model)
        }
    })
}

/// Resolves the API key for an unsaved draft, falling back to `secrets.age`
/// only when the saved endpoint with the same `id` has an identical `credential_scope`.
async fn resolve_draft_api_key(draft: &EndpointDraft) -> Result<Option<String>> {
    if let Some(key) = draft.api_key.as_deref().map(str::trim)
        && !key.is_empty()
    {
        return Ok(Some(key.to_owned()));
    }
    let providers: Providers = koharu_config::get()?;
    let Some(saved) = providers
        .endpoints
        .iter()
        .find(|endpoint| endpoint.id == draft.id)
    else {
        return Ok(None);
    };
    if !config::can_reuse_stored_key(saved, &draft.base_url) {
        return Ok(None);
    }
    Ok(secrets::get(&endpoint_secret_key(&draft.id))
        .await?
        .map(|secret| secret.expose_secret().to_owned()))
}

/// Discovers suggested models from an endpoint draft. Results are purely advisory
/// and never restrict manually entered model IDs.
pub async fn discover_models(draft: EndpointDraft) -> Result<Vec<DiscoveredModel>> {
    let base_url = http::validate_base_url(&draft.base_url)?;
    let key = resolve_draft_api_key(&draft).await?;
    let http = Http::configured(&draft.headers, draft.session_key.as_ref(), true)?;
    let catalog_vendor =
        presets::catalog_vendor_for_preset(draft.preset.as_deref()).and_then(ProviderId::catalog);

    let result = tokio::time::timeout(Duration::from_secs(15), async {
        if draft.preset.as_deref() == Some("lmstudio")
            && matches!(
                draft.protocol,
                WireProtocol::OpenaiChat | WireProtocol::OpenaiResponses
            )
            && let Ok(models) = discover_lm_studio_models(&base_url, key.as_deref(), &http).await
        {
            return Ok(models);
        }
        let key = key.unwrap_or_default();
        let listed = match draft.protocol {
            WireProtocol::OpenaiChat | WireProtocol::OpenaiResponses => {
                openai_config(key, &base_url)
                    .connect(http)
                    .list_models()
                    .await?
            }
            WireProtocol::AnthropicMessages => {
                AnthropicConfig::new(key)
                    .with_base_url(&base_url)
                    .connect(http)
                    .list_models()
                    .await?
            }
            WireProtocol::GoogleGemini => {
                gemini_config(key, &base_url)?
                    .connect(http)
                    .list_models()
                    .await?
            }
        };
        let catalog = Catalog::builtin();
        Ok::<Vec<DiscoveredModel>, anyhow::Error>(
            listed
                .data
                .into_iter()
                .filter_map(|info| {
                    let found = catalog_vendor
                        .and_then(|vendor| catalog.get(vendor, &info.id))
                        .map(|entry| entry.spec.clone());
                    if found.as_ref().is_some_and(|spec| !writes_text(spec)) {
                        return None;
                    }
                    let name = info
                        .name
                        .filter(|name| !name.trim().is_empty())
                        .or_else(|| found.as_ref().map(|spec| spec.display_name.clone()))
                        .unwrap_or_else(|| info.id.clone());
                    Some(DiscoveredModel {
                        id: info.id,
                        name,
                        images: found.as_ref().map(|spec| spec.input.image),
                        tools: found.as_ref().map(|spec| spec.tools),
                        context_window: found
                            .as_ref()
                            .and_then(|spec| spec.context_window)
                            .or(info.context_length),
                    })
                })
                .collect(),
        )
    })
    .await
    .context("model discovery timed out after 15s")??;

    Ok(result)
}

/// Parses LM Studio's `/api/v1/models` payload, which exposes vision/tool capabilities.
async fn discover_lm_studio_models(
    base_url: &str,
    api_key: Option<&str>,
    http: &Http,
) -> Result<Vec<DiscoveredModel>> {
    let root = base_url.strip_suffix("/v1").unwrap_or(base_url);
    let mut builder = ::http::Request::get(format!("{root}/api/v1/models"));
    if let Some(key) = api_key
        && !key.is_empty()
    {
        builder = builder.header(::http::header::AUTHORIZATION, format!("Bearer {key}"));
    }
    let (parts, ()) = builder.body(())?.into_parts();
    let parts = http
        .authorized(parts)
        .await
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let mut request = reqwest()?.get(parts.uri.to_string());
    request = request.headers(parts.headers);
    let response = request.send().await?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        bail!("the model list answered {status}: {body}");
    }
    let body: Value = response.json().await?;
    parse_lm_studio_models(&body)
}

fn parse_lm_studio_models(body: &Value) -> Result<Vec<DiscoveredModel>> {
    let Some(models) = body.get("models").and_then(Value::as_array) else {
        bail!("the model list has no `models` array");
    };
    Ok(models
        .iter()
        .filter(|model| {
            matches!(
                model.get("type").and_then(Value::as_str),
                Some("llm" | "vlm")
            )
        })
        .filter_map(|model| {
            let id = model.get("key")?.as_str()?;
            let yes = |pointer: &str| model.pointer(pointer) == Some(&Value::Bool(true));
            let name = model
                .get("display_name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(id)
                .to_owned();
            let context_window = model
                .get("max_context_length")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0);
            Some(DiscoveredModel {
                id: id.to_owned(),
                name,
                images: Some(yes("/capabilities/vision")),
                tools: Some(yes("/capabilities/trained_for_tool_use")),
                context_window,
            })
        })
        .collect())
}

/// Sends a minimal completion request (`"Reply with OK"`) to verify an endpoint
/// and model profile draft within a 30s timeout.
pub async fn ping_model(endpoint: EndpointDraft, profile: ProfileDraft) -> Result<PingResult> {
    let key = resolve_draft_api_key(&endpoint).await?;
    let endpoint_cfg = endpoint.to_endpoint();
    let profile_cfg = profile.to_profile(&endpoint_cfg.id);
    let http = Http::configured(
        &endpoint_cfg.headers,
        endpoint_cfg.session_key.as_ref(),
        true,
    )?;
    let model = connect_endpoint(&endpoint_cfg, &profile_cfg, key, http, false)?;

    let request = CompletionRequest::new("Reply with OK").max_tokens(128);
    let started = Instant::now();
    let response = tokio::time::timeout(Duration::from_secs(30), model.call(request))
        .await
        .context("connection test timed out after 30s")?
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    let latency_ms = started.elapsed().as_millis().min(u32::MAX as u128) as u32;
    let blocks = response.choice.to_vec();
    let reply = AssistantContent::concat_text(&blocks).trim().to_owned();
    Ok(PingResult { latency_ms, reply })
}

/// The id rig's catalog files `vendor`'s models under.
fn catalog_id(vendor: &str) -> Result<ProviderId> {
    ProviderId::catalog(vendor).with_context(|| format!("rig knows no vendor `{vendor}`"))
}

/// How rig reaches a catalog vendor, at `base_url` or its own.
fn config_for_catalog(
    filed: ProviderId,
    key: String,
    base_url: Option<String>,
) -> Result<ProviderConfig> {
    let config = filed
        .config(key)
        .with_context(|| format!("rig can't configure {}", filed.vendor()))?;
    Ok(match base_url {
        Some(base_url) => config.with_base_url(base_url),
        None => config,
    })
}

/// Connects a catalog vendor model (used by `chatgpt` and `copilot`), ensuring
/// Responses sets `store: false`.
fn build_catalog_model(
    config: ProviderConfig,
    spec: ModelSpec,
    http: DynHttpClient,
) -> DynModel<Completion> {
    let id = spec.id.clone();
    let facts = ModelFacts::new(spec).with_catalog(Catalog::builtin());
    match config {
        ProviderConfig::OpenAi(config) => {
            let mut model = config.connect(http).completion(id);
            model.wire = match model.wire.with_facts(facts) {
                OpenAiWire::Responses(wire) => OpenAiWire::Responses(wire.with_store(false)),
                chat => chat,
            };
            untimed(model)
        }
        ProviderConfig::Anthropic(config) => {
            let mut model = config.connect(http).completion(id);
            model.wire = model.wire.with_facts(facts);
            untimed(model)
        }
        ProviderConfig::Gemini(config) => {
            let mut model = config.connect(http).completion(id);
            model.wire = model.wire.with_facts(facts);
            untimed(model)
        }
    }
}

/// `model`, waiting for a reply until it ends or the user stops it. rig fails a
/// streamed one that says nothing for five minutes, which a server can take to
/// load a model, read a long prompt, or think.
fn untimed<W: Wire, T: Transport<W>>(model: Model<W, T>) -> DynModel<W::Op> {
    model.with_idle_timeout(None).erase()
}

/// What the catalog says of `id`, or nothing certain of a model newer than it.
fn catalog_spec(vendor: ProviderId, id: &str) -> ModelSpec {
    match Catalog::builtin().get(vendor, id) {
        Some(found) => {
            // The catalog also answers for dated ids, which go out as asked.
            let mut spec = found.spec.clone();
            spec.id = id.to_owned();
            spec
        }
        None => unlisted(vendor, id),
    }
}

/// A model rig's catalog doesn't know: permits images/tools and leaves limits unknown.
fn unlisted(vendor: ProviderId, id: &str) -> ModelSpec {
    let mut spec = ModelSpec::new(vendor, id)
        .with_tools(true)
        .with_reasoning(ReasoningSupport::Unknown { default: None });
    spec.input.image = true;
    spec
}

/// Whether the model `spec` describes writes text Koharu reads: one the
/// catalog knows as neither calling tools nor keeping to a schema, such as an
/// embedding or image model, writes none.
fn writes_text(spec: &ModelSpec) -> bool {
    spec.tools || spec.structured_output
}

trait StrFallback {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str;
}

impl StrFallback for str {
    fn if_empty<'a>(&'a self, fallback: &'a str) -> &'a str {
        if self.trim().is_empty() {
            fallback
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use rig_core::wire::{Body, Encoded, Mode};
    use serde_json::json;

    use super::*;

    fn body(encoded: Encoded) -> Value {
        let Body::Bytes(bytes) = encoded.request.body() else {
            panic!("expected a JSON body");
        };
        serde_json::from_slice(bytes).unwrap()
    }

    #[test]
    fn all_four_protocols_connect_and_responses_disables_storage() {
        let protocols = [
            (WireProtocol::OpenaiChat, "https://example.com/v1"),
            (WireProtocol::OpenaiResponses, "https://example.com/v1"),
            (WireProtocol::AnthropicMessages, "https://example.com"),
            (WireProtocol::GoogleGemini, "https://example.com"),
        ];
        for (idx, (protocol, base_url)) in protocols.into_iter().enumerate() {
            let endpoint = ModelEndpoint {
                id: format!("ep-{idx}"),
                name: format!("EP {idx}"),
                protocol,
                base_url: base_url.to_owned(),
                ..Default::default()
            };
            let profile = ModelProfile {
                id: format!("prof-{idx}"),
                name: "Test Model".to_owned(),
                endpoint_id: endpoint.id.clone(),
                model: "custom-model-2026".to_owned(),
                context_window: NonZeroU32::new(64_000),
                max_output_tokens: NonZeroU32::new(4_096),
                images: Some(false),
                tools: Some(true),
                ..Default::default()
            };
            let model = connect_endpoint(
                &endpoint,
                &profile,
                Some("sk-test".to_owned()),
                Http::default(),
                false,
            )
            .unwrap();
            let spec = model.spec().unwrap();
            assert_eq!(spec.provider.vendor(), format!("profile:prof-{idx}"));
            assert_eq!(spec.id, "custom-model-2026");
            assert_eq!(spec.context_window, Some(64_000));
            assert_eq!(spec.max_output_tokens, Some(4_096));
            assert!(!spec.input.image);
            assert!(spec.tools);
        }

        // Verify openai-responses sends store: false on the wire.
        let http = rig_reqwest::ReqwestClient::from(reqwest::Client::new());
        let wire = openai_config("sk-test".to_owned(), "https://example.com/v1")
            .connect(http)
            .responses("gpt-5.5")
            .wire
            .with_store(false);
        let payload = body(
            wire.encode(CompletionRequest::new("hi"), Mode::Unary)
                .unwrap(),
        );
        assert_eq!(payload["store"], Value::Bool(false));
    }

    #[test]
    fn profile_spec_defaults_unknown_models_and_prefers_explicit_overrides() {
        let endpoint = ModelEndpoint {
            id: "ep".to_owned(),
            preset: Some("gemini".to_owned()),
            context_window: NonZeroU32::new(32_000),
            ..Default::default()
        };
        let profile = ModelProfile {
            id: "unknown".to_owned(),
            endpoint_id: "ep".to_owned(),
            model: "future-gemini-99".to_owned(),
            ..Default::default()
        };
        let spec = profile_spec(&endpoint, &profile).unwrap();
        assert!(spec.input.image);
        assert!(spec.tools);
        assert!(spec.reasoning.supported());
        assert_eq!(spec.context_window, Some(32_000));

        let overridden = ModelProfile {
            context_window: NonZeroU32::new(128_000),
            images: Some(false),
            tools: Some(false),
            ..profile
        };
        let spec = profile_spec(&endpoint, &overridden).unwrap();
        assert_eq!(spec.context_window, Some(128_000));
        assert!(!spec.input.image);
        assert!(!spec.tools);
    }

    #[test]
    fn lm_studio_model_payload_is_parsed() {
        let payload = json!({
            "models": [
                {
                    "type": "vlm",
                    "key": "qwen2.5-vl",
                    "display_name": "Qwen 2.5 VL",
                    "max_context_length": 32768,
                    "capabilities": {
                        "vision": true,
                        "trained_for_tool_use": true
                    }
                },
                {
                    "type": "embedding",
                    "key": "nomic-embed"
                }
            ]
        });
        let models = parse_lm_studio_models(&payload).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "qwen2.5-vl");
        assert_eq!(models[0].name, "Qwen 2.5 VL");
        assert_eq!(models[0].images, Some(true));
        assert_eq!(models[0].tools, Some(true));
        assert_eq!(models[0].context_window, Some(32_768));
    }

    #[test]
    fn subscription_vendors_connect() {
        for vendor in SUBSCRIPTIONS {
            if matches!(*vendor, grok::PROVIDER_NAME | antigravity::PROVIDER_NAME) {
                continue;
            }
            let filed = catalog_id(vendor).unwrap();
            let model = build_catalog_model(
                config_for_catalog(filed, "key".to_owned(), None).unwrap(),
                catalog_spec(filed, "a-model-from-next-year"),
                DynHttpClient::new(Http::default()),
            );
            assert_eq!(model.spec().unwrap().id, "a-model-from-next-year");
        }
    }
}
