//! The preferences: `config.toml`'s sections, each handed to its owner when
//! saved, and each endpoint's API key or subscription vendor's sign-in.

use std::{collections::BTreeMap, sync::Arc};

use futures::future::{AbortHandle, Abortable};
use koharu_agent::AgentConfig;
use koharu_config::secrets::SecretString;
use koharu_llm::{
    DiscoveredModel, EndpointDraft, Model, PingResult, ProfileDraft, ProviderPreset, Providers,
    SUBSCRIPTIONS, SignInPrompt,
};
use koharu_pipeline::PipelineConfig;
use koharu_renderer::RendererConfig;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::{State, ipc::Channel};

use super::Result;
use crate::app::App;

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct Preferences {
    pub pipeline: PipelineConfig,
    pub renderer: RendererConfig,
    pub agent: AgentConfig,
    pub providers: Providers,
}

fn preferences() -> anyhow::Result<Preferences> {
    Ok(Preferences {
        pipeline: koharu_config::get()?,
        renderer: koharu_config::get()?,
        agent: koharu_config::get()?,
        providers: koharu_config::get()?,
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_preferences() -> Result<Preferences> {
    Ok(preferences()?)
}

/// Saves every section, removes secrets for deleted endpoints, hands each
/// section to its owner, and answers them as the file holds them now.
#[tauri::command]
#[specta::specta]
pub async fn save_preferences(
    app: State<'_, Arc<App>>,
    preferences: Preferences,
) -> Result<Preferences> {
    let app = Arc::clone(&app);
    let (saved, removed_endpoint_ids) =
        tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let Preferences {
                pipeline,
                renderer,
                agent,
                providers,
            } = preferences;
            let previous: Providers = koharu_config::get()?;
            let removed_endpoint_ids: Vec<String> = previous
                .endpoints
                .iter()
                .filter(|old| !providers.endpoints.iter().any(|next| next.id == old.id))
                .map(|old| old.id.clone())
                .collect();
            koharu_config::update(|section: &mut PipelineConfig| *section = pipeline)?;
            koharu_config::update(|section: &mut RendererConfig| *section = renderer)?;
            koharu_config::update(|section: &mut AgentConfig| *section = agent)?;
            koharu_config::update(|section: &mut Providers| *section = providers)?;
            let saved = self::preferences()?;
            app.pipeline.set_config(saved.pipeline.clone());
            // The preferences are saved by now, so a page that fails to redraw
            // with them doesn't fail the save.
            if let Err(error) = app.refresh() {
                tracing::error!("failed to show the project: {error:#}");
            }
            Ok((saved, removed_endpoint_ids))
        })
        .await??;
    for endpoint_id in removed_endpoint_ids {
        let secret_key = koharu_llm::endpoint_secret_key(&endpoint_id);
        if let Err(error) = koharu_config::secrets::delete(&secret_key).await {
            tracing::warn!("failed to remove API key for endpoint `{endpoint_id}`: {error:#}");
        }
    }
    Ok(saved)
}

/// Configured profile models, signed-in subscription models, and optionally local models.
#[tauri::command]
#[specta::specta]
pub async fn list_models() -> Vec<Model> {
    koharu_llm::models().await
}

/// Built-in local GGUF models, independent of `providers.show_local_models`.
#[tauri::command]
#[specta::specta]
pub fn list_local_models() -> Vec<Model> {
    koharu_llm::local_models()
}

/// Built-in provider presets offered when adding a new endpoint.
#[tauri::command]
#[specta::specta]
pub fn list_provider_presets() -> Vec<ProviderPreset> {
    koharu_llm::presets()
}

/// A subscription vendor and whether its sign-in is active.
#[derive(Clone, Debug, Serialize, Type)]
pub struct Vendor {
    pub name: String,
    pub connected: bool,
}

/// Subscription accounts Koharu supports (`chatgpt`, `copilot`, `grok`, `antigravity`).
#[tauri::command]
#[specta::specta]
pub async fn list_subscriptions() -> Result<Vec<Vendor>> {
    let mut vendors = Vec::with_capacity(SUBSCRIPTIONS.len());
    for &name in SUBSCRIPTIONS {
        vendors.push(Vendor {
            name: name.to_owned(),
            connected: koharu_llm::connected(name).await?,
        });
    }
    Ok(vendors)
}

/// Map of configured `endpoint.id` -> whether an encrypted API key is stored.
#[tauri::command]
#[specta::specta]
pub async fn list_endpoint_credentials() -> Result<BTreeMap<String, bool>> {
    let providers: Providers = tokio::task::spawn_blocking(koharu_config::get).await??;
    let mut status = BTreeMap::new();
    for endpoint in providers.endpoints {
        let secret_key = koharu_llm::endpoint_secret_key(&endpoint.id);
        status.insert(
            endpoint.id,
            koharu_config::secrets::get(&secret_key).await?.is_some(),
        );
    }
    Ok(status)
}

/// Stores an endpoint's API key encrypted under `endpoint:<id>`, or removes it.
#[tauri::command]
#[specta::specta]
pub async fn set_endpoint_api_key(endpoint_id: String, key: Option<String>) -> Result<()> {
    let endpoint_id = endpoint_id.trim();
    if endpoint_id.is_empty() {
        return Err(anyhow::anyhow!("endpoint ID must not be empty").into());
    }
    let secret_key = koharu_llm::endpoint_secret_key(endpoint_id);
    match key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => koharu_config::secrets::set(&secret_key, SecretString::from(key)).await?,
        None => koharu_config::secrets::delete(&secret_key).await?,
    }
    Ok(())
}

/// Discovers suggested models from an endpoint draft (advisory only).
#[tauri::command]
#[specta::specta]
pub async fn discover_endpoint_models(draft: EndpointDraft) -> Result<Vec<DiscoveredModel>> {
    Ok(koharu_llm::discover_models(draft).await?)
}

/// Tests an endpoint/profile draft with a minimal completion request.
#[tauri::command]
#[specta::specta]
pub async fn ping_model(endpoint: EndpointDraft, profile: ProfileDraft) -> Result<PingResult> {
    Ok(koharu_llm::ping_model(endpoint, profile).await?)
}

/// The sign-in waiting for the user, which the next one or `stop_sign_in`
/// ends.
static SIGNING_IN: Mutex<Option<AbortHandle>> = Mutex::new(None);

/// Signs in to `vendor`, one that signs in, in place of the sign-in
/// waiting; `on_prompt` hears what the user must do. A stopped sign-in ends
/// without one.
#[tauri::command]
#[specta::specta]
pub async fn sign_in(vendor: String, on_prompt: Channel<SignInPrompt>) -> Result<()> {
    let (stop, stopped) = AbortHandle::new_pair();
    if let Some(waiting) = SIGNING_IN.lock().replace(stop) {
        waiting.abort();
    }
    let signed_in = koharu_llm::sign_in(&vendor, move |prompt| {
        let _ = on_prompt.send(prompt);
    });
    Ok(Abortable::new(signed_in, stopped).await.unwrap_or(Ok(()))?)
}

/// Stops the sign-in waiting for the user.
#[tauri::command]
#[specta::specta]
pub fn stop_sign_in() {
    if let Some(waiting) = SIGNING_IN.lock().take() {
        waiting.abort();
    }
}

/// Signs out of `vendor`: the vendor revokes the sign-in, and Koharu
/// deletes it.
#[tauri::command]
#[specta::specta]
pub async fn sign_out(vendor: String) -> Result<()> {
    Ok(koharu_llm::sign_out(&vendor).await?)
}
