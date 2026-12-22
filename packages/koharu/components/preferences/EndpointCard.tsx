'use client'

import { useMutation } from '@tanstack/react-query'
import {
  Activity,
  ChevronDown,
  ChevronRight,
  Download,
  Eraser,
  LoaderCircle,
  Plus,
  RefreshCw,
  SlidersHorizontal,
  Trash2,
} from 'lucide-react'
import { useEffect, useId, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Choice } from '@/components/controls/Choice'
import { NumberField } from '@/components/preferences/PreferenceFields'
import { createModelProfile } from '@/lib/models'
import { endpointCredentialsKey, modelsKey, refresh } from '@/lib/queries'
import { outputModeLabel, protocolLabel } from '@/lib/vendors'
import {
  commands,
  type DiscoveredModel,
  type EndpointDraft,
  type ModelEndpoint,
  type ModelProfile,
  type PingResult,
  type ProfileDraft,
  type SessionKeyLocation,
  type StructuredOutputMode,
  type WireProtocol,
} from '@koharu/ipc/protocol'
import { Badge } from '@koharu/ui/components/badge'
import { Button } from '@koharu/ui/components/button'
import { Checkbox } from '@koharu/ui/components/checkbox'
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from '@koharu/ui/components/collapsible'
import { Input } from '@koharu/ui/components/input'
import { Popover, PopoverContent, PopoverTrigger } from '@koharu/ui/components/popover'
import { ScrollArea } from '@koharu/ui/components/scroll-area'
import { Switch } from '@koharu/ui/components/switch'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'

const PROTOCOLS: WireProtocol[] = [
  'openai-chat',
  'openai-responses',
  'anthropic-messages',
  'google-gemini',
]

const OUTPUT_MODES: StructuredOutputMode[] = ['auto', 'native', 'json-object', 'prompted']

const SESSION_LOCATIONS: SessionKeyLocation[] = ['none', 'header', 'body']

type TriState = 'inherit' | 'enabled' | 'disabled'

function toTriState(value: boolean | null | undefined): TriState {
  if (value === true) return 'enabled'
  if (value === false) return 'disabled'
  return 'inherit'
}

function fromTriState(value: TriState): boolean | null {
  if (value === 'enabled') return true
  if (value === 'disabled') return false
  return null
}

function isValidBaseUrl(raw: string): boolean {
  const trimmed = raw.trim()
  if (!trimmed) return false
  try {
    const parsed = new URL(trimmed)
    return parsed.protocol === 'http:' || parsed.protocol === 'https:'
  } catch {
    return false
  }
}

function toEndpointDraft(endpoint: ModelEndpoint, apiKeyDraft: string): EndpointDraft {
  return {
    id: endpoint.id ?? '',
    preset: endpoint.preset ?? null,
    protocol: endpoint.protocol ?? 'openai-chat',
    base_url: endpoint.base_url ?? '',
    headers: endpoint.headers ?? {},
    session_key: endpoint.session_key ?? null,
    output_mode: endpoint.output_mode ?? 'auto',
    context_window: endpoint.context_window ?? null,
    api_key: apiKeyDraft.trim() || null,
  }
}

function toProfileDraft(profile: ModelProfile): ProfileDraft {
  return {
    id: profile.id ?? '',
    model: profile.model ?? '',
    context_window: profile.context_window ?? null,
    max_output_tokens: profile.max_output_tokens ?? null,
    images: profile.images ?? null,
    tools: profile.tools ?? null,
    output_mode: profile.output_mode ?? null,
  }
}

type HeaderRow = { id: string; key: string; value: string }

function headersToRows(headers: Record<string, string> | undefined): HeaderRow[] {
  return Object.entries(headers ?? {}).map(([key, value], index) => ({
    id: `${index}-${key}`,
    key,
    value,
  }))
}

function rowsToHeaders(rows: HeaderRow[]): Record<string, string> {
  const out: Record<string, string> = {}
  for (const row of rows) {
    const key = row.key.trim()
    if (key) out[key] = row.value
  }
  return out
}

export function EndpointCard({
  endpoint,
  profiles,
  hasKey,
  requiresApiKey,
  defaultExpanded = false,
  onEndpointChange,
  onDeleteEndpoint,
  onAddProfiles,
  onUpdateProfile,
  onDeleteProfile,
}: {
  endpoint: ModelEndpoint
  profiles: ModelProfile[]
  hasKey: boolean
  requiresApiKey: boolean
  defaultExpanded?: boolean
  onEndpointChange: (patch: Partial<ModelEndpoint>) => void
  onDeleteEndpoint: () => void
  onAddProfiles: (profiles: ModelProfile[]) => void
  onUpdateProfile: (profileId: string, patch: Partial<ModelProfile>) => void
  onDeleteProfile: (profileId: string) => void
}) {
  const { t } = useTranslation()
  const [expanded, setExpanded] = useState(defaultExpanded)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const [apiKeyDraft, setApiKeyDraft] = useState('')
  const [headerRows, setHeaderRows] = useState<HeaderRow[]>(() => headersToRows(endpoint.headers))
  const keyInputId = useId()

  const endpointId = endpoint.id ?? ''
  const endpointName = endpoint.name ?? ''
  const endpointProtocol: WireProtocol = endpoint.protocol ?? 'openai-chat'
  const endpointBaseUrl = endpoint.base_url ?? ''
  const endpointOutputMode: StructuredOutputMode = endpoint.output_mode ?? 'auto'
  const endpointEnabled = endpoint.enabled ?? true

  const externalHeadersSig = JSON.stringify(endpoint.headers ?? {})
  useEffect(() => {
    setHeaderRows((current) =>
      JSON.stringify(rowsToHeaders(current)) === externalHeadersSig
        ? current
        : headersToRows(endpoint.headers),
    )
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [externalHeadersSig])

  const storeKey = useMutation({
    mutationFn: (key: string | null) => commands.setEndpointApiKey(endpointId, key),
    onSuccess: async () => {
      setApiKeyDraft('')
      await refresh(endpointCredentialsKey, modelsKey)
    },
  })

  const protocolChoices = useMemo(
    () =>
      Object.fromEntries(
        PROTOCOLS.map((protocol) => [protocol, protocolLabel(protocol, t)]),
      ) as Record<WireProtocol, string>,
    [t],
  )
  const outputModeChoices = useMemo(
    () =>
      Object.fromEntries(OUTPUT_MODES.map((mode) => [mode, outputModeLabel(mode, t)])) as Record<
        StructuredOutputMode,
        string
      >,
    [t],
  )
  const sessionChoices = useMemo(
    () => ({
      none: t('settings.providers.sessionLocations.none'),
      header: t('settings.providers.sessionLocations.header'),
      body: t('settings.providers.sessionLocations.body'),
    }),
    [t],
  )

  const displayTitle = endpointName.trim() || endpointId
  const baseUrlValid = isValidBaseUrl(endpointBaseUrl)
  const sessionLocation: SessionKeyLocation = endpoint.session_key?.location ?? 'none'
  const sessionName = endpoint.session_key?.name ?? ''
  const endpointDraft = toEndpointDraft(endpoint, apiKeyDraft)

  const updateHeaders = (nextRows: HeaderRow[]) => {
    setHeaderRows(nextRows)
    onEndpointChange({ headers: rowsToHeaders(nextRows) })
  }

  return (
    <div className='rounded-xl border border-border/80 bg-[var(--surface-panel)]'>
      <div className='flex min-w-0 items-center gap-2.5 px-4 py-3'>
        <Switch
          size='sm'
          aria-label={displayTitle}
          checked={endpointEnabled}
          onCheckedChange={(enabled) => onEndpointChange({ enabled })}
        />
        <button
          type='button'
          aria-expanded={expanded}
          className='flex min-w-0 flex-1 items-center gap-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/40'
          onClick={() => setExpanded((open) => !open)}
        >
          {expanded ? (
            <ChevronDown className='size-3.5 shrink-0 text-muted-foreground' />
          ) : (
            <ChevronRight className='size-3.5 shrink-0 text-muted-foreground' />
          )}
          <span className='truncate text-[12px] font-medium'>{displayTitle}</span>
          <Badge variant='outline' className='shrink-0 px-1.5 py-0 text-[9px] font-medium'>
            {protocolLabel(endpointProtocol, t)}
          </Badge>
          <Badge
            variant={hasKey ? 'secondary' : 'outline'}
            className='shrink-0 px-1.5 py-0 text-[9px] font-normal'
          >
            {hasKey
              ? t('settings.providers.configured')
              : requiresApiKey
                ? t('settings.providers.notConfigured')
                : t('settings.providers.apiKeyOptional')}
          </Badge>
          <span className='ml-auto shrink-0 text-[10px] text-muted-foreground'>
            {t('settings.providers.modelCount', { count: profiles.length })}
          </span>
        </button>
        <Tooltip>
          <TooltipTrigger
            render={
              <Button
                type='button'
                variant='ghost'
                size='icon-sm'
                aria-label={t('settings.providers.deleteEndpoint')}
                className='size-7 shrink-0 text-muted-foreground hover:bg-destructive/10 hover:text-destructive'
                onClick={onDeleteEndpoint}
              />
            }
          >
            <Trash2 className='size-3.5' />
          </TooltipTrigger>
          <TooltipContent>{t('settings.providers.deleteEndpoint')}</TooltipContent>
        </Tooltip>
      </div>

      {expanded && (
        <div className='grid gap-4 border-t border-border/70 px-4 py-4'>
          <div className='grid grid-cols-1 gap-3 sm:grid-cols-2'>
            <label className='grid gap-1 text-[10px] text-muted-foreground'>
              {t('settings.providers.endpointName')}
              <Input
                value={endpointName}
                aria-label={t('settings.providers.endpointName')}
                className='h-8 text-[12px] text-foreground'
                onChange={(event) => onEndpointChange({ name: event.currentTarget.value })}
              />
            </label>
            <div className='grid gap-1 text-[10px] text-muted-foreground'>
              <span>{t('settings.providers.protocol')}</span>
              <Choice
                value={endpointProtocol}
                choices={protocolChoices}
                label={t('settings.providers.protocol')}
                onChange={(protocol) => onEndpointChange({ protocol })}
              />
            </div>
            <label className='grid gap-1 text-[10px] text-muted-foreground sm:col-span-2'>
              {t('model.baseUrl')}
              <Input
                type='url'
                value={endpointBaseUrl}
                aria-label={t('model.baseUrl')}
                aria-invalid={!baseUrlValid}
                placeholder='https://api.openai.com/v1'
                className='h-8 font-mono text-[11px] text-foreground'
                onChange={(event) => onEndpointChange({ base_url: event.currentTarget.value })}
              />
            </label>
            <div className='grid gap-1 sm:col-span-2'>
              <label htmlFor={keyInputId} className='text-[10px] text-muted-foreground'>
                {t('settings.providers.apiKey')}
              </label>
              <div className='flex gap-2'>
                <Input
                  id={keyInputId}
                  aria-label={t('settings.providers.credentialLabel', { provider: displayTitle })}
                  type='text'
                  autoComplete='off'
                  autoCapitalize='none'
                  spellCheck={false}
                  value={apiKeyDraft}
                  placeholder={
                    hasKey
                      ? t('settings.providers.configured')
                      : requiresApiKey
                        ? t('settings.providers.notConfigured')
                        : t('settings.providers.apiKeyOptional')
                  }
                  className='h-8 min-w-0 flex-1 text-[12px] [-webkit-text-security:disc] [&::placeholder]:[-webkit-text-security:none]'
                  onChange={(event) => setApiKeyDraft(event.currentTarget.value)}
                  onBlur={() => {
                    if (apiKeyDraft.trim()) storeKey.mutate(apiKeyDraft.trim())
                  }}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') event.currentTarget.blur()
                  }}
                />
                {hasKey && (
                  <Tooltip>
                    <TooltipTrigger
                      render={
                        <Button
                          type='button'
                          variant='destructive'
                          size='icon'
                          aria-label={t('settings.providers.clearCredential', {
                            provider: displayTitle,
                          })}
                          onClick={() => storeKey.mutate(null)}
                        />
                      }
                    >
                      <Eraser />
                    </TooltipTrigger>
                    <TooltipContent>
                      {t('settings.providers.clearCredential', { provider: displayTitle })}
                    </TooltipContent>
                  </Tooltip>
                )}
              </div>
            </div>
          </div>

          <Collapsible open={advancedOpen} onOpenChange={setAdvancedOpen}>
            <CollapsibleTrigger className='group flex items-center gap-1.5 text-[11px] font-medium text-muted-foreground transition-colors outline-none hover:text-foreground'>
              <SlidersHorizontal className='size-3' />
              <span>{t('settings.providers.advancedRouting')}</span>
              <ChevronRight className='size-3 transition-transform group-data-[panel-open]:rotate-90' />
            </CollapsibleTrigger>
            <CollapsibleContent className='mt-3 grid gap-3 rounded-lg border border-border/70 bg-muted/20 p-3'>
              <div className='grid grid-cols-1 gap-3 sm:grid-cols-2'>
                <NumberField
                  label={t('settings.providers.contextWindow')}
                  value={endpoint.context_window ?? null}
                  min={1}
                  max={2 ** 32 - 1}
                  step={1}
                  integer
                  placeholder={t('model.default')}
                  onChange={(context_window) => onEndpointChange({ context_window })}
                />
                <div className='grid gap-1 text-[10px] text-muted-foreground'>
                  <span>{t('settings.providers.outputMode')}</span>
                  <Choice
                    value={endpointOutputMode}
                    choices={outputModeChoices}
                    label={t('settings.providers.outputMode')}
                    onChange={(output_mode) => onEndpointChange({ output_mode })}
                  />
                </div>
              </div>

              <div className='grid grid-cols-1 gap-2 sm:grid-cols-[180px_1fr]'>
                <div className='grid gap-1 text-[10px] text-muted-foreground'>
                  <span>{t('settings.providers.sessionKey')}</span>
                  <Choice
                    value={sessionLocation}
                    choices={sessionChoices}
                    label={t('settings.providers.sessionKey')}
                    onChange={(location) => {
                      if (location === 'none') {
                        onEndpointChange({ session_key: { location: 'none', name: '' } })
                      } else {
                        onEndpointChange({ session_key: { location, name: sessionName } })
                      }
                    }}
                  />
                </div>
                {SESSION_LOCATIONS.includes(sessionLocation) && sessionLocation !== 'none' && (
                  <label className='grid gap-1 text-[10px] text-muted-foreground'>
                    {t('settings.providers.sessionFieldName')}
                    <Input
                      value={sessionName}
                      placeholder={sessionLocation === 'header' ? 'X-Session-Id' : 'session_id'}
                      className='h-8 font-mono text-[11px] text-foreground'
                      onChange={(event) =>
                        onEndpointChange({
                          session_key: {
                            location: sessionLocation,
                            name: event.currentTarget.value,
                          },
                        })
                      }
                    />
                  </label>
                )}
              </div>

              <div className='grid gap-2'>
                <div className='flex items-center justify-between'>
                  <span className='text-[10px] text-muted-foreground'>
                    {t('settings.providers.headers')}
                  </span>
                  <Button
                    type='button'
                    variant='ghost'
                    size='sm'
                    className='h-6 gap-1 px-2 text-[10px]'
                    onClick={() =>
                      updateHeaders([
                        ...headerRows,
                        { id: `${Date.now()}-${headerRows.length}`, key: '', value: '' },
                      ])
                    }
                  >
                    <Plus className='size-3' />
                    {t('settings.providers.addHeader')}
                  </Button>
                </div>
                {headerRows.map((row) => (
                  <div key={row.id} className='flex items-center gap-2'>
                    <Input
                      value={row.key}
                      aria-label={t('settings.providers.headerName')}
                      placeholder={t('settings.providers.headerName')}
                      className='h-7 min-w-0 flex-1 font-mono text-[11px]'
                      onChange={(event) =>
                        updateHeaders(
                          headerRows.map((item) =>
                            item.id === row.id ? { ...item, key: event.currentTarget.value } : item,
                          ),
                        )
                      }
                    />
                    <Input
                      value={row.value}
                      aria-label={t('settings.providers.headerValue')}
                      placeholder={t('settings.providers.headerValue')}
                      className='h-7 min-w-0 flex-1 font-mono text-[11px]'
                      onChange={(event) =>
                        updateHeaders(
                          headerRows.map((item) =>
                            item.id === row.id
                              ? { ...item, value: event.currentTarget.value }
                              : item,
                          ),
                        )
                      }
                    />
                    <Button
                      type='button'
                      variant='ghost'
                      size='icon-sm'
                      aria-label={t('settings.providers.removeHeader')}
                      className='size-7 shrink-0 text-muted-foreground hover:text-destructive'
                      onClick={() => updateHeaders(headerRows.filter((item) => item.id !== row.id))}
                    >
                      <Trash2 className='size-3' />
                    </Button>
                  </div>
                ))}
              </div>
            </CollapsibleContent>
          </Collapsible>

          <div className='grid gap-2.5 border-t border-border/60 pt-3'>
            <div className='flex flex-wrap items-center justify-between gap-2'>
              <span className='text-[11px] font-medium'>{t('settings.providers.models')}</span>
              <div className='flex items-center gap-1.5'>
                <DiscoverModelsPopover
                  draft={endpointDraft}
                  existingIds={
                    new Set(profiles.map((profile) => profile.model ?? '').filter(Boolean))
                  }
                  disabled={!baseUrlValid}
                  onAdd={(selected) => {
                    const additions = selected.map((model) =>
                      createModelProfile(endpointId, {
                        model: model.id,
                        name: model.name || model.id,
                        images: model.images ?? null,
                        tools: model.tools ?? null,
                        context_window: model.context_window ?? null,
                      }),
                    )
                    if (additions.length > 0) onAddProfiles(additions)
                  }}
                />
                <Button
                  type='button'
                  variant='outline'
                  size='sm'
                  className='h-7 gap-1 px-2.5 text-[11px]'
                  onClick={() => onAddProfiles([createModelProfile(endpointId)])}
                >
                  <Plus className='size-3' />
                  {t('settings.providers.addModel')}
                </Button>
              </div>
            </div>

            {profiles.length === 0 ? (
              <p className='rounded-lg border border-dashed border-border/80 px-3 py-4 text-center text-[11px] text-muted-foreground'>
                {t('settings.providers.noModels')}
              </p>
            ) : (
              <div className='grid gap-2'>
                {profiles.map((profile) => {
                  const profileId = profile.id ?? ''
                  return (
                    <ProfileRow
                      key={profileId}
                      profile={profile}
                      endpointDraft={endpointDraft}
                      onUpdate={(patch) => onUpdateProfile(profileId, patch)}
                      onDelete={() => onDeleteProfile(profileId)}
                    />
                  )
                })}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

function DiscoverModelsPopover({
  draft,
  existingIds,
  disabled,
  onAdd,
}: {
  draft: EndpointDraft
  existingIds: Set<string>
  disabled: boolean
  onAdd: (models: DiscoveredModel[]) => void
}) {
  const { t } = useTranslation()
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const [selected, setSelected] = useState<Set<string>>(() => new Set())
  const discover = useMutation({
    mutationFn: () => commands.discoverEndpointModels(draft),
  })

  const handleOpenChange = (next: boolean) => {
    setOpen(next)
    if (next) {
      setSearch('')
      setSelected(new Set())
      discover.mutate()
    }
  }

  const items = discover.data ?? []
  const needle = search.trim().toLocaleLowerCase()
  const filtered = needle
    ? items.filter(
        (item) =>
          item.id.toLocaleLowerCase().includes(needle) ||
          item.name.toLocaleLowerCase().includes(needle),
      )
    : items

  const toggle = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev)
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
  }

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger
        render={
          <Button
            type='button'
            variant='outline'
            size='sm'
            disabled={disabled}
            className='h-7 gap-1 px-2.5 text-[11px]'
          />
        }
      >
        <Download className='size-3' />
        {t('settings.providers.discoverModels')}
      </PopoverTrigger>
      <PopoverContent align='end' sideOffset={4} className='w-80 gap-2 p-2.5'>
        <div className='flex items-center gap-1.5'>
          <Input
            value={search}
            aria-label={t('settings.providers.discoverSearch')}
            placeholder={t('settings.providers.discoverSearch')}
            className='h-7 min-w-0 flex-1 text-[11px]'
            onChange={(event) => setSearch(event.currentTarget.value)}
          />
          <Button
            type='button'
            variant='ghost'
            size='icon-sm'
            aria-label={t('settings.providers.discoverModels')}
            disabled={discover.isPending}
            className='size-7 shrink-0'
            onClick={() => discover.mutate()}
          >
            <RefreshCw className={discover.isPending ? 'size-3 animate-spin' : 'size-3'} />
          </Button>
        </div>

        {discover.isPending ? (
          <div className='flex items-center justify-center gap-2 py-6 text-[11px] text-muted-foreground'>
            <LoaderCircle className='size-3.5 animate-spin' />
            {t('settings.providers.discoverLoading')}
          </div>
        ) : discover.isError ? (
          <div className='grid gap-1 rounded-md bg-destructive/10 p-2.5 text-[11px] text-destructive'>
            <span className='font-medium'>{t('settings.providers.discoverError')}</span>
            <span className='text-[10px] break-words'>
              {discover.error instanceof Error ? discover.error.message : String(discover.error)}
            </span>
          </div>
        ) : filtered.length === 0 ? (
          <p className='py-6 text-center text-[11px] text-muted-foreground'>
            {t('settings.providers.discoverEmpty')}
          </p>
        ) : (
          <ScrollArea className='max-h-56'>
            <div className='grid gap-0.5 pr-2'>
              {filtered.map((item) => {
                const alreadyAdded = existingIds.has(item.id)
                const checked = alreadyAdded || selected.has(item.id)
                return (
                  <label
                    key={item.id}
                    className='flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-[11px] hover:bg-muted/60 has-[:disabled]:opacity-60'
                  >
                    <Checkbox
                      checked={checked}
                      disabled={alreadyAdded}
                      onCheckedChange={() => !alreadyAdded && toggle(item.id)}
                    />
                    <div className='min-w-0 flex-1'>
                      <div className='truncate font-medium'>{item.name || item.id}</div>
                      <div className='truncate font-mono text-[10px] text-muted-foreground'>
                        {item.id}
                      </div>
                    </div>
                  </label>
                )
              })}
            </div>
          </ScrollArea>
        )}

        <div className='flex justify-end border-t border-border/60 pt-2'>
          <Button
            type='button'
            size='sm'
            disabled={selected.size === 0}
            className='h-7 text-[11px]'
            onClick={() => {
              onAdd(items.filter((item) => selected.has(item.id)))
              setOpen(false)
            }}
          >
            {t('settings.providers.addSelectedModels', { count: selected.size })}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  )
}

function ProfileRow({
  profile,
  endpointDraft,
  onUpdate,
  onDelete,
}: {
  profile: ModelProfile
  endpointDraft: EndpointDraft
  onUpdate: (patch: Partial<ModelProfile>) => void
  onDelete: () => void
}) {
  const { t } = useTranslation()
  const [capsOpen, setCapsOpen] = useState(false)
  const [pingResult, setPingResult] = useState<PingResult | null>(null)
  const [pingError, setPingError] = useState<string | null>(null)

  const ping = useMutation({
    mutationFn: () => commands.pingModel(endpointDraft, toProfileDraft(profile)),
    onMutate: () => {
      setPingResult(null)
      setPingError(null)
    },
    onSuccess: (result) => setPingResult(result),
    onError: (error) => setPingError(error instanceof Error ? error.message : String(error)),
  })

  const triChoices: Record<TriState, string> = {
    inherit: t('settings.providers.triState.inherit'),
    enabled: t('settings.providers.triState.enabled'),
    disabled: t('settings.providers.triState.disabled'),
  }
  const outputChoices = {
    inherit: t('settings.providers.inherit'),
    auto: outputModeLabel('auto', t),
    native: outputModeLabel('native', t),
    'json-object': outputModeLabel('json-object', t),
    prompted: outputModeLabel('prompted', t),
  }

  const profileModel = profile.model ?? ''
  const profileName = profile.name ?? ''
  const profileEnabled = profile.enabled ?? true

  return (
    <div className='rounded-lg border border-border/70 bg-background/60 p-2.5'>
      <div className='flex flex-wrap items-center gap-2'>
        <Switch
          size='sm'
          aria-label={profileName || profileModel || t('settings.providers.modelId')}
          checked={profileEnabled}
          onCheckedChange={(enabled) => onUpdate({ enabled })}
        />
        <Input
          value={profileModel}
          aria-label={t('settings.providers.modelId')}
          placeholder={t('settings.providers.modelIdPlaceholder')}
          className='h-7 min-w-36 flex-1 font-mono text-[11px]'
          onChange={(event) => onUpdate({ model: event.currentTarget.value })}
        />
        <Input
          value={profileName}
          aria-label={t('settings.providers.displayName')}
          placeholder={t('settings.providers.displayName')}
          className='h-7 min-w-28 flex-1 text-[11px]'
          onChange={(event) => onUpdate({ name: event.currentTarget.value })}
        />
        <Button
          type='button'
          variant='outline'
          size='sm'
          disabled={
            !profileModel.trim() || !isValidBaseUrl(endpointDraft.base_url) || ping.isPending
          }
          className='h-7 shrink-0 gap-1 px-2 text-[10px]'
          onClick={() => ping.mutate()}
        >
          {ping.isPending ? (
            <LoaderCircle className='size-3 animate-spin' />
          ) : (
            <Activity className='size-3' />
          )}
          {ping.isPending ? t('settings.providers.pinging') : t('settings.providers.ping')}
        </Button>
        <Button
          type='button'
          variant='ghost'
          size='icon-sm'
          aria-label={t('settings.providers.capabilityOverrides')}
          aria-expanded={capsOpen}
          className='size-7 shrink-0 text-muted-foreground'
          onClick={() => setCapsOpen((open) => !open)}
        >
          <SlidersHorizontal className='size-3' />
        </Button>
        <Button
          type='button'
          variant='ghost'
          size='icon-sm'
          aria-label={t('settings.providers.deleteModel')}
          className='size-7 shrink-0 text-muted-foreground hover:bg-destructive/10 hover:text-destructive'
          onClick={onDelete}
        >
          <Trash2 className='size-3' />
        </Button>
      </div>

      {pingResult && (
        <div className='mt-1.5 flex items-center gap-2 text-[10px]'>
          <Badge
            variant='secondary'
            className='px-1.5 py-0 text-[9px] text-emerald-700 dark:text-emerald-300'
          >
            {t('settings.providers.pingOk', { ms: pingResult.latency_ms })}
          </Badge>
          {pingResult.reply && (
            <span className='truncate text-muted-foreground'>{pingResult.reply}</span>
          )}
        </div>
      )}
      {pingError && <p className='mt-1.5 text-[10px] break-words text-destructive'>{pingError}</p>}

      {capsOpen && (
        <div className='mt-2.5 grid grid-cols-2 gap-2.5 border-t border-border/60 pt-2.5 sm:grid-cols-3'>
          <NumberField
            label={t('settings.providers.contextWindow')}
            value={profile.context_window ?? null}
            min={1}
            max={2 ** 32 - 1}
            step={1}
            integer
            placeholder={t('settings.providers.inherit')}
            onChange={(context_window) => onUpdate({ context_window })}
          />
          <NumberField
            label={t('settings.providers.maxOutputTokens')}
            value={profile.max_output_tokens ?? null}
            min={1}
            max={2 ** 32 - 1}
            step={1}
            integer
            placeholder={t('model.default')}
            onChange={(max_output_tokens) => onUpdate({ max_output_tokens })}
          />
          <div className='grid gap-1 text-[10px] text-muted-foreground'>
            <span>{t('settings.providers.outputMode')}</span>
            <Choice
              value={profile.output_mode ?? 'inherit'}
              choices={outputChoices}
              label={t('settings.providers.outputMode')}
              onChange={(mode) =>
                onUpdate({
                  output_mode: mode === 'inherit' ? null : (mode as StructuredOutputMode),
                })
              }
            />
          </div>
          <div className='grid gap-1 text-[10px] text-muted-foreground'>
            <span>{t('settings.providers.images')}</span>
            <Choice
              value={toTriState(profile.images)}
              choices={triChoices}
              label={t('settings.providers.images')}
              onChange={(state) => onUpdate({ images: fromTriState(state) })}
            />
          </div>
          <div className='grid gap-1 text-[10px] text-muted-foreground'>
            <span>{t('settings.providers.tools')}</span>
            <Choice
              value={toTriState(profile.tools)}
              choices={triChoices}
              label={t('settings.providers.tools')}
              onChange={(state) => onUpdate({ tools: fromTriState(state) })}
            />
          </div>
        </div>
      )}
    </div>
  )
}
