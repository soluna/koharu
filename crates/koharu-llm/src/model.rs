//! How each model keeps to a JSON schema, driven by endpoint/profile policy.

use std::{
    collections::BTreeMap,
    sync::{OnceLock, RwLock},
};

use rig_agent::agent::{
    AgentBuilder, AgentHook, HookContext, ModelTurnAction, ModelTurnFinished, OutcomeAction,
    OutcomeEvent, OutputMode,
};
use rig_core::{
    completion::{AssistantContent, FinishReason},
    driver::DynModel,
    effect::Answered,
    error::{ErrorKind, ErrorReport},
    operation::Completion,
    providers::{chatgpt, copilot},
    structured_output::json_in_text,
};
use serde::de::IgnoredAny;
use serde_json::{Value, json};

use crate::hosted::{ModelEndpoint, ModelProfile, Providers, StructuredOutputMode, WireProtocol};

/// Resolved structured-output strategy for a connected model.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnswerPolicy {
    pub(crate) mode: OutputMode,
    pub(crate) params: Option<Value>,
}

fn policy_registry() -> &'static RwLock<BTreeMap<String, AnswerPolicy>> {
    static REGISTRY: OnceLock<RwLock<BTreeMap<String, AnswerPolicy>>> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(BTreeMap::new()))
}

/// Records the resolved policy for a `profile:<id>` vendor so `answers()` can
/// apply it without changing its public signature.
pub(crate) fn register_policy(vendor_key: &str, policy: AnswerPolicy) {
    let mut map = policy_registry()
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    map.insert(vendor_key.to_owned(), policy);
}

/// Resolves the structured-output mode and extra request parameters for a profile.
pub(crate) fn resolve_answer_policy(
    endpoint: &ModelEndpoint,
    profile: &ModelProfile,
) -> AnswerPolicy {
    let effective = profile.output_mode.unwrap_or(endpoint.output_mode);
    match effective {
        StructuredOutputMode::Native => AnswerPolicy {
            mode: OutputMode::Native,
            params: None,
        },
        StructuredOutputMode::JsonObject => AnswerPolicy {
            mode: OutputMode::Prompted,
            params: Some(json!({"response_format": {"type": "json_object"}})),
        },
        StructuredOutputMode::Prompted => AnswerPolicy {
            mode: OutputMode::Prompted,
            params: None,
        },
        StructuredOutputMode::Auto => match endpoint.preset.as_deref() {
            Some("openrouter") => AnswerPolicy {
                mode: OutputMode::Native,
                params: Some(json!({"provider": {"require_parameters": true}})),
            },
            Some("deepseek") => AnswerPolicy {
                mode: OutputMode::Prompted,
                params: Some(json!({"response_format": {"type": "json_object"}})),
            },
            Some("huggingface" | "minimax" | "minimax-cn" | "moonshot" | "together") => {
                AnswerPolicy {
                    mode: OutputMode::Prompted,
                    params: None,
                }
            }
            _ => match endpoint.protocol {
                WireProtocol::OpenaiChat => AnswerPolicy {
                    mode: OutputMode::Prompted,
                    params: None,
                },
                WireProtocol::OpenaiResponses
                | WireProtocol::AnthropicMessages
                | WireProtocol::GoogleGemini => AnswerPolicy {
                    mode: OutputMode::Native,
                    params: None,
                },
            },
        },
    }
}

fn policy_for_vendor(vendor: &str) -> AnswerPolicy {
    if let Some(profile_id) = vendor.strip_prefix("profile:") {
        if let Ok(providers) = koharu_config::get::<Providers>()
            && let Some(profile) = providers
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
            && let Some(endpoint) = providers
                .endpoints
                .iter()
                .find(|endpoint| endpoint.id == profile.endpoint_id)
        {
            return resolve_answer_policy(endpoint, profile);
        }
        if let Some(policy) = policy_registry()
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(vendor)
            .cloned()
        {
            return policy;
        }
        return AnswerPolicy {
            mode: OutputMode::Prompted,
            params: None,
        };
    }
    // Copilot relays to vendors that may not all take a schema; ChatGPT's
    // catalog entry also needs prompted output.
    if matches!(vendor, chatgpt::PROVIDER_NAME | copilot::PROVIDER_NAME) {
        return AnswerPolicy {
            mode: OutputMode::Prompted,
            params: None,
        };
    }
    AnswerPolicy {
        mode: OutputMode::Native,
        params: None,
    }
}

/// rig's agent builder on `model`, asking for answers `schema` describes in
/// the way its endpoint/profile keeps to one. An answer that doesn't fit it is
/// asked for once more, and fails the run if that one doesn't either.
#[must_use]
pub fn answers(model: &DynModel<Completion>, schema: schemars::Schema) -> AgentBuilder {
    let vendor = model.spec().map_or("", |spec| spec.provider.vendor());
    let policy = policy_for_vendor(vendor);
    let builder = AgentBuilder::new(model.clone())
        .output_schema_raw(schema)
        .output_mode(policy.mode)
        .default_max_turns(2)
        .add_hook(Whole);
    match policy.params {
        Some(params) => builder.additional_params(params),
        None => builder,
    }
}

/// Stops a run at an answer its provider filtered, or its token limit cut off:
/// asked for again, the cut one would have less room, as it goes with the
/// request.
struct Whole;

impl AgentHook for Whole {
    /// A filtered answer is refused, as a blocked request is.
    async fn on_outcome(&self, _ctx: &HookContext, event: OutcomeEvent<'_>) -> OutcomeAction {
        match event.outcome {
            Ok(Answered::Completion(answer))
                if answer.finish_reason() == Some(FinishReason::ContentFilter) =>
            {
                OutcomeAction::replace(Err(ErrorReport {
                    refusal: true,
                    ..ErrorReport::new(ErrorKind::Provider, "the provider blocked the answer")
                }))
            }
            _ => OutcomeAction::proceed(),
        }
    }

    async fn on_model_turn_finished(
        &self,
        _ctx: &HookContext,
        event: ModelTurnFinished<'_>,
    ) -> ModelTurnAction {
        let answer = AssistantContent::concat_text(event.content);
        if event.finish_reason == Some(&FinishReason::Length)
            && json_in_text::<IgnoredAny>(&answer).is_err()
        {
            return ModelTurnAction::stop("the model's answer ran on too long and was cut off");
        }
        ModelTurnAction::Continue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(
        preset: Option<&str>,
        protocol: WireProtocol,
        output_mode: StructuredOutputMode,
    ) -> ModelEndpoint {
        ModelEndpoint {
            id: "ep".to_owned(),
            preset: preset.map(str::to_owned),
            protocol,
            output_mode,
            ..Default::default()
        }
    }

    fn prof(output_mode: Option<StructuredOutputMode>) -> ModelProfile {
        ModelProfile {
            id: "p".to_owned(),
            endpoint_id: "ep".to_owned(),
            model: "m".to_owned(),
            output_mode,
            ..Default::default()
        }
    }

    #[test]
    fn auto_policy_matches_presets_and_protocols() {
        let openrouter = resolve_answer_policy(
            &ep(
                Some("openrouter"),
                WireProtocol::OpenaiChat,
                StructuredOutputMode::Auto,
            ),
            &prof(None),
        );
        assert_eq!(openrouter.mode, OutputMode::Native);
        assert_eq!(
            openrouter.params,
            Some(json!({"provider": {"require_parameters": true}}))
        );

        let deepseek = resolve_answer_policy(
            &ep(
                Some("deepseek"),
                WireProtocol::OpenaiChat,
                StructuredOutputMode::Auto,
            ),
            &prof(None),
        );
        assert_eq!(deepseek.mode, OutputMode::Prompted);
        assert_eq!(
            deepseek.params,
            Some(json!({"response_format": {"type": "json_object"}}))
        );

        for preset in [
            "huggingface",
            "minimax",
            "minimax-cn",
            "moonshot",
            "together",
        ] {
            let prompted = resolve_answer_policy(
                &ep(
                    Some(preset),
                    WireProtocol::OpenaiResponses,
                    StructuredOutputMode::Auto,
                ),
                &prof(None),
            );
            assert_eq!(prompted.mode, OutputMode::Prompted);
            assert_eq!(prompted.params, None);
        }

        let chat = resolve_answer_policy(
            &ep(None, WireProtocol::OpenaiChat, StructuredOutputMode::Auto),
            &prof(None),
        );
        assert_eq!(chat.mode, OutputMode::Prompted);
        assert_eq!(chat.params, None);

        for protocol in [
            WireProtocol::OpenaiResponses,
            WireProtocol::AnthropicMessages,
            WireProtocol::GoogleGemini,
        ] {
            let native =
                resolve_answer_policy(&ep(None, protocol, StructuredOutputMode::Auto), &prof(None));
            assert_eq!(native.mode, OutputMode::Native);
            assert_eq!(native.params, None);
        }
    }

    #[test]
    fn explicit_overrides_beat_auto_and_endpoint_defaults() {
        let native = resolve_answer_policy(
            &ep(
                Some("deepseek"),
                WireProtocol::OpenaiChat,
                StructuredOutputMode::Auto,
            ),
            &prof(Some(StructuredOutputMode::Native)),
        );
        assert_eq!(native.mode, OutputMode::Native);
        assert_eq!(native.params, None);

        let json_obj = resolve_answer_policy(
            &ep(
                Some("openai"),
                WireProtocol::OpenaiResponses,
                StructuredOutputMode::Native,
            ),
            &prof(Some(StructuredOutputMode::JsonObject)),
        );
        assert_eq!(json_obj.mode, OutputMode::Prompted);
        assert_eq!(
            json_obj.params,
            Some(json!({"response_format": {"type": "json_object"}}))
        );

        let prompted = resolve_answer_policy(
            &ep(
                Some("openrouter"),
                WireProtocol::OpenaiChat,
                StructuredOutputMode::JsonObject,
            ),
            &prof(Some(StructuredOutputMode::Prompted)),
        );
        assert_eq!(prompted.mode, OutputMode::Prompted);
        assert_eq!(prompted.params, None);
    }

    #[test]
    fn policy_for_vendor_reads_registered_profile_policy() {
        let key = "profile:unit-test-registered-deepseek";
        register_policy(
            key,
            AnswerPolicy {
                mode: OutputMode::Prompted,
                params: Some(json!({"response_format": {"type": "json_object"}})),
            },
        );
        let resolved = policy_for_vendor(key);
        assert_eq!(resolved.mode, OutputMode::Prompted);
        assert_eq!(
            resolved.params,
            Some(json!({"response_format": {"type": "json_object"}}))
        );
        assert_eq!(
            policy_for_vendor(copilot::PROVIDER_NAME).mode,
            OutputMode::Prompted
        );
        assert_eq!(
            policy_for_vendor(chatgpt::PROVIDER_NAME).mode,
            OutputMode::Prompted
        );
    }
}
