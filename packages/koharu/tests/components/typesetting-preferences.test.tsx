import { QueryClientProvider } from '@tanstack/react-query'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { describe, expect, it } from 'vitest'

import { TypesettingPreferences } from '@/components/preferences/TypesettingPreferences'
import { fontsKey, queryClient } from '@/lib/queries'
import type { RendererConfig } from '@koharu/ipc/protocol'

const defaultConfig: RendererConfig = {
  styles: {},
  direction: 'auto',
  align: 'auto',
  line_height: null,
  tracking: null,
  balloon_inset: null,
  stroke_policy: 'auto',
  stroke_color: null,
  stroke_width: null,
}

function Harness({
  initial,
  onUpdate,
}: {
  initial: RendererConfig
  onUpdate: (next: RendererConfig) => void
}) {
  const [value, setValue] = useState(initial)
  return (
    <QueryClientProvider client={queryClient}>
      <TypesettingPreferences
        value={value}
        onChange={(next) => {
          setValue(next)
          onUpdate(next)
        }}
      />
    </QueryClientProvider>
  )
}

describe('TypesettingPreferences', () => {
  it('renders native styles alongside default layout policies and persists updates', async () => {
    const user = userEvent.setup()
    queryClient.setQueryData(fontsKey, [
      {
        name: 'Arial',
        faces: [{ post_script_name: 'ArialMT', weight: 400, weight_range: null, italic: false }],
      },
      {
        name: 'CCWildWords',
        faces: [
          {
            post_script_name: 'CCWildWords-Regular',
            weight: 400,
            weight_range: null,
            italic: false,
          },
        ],
      },
    ])
    let latest: RendererConfig = defaultConfig
    render(
      <Harness
        initial={{
          ...defaultConfig,
          line_height: 1.4,
          tracking: 40,
          balloon_inset: 0.75,
          stroke_color: '#FFFFFF',
          stroke_width: 2.5,
        }}
        onUpdate={(next) => {
          latest = next
        }}
      />,
    )

    // Native Kernel x Script matrix section remains intact.
    expect(screen.getByText('Styles')).toBeInTheDocument()
    expect(screen.getByText('Default layout')).toBeInTheDocument()

    // Clearing line height, tracking, and balloon inset resets each to null.
    await user.click(screen.getByRole('button', { name: 'Clear Line height' }))
    await waitFor(() => expect(latest.line_height).toBeNull())

    await user.click(screen.getByRole('button', { name: 'Clear Tracking (1/1000 em)' }))
    await waitFor(() => expect(latest.tracking).toBeNull())

    await user.click(screen.getByRole('button', { name: 'Clear Balloon inset (em)' }))
    await waitFor(() => expect(latest.balloon_inset).toBeNull())

    // Changing direction updates renderer config.
    await user.click(screen.getByRole('combobox', { name: 'Direction' }))
    await user.click(await screen.findByRole('option', { name: 'Vertical' }))
    await waitFor(() => expect(latest.direction).toBe('vertical'))

    // Changing alignment updates renderer config.
    await user.click(screen.getByRole('combobox', { name: 'Alignment' }))
    await user.click(await screen.findByRole('option', { name: 'End' }))
    await waitFor(() => expect(latest.align).toBe('end'))

    // Clearing stroke color and width works while stroke policy != 'never'.
    expect(screen.getByLabelText('Outline color')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Clear Outline color' }))
    await waitFor(() => expect(latest.stroke_color).toBeNull())

    await user.click(screen.getByRole('button', { name: 'Clear Outline width (px)' }))
    await waitFor(() => expect(latest.stroke_width).toBeNull())

    // Setting stroke policy to Never hides outline color and width.
    await user.click(screen.getByRole('combobox', { name: 'Text outline' }))
    await user.click(await screen.findByRole('option', { name: 'Never' }))
    await waitFor(() => expect(latest.stroke_policy).toBe('never'))
    expect(screen.queryByLabelText('Outline color')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('Outline width (px)')).not.toBeInTheDocument()
  })
})
