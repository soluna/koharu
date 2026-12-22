'use client'

import { EyeOff, LayoutGrid, MoreHorizontal, RotateCcw } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { isBlockLayer } from '@/lib/document'
import { readPage, send } from '@/lib/queries'
import {
  applyStyleToPage,
  isKeepOriginal,
  rotationOf,
  setFrame,
  setRotation,
  toggleKeepOriginal,
  type StyleScope,
} from '@/lib/scene'
import {
  commands,
  type Anchor,
  type Layer,
  type Page,
  type PathFit,
  type Text,
} from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import { NumberField, NumberFieldGroup, NumberFieldInput } from '@koharu/ui/components/number-field'
import { Popover, PopoverContent, PopoverTrigger } from '@koharu/ui/components/popover'
import { Separator } from '@koharu/ui/components/separator'
import { Switch } from '@koharu/ui/components/switch'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'
import { cn } from '@koharu/ui/lib/utils'

const FIT_OPTIONS: PathFit[] = ['best', 'shrink', 'none']
const ANCHOR_OPTIONS: Anchor[] = ['start', 'center', 'end']
const SCOPES: StyleScope[] = ['font', 'direction', 'spacing', 'all']

/** Trailing power-user popover for TypeBar: frame fit/anchor/inset, precise rotation, block
 * Keep Original toggle, Apply Style to Page, and Re-layout Page. */
export function TypeMorePopover({
  targets,
  current,
  lettering,
  page,
  disabled,
}: {
  targets: Layer[]
  current: Layer | undefined
  lettering: Text | null
  page: Page | undefined
  disabled: boolean
}) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [relayouting, setRelayouting] = useState(false)

  const frame = lettering?.frame
  const frameObj = typeof frame === 'object' && frame !== null ? frame : null
  const isPath = Boolean(frameObj?.path)
  const currentFit: PathFit | null = frameObj
    ? frameObj.box
      ? frameObj.box.fit === 'grow'
        ? null
        : (frameObj.box.fit ?? null)
      : (frameObj.path?.fit ?? null)
    : null
  const currentAnchor: Anchor = frameObj
    ? ((frameObj.box ?? frameObj.path)?.anchor ?? 'center')
    : 'center'
  const currentInset = frameObj?.path ? (frameObj.path.inset ?? 1.0) : null
  const currentRotation = rotationOf(lettering)

  const [insetDraft, setInsetDraft] = useState<number | null>(currentInset)
  const [rotationDraft, setRotationDraft] = useState<number | null>(currentRotation)

  useEffect(() => setInsetDraft(currentInset), [currentInset])
  useEffect(() => setRotationDraft(currentRotation), [currentRotation])

  const currentBlock = current && isBlockLayer(current) ? current : null
  const keepOriginal = currentBlock ? isKeepOriginal(currentBlock) : false

  const commitInset = (next: number | null) => {
    if (next === null || !isPath) {
      setInsetDraft(currentInset)
      return
    }
    const clamped = Math.max(0, Math.min(3, next))
    setInsetDraft(clamped)
    send(setFrame, targets, { inset: clamped })
  }

  const commitRotation = (next: number | null) => {
    if (next === null) {
      setRotationDraft(currentRotation)
      return
    }
    const clamped = Math.max(-180, Math.min(180, next))
    setRotationDraft(clamped)
    send(setRotation, targets, clamped)
  }

  const runRelayout = async () => {
    if (!page || relayouting) return
    setRelayouting(true)
    try {
      await commands.relayoutPage(page.id)
      await readPage()
    } finally {
      setRelayouting(false)
    }
  }

  const chip = (active: boolean) =>
    cn(
      'h-6 rounded-md border px-2 text-[10px] tabular-nums transition-colors',
      active
        ? 'border-primary bg-primary text-primary-foreground'
        : 'border-input bg-background text-muted-foreground hover:bg-muted hover:text-foreground',
    )

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <TooltipTrigger
          render={
            <PopoverTrigger
              aria-label={t('typeMore.trigger')}
              data-testid='type-more-trigger'
              disabled={disabled}
              className='grid h-6 w-6 shrink-0 place-items-center rounded-md border border-input bg-background text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40'
            />
          }
        >
          <MoreHorizontal className='size-3.5' />
        </TooltipTrigger>
        <TooltipContent>{t('typeMore.trigger')}</TooltipContent>
      </Tooltip>
      <PopoverContent side='top' align='end' className='grid w-72 gap-3 p-3 text-[11px]'>
        {frameObj && (
          <>
            <section className='grid gap-2'>
              <h4 className='text-[10px] font-semibold tracking-wider text-muted-foreground uppercase'>
                {t('typeMore.frame')}
              </h4>
              <div className='grid grid-cols-[1fr_auto] items-center gap-2'>
                <span className='text-muted-foreground'>{t('typeMore.fit')}</span>
                <div role='group' aria-label={t('typeMore.fit')} className='flex gap-1'>
                  {FIT_OPTIONS.map((fit) => (
                    <button
                      key={fit}
                      type='button'
                      aria-pressed={currentFit === fit}
                      className={chip(currentFit === fit)}
                      onClick={() => send(setFrame, targets, { fit })}
                    >
                      {t(`typeMore.fits.${fit}`)}
                    </button>
                  ))}
                </div>
              </div>
              <div className='grid grid-cols-[1fr_auto] items-center gap-2'>
                <span className='text-muted-foreground'>{t('typeMore.anchor')}</span>
                <div role='group' aria-label={t('typeMore.anchor')} className='flex gap-1'>
                  {ANCHOR_OPTIONS.map((anchor) => (
                    <button
                      key={anchor}
                      type='button'
                      aria-pressed={currentAnchor === anchor}
                      className={chip(currentAnchor === anchor)}
                      onClick={() => send(setFrame, targets, { anchor })}
                    >
                      {t(`typeMore.anchors.${anchor}`)}
                    </button>
                  ))}
                </div>
              </div>
              {isPath && (
                <div className='grid grid-cols-[1fr_5rem] items-center gap-2'>
                  <span className='text-muted-foreground'>{t('typeMore.balloonInset')}</span>
                  <NumberField
                    value={insetDraft}
                    min={0}
                    max={3}
                    step={0.1}
                    onValueChange={setInsetDraft}
                    onValueCommitted={commitInset}
                  >
                    <NumberFieldGroup className='h-7'>
                      <NumberFieldInput
                        aria-label={t('typeMore.balloonInset')}
                        placeholder='1.0'
                        className='px-2 text-left text-[11px]'
                      />
                    </NumberFieldGroup>
                  </NumberField>
                </div>
              )}
            </section>
            <Separator />
          </>
        )}

        <section className='grid gap-2'>
          <h4 className='text-[10px] font-semibold tracking-wider text-muted-foreground uppercase'>
            {t('typeMore.rotation')}
          </h4>
          <div className='flex items-center gap-1.5'>
            <NumberField
              className='min-w-0 flex-1'
              value={rotationDraft}
              min={-180}
              max={180}
              step={1}
              onValueChange={setRotationDraft}
              onValueCommitted={commitRotation}
            >
              <NumberFieldGroup className='h-7'>
                <NumberFieldInput
                  aria-label={t('typeMore.angle')}
                  placeholder='0'
                  className='px-2 text-left text-[11px]'
                />
              </NumberFieldGroup>
            </NumberField>
            <Button
              type='button'
              variant='outline'
              size='sm'
              className='h-7 gap-1 px-2 text-[10px]'
              onClick={() => commitRotation(0)}
            >
              <RotateCcw className='size-3' />
              0°
            </Button>
          </div>
        </section>

        <Separator />
        <section className='grid gap-2'>
          <h4 className='text-[10px] font-semibold tracking-wider text-muted-foreground uppercase'>
            {t('typeMore.actions')}
          </h4>

          {currentBlock && (
            <label className='flex items-center justify-between gap-2 rounded-md border border-input px-2 py-1.5'>
              <span className='flex items-center gap-1.5 text-foreground'>
                <EyeOff className='size-3.5 text-muted-foreground' />
                {t('typeMore.keepOriginal')}
              </span>
              <Switch
                checked={keepOriginal}
                aria-label={t('typeMore.keepOriginal')}
                onCheckedChange={(checked) => send(toggleKeepOriginal, currentBlock, checked)}
              />
            </label>
          )}

          {page && current && (
            <div className='grid gap-1'>
              <span className='text-[10px] text-muted-foreground'>{t('typeMore.applyToPage')}</span>
              <div className='grid grid-cols-4 gap-1'>
                {SCOPES.map((scope) => (
                  <Button
                    key={scope}
                    type='button'
                    variant='outline'
                    size='sm'
                    className='h-7 px-1 text-[10px]'
                    onClick={() => {
                      const job = applyStyleToPage(page, current, scope)
                      if (job) send(() => job)
                    }}
                  >
                    {t(`typeMore.scopes.${scope}`)}
                  </Button>
                ))}
              </div>
            </div>
          )}

          {page && (
            <Button
              type='button'
              variant='secondary'
              size='sm'
              className='h-7 gap-1.5 text-[10px]'
              disabled={relayouting}
              onClick={() => void runRelayout()}
            >
              <LayoutGrid className='size-3' />
              {t('typeMore.relayoutPage')}
            </Button>
          )}
        </section>
      </PopoverContent>
    </Popover>
  )
}
