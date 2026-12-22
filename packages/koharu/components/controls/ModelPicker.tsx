'use client'

import { useVirtualizer } from '@tanstack/react-virtual'
import { ChevronDown, ChevronRight, LoaderCircle } from 'lucide-react'
import { useImperativeHandle, useMemo, useRef, useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'

import { MenuPanel } from '@/components/controls/MenuPanel'
import { PickerSearch } from '@/components/controls/PickerSearch'
import { vendorName } from '@/lib/vendors'
import type { Model, ModelSource } from '@koharu/ipc/protocol'
import {
  Combobox,
  ComboboxEmpty,
  ComboboxItem,
  ComboboxList,
  useComboboxFilteredItems,
} from '@koharu/ui/components/combobox'
import { ScrollArea } from '@koharu/ui/components/scroll-area'

type Row =
  | { kind: 'heading'; key: string; label: string }
  | { kind: 'local-toggle'; count: number; expanded: boolean }
  | { kind: 'model'; model: Model; index: number }

const SOURCE_ORDER: Record<ModelSource, number> = {
  configured: 0,
  subscription: 1,
  local: 2,
}

/** A row's height in pixels until it's drawn: a model's one line, or a heading/toggle row. A model
 * whose name wraps is measured once it's drawn. */
const rowHeight = (row: Row | undefined) => (row?.kind === 'model' ? 28 : 26)
const LIST_HEIGHT = 288

/** Picks a model by its reference, ordered Configured -> Subscription -> Local. When external models
 * exist, no query is entered, and the active selection isn't local, local models fold into a single
 * toggle row at the bottom. */
export function ModelPicker({
  value,
  models,
  loading = false,
  disabled = false,
  onBack,
  onSelect,
}: {
  value: string | null
  models: Model[]
  loading?: boolean
  disabled?: boolean
  onBack?: () => void
  onSelect: (reference: string) => void
}) {
  const { t } = useTranslation()
  const [query, setQuery] = useState('')
  const [localExpanded, setLocalExpanded] = useState(false)
  const list = useRef<{ reveal: (index: number) => void }>(null)

  const ordered = useMemo(() => {
    const groups = new Map<string, Model[]>()
    const sorted = [...models].sort((a, b) => SOURCE_ORDER[a.source] - SOURCE_ORDER[b.source])
    for (const model of sorted) {
      const groupKey = `${model.source}\0${model.group || model.vendor}`
      const bucket = groups.get(groupKey)
      if (bucket) bucket.push(model)
      else groups.set(groupKey, [model])
    }
    return [...groups.values()].flat()
  }, [models])

  const hasExternal = useMemo(() => ordered.some((model) => model.source !== 'local'), [ordered])
  const localCount = useMemo(
    () => ordered.filter((model) => model.source === 'local').length,
    [ordered],
  )
  const selectedIsLocal = useMemo(
    () => ordered.some((model) => model.reference === value && model.source === 'local'),
    [ordered, value],
  )
  const searching = query.trim().length > 0
  const canToggleLocal = hasExternal && localCount > 0 && !searching && !selectedIsLocal
  const localCollapsed = canToggleLocal && !localExpanded

  const visibleModels = useMemo(
    () => (localCollapsed ? ordered.filter((model) => model.source !== 'local') : ordered),
    [localCollapsed, ordered],
  )

  const body = (
    <Combobox<Model>
      inline
      open
      virtualized
      items={visibleModels}
      value={ordered.find((model) => model.reference === value) ?? null}
      inputValue={query}
      readOnly={disabled}
      itemToStringLabel={(model) => model.name}
      isItemEqualToValue={(model, other) => model.reference === other.reference}
      filter={(model, text) => {
        const needle = text.trim().toLocaleLowerCase()
        if (!needle) return true
        return [model.name, model.reference, model.vendor, model.group].some((candidate) =>
          candidate.toLocaleLowerCase().includes(needle),
        )
      }}
      onInputValueChange={setQuery}
      onValueChange={(model) => model && onSelect(model.reference)}
      onItemHighlighted={(_, { reason, index }) => {
        if (reason === 'keyboard') list.current?.reveal(index)
      }}
    >
      <div className='mb-0.5 border-b border-border/60 pb-1'>
        <PickerSearch query={query} label={t('modelPicker.search')} onClear={() => setQuery('')} />
      </div>
      <ComboboxEmpty className='flex items-center gap-2 px-2.5 py-5 empty:hidden'>
        {loading && models.length === 0 && <LoaderCircle className='size-3.5 animate-spin' />}
        {t(
          models.length > 0
            ? 'modelPicker.noResults'
            : loading
              ? 'modelPicker.loading'
              : 'modelPicker.empty',
        )}
      </ComboboxEmpty>
      <ComboboxList aria-label={t('modelPicker.title')} className='max-h-none overflow-visible p-0'>
        <ModelList
          key={query}
          selected={value}
          canToggleLocal={canToggleLocal}
          localCount={localCount}
          localCollapsed={localCollapsed}
          onToggleLocal={() => setLocalExpanded((expanded) => !expanded)}
          ref={list}
        />
      </ComboboxList>
    </Combobox>
  )
  return onBack ? (
    <MenuPanel title={t('modelPicker.title')} backDisabled={disabled} onBack={onBack}>
      {body}
    </MenuPanel>
  ) : (
    <div className='min-w-0 overflow-hidden'>{body}</div>
  )
}

function ModelList({
  selected,
  canToggleLocal,
  localCount,
  localCollapsed,
  onToggleLocal,
  ref,
}: {
  selected: string | null
  canToggleLocal: boolean
  localCount: number
  localCollapsed: boolean
  onToggleLocal: () => void
  ref: Ref<{ reveal: (index: number) => void }>
}) {
  const { t } = useTranslation()
  const matches = useComboboxFilteredItems<Model>()

  const rows = useMemo(() => {
    const built: Row[] = []
    let lastGroup: string | null = null
    for (let index = 0; index < matches.length; index += 1) {
      const model = matches[index]!
      const label = model.group || vendorName(model.vendor, t)
      const groupKey = `${model.source}\0${label}`
      if (groupKey !== lastGroup) {
        if (model.source === 'local' && canToggleLocal) {
          built.push({ kind: 'local-toggle', count: localCount, expanded: true })
        } else {
          built.push({ kind: 'heading', key: groupKey, label })
        }
        lastGroup = groupKey
      }
      built.push({ kind: 'model', model, index })
    }
    if (localCollapsed) {
      built.push({ kind: 'local-toggle', count: localCount, expanded: false })
    }
    return built
  }, [canToggleLocal, localCollapsed, localCount, matches, t])

  const current = rows.findIndex((row) => row.kind === 'model' && row.model.reference === selected)
  const viewport = useRef<HTMLDivElement>(null)
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => viewport.current,
    getItemKey: (index) => {
      const row = rows[index]
      if (!row) return index
      if (row.kind === 'model') return row.model.reference
      if (row.kind === 'local-toggle') return 'local-toggle'
      return `group:${row.key}`
    },
    estimateSize: (index) => rowHeight(rows[index]),
    paddingStart: 2,
    paddingEnd: 2,
    overscan: 8,
    initialOffset: () =>
      current < 0
        ? 0
        : Math.max(
            0,
            rows.slice(0, current).reduce((top, row) => top + rowHeight(row), 2) +
              (28 - LIST_HEIGHT) / 2,
          ),
    initialRect: { width: 256, height: LIST_HEIGHT },
  })

  useImperativeHandle(ref, () => ({
    reveal: (index) =>
      virtualizer.scrollToIndex(
        rows.findIndex((row) => row.kind === 'model' && row.index === index),
        { align: 'auto' },
      ),
  }))

  if (rows.length === 0) return null
  return (
    <ScrollArea
      className='max-h-72 min-w-0 overflow-hidden'
      viewportClassName='h-auto max-h-72 min-w-0 overscroll-contain'
      viewportRef={viewport}
    >
      <div className='relative w-full min-w-0' style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((item) => {
          const row = rows[item.index]
          if (!row) return null
          const place = { transform: `translateY(${item.start}px)` }
          if (row.kind === 'local-toggle') {
            return (
              <button
                key={item.key}
                type='button'
                aria-expanded={row.expanded}
                className='absolute top-0 left-0 flex h-[26px] w-full items-center gap-1 rounded-md px-2 text-left text-[10px] font-medium text-muted-foreground transition-colors outline-none hover:bg-foreground/[0.04] hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40'
                style={place}
                onMouseDown={(event) => event.preventDefault()}
                onClick={onToggleLocal}
              >
                {row.expanded ? (
                  <ChevronDown className='size-3 shrink-0' />
                ) : (
                  <ChevronRight className='size-3 shrink-0' />
                )}
                <span className='truncate'>
                  {t('modelPicker.localModels', { count: row.count })}
                </span>
              </button>
            )
          }
          if (row.kind === 'heading') {
            return (
              <div
                key={item.key}
                role='presentation'
                className='absolute top-0 left-0 flex h-[26px] w-full items-end truncate px-2 pb-0.5 text-[10px] text-muted-foreground'
                style={place}
              >
                {row.label}
              </div>
            )
          }
          const providerLabel = row.model.group || vendorName(row.model.vendor, t)
          return (
            <ComboboxItem
              key={item.key}
              index={row.index}
              value={row.model}
              aria-label={t('modelPicker.useModel', {
                model: row.model.name,
                provider: providerLabel,
              })}
              aria-setsize={matches.length}
              aria-posinset={row.index + 1}
              data-index={item.index}
              ref={virtualizer.measureElement}
              className='absolute top-0 left-0'
              style={place}
            >
              {/* A name has no spaces to wrap at, and a long one differs from its neighbours only
                  at its end, such as a quantization, so it breaks anywhere rather than cut off. */}
              <span className='min-w-0 flex-1 wrap-anywhere'>{row.model.name}</span>
            </ComboboxItem>
          )
        })}
      </div>
    </ScrollArea>
  )
}
