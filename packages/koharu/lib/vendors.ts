import type { TFunction } from 'i18next'

import type { PresetCategory, StructuredOutputMode, WireProtocol } from '@koharu/ipc/protocol'

/** Known brand names by vendor/preset id; others fall back to their own id. */
const vendorNames: Record<string, string> = {
  openai: 'OpenAI',
  anthropic: 'Anthropic',
  'gcp.gemini': 'Google Gemini',
  gemini: 'Google Gemini',
  xai: 'xAI',
  deepseek: 'DeepSeek',
  minimax: 'MiniMax',
  'minimax-cn': 'MiniMax (CN)',
  moonshot: 'Moonshot AI',
  zai: 'Z.ai',
  zhipu: 'Zhipu',
  mistral: 'Mistral AI',
  xiaomimimo: 'Xiaomi MiMo',
  cohere: 'Cohere',
  openrouter: 'OpenRouter',
  opencode: 'OpenCode Zen',
  'opencode-go': 'OpenCode Go',
  volcengine: 'Volcengine Ark',
  siliconflow: 'SiliconFlow',
  dashscope: 'DashScope',
  groq: 'Groq',
  together: 'Together AI',
  huggingface: 'Hugging Face',
  venice: 'Venice',
  doubleword: 'Doubleword',
  chatgpt: 'ChatGPT',
  copilot: 'GitHub Copilot',
  grok: 'Grok',
  antigravity: 'Google Antigravity',
  ollama: 'Ollama',
  lmstudio: 'LM Studio',
  koharu: 'Koharu',
}

/** Localized fallback name for a vendor or preset id. */
export function vendorName(vendor: string, t: TFunction): string {
  if (vendor === 'custom') return t('settings.providers.customPreset')
  return vendorNames[vendor] ?? vendor
}

export function protocolLabel(protocol: WireProtocol, t: TFunction): string {
  switch (protocol) {
    case 'openai-chat':
      return t('settings.providers.protocols.openaiChat')
    case 'openai-responses':
      return t('settings.providers.protocols.openaiResponses')
    case 'anthropic-messages':
      return t('settings.providers.protocols.anthropicMessages')
    case 'google-gemini':
      return t('settings.providers.protocols.googleGemini')
  }
}

export function presetCategoryLabel(category: PresetCategory, t: TFunction): string {
  switch (category) {
    case 'international':
      return t('settings.providers.categories.international')
    case 'china-and-relay':
      return t('settings.providers.categories.chinaAndRelay')
    case 'local-server':
      return t('settings.providers.categories.localServer')
    case 'custom':
      return t('settings.providers.categories.custom')
  }
}

export function outputModeLabel(mode: StructuredOutputMode, t: TFunction): string {
  switch (mode) {
    case 'auto':
      return t('settings.providers.outputModes.auto')
    case 'native':
      return t('settings.providers.outputModes.native')
    case 'json-object':
      return t('settings.providers.outputModes.jsonObject')
    case 'prompted':
      return t('settings.providers.outputModes.prompted')
  }
}
