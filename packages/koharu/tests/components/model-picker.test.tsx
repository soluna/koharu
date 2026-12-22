import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { ModelPicker } from '@/components/controls/ModelPicker'
import type { Model } from '@koharu/ipc/protocol'

let originalClientHeight: PropertyDescriptor | undefined
let originalClientWidth: PropertyDescriptor | undefined

beforeEach(() => {
  originalClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientHeight')
  originalClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'clientWidth')
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
    configurable: true,
    get: () => 288,
  })
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', {
    configurable: true,
    get: () => 256,
  })
})

afterEach(() => {
  if (originalClientHeight) {
    Object.defineProperty(HTMLElement.prototype, 'clientHeight', originalClientHeight)
  }
  if (originalClientWidth) {
    Object.defineProperty(HTMLElement.prototype, 'clientWidth', originalClientWidth)
  }
})

const configuredModel: Model = {
  reference: 'profile/ds-chat',
  name: 'DeepSeek Chat',
  vendor: 'deepseek',
  group: 'DeepSeek Relay',
  source: 'configured',
  endpoint_id: 'ds-relay',
  profile_id: 'ds-chat',
  images: false,
  tools: true,
}

const subscriptionModel: Model = {
  reference: 'chatgpt/gpt-5',
  name: 'GPT-5',
  vendor: 'chatgpt',
  group: 'ChatGPT',
  source: 'subscription',
  endpoint_id: null,
  profile_id: null,
  images: true,
  tools: true,
}

const localModels: Model[] = [
  {
    reference: 'koharu/gemma-4',
    name: 'Gemma 4 Local',
    vendor: 'koharu',
    group: 'Koharu',
    source: 'local',
    endpoint_id: null,
    profile_id: null,
    images: true,
    tools: true,
  },
  {
    reference: 'koharu/index-translate',
    name: 'Index Translate',
    vendor: 'koharu',
    group: 'Koharu',
    source: 'local',
    endpoint_id: null,
    profile_id: null,
    images: false,
    tools: false,
  },
]

describe('ModelPicker', () => {
  it('collapses local models by default when external models exist, and expands on click', async () => {
    const user = userEvent.setup()
    render(
      <ModelPicker
        value='profile/ds-chat'
        models={[...localModels, subscriptionModel, configuredModel]}
        onSelect={vi.fn()}
      />,
    )

    expect(screen.getByText('DeepSeek Chat')).toBeInTheDocument()
    expect(screen.getByText('GPT-5')).toBeInTheDocument()
    expect(screen.queryByText('Gemma 4 Local')).not.toBeInTheDocument()

    const toggle = screen.getByRole('button', { name: 'Local models (2)' })
    expect(toggle).toHaveAttribute('aria-expanded', 'false')

    await user.click(toggle)
    expect(screen.getByText('Gemma 4 Local')).toBeInTheDocument()
    expect(screen.getByText('Index Translate')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Local models (2)' })).toHaveAttribute(
      'aria-expanded',
      'true',
    )
  })

  it('penetrates collapsed local models when searching', async () => {
    const user = userEvent.setup()
    render(
      <ModelPicker
        value='profile/ds-chat'
        models={[configuredModel, ...localModels]}
        onSelect={vi.fn()}
      />,
    )

    expect(screen.queryByText('Gemma 4 Local')).not.toBeInTheDocument()
    await user.type(screen.getByLabelText('Search models'), 'gemma')
    expect(screen.getByText('Gemma 4 Local')).toBeInTheDocument()
    expect(screen.queryByText('DeepSeek Chat')).not.toBeInTheDocument()
  })

  it('expands local models by default when the selected model is local', () => {
    render(
      <ModelPicker
        value='koharu/gemma-4'
        models={[configuredModel, ...localModels]}
        onSelect={vi.fn()}
      />,
    )

    expect(screen.getByText('Gemma 4 Local')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Local models/ })).not.toBeInTheDocument()
  })

  it('does not collapse local models when there are no external models', () => {
    render(<ModelPicker value={null} models={localModels} onSelect={vi.fn()} />)

    expect(screen.getByText('Gemma 4 Local')).toBeInTheDocument()
    expect(screen.getByText('Index Translate')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: /Local models/ })).not.toBeInTheDocument()
  })
})
