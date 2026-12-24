import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createElement, StrictMode } from 'react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import Providers from '@/app/providers'
import { AgentPanel } from '@/components/editor/AgentPanel'
import { useConversation } from '@/lib/agent'
import { hear } from '@/lib/events'
import { queryClient, thumbnailKey, usePageStory, useProject } from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'
import {
  commands,
  events,
  type Change,
  type McpStatus,
  type Page,
  type Preferences,
} from '@koharu/ipc/protocol'

vi.mock('@tauri-apps/api/core', () => ({
  Channel: class {},
  invoke: vi.fn(),
}))

/** Each event's handlers, as the interface listened. */
const handlers = new Map<string, ((payload: unknown) => void)[]>()

/** Tells `payload` as the desktop would. */
function tell(name: keyof typeof events, payload: unknown): void {
  for (const handler of handlers.get(name) ?? []) handler(payload)
}

const preferences: Preferences = {
  pipeline: {},
  renderer: { styles: { antique: { Latn: { family: 'CCWildWords' } } } },
  agent: {},
  providers: { endpoints: [], profiles: [], show_local_models: true },
}

/** The desktop with `open` as its open project, empty. */
function desktop(open: () => string | null) {
  vi.spyOn(commands, 'getOpenProject').mockImplementation(async () => open())
  vi.spyOn(commands, 'getShownPage').mockResolvedValue(null)
  vi.spyOn(commands, 'query').mockImplementation(async (query) =>
    query.query === 'get_project'
      ? { id: 'project', version: '1', pages: [], meta: {} }
      : { steps: [], current: 0 },
  )
}

beforeEach(() => {
  useConversation.setState(useConversation.getInitialState())
  handlers.clear()
  vi.spyOn(commands, 'getMcpStatus').mockResolvedValue({ state: 'starting' })
  for (const name of Object.keys(events) as (keyof typeof events)[]) {
    vi.spyOn(events, name).mockImplementation(async (handler: (payload: never) => void) => {
      handlers.set(name, [...(handlers.get(name) ?? []), handler as (payload: unknown) => void])
      return () => undefined
    })
  }
  vi.spyOn(commands, 'listModels').mockResolvedValue([])
  vi.spyOn(commands, 'getPreferences').mockResolvedValue(preferences)
  vi.spyOn(commands, 'getPipelineEvents').mockResolvedValue([])
})

function ProjectProbe() {
  const project = useProject().data
  return createElement(
    'span',
    null,
    project === undefined ? 'Loading' : (project?.name ?? 'Closed'),
  )
}

describe('Tauri runtime', () => {
  it('prefers a live MCP event over an older snapshot', async () => {
    const snapshot = Promise.withResolvers<McpStatus>()
    vi.mocked(commands.getMcpStatus).mockReturnValue(snapshot.promise)
    const ready = hear(() => true)
    await waitFor(() => expect(commands.getMcpStatus).toHaveBeenCalledOnce())
    const running = { state: 'running', address: '127.0.0.1:7878' }
    tell('mcpStatus', running)
    snapshot.resolve({ state: 'starting' })
    await ready
    expect(useKoharuStore.getState().mcpStatus).toEqual(running)
  })

  it('still initializes and listens when the MCP snapshot fails', async () => {
    vi.mocked(commands.getMcpStatus).mockRejectedValue(new Error('unavailable'))
    await hear(() => true)
    expect(useKoharuStore.getState().initialized).toBe(true)
    const failed = { state: 'failed', error: 'address in use' }
    tell('mcpStatus', failed)
    expect(useKoharuStore.getState().mcpStatus).toEqual(failed)
  })

  it('follows the agent between home and the editor while clearing project data', async () => {
    let open: string | null = null
    desktop(() => open)
    const view = render(createElement(Providers, null, createElement(ProjectProbe)))
    await screen.findByText('Closed')
    const chat = {
      prompt: 'next',
      running: 3,
      turns: [{ id: '1', role: 'user' as const, text: 'create' }],
    }
    useConversation.setState({ ...chat, homeOpen: true })
    useKoharuStore.setState({ reading: true, selectedLayers: ['layer'] })
    queryClient.setQueryData([...thumbnailKey, 'a'], 'old')
    open = 'Book'
    act(() => tell('project', { name: open, keep_chat: true }))
    await screen.findByText('Book')
    expect(useKoharuStore.getState()).toMatchObject({
      panel: 'agent',
      reading: false,
      selectedLayers: [],
    })
    expect(queryClient.getQueryData([...thumbnailKey, 'a'])).toBeUndefined()
    expect(useConversation.getState()).toMatchObject({ ...chat, homeOpen: false })

    useKoharuStore.getState().showPanel('story')
    act(() => tell('project', { name: open, keep_chat: true }))
    expect(useKoharuStore.getState().panel).toBe('story')
    open = null
    act(() => tell('project', { name: open, keep_chat: true }))
    await screen.findByText('Closed')
    expect(useConversation.getState()).toMatchObject({ ...chat, homeOpen: true })
    view.unmount()
  })

  it('ignores late run ids and completions after an external project switch', async () => {
    desktop(() => 'Book')
    vi.mocked(commands.getPreferences).mockResolvedValue({
      ...preferences,
      agent: { model: 'local/test' },
    })
    const first = Promise.withResolvers<number>()
    const run = vi
      .spyOn(commands, 'runAgent')
      .mockReturnValueOnce(first.promise)
      .mockResolvedValue(2)
    const view = render(createElement(Providers, null, createElement(AgentPanel)))
    const input = await screen.findByRole('textbox')
    fireEvent.change(input, { target: { value: 'first' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    act(() => tell('project', { name: 'Book', keep_chat: false }))
    fireEvent.change(input, { target: { value: 'second' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitFor(() => expect(useConversation.getState().running).toBe(2))
    await act(async () => first.resolve(1))
    expect(useConversation.getState().running).toBe(2)
    act(() => run.mock.calls[0][1].onmessage({ type: 'completed', answer: 'stale' }))
    expect(useConversation.getState().running).toBe(2)
    expect(useConversation.getState().turns).toHaveLength(2)
    view.unmount()
  })

  it('reads the project that was open before the interface loaded', async () => {
    desktop(() => 'Book')
    const view = render(createElement(Providers, null, createElement(ProjectProbe)))

    expect(await screen.findByText('Book')).toBeInTheDocument()
    view.unmount()
  })

  it('listens once through Strict Mode effect replay', async () => {
    const runs = vi.spyOn(commands, 'getPipelineEvents').mockResolvedValue([])
    const view = render(
      createElement(StrictMode, null, createElement(Providers, null, createElement('div'))),
    )

    await waitFor(() => expect(runs).toHaveBeenCalledTimes(1))
    expect(handlers.get('pipeline')).toHaveLength(1)
    act(() => {
      tell('pipeline', { kind: 'queued', run: 1, steps: 4 })
      tell('pipeline', { kind: 'started', run: 1, page: 'page', stage: 'detect' })
    })

    expect(useKoharuStore.getState().jobs[1]).toMatchObject({
      state: 'running',
      total: 4,
      stage: 'detect',
    })
    view.unmount()
  })

  it('applies the canvas and download events directly to the store', async () => {
    useKoharuStore.setState({ downloads: {} })
    const view = render(createElement(Providers, null, createElement('div')))
    await waitFor(() => expect(commands.getPipelineEvents).toHaveBeenCalledTimes(1))

    act(() => {
      tell('download', { id: 7, state: 'Running', name: 'model.bin', completed: 25, total: 100 })
      tell('camera', { zoom: 0.5, x: 12, y: 34 })
      tell('selection', ['layer'])
    })
    expect(useKoharuStore.getState().downloads[7]).toMatchObject({ completed: 25, total: 100 })
    expect(useKoharuStore.getState().camera).toEqual({ zoom: 0.5, x: 12, y: 34 })
    expect(useKoharuStore.getState().selectedLayers).toEqual(['layer'])
    view.unmount()
  })

  it('shows a project the desktop tells it opened', async () => {
    let open: string | null = null
    desktop(() => open)
    const view = render(createElement(Providers, null, createElement(ProjectProbe)))
    expect(await screen.findByText('Closed')).toBeInTheDocument()

    open = 'Book'
    useConversation.setState({ turns: [{ id: '1', role: 'user', text: 'draft' }] })
    act(() => tell('project', { name: open, keep_chat: false }))
    expect(useConversation.getState().turns).toEqual([])

    expect(await screen.findByText('Book')).toBeInTheDocument()
    view.unmount()
  })

  it("drops a page's first Story read that started before a change named the page", async () => {
    desktop(() => 'Book')
    const page = (width: number): Page => ({
      id: 'a',
      size: { width, height: 100 },
      background: null,
      layers: [],
    })
    const stale = Promise.withResolvers<Page>()
    let reads = 0
    vi.mocked(commands.query).mockImplementation(async (request) => {
      if (request.query === 'get_page') return ++reads === 1 ? stale.promise : page(150)
      if (request.query === 'get_story') return []
      if (request.query === 'get_project') return { id: 'book', version: '1', meta: {}, pages: [] }
      return { current: 0, steps: [] }
    })
    function Probe() {
      return createElement('span', null, usePageStory('a').data?.page.size.width ?? 'Loading')
    }
    const view = render(createElement(Providers, null, createElement(Probe)))
    await waitFor(() => expect(reads).toBe(1))

    act(() =>
      tell('change', {
        revision: '2',
        created: [],
        layers: [],
        history: { current: 1, steps: ['resize'] },
        pages: { added: [], changed: ['a'], removed: [], reordered: false },
      } satisfies Change),
    )
    expect(await screen.findByText('150')).toBeInTheDocument()
    await act(async () => stale.resolve(page(100)))

    expect(screen.getByText('150')).toBeInTheDocument()
    expect(reads).toBe(2)
    view.unmount()
  })
})
