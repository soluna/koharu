import { QueryClientProvider } from '@tanstack/react-query'
import type { DownloadEvent } from '@tauri-apps/plugin-updater'
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'

import { checkForUpdates, Updater } from '@/components/app/Updater'
import { useConversation } from '@/lib/agent'
import { projectKey, queryClient } from '@/lib/queries'
import { commands } from '@koharu/ipc/protocol'

const nativeCheck = vi.hoisted(() => vi.fn())
const relaunch = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/plugin-process', () => ({ relaunch }))
vi.mock('@tauri-apps/plugin-updater', () => ({ check: nativeCheck }))

function showUpdater() {
  queryClient.setQueryData(projectKey, null)
  render(
    <QueryClientProvider client={queryClient}>
      <Updater />
    </QueryClientProvider>,
  )
}

function release() {
  return {
    currentVersion: '0.62.0',
    version: '0.63.0',
    body: '# Highlights\n\n- Fixed the canvas',
    close: vi.fn(async () => undefined),
    download: vi.fn(),
    install: vi.fn(),
  }
}

describe('updater', () => {
  it('offers startup updates without taking focus and releases a dismissed offer', async () => {
    showUpdater()
    const update = release()
    nativeCheck.mockResolvedValueOnce(update)
    await act(() => checkForUpdates(false))
    expect(screen.queryByRole('alertdialog')).toBeNull()
    fireEvent.click(screen.getByRole('button'))
    expect(await screen.findByRole('heading', { level: 1 })).toHaveTextContent('Highlights')
    const dialog = screen.getByRole('alertdialog')
    expect(dialog).toHaveTextContent(update.currentVersion)
    expect(dialog).toHaveTextContent(update.version)
    expect(screen.getByRole('listitem').closest('[data-slot="scroll-area"]')).toHaveClass(
      'max-h-[40dvh]',
    )
    fireEvent.click(screen.getByRole('button', { name: 'Later' }))
    expect(update.close).toHaveBeenCalledTimes(1)
    expect(update.download).not.toHaveBeenCalled()
  })

  it('reports a failed startup check joined by Help and retries only on request', async () => {
    showUpdater()
    nativeCheck.mockRejectedValueOnce(new Error('unreachable')).mockResolvedValueOnce(release())
    await act(async () => {
      await Promise.all([checkForUpdates(false), checkForUpdates(true)])
    })
    expect(nativeCheck).toHaveBeenCalledTimes(1)
    expect(await screen.findByText('unreachable')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    await screen.findByRole('listitem')
    expect(nativeCheck).toHaveBeenCalledTimes(2)
    fireEvent.click(screen.getByRole('button', { name: 'Later' }))
  })

  it('holds the update during download and rechecks work before a confirmed install', async () => {
    showUpdater()
    const update = release()
    const pending = Promise.withResolvers<void>()
    update.download.mockImplementation((send: (event: DownloadEvent) => void) => {
      send({ event: 'Started', data: { contentLength: 400 } })
      send({ event: 'Progress', data: { chunkLength: 100 } })
      return pending.promise
    })
    nativeCheck.mockResolvedValueOnce(update)
    await act(() => checkForUpdates(true))
    fireEvent.click(await screen.findByRole('button', { name: 'Download update' }))
    const progress = await screen.findByRole('progressbar')
    expect(progress).toHaveAttribute('aria-valuenow', '25')
    fireEvent.keyDown(progress, { key: 'Escape' })
    expect(update.close).not.toHaveBeenCalled()
    await act(async () => {
      useConversation.setState({ running: 1 })
      pending.resolve()
    })
    const install = await screen.findByRole('button', { name: 'Install and restart' })
    expect(install).toBeDisabled()
    expect(update.install).not.toHaveBeenCalled()
    act(() => useConversation.setState({ running: null }))
    vi.spyOn(commands, 'getOpenProject').mockResolvedValueOnce('New project')
    fireEvent.click(install)
    await screen.findByRole('button', { name: 'Retry' })
    expect(update.install).not.toHaveBeenCalled()
    expect(relaunch).not.toHaveBeenCalled()
    expect(update.close).toHaveBeenCalledTimes(1)
    fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  })

  it('discards rejected bytes and requires a fresh check before retrying', async () => {
    showUpdater()
    const invalid = release()
    invalid.download.mockRejectedValueOnce(new Error('signature mismatch'))
    const next = release()
    nativeCheck.mockResolvedValueOnce(invalid).mockResolvedValueOnce(next)
    await act(() => checkForUpdates(true))
    fireEvent.click(await screen.findByRole('button', { name: 'Download update' }))
    expect(await screen.findByText('signature mismatch')).toBeInTheDocument()
    expect(invalid.close).toHaveBeenCalledTimes(1)
    expect(invalid.install).not.toHaveBeenCalled()
    expect(relaunch).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    await screen.findByRole('listitem')
    expect(next.download).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Later' }))
    expect(next.close).toHaveBeenCalledTimes(1)
  })

  it('installs only after the verified download is confirmed', async () => {
    showUpdater()
    const update = release()
    nativeCheck.mockResolvedValueOnce(update)
    vi.spyOn(commands, 'getOpenProject').mockResolvedValueOnce(null)
    await act(() => checkForUpdates(true))
    fireEvent.click(await screen.findByRole('button', { name: 'Download update' }))
    const install = await screen.findByRole('button', { name: 'Install and restart' })
    expect(update.install).not.toHaveBeenCalled()
    fireEvent.click(install)
    await waitFor(() => expect(relaunch).toHaveBeenCalledTimes(1))
    expect(update.install).toHaveBeenCalledTimes(1)
  })
})
