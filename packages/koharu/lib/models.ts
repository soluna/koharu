import type { TFunction } from 'i18next'

import { vendorName } from '@/lib/vendors'
import type {
  Detector,
  Inpainter,
  Model,
  ModelEndpoint,
  ModelProfile,
  ProviderPreset,
  Recognizer,
} from '@koharu/ipc/protocol'

/** The pipeline's models by id, as the backend names them; product names stay untranslated. */
export const detectors: Record<Detector, string> = {
  'koharu-layout-highres': 'Koharu Layout HighRes',
}

export const recognizers: Record<Recognizer, string> = {
  'manga-ocr-ar': 'Manga OCR AR',
  'baberu-ocr': 'Baberu OCR',
  'hayai-ocr': 'Hayai OCR',
  'paddle-ocr-vl': 'PaddleOCR-VL',
}

export const inpainters: Record<Inpainter, string> = {
  lama: 'LaMa',
  'flux3-klein': 'FLUX.3 Klein',
  'qwen-image': 'Qwen-Image 2.1 Turbo',
  'qwen-image-uncensored': 'Qwen-Image 2.1 Uncensored',
  'ideogram-4.6': 'Ideogram 4.6 dev',
}

/** Off, then rig's portable reasoning levels, lowest first, as the settings write them. */
export const REASONING = ['off', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'] as const

/** A model's display name, or its reference when the list doesn't have it. */
export function modelName(models: Model[], reference: string | null | undefined): string {
  if (!reference) return ''
  return models.find((model) => model.reference === reference)?.name ?? reference
}

/** A model's group label (endpoint name, subscription name, or `Koharu`), falling back to vendor. */
export function modelGroup(
  models: Model[],
  reference: string | null | undefined,
  t: TFunction,
): string {
  if (!reference) return ''
  const matched = models.find((model) => model.reference === reference)
  if (matched?.group) return matched.group
  return vendorName(vendorOf(reference), t)
}

/** A model's prefix/vendor, from its `prefix/id` reference. */
export function vendorOf(reference: string): string {
  return reference.split('/', 1)[0] ?? reference
}

/** Creates a new endpoint from a built-in preset with a unique readable ID. */
export function createEndpointFromPreset(
  preset: ProviderPreset,
  existing: ModelEndpoint[],
  fallbackName: string,
): ModelEndpoint {
  const taken = new Set(existing.map((endpoint) => endpoint.id))
  let id = preset.id
  let suffix = 2
  while (taken.has(id)) {
    id = `${preset.id}-${suffix}`
    suffix += 1
  }
  const name = preset.id === 'custom' ? fallbackName : preset.name
  return {
    id,
    name: taken.has(preset.id) ? `${name} ${suffix - 1}` : name,
    enabled: true,
    preset: preset.id === 'custom' ? null : preset.id,
    protocol: preset.protocol,
    base_url: preset.base_url,
    headers: { ...preset.headers },
    session_key: preset.session_key ? { ...preset.session_key } : null,
    output_mode: preset.output_mode,
    context_window: null,
  }
}

/** Generates a unique model profile ID without requiring a backend round-trip. */
export function createModelProfile(
  endpointId: string,
  partial: Partial<ModelProfile> = {},
): ModelProfile {
  const raw =
    typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
      ? crypto.randomUUID().slice(0, 8)
      : Math.random().toString(36).slice(2, 10)
  return {
    id: partial.id ?? `${endpointId}-${raw}`,
    name: partial.name ?? '',
    enabled: partial.enabled ?? true,
    endpoint_id: endpointId,
    model: partial.model ?? '',
    context_window: partial.context_window ?? null,
    max_output_tokens: partial.max_output_tokens ?? null,
    images: partial.images ?? null,
    tools: partial.tools ?? null,
    output_mode: partial.output_mode ?? null,
  }
}
