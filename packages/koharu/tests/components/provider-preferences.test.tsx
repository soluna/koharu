import { QueryClientProvider } from '@tanstack/react-query'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ProviderPreferences } from '@/components/preferences/ProviderPreferences'
import { queryClient } from '@/lib/queries'
import { commands, type ProviderPreset, type Providers } from '@koharu/ipc/protocol'

const mockPresets: ProviderPreset[] = [
  {
    id: 'openai',
    name: 'OpenAI',
    category: 'international',
    protocol: 'openai-responses',
    base_url: 'https://api.openai.com/v1',
    headers: {},
    session_key: null,
    output_mode: 'auto',
    requires_api_key: true,
  },
  {
    id: 'deepseek',
    name: 'DeepSeek',
    category: 'china-and-relay',
    protocol: 'openai-chat',
    base_url: 'https://api.deepseek.com/v1',
    headers: {},
    session_key: null,
    output_mode: 'json-object',
    requires_api_key: true,
  },
  {
    id: 'opencode-go',
    name: 'OpenCode Go',
    category: 'china-and-relay',
    protocol: 'openai-chat',
    base_url: 'https://opencode.ai/inference/go/openai/v1',
    headers: { 'User-Agent': 'Koharu' },
    session_key: { location: 'header', name: 'x-opencode-session' },
    output_mode: 'auto',
    requires_api_key: true,
  },
  {
    id: 'custom',
    name: 'Custom',
    category: 'custom',
    protocol: 'openai-chat',
    base_url: '',
    headers: {},
    session_key: null,
    output_mode: 'auto',
    requires_api_key: false,
  },
]

function Harness({ initial, onFlush }: { initial: Providers; onFlush?: () => void }) {
  const [value, setValue] = useState(initial)
  return (
    <QueryClientProvider client={queryClient}>
      <ProviderPreferences value={value} onChange={setValue} onFlush={onFlush} />
    </QueryClientProvider>
  )
}

beforeEach(() => {
  vi.spyOn(commands, 'listProviderPresets').mockResolvedValue(mockPresets)
  vi.spyOn(commands, 'listSubscriptions').mockResolvedValue([
    { name: 'chatgpt', connected: false },
    { name: 'copilot', connected: false },
    { name: 'grok', connected: false },
    { name: 'antigravity', connected: false },
  ])
  vi.spyOn(commands, 'listEndpointCredentials').mockResolvedValue({})
  vi.spyOn(commands, 'listLocalModels').mockResolvedValue([
    {
      reference: 'koharu/gemma-4',
      name: 'Gemma 4',
      vendor: 'koharu',
      group: 'Koharu',
      source: 'local',
      endpoint_id: null,
      profile_id: null,
      images: true,
      tools: true,
    },
  ])
})

describe('ProviderPreferences', () => {
  it('adds an endpoint from empty quick presets, adds a manual model ID, fetches models, and pings', async () => {
    const user = userEvent.setup()
    vi.spyOn(commands, 'discoverEndpointModels').mockResolvedValue([
      {
        id: 'deepseek-reasoner',
        name: 'DeepSeek Reasoner',
        images: false,
        tools: true,
        context_window: 64000,
      },
    ])
    const ping = vi.spyOn(commands, 'pingModel').mockResolvedValue({ latency_ms: 142, reply: 'OK' })

    render(<Harness initial={{ endpoints: [], profiles: [], show_local_models: true }} />)

    // Empty state quick preset adds DeepSeek endpoint expanded.
    await user.click(await screen.findByRole('button', { name: 'DeepSeek' }))
    expect(screen.getByDisplayValue('https://api.deepseek.com/v1')).toBeInTheDocument()

    // All four subscription accounts are rendered.
    expect(screen.getByText('ChatGPT')).toBeInTheDocument()
    expect(screen.getByText('GitHub Copilot')).toBeInTheDocument()
    expect(screen.getByText('Grok')).toBeInTheDocument()
    expect(screen.getByText('Google Antigravity')).toBeInTheDocument()

    // Manual model addition accepts arbitrary model IDs.
    await user.click(screen.getByRole('button', { name: 'Add model' }))
    const modelInput = screen.getByRole('textbox', { name: 'Model ID' })
    await user.type(modelInput, 'my-custom-model-2026')
    expect(modelInput).toHaveValue('my-custom-model-2026')

    // Fetch models popover selects and adds discovered models.
    await user.click(screen.getByRole('button', { name: 'Fetch models' }))
    expect(await screen.findByText('DeepSeek Reasoner')).toBeInTheDocument()
    await user.click(screen.getByText('DeepSeek Reasoner'))
    await user.click(screen.getByRole('button', { name: 'Add selected (1)' }))
    expect(screen.getByDisplayValue('deepseek-reasoner')).toBeInTheDocument()

    // Ping uses the live draft before persistence.
    const testButtons = screen.getAllByRole('button', { name: 'Test' })
    await user.click(testButtons[0]!)
    await waitFor(() => expect(ping).toHaveBeenCalledTimes(1))
    expect(ping).toHaveBeenCalledWith(
      expect.objectContaining({ id: 'deepseek', base_url: 'https://api.deepseek.com/v1' }),
      expect.objectContaining({ model: 'my-custom-model-2026' }),
    )
    expect(await screen.findByText('142 ms')).toBeInTheDocument()
  })

  it('toggles built-in local model visibility and expands the read-only list', async () => {
    const user = userEvent.setup()
    render(<Harness initial={{ endpoints: [], profiles: [], show_local_models: true }} />)

    const toggle = await screen.findByRole('switch', { name: 'Show in model picker' })
    expect(toggle).toHaveAttribute('aria-checked', 'true')
    await user.click(toggle)
    expect(toggle).toHaveAttribute('aria-checked', 'false')

    await user.click(screen.getByRole('button', { name: /Built-in local models/ }))
    expect(await screen.findByText('koharu/gemma-4')).toBeInTheDocument()
  })
})
