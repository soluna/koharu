//! Built-in provider presets exported to the UI as quick-add templates.

use std::collections::BTreeMap;

use rig_core::providers::{
    anthropic, deepseek, gemini, minimax, moonshot, ollama, openai, openrouter, xai, zai,
};
use serde::{Deserialize, Serialize};

use super::config::{SessionKeyLocation, SessionKeyMapping, StructuredOutputMode, WireProtocol};

/// Grouping shown in the UI's "Add endpoint" menu.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "kebab-case")]
pub enum PresetCategory {
    International,
    ChinaAndRelay,
    LocalServer,
    Custom,
}

/// Template values pre-filled when the user creates an endpoint from a preset.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, specta::Type)]
pub struct ProviderPreset {
    pub id: String,
    pub name: String,
    pub category: PresetCategory,
    pub protocol: WireProtocol,
    pub base_url: String,
    pub headers: BTreeMap<String, String>,
    pub session_key: Option<SessionKeyMapping>,
    pub output_mode: StructuredOutputMode,
    pub requires_api_key: bool,
}

fn header_session(name: &str) -> Option<SessionKeyMapping> {
    Some(SessionKeyMapping {
        location: SessionKeyLocation::Header,
        name: name.to_owned(),
    })
}

fn preset(
    id: &str,
    name: &str,
    category: PresetCategory,
    protocol: WireProtocol,
    base_url: &str,
) -> ProviderPreset {
    ProviderPreset {
        id: id.to_owned(),
        name: name.to_owned(),
        category,
        protocol,
        base_url: base_url.to_owned(),
        headers: BTreeMap::new(),
        session_key: None,
        output_mode: StructuredOutputMode::Auto,
        requires_api_key: true,
    }
}

/// All built-in provider presets in display order.
#[must_use]
pub fn presets() -> Vec<ProviderPreset> {
    let mut openrouter = preset(
        "openrouter",
        "OpenRouter",
        PresetCategory::International,
        WireProtocol::OpenaiChat,
        "https://openrouter.ai/api/v1",
    );
    openrouter.session_key = header_session("X-Session-Id");

    let mut opencode_go = preset(
        "opencode-go",
        "OpenCode Go",
        PresetCategory::ChinaAndRelay,
        WireProtocol::OpenaiChat,
        "https://opencode.ai/inference/go/openai/v1",
    );
    opencode_go
        .headers
        .insert("User-Agent".to_owned(), "Koharu".to_owned());
    opencode_go.session_key = header_session("x-opencode-session");

    let mut deepseek = preset(
        "deepseek",
        "DeepSeek",
        PresetCategory::ChinaAndRelay,
        WireProtocol::OpenaiChat,
        "https://api.deepseek.com/v1",
    );
    deepseek.output_mode = StructuredOutputMode::JsonObject;

    let mut minimax = preset(
        "minimax",
        "MiniMax",
        PresetCategory::ChinaAndRelay,
        WireProtocol::OpenaiChat,
        "https://api.minimax.io/v1",
    );
    minimax.output_mode = StructuredOutputMode::Prompted;

    let mut minimax_cn = preset(
        "minimax-cn",
        "MiniMax (CN)",
        PresetCategory::ChinaAndRelay,
        WireProtocol::OpenaiChat,
        "https://api.minimaxi.com/v1",
    );
    minimax_cn.output_mode = StructuredOutputMode::Prompted;

    let mut moonshot = preset(
        "moonshot",
        "Moonshot",
        PresetCategory::ChinaAndRelay,
        WireProtocol::OpenaiChat,
        "https://api.moonshot.ai/v1",
    );
    moonshot.output_mode = StructuredOutputMode::Prompted;

    let mut ollama = preset(
        "ollama",
        "Ollama",
        PresetCategory::LocalServer,
        WireProtocol::OpenaiChat,
        "http://127.0.0.1:11434/v1",
    );
    ollama.requires_api_key = false;

    let mut lmstudio = preset(
        "lmstudio",
        "LM Studio",
        PresetCategory::LocalServer,
        WireProtocol::OpenaiChat,
        "http://127.0.0.1:1234/v1",
    );
    lmstudio.requires_api_key = false;

    let mut custom = preset(
        "custom",
        "Custom",
        PresetCategory::Custom,
        WireProtocol::OpenaiChat,
        "",
    );
    custom.requires_api_key = false;

    vec![
        // International
        preset(
            "openai",
            "OpenAI",
            PresetCategory::International,
            WireProtocol::OpenaiResponses,
            "https://api.openai.com/v1",
        ),
        preset(
            "anthropic",
            "Anthropic",
            PresetCategory::International,
            WireProtocol::AnthropicMessages,
            "https://api.anthropic.com",
        ),
        preset(
            "gemini",
            "Google Gemini",
            PresetCategory::International,
            WireProtocol::GoogleGemini,
            "https://generativelanguage.googleapis.com",
        ),
        openrouter,
        preset(
            "xai",
            "xAI",
            PresetCategory::International,
            WireProtocol::OpenaiResponses,
            "https://api.x.ai/v1",
        ),
        // China & Relay
        opencode_go,
        deepseek,
        preset(
            "volcengine",
            "Volcengine Ark",
            PresetCategory::ChinaAndRelay,
            WireProtocol::OpenaiChat,
            "https://ark.cn-beijing.volces.com/api/v3",
        ),
        minimax,
        minimax_cn,
        preset(
            "siliconflow",
            "SiliconFlow",
            PresetCategory::ChinaAndRelay,
            WireProtocol::OpenaiChat,
            "https://api.siliconflow.cn/v1",
        ),
        preset(
            "dashscope",
            "DashScope",
            PresetCategory::ChinaAndRelay,
            WireProtocol::OpenaiChat,
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
        ),
        preset(
            "zhipu",
            "Zhipu",
            PresetCategory::ChinaAndRelay,
            WireProtocol::OpenaiChat,
            "https://open.bigmodel.cn/api/paas/v4",
        ),
        moonshot,
        // Local servers
        ollama,
        lmstudio,
        // Custom
        custom,
    ]
}

/// rig's catalog vendor name used purely as optional reference metadata for a preset.
pub(crate) fn catalog_vendor_for_preset(preset: Option<&str>) -> Option<&'static str> {
    match preset? {
        "openai" => Some(openai::PROVIDER_NAME),
        "anthropic" => Some(anthropic::PROVIDER_NAME),
        "gemini" => Some(gemini::PROVIDER_NAME),
        "openrouter" => Some(openrouter::PROVIDER_NAME),
        "xai" => Some(xai::PROVIDER_NAME),
        "deepseek" => Some(deepseek::PROVIDER_NAME),
        "minimax" | "minimax-cn" => Some(minimax::PROVIDER_NAME),
        "moonshot" => Some(moonshot::PROVIDER_NAME),
        "zhipu" => Some(zai::PROVIDER_NAME),
        "ollama" => Some(ollama::PROVIDER_NAME),
        _ => None,
    }
}
