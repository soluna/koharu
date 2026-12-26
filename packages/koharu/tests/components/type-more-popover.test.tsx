import { QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { TypeBar } from '@/components/editor/TypeBar'
import { fontsKey, pageKey, preferencesKey, projectKey, queryClient } from '@/lib/queries'
import { setRotation } from '@/lib/scene'
import { useKoharuStore } from '@/lib/store'
import { commands, type Change, type Layer, type Page, type Projection } from '@koharu/ipc/protocol'

const bounds = { x: 40, y: 20, width: 80, height: 40 }
const base = { visible: true, locked: false, opacity: 1, blend: 'normal', attributes: {} } as const
const change: Change = {
  revision: '2',
  created: [],
  layers: [],
  pages: { added: [], removed: [], changed: [], reordered: false },
  history: { current: 1, steps: [] },
}

function setupPage(
  layers: Layer[],
  selected: string[],
  selectionBounds: typeof bounds | null = bounds,
) {
  const page: Page = { id: 'p1', size: { width: 400, height: 400 }, background: null, layers }
  queryClient.setQueryData(pageKey, page)
  queryClient.setQueryData(projectKey, {
    name: 'Test',
    page: 'p1',
    pages: [],
    history: { current: 0, steps: [] },
    meta: { styles: {} },
    revisions: {},
  })
  queryClient.setQueryData(preferencesKey, { renderer: {} })
  queryClient.setQueryData(fontsKey, [])
  useKoharuStore.setState({
    selectedLayers: selected,
    selectionBounds,
    tool: 'select',
    typing: null,
  })
}

describe('TypeMorePopover', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('controls frame fit/anchor/inset, rotation, Apply to Page, and Re-layout Page', async () => {
    const user = userEvent.setup()
    const layers: Layer[] = [
      {
        ...base,
        id: 'balloon',
        name: 'balloon',
        kind: 'block',
        source: { content: [{ insert: '猫' }], frame: { box: { bounds } } },
        translation: {
          content: [{ insert: 'Cat' }],
          direction: 'vertical',
          frame: { path: { path: 'M40 20 L120 20 L120 60 L40 60 Z', fit: 'best', inset: 1.0 } },
          style: {
            align: 'center',
            line_height: 1.2,
            kernel: 'antique',
            chars: { family: 'Arial', size: 24, tracking: 25 },
          },
        },
      },
      {
        ...base,
        id: 'other',
        name: 'other',
        kind: 'text',
        content: [{ insert: 'Other' }],
        frame: { box: { bounds } },
      },
      {
        ...base,
        id: 'locked-other',
        name: 'locked-other',
        locked: true,
        kind: 'text',
        content: [{ insert: 'Locked' }],
        frame: { box: { bounds } },
      },
      {
        ...base,
        id: 'hidden-other',
        name: 'hidden-other',
        visible: false,
        kind: 'text',
        content: [{ insert: 'Hidden' }],
        frame: { box: { bounds } },
      },
      {
        ...base,
        id: 'untranslated',
        name: 'untranslated',
        kind: 'block',
        source: { content: [{ insert: '犬' }], frame: { box: { bounds } } },
      },
    ]
    setupPage(layers, ['balloon'])
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(change)
    const relayout = vi.spyOn(commands, 'relayoutPage').mockResolvedValue(1)

    render(
      <QueryClientProvider client={queryClient}>
        <TypeBar />
      </QueryClientProvider>,
    )

    await user.click(screen.getByTestId('type-more-trigger'))

    // No duplicated spacing controls inside TypeMorePopover (native TypeBar owns leading & tracking).
    expect(screen.queryByLabelText('Line height')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('Letter spacing (em)')).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Copy style' })).not.toBeInTheDocument()

    // Frame fit, anchor, and balloon inset.
    await user.click(screen.getByRole('button', { name: 'Shrink' }))
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'set_frame',
        ops: [
          {
            op: 'update_layer',
            layer: 'balloon',
            patch: { translation: { frame: { path: { fit: 'shrink' } } } },
          },
        ],
      }),
    )

    await user.click(screen.getByRole('button', { name: 'Start' }))
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'set_frame',
        ops: [
          {
            op: 'update_layer',
            layer: 'balloon',
            patch: { translation: { frame: { path: { anchor: 'start' } } } },
          },
        ],
      }),
    )

    const insetInput = screen.getByLabelText('Balloon inset (em)')
    fireEvent.change(insetInput, { target: { value: '0.6' } })
    fireEvent.blur(insetInput)
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'set_frame',
        ops: [
          {
            op: 'update_layer',
            layer: 'balloon',
            patch: { translation: { frame: { path: { inset: 0.6 } } } },
          },
        ],
      }),
    )

    // Rotation around center (80, 40) keeps center pinned at (80, 40).
    const angleInput = screen.getByLabelText('Angle (°)')
    fireEvent.change(angleInput, { target: { value: '90' } })
    fireEvent.blur(angleInput)
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith(expect.objectContaining({ label: 'rotate_text' })),
    )
    const rotateCall = edit.mock.calls.find(([{ label }]) => label === 'rotate_text')
    const rotateOp = rotateCall?.[0].ops[0] as unknown as {
      patch: { translation: { transform: Projection } }
    }
    const transform = rotateOp.patch.translation.transform
    expect(transform).toHaveLength(2)
    const [a, b, c] = transform[0]!
    const [d, e, f] = transform[1]!
    expect(a * 80 + b * 40 + c).toBeCloseTo(80, 5)
    expect(d * 80 + e * 40 + f).toBeCloseTo(40, 5)
    expect((Math.atan2(d, a) * 180) / Math.PI).toBeCloseTo(90, 5)

    // Apply to page skips source, locked, hidden, and untranslated block layers in one edit.
    await user.click(screen.getByRole('button', { name: 'Font' }))
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith(
        expect.objectContaining({
          label: 'apply_style_to_page',
          ops: [expect.objectContaining({ op: 'update_layer', layer: 'other' })],
        }),
      ),
    )

    // Spacing scope copies align, line_height, and chars.tracking.
    await user.click(screen.getByRole('button', { name: 'Spacing' }))
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'apply_style_to_page',
        ops: [
          {
            op: 'update_layer',
            layer: 'other',
            patch: { style: { align: 'center', line_height: 1.2, chars: { tracking: 25 } } },
          },
        ],
      }),
    )

    // Re-layout page invokes IPC command.
    await user.click(screen.getByRole('button', { name: 'Re-layout page' }))
    await waitFor(() => expect(relayout).toHaveBeenCalledWith('p1'))
  })

  it('preserves perspective rows when rotating a 3x3 projective text transform', async () => {
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(change)
    const perspective: Layer = {
      ...base,
      id: 'persp',
      name: 'persp',
      kind: 'text',
      content: [{ insert: 'Whoa' }],
      frame: { box: { bounds } },
      transform: [
        [1, 0, 0],
        [0, 1, 0],
        [0.0005, 0.0002, 1],
      ],
    }
    await setRotation([perspective], 15)
    expect(edit).toHaveBeenCalledTimes(1)
    const op = edit.mock.calls[0]![0].ops[0] as unknown as {
      patch: { transform: Projection }
    }
    expect(op.patch.transform).toHaveLength(3)
    const [r0, r1, r2] = op.patch.transform as [
      [number, number, number],
      [number, number, number],
      [number, number, number],
    ]
    const wBefore = 0.0005 * 80 + 0.0002 * 40 + 1
    const pxBefore = 80 / wBefore
    const pyBefore = 40 / wBefore
    const wAfter = r2[0] * 80 + r2[1] * 40 + r2[2]
    const pxAfter = (r0[0] * 80 + r0[1] * 40 + r0[2]) / wAfter
    const pyAfter = (r1[0] * 80 + r1[1] * 40 + r1[2]) / wAfter
    expect(pxAfter).toBeCloseTo(pxBefore, 5)
    expect(pyAfter).toBeCloseTo(pyBefore, 5)
  })

  it.each([true, false])(
    'round-trips explicit preservation in one edit when visible=%s',
    async (visible) => {
      const user = userEvent.setup()
      setupPage(
        [
          {
            ...base,
            id: 'kept',
            name: 'kept',
            visible,
            attributes: visible ? {} : { koharu: { disposition: 'preserve' } },
            kind: 'block',
            source: { content: [{ insert: '猫' }], frame: { box: { bounds } } },
            translation: { content: [{ insert: 'Cat' }], frame: { box: { bounds } } },
          },
        ],
        ['kept'],
        visible ? bounds : null,
      )
      const edit = vi.spyOn(commands, 'edit').mockResolvedValue(change)
      render(
        <QueryClientProvider client={queryClient}>
          <TypeBar />
        </QueryClientProvider>,
      )
      await user.click(screen.getByTestId('type-more-trigger'))
      await user.click(await screen.findByRole('switch', { name: 'Keep original' }))
      await waitFor(() =>
        expect(edit).toHaveBeenCalledWith({
          label: 'keep_original',
          ops: [
            {
              op: 'set_attribute',
              layer: 'kept',
              namespace: 'koharu',
              key: 'disposition',
              value: visible ? 'preserve' : null,
            },
            { op: 'update_layer', layer: 'kept', patch: { visible: !visible } },
          ],
        }),
      )
    },
  )

  it('keeps TypeBar accessible when a hidden block is selected so Keep Original can be toggled off', async () => {
    const user = userEvent.setup()
    const layers: Layer[] = [
      {
        ...base,
        id: 'hidden-block',
        name: 'hidden-block',
        visible: false,
        kind: 'block',
        source: { content: [{ insert: '猫' }], frame: { box: { bounds } } },
        translation: { content: [{ insert: 'Cat' }], frame: { box: { bounds } } },
      },
    ]
    setupPage(layers, ['hidden-block'], null)
    const edit = vi.spyOn(commands, 'edit').mockResolvedValue(change)

    render(
      <QueryClientProvider client={queryClient}>
        <TypeBar />
      </QueryClientProvider>,
    )

    await user.click(screen.getByTestId('type-more-trigger'))
    const keepSwitch = await screen.findByRole('switch', { name: 'Keep original' })
    expect(keepSwitch).toHaveAttribute('aria-checked', 'true')
    await user.click(keepSwitch)
    await waitFor(() =>
      expect(edit).toHaveBeenCalledWith({
        label: 'keep_original',
        ops: [
          {
            op: 'update_layer',
            layer: 'hidden-block',
            patch: { visible: true },
          },
        ],
      }),
    )
  })
})
