import { QueryClientProvider } from '@tanstack/react-query'
import { render as testingRender, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type { ReactNode } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { GlossaryPanel } from '@/components/editor/GlossaryPanel'
import { projectKey, projectTranslationProfileKey, queryClient } from '@/lib/queries'
import { commands, type ProjectTranslationProfile } from '@koharu/ipc/protocol'

function render(ui: ReactNode) {
  return testingRender(<QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>)
}

const baseProfile: ProjectTranslationProfile = {
  style: 'default',
  honorifics: 'auto',
  sfx: 'translate',
  instructions: '',
  punctuation: {
    enabled: true,
    strip_trailing_period: true,
    normalize_ellipsis: true,
    corner_quotes: false,
    fullwidth_punctuation: true,
  },
  glossary: [],
}

describe('GlossaryPanel', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
    queryClient.clear()
    queryClient.setQueryData(projectKey, {
      name: 'SampleBook',
      page: 'page-1',
      pages: [
        {
          id: 'page-1',
          size: { width: 800, height: 1200 },
          background: null,
          texts: 2,
          translated: 2,
        },
      ],
      history: { steps: [], current: 0 },
      meta: {},
      revisions: {},
    })
    queryClient.setQueryData(projectTranslationProfileKey('SampleBook'), baseProfile)
  })

  it('discovers and adopts a candidate, then saves the profile', async () => {
    const discoverSpy = vi.spyOn(commands, 'discoverGlossaryCandidates').mockResolvedValueOnce([
      {
        source: '星野アクア',
        reason: 'self_introduction',
        evidence: [
          { page: 'page-1', page_index: 0, layer: 'layer-1', text: '私の名前は星野アクア' },
        ],
      },
    ])
    const saveSpy = vi
      .spyOn(commands, 'saveProjectTranslationProfile')
      .mockImplementation(async (profile) => profile)

    const user = userEvent.setup()
    render(<GlossaryPanel />)

    await user.click(screen.getByRole('button', { name: 'Discover' }))
    expect(discoverSpy).toHaveBeenCalledTimes(1)
    expect(await screen.findByText('星野アクア')).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Adopt' }))
    expect(screen.getByLabelText('Source term')).toHaveValue('星野アクア')

    await user.type(screen.getByLabelText('Translation'), '星野阿库娅')
    await user.click(screen.getByRole('button', { name: 'Save' }))

    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(1))
    expect(saveSpy.mock.calls[0]?.[0].glossary?.[0]).toMatchObject({
      source: '星野アクア',
      target: '星野阿库娅',
    })
  })

  it('fills an untranslated candidate once without discarding the draft note', async () => {
    const entry = {
      id: 'pending',
      source: 'ハル',
      target: '',
      category: 'other' as const,
      note: 'voice',
      aliases: [],
    }
    queryClient.setQueryData(projectTranslationProfileKey('SampleBook'), {
      ...baseProfile,
      glossary: [entry],
    })
    vi.spyOn(commands, 'discoverGlossaryCandidates').mockResolvedValueOnce([
      {
        source: 'ハル',
        reason: 'context',
        suggestion: { ...entry, target: 'Haru', category: 'character', language: 'en' },
        evidence: [{ page: 'page-1', page_index: 0, layer: 'layer-1', text: 'ハル！' }],
      },
    ])
    const save = vi
      .spyOn(commands, 'saveProjectTranslationProfile')
      .mockImplementation(async (profile) => profile)
    const user = userEvent.setup()
    render(<GlossaryPanel />)
    await user.click(screen.getByRole('button', { name: 'Discover' }))
    expect(await screen.findByText('Haru')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: 'Adopt' }))
    expect(screen.getByLabelText('Translation')).toHaveValue('Haru')
    await user.click(screen.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1))
    expect(save.mock.calls[0]?.[0].glossary).toEqual([
      { ...entry, target: 'Haru', category: 'character', language: 'en' },
    ])
  })

  it('previews and applies glossary replacements', async () => {
    queryClient.setQueryData(projectTranslationProfileKey('SampleBook'), {
      ...baseProfile,
      glossary: [
        {
          id: 'g-1',
          source: 'シャーレ',
          target: '夏莱',
          category: 'organization',
          note: '',
          aliases: ['沙勒'],
        },
      ],
    })
    const previewSpy = vi.spyOn(commands, 'previewGlossaryApply').mockResolvedValueOnce([
      {
        page: 'page-1',
        page_index: 0,
        layer: 'layer-1',
        source_text: 'シャーレへ',
        before: '去沙勒',
        after: '去夏莱',
      },
    ])
    const applySpy = vi.spyOn(commands, 'applyGlossary').mockResolvedValueOnce(1)

    const user = userEvent.setup()
    render(<GlossaryPanel />)

    await user.click(screen.getByRole('button', { name: 'Apply' }))
    await waitFor(() => expect(previewSpy).toHaveBeenCalledTimes(1))

    expect(await screen.findByRole('dialog')).toBeInTheDocument()
    expect(screen.getByText('Page 1')).toBeInTheDocument()
    expect(screen.getByText('去沙勒')).toBeInTheDocument()
    expect(screen.getByText('去夏莱')).toBeInTheDocument()

    await user.click(screen.getByRole('button', { name: 'Confirm apply (1)' }))
    await waitFor(() => expect(applySpy).toHaveBeenCalledTimes(1))
  })

  it('switches style and SFX rules and triggers Chinese punctuation normalization', async () => {
    const saveSpy = vi
      .spyOn(commands, 'saveProjectTranslationProfile')
      .mockImplementation(async (profile) => profile)
    const normalizeSpy = vi.spyOn(commands, 'normalizeChinesePunctuation').mockResolvedValue(2)

    const user = userEvent.setup()
    render(<GlossaryPanel />)

    await user.click(screen.getByRole('tab', { name: 'Rules' }))

    await user.click(screen.getByRole('combobox', { name: 'Translation style' }))
    await user.click(await screen.findByRole('option', { name: 'Light novel' }))

    await user.click(screen.getByRole('combobox', { name: 'Sound effects (SFX)' }))
    await user.click(await screen.findByRole('option', { name: 'Keep original' }))

    await user.click(screen.getByRole('button', { name: 'Normalize current page' }))
    await waitFor(() => expect(saveSpy).toHaveBeenCalledTimes(1))
    expect(saveSpy.mock.calls[0]?.[0]).toMatchObject({
      style: 'light-novel',
      sfx: 'keep-original',
    })
    await waitFor(() => expect(normalizeSpy).toHaveBeenCalledWith('page-1'))

    await user.click(screen.getByRole('button', { name: 'Normalize all pages' }))
    await waitFor(() => expect(normalizeSpy).toHaveBeenCalledWith(null))
  })
})
