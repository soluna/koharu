import { QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen } from '@testing-library/react'
import { expect, it, vi } from 'vitest'

import { CanvasWorkspace } from '@/components/editor/CanvasWorkspace'
import { pageKey, queryClient } from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'
import type { Page } from '@koharu/ipc/protocol'

const key = { key: '\\', code: 'Backslash' }
const comparison = () => useKoharuStore.getState().comparison

function workspace() {
  queryClient.setQueryData<Page>(pageKey, {
    id: 'page',
    background: { file: 'scan', visible: true },
    size: { width: 800, height: 1200 },
    layers: [],
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <CanvasWorkspace />
      <input />
    </QueryClientProvider>,
  )
}

it('taps to switch, holds to peek in either direction, and cancels a press on blur', () => {
  let now = 0
  vi.spyOn(performance, 'now').mockImplementation(() => now)
  workspace()
  const press = (milliseconds: number, peek: string) => {
    fireEvent.keyDown(document, key)
    now += milliseconds
    fireEvent.keyDown(document, { ...key, repeat: true })
    fireEvent.keyUp(document, { code: 'ShiftLeft', key: 'Shift' })
    expect(useKoharuStore.getState().peek).toBe(peek)
    fireEvent.keyUp(document, key)
    return comparison()
  }

  expect(press(100, 'original')).toBe('original')
  expect(press(400, 'edited')).toBe('original')
  expect(press(100, 'edited')).toBe('edited')
  expect(press(400, 'original')).toBe('edited')
  fireEvent.keyDown(document, key)
  fireEvent.blur(window)
  expect(useKoharuStore.getState().peek).toBeNull()
  expect(comparison()).toBe('edited')
  fireEvent.keyDown(screen.getByRole('textbox'), key)
  expect(useKoharuStore.getState().peek).toBeNull()
})

it('restores split view after a peek, even if the editor closes before keyup', () => {
  const view = workspace()
  act(() => useKoharuStore.getState().setComparison('split'))
  fireEvent.keyDown(document, key)
  expect(useKoharuStore.getState().peek).toBe('original')
  expect(comparison()).toBe('split')
  view.unmount()
  expect(useKoharuStore.getState().peek).toBeNull()
  fireEvent.keyUp(document, key)
  expect(comparison()).toBe('split')
})

it('keeps an explicit choice made during the shortcut', () => {
  workspace()
  fireEvent.keyDown(document, key)
  act(() => useKoharuStore.getState().setComparison('split'))
  fireEvent.keyUp(document, key)
  expect(comparison()).toBe('split')
  expect(useKoharuStore.getState().peek).toBeNull()
})
