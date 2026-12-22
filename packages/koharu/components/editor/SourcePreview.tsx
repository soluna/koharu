'use client'

// Deliberate divergence from "translation is the only visible text": the source page here is
// a read-only comparison reference. It never enters a rendered or exported frame, so the
// visible output remains translation-only.

import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { usePage, useSourceImage } from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'

/** Where the canvas's surface sits inside this pane, so both pages hold the same offset. */
interface Geometry {
  insetX: number
  insetY: number
  ready: boolean
}

const emptyGeometry: Geometry = { insetX: 0, insetY: 0, ready: false }

export function SourcePreview() {
  const { t } = useTranslation()
  const page = usePage().data
  const sourceBytes = useSourceImage(page?.id).data
  const camera = useKoharuStore((state) => state.camera)
  const rootRef = useRef<HTMLDivElement>(null)
  const frameRef = useRef<HTMLDivElement>(null)
  const [source, setSource] = useState<string | null>(null)
  const [geometry, setGeometry] = useState<Geometry>(emptyGeometry)

  useEffect(() => {
    if (!sourceBytes) {
      setSource(null)
      return
    }
    const mime = detectMime(sourceBytes)
    const url = URL.createObjectURL(new Blob([sourceBytes], { type: mime }))
    setSource(url)
    return () => {
      URL.revokeObjectURL(url)
    }
  }, [sourceBytes])

  // The camera is published against the native canvas's surface, which sits below the command
  // bar and beside the tool rail. Our frame mirrors that chrome (same 40px header / 28px
  // footer) so the residual insets are normally zero, but they are measured rather than
  // assumed: the translated pane can change its internal layout without desynchronizing the
  // pages.
  const measure = useCallback(() => {
    const frame = frameRef.current
    const pane = document.querySelector<HTMLElement>('[data-compare-pane="canvas"]')
    if (!frame || !pane) return
    const surface = pane.querySelector<HTMLElement>('[data-testid="canvas-viewport"]') ?? pane
    const surfaceRect = surface.getBoundingClientRect()
    const frameRect = frame.getBoundingClientRect()
    setGeometry({
      insetX: surfaceRect.left - frameRect.left,
      insetY: surfaceRect.top - frameRect.top,
      ready:
        surfaceRect.width > 0 &&
        surfaceRect.height > 0 &&
        frameRect.width > 0 &&
        frameRect.height > 0,
    })
  }, [])

  useEffect(() => {
    const root = rootRef.current
    const frame = frameRef.current
    if (!root || !frame) return
    let observedSurface: Element | null = null
    const observer = new ResizeObserver(() => measure())
    const refresh = () => {
      const pane = document.querySelector<HTMLElement>('[data-compare-pane="canvas"]')
      const surface =
        pane?.querySelector<HTMLElement>('[data-testid="canvas-viewport"]') ?? pane ?? null
      if (surface !== observedSurface) {
        if (observedSurface) observer.unobserve(observedSurface)
        if (surface) observer.observe(surface)
        observedSurface = surface
      }
      measure()
    }
    observer.observe(root)
    observer.observe(frame)
    refresh()
    window.addEventListener('resize', refresh)
    window.visualViewport?.addEventListener('resize', refresh)
    return () => {
      observer.disconnect()
      window.removeEventListener('resize', refresh)
      window.visualViewport?.removeEventListener('resize', refresh)
    }
  }, [measure])

  const pageWidth = page?.size.width ?? 0
  const pageHeight = page?.size.height ?? 0
  const zoom = camera?.zoom ?? 0
  const x = camera?.x ?? 0
  const y = camera?.y ?? 0
  const turn = camera?.turn ?? 0
  const aboutX = geometry.insetX + (camera?.about_x ?? 0)
  const aboutY = geometry.insetY + (camera?.about_y ?? 0)
  const { insetX, insetY, ready } = geometry

  // The camera is already in CSS pixels from the surface's corner, so reusing it verbatim
  // (plus the measured chrome inset and view turn) keeps both pages aligned within their panes.
  const cssW = pageWidth * zoom
  const cssH = pageHeight * zoom
  const cssTx = insetX + x
  const cssTy = insetY + y

  const placeable =
    source !== null &&
    camera !== null &&
    ready &&
    pageWidth > 0 &&
    pageHeight > 0 &&
    Number.isFinite(zoom) &&
    zoom > 0 &&
    [cssTx, cssTy, cssW, cssH, turn, aboutX, aboutY].every(Number.isFinite)

  const transform =
    turn === 0
      ? `translate(${cssTx}px, ${cssTy}px)`
      : `translate(${aboutX}px, ${aboutY}px) rotate(${turn}deg) translate(${-aboutX}px, ${-aboutY}px) translate(${cssTx}px, ${cssTy}px)`

  const label = t('canvas.sourceArtwork')
  const zoomPercent = Math.round(zoom * 100)

  return (
    <div
      ref={rootRef}
      data-testid='source-preview'
      className='flex h-full min-h-0 min-w-0 flex-col overflow-hidden bg-[var(--surface-canvas)]'
    >
      <header className='flex h-10 shrink-0 items-center gap-2 border-b border-border/80 bg-[var(--surface-toolbar)] px-2.5'>
        <span className='min-w-0 truncate text-[11px] font-medium text-foreground'>{label}</span>
      </header>
      <div
        ref={frameRef}
        className='relative min-h-0 min-w-0 flex-1 overflow-hidden bg-[var(--surface-canvas)]'
      >
        {placeable && (
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={source ?? undefined}
            alt={label}
            draggable={false}
            style={{
              position: 'absolute',
              left: 0,
              top: 0,
              width: `${cssW}px`,
              height: `${cssH}px`,
              maxWidth: 'none',
              transform,
              transformOrigin: '0 0',
              userSelect: 'none',
              pointerEvents: 'none',
            }}
          />
        )}
      </div>
      <footer className='flex h-7 shrink-0 items-center gap-3 border-t border-border/80 bg-[var(--surface-toolbar)] px-2.5 text-[10px] text-muted-foreground'>
        <span className='text-foreground tabular-nums'>{camera ? `${zoomPercent}%` : '—'}</span>
        <div className='flex-1' />
        {page && (
          <span className='tabular-nums'>
            {pageWidth} × {pageHeight} px
          </span>
        )}
      </footer>
    </div>
  )
}

/** The image type the file's own bytes declare, which a blob URL needs to display. */
function detectMime(bytes: Uint8Array): string {
  const matches = (offset: number, tag: string) => {
    for (let index = 0; index < tag.length; index += 1) {
      if (bytes[offset + index] !== tag.charCodeAt(index)) return false
    }
    return true
  }
  if (matches(0, '\x89PNG')) return 'image/png'
  if (matches(0, '\xff\xd8\xff')) return 'image/jpeg'
  if (matches(0, 'RIFF') && matches(8, 'WEBP')) return 'image/webp'
  if (matches(0, 'GIF8')) return 'image/gif'
  if (matches(0, 'BM')) return 'image/bmp'
  if (matches(4, 'ftyp')) {
    for (let offset = 8; offset + 4 <= Math.min(bytes.length, 64); offset += 4) {
      if (matches(offset, 'avif') || matches(offset, 'avis')) return 'image/avif'
    }
  }
  return ''
}
