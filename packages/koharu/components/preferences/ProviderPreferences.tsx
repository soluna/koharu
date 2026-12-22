'use client'

import { useMutation, useQuery } from '@tanstack/react-query'
import { openUrl } from '@tauri-apps/plugin-opener'
import { ChevronDown, ChevronRight, Plus } from 'lucide-react'
import { useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Downloads } from '@/components/controls/Downloads'
import { EndpointCard } from '@/components/preferences/EndpointCard'
import {
  PreferencePage,
  PreferenceRow,
  PreferenceSection,
} from '@/components/preferences/PreferenceFields'
import { createEndpointFromPreset } from '@/lib/models'
import {
  endpointCredentialsKey,
  localModelsKey,
  modelsKey,
  presetsKey,
  refresh,
  send,
  subscriptionsKey,
} from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'
import { presetCategoryLabel, vendorName } from '@/lib/vendors'
import {
  Channel,
  commands,
  type ModelEndpoint,
  type ModelProfile,
  type PresetCategory,
  type ProviderPreset,
  type Providers,
  type SignInPrompt,
  type Vendor,
} from '@koharu/ipc/protocol'
import { Badge } from '@koharu/ui/components/badge'
import { Button } from '@koharu/ui/components/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '@koharu/ui/components/dropdown-menu'
import { Switch } from '@koharu/ui/components/switch'

const CATEGORY_ORDER: PresetCategory[] = [
  'international',
  'china-and-relay',
  'local-server',
  'custom',
]

const QUICK_PRESET_IDS = ['openai', 'deepseek', 'opencode-go', 'volcengine', 'custom']

function subscriptionsChanged() {
  return refresh(subscriptionsKey, modelsKey)
}

/** Provider & model configuration: user-configured API endpoints + model profiles,
 * subscription accounts (`chatgpt`, `copilot`, `grok`, `antigravity`), and the single collapsible
 * built-in local models card. */
export function ProviderPreferences({
  value,
  onChange,
  onFlush,
}: {
  value: Providers
  onChange: (value: Providers) => void
  onFlush?: () => void
}) {
  const { t } = useTranslation()
  const valueRef = useRef(value)
  valueRef.current = value
  const [newlyAddedIds, setNewlyAddedIds] = useState<Set<string>>(() => new Set())
  const [localOpen, setLocalOpen] = useState(false)

  const presetsQuery = useQuery({
    queryKey: presetsKey,
    queryFn: () => commands.listProviderPresets(),
  })
  // Asked again each time this opens, as a vendor's own program is signed in to outside Koharu.
  const subscriptionsQuery = useQuery({
    queryKey: subscriptionsKey,
    queryFn: () => commands.listSubscriptions(),
    staleTime: 0,
  })
  const credentialsQuery = useQuery({
    queryKey: endpointCredentialsKey,
    queryFn: () => commands.listEndpointCredentials(),
  })
  const localModelsQuery = useQuery({
    queryKey: localModelsKey,
    queryFn: () => commands.listLocalModels(),
  })

  const presets = useMemo(() => presetsQuery.data ?? [], [presetsQuery.data])
  const presetMap = useMemo(() => new Map(presets.map((preset) => [preset.id, preset])), [presets])
  const groupedPresets = useMemo(
    () =>
      CATEGORY_ORDER.map((category) => ({
        category,
        items: presets.filter((preset) => preset.category === category),
      })).filter((group) => group.items.length > 0),
    [presets],
  )
  const quickPresets = useMemo(
    () =>
      QUICK_PRESET_IDS.map((id) => presetMap.get(id)).filter(
        (preset): preset is ProviderPreset => preset !== undefined,
      ),
    [presetMap],
  )

  const addFromPreset = (preset: ProviderPreset) => {
    const current = valueRef.current
    const currentEndpoints = current.endpoints ?? []
    const endpoint = createEndpointFromPreset(
      preset,
      currentEndpoints,
      t('settings.providers.customPreset'),
    )
    const endpointId = endpoint.id ?? ''
    if (endpointId) {
      setNewlyAddedIds((prev) => new Set(prev).add(endpointId))
    }
    const next: Providers = { ...current, endpoints: [...currentEndpoints, endpoint] }
    valueRef.current = next
    onChange(next)
    void refresh(modelsKey)
  }

  const updateEndpoint = (endpointId: string, patch: Partial<ModelEndpoint>) => {
    const current = valueRef.current
    const currentEndpoints = current.endpoints ?? []
    const next: Providers = {
      ...current,
      endpoints: currentEndpoints.map((endpoint) =>
        endpoint.id === endpointId ? { ...endpoint, ...patch } : endpoint,
      ),
    }
    valueRef.current = next
    onChange(next)
    void refresh(modelsKey)
  }

  const deleteEndpoint = (endpointId: string) => {
    const current = valueRef.current
    const currentEndpoints = current.endpoints ?? []
    const currentProfiles = current.profiles ?? []
    const next: Providers = {
      ...current,
      endpoints: currentEndpoints.filter((endpoint) => endpoint.id !== endpointId),
      profiles: currentProfiles.filter((profile) => profile.endpoint_id !== endpointId),
    }
    valueRef.current = next
    onChange(next)
    onFlush?.()
    void refresh(endpointCredentialsKey, modelsKey)
  }

  const addProfiles = (additions: ModelProfile[]) => {
    const current = valueRef.current
    const currentProfiles = current.profiles ?? []
    const next: Providers = { ...current, profiles: [...currentProfiles, ...additions] }
    valueRef.current = next
    onChange(next)
    void refresh(modelsKey)
  }

  const updateProfile = (profileId: string, patch: Partial<ModelProfile>) => {
    const current = valueRef.current
    const currentProfiles = current.profiles ?? []
    const next: Providers = {
      ...current,
      profiles: currentProfiles.map((profile) =>
        profile.id === profileId ? { ...profile, ...patch } : profile,
      ),
    }
    valueRef.current = next
    onChange(next)
    void refresh(modelsKey)
  }

  const deleteProfile = (profileId: string) => {
    const current = valueRef.current
    const currentProfiles = current.profiles ?? []
    const next: Providers = {
      ...current,
      profiles: currentProfiles.filter((profile) => profile.id !== profileId),
    }
    valueRef.current = next
    onChange(next)
    void refresh(modelsKey)
  }

  const endpoints = value.endpoints ?? []
  const profiles = value.profiles ?? []
  const credentials = credentialsQuery.data ?? {}
  const localModels = localModelsQuery.data ?? []

  return (
    <PreferencePage
      title={t('settings.providers.title')}
      description={t('settings.providers.description')}
    >
      {/* Section 1: API Endpoints & Models */}
      <section className='grid gap-3'>
        <div className='flex flex-wrap items-start justify-between gap-3'>
          <div>
            <h3 className='text-[12px] font-semibold'>{t('settings.providers.endpoints')}</h3>
            <p className='mt-0.5 text-[11px] leading-4 text-muted-foreground'>
              {t('settings.providers.endpointsDescription')}
            </p>
          </div>
          <DropdownMenu>
            <DropdownMenuTrigger
              render={
                <Button
                  type='button'
                  variant='outline'
                  size='sm'
                  className='h-8 gap-1.5 text-[11px]'
                />
              }
            >
              <Plus className='size-3.5' />
              {t('settings.providers.addEndpoint')}
            </DropdownMenuTrigger>
            <DropdownMenuContent align='end' className='w-56'>
              {groupedPresets.map((group, groupIndex) => (
                <DropdownMenuGroup key={group.category}>
                  {groupIndex > 0 && <DropdownMenuSeparator />}
                  <DropdownMenuLabel className='text-[10px]'>
                    {presetCategoryLabel(group.category, t)}
                  </DropdownMenuLabel>
                  {group.items.map((preset) => (
                    <DropdownMenuItem key={preset.id} onClick={() => addFromPreset(preset)}>
                      <span className='truncate'>
                        {preset.id === 'custom'
                          ? t('settings.providers.customPreset')
                          : preset.name}
                      </span>
                    </DropdownMenuItem>
                  ))}
                </DropdownMenuGroup>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>

        {endpoints.length === 0 ? (
          <div className='grid gap-3 rounded-xl border border-dashed border-border/80 bg-[var(--surface-panel)] px-6 py-8 text-center'>
            <div className='grid gap-1'>
              <p className='text-[13px] font-medium'>{t('settings.providers.emptyTitle')}</p>
              <p className='text-[11px] text-muted-foreground'>
                {t('settings.providers.emptyDescription')}
              </p>
            </div>
            {quickPresets.length > 0 && (
              <div className='flex flex-wrap justify-center gap-2'>
                {quickPresets.map((preset) => (
                  <Button
                    key={preset.id}
                    type='button'
                    variant='outline'
                    size='sm'
                    className='h-7 gap-1 px-2.5 text-[11px]'
                    onClick={() => addFromPreset(preset)}
                  >
                    <Plus className='size-3' />
                    {preset.id === 'custom' ? t('settings.providers.customPreset') : preset.name}
                  </Button>
                ))}
              </div>
            )}
          </div>
        ) : (
          <div className='grid gap-3'>
            {endpoints.map((endpoint) => {
              const endpointId = endpoint.id ?? ''
              const preset = endpoint.preset ? presetMap.get(endpoint.preset) : undefined
              return (
                <EndpointCard
                  key={endpointId}
                  endpoint={endpoint}
                  profiles={profiles.filter((profile) => profile.endpoint_id === endpointId)}
                  hasKey={Boolean(credentials[endpointId])}
                  requiresApiKey={preset?.requires_api_key ?? false}
                  defaultExpanded={newlyAddedIds.has(endpointId)}
                  onEndpointChange={(patch) => updateEndpoint(endpointId, patch)}
                  onDeleteEndpoint={() => deleteEndpoint(endpointId)}
                  onAddProfiles={addProfiles}
                  onUpdateProfile={updateProfile}
                  onDeleteProfile={deleteProfile}
                />
              )
            })}
          </div>
        )}
      </section>

      {/* Section 2: Subscription Accounts */}
      <PreferenceSection
        title={t('settings.providers.subscriptions')}
        description={t('settings.providers.subscriptionsDescription')}
      >
        {(subscriptionsQuery.data ?? []).map((vendor) => (
          <PreferenceRow key={vendor.name} title={vendorName(vendor.name, t)} align='start'>
            <SignInField vendor={vendor} />
          </PreferenceRow>
        ))}
      </PreferenceSection>

      {/* Section 3: Built-in Local Models (single collapsible card) */}
      <section className='rounded-xl border border-border/80 bg-[var(--surface-panel)]'>
        <div className='flex flex-wrap items-center gap-3 px-5 py-3.5'>
          <button
            type='button'
            aria-expanded={localOpen}
            className='flex min-w-0 flex-1 items-center gap-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/40'
            onClick={() => setLocalOpen((open) => !open)}
          >
            {localOpen ? (
              <ChevronDown className='size-3.5 shrink-0 text-muted-foreground' />
            ) : (
              <ChevronRight className='size-3.5 shrink-0 text-muted-foreground' />
            )}
            <div className='min-w-0 flex-1'>
              <div className='flex items-center gap-2'>
                <span className='truncate text-[12px] font-semibold'>
                  {t('settings.providers.localModels')}
                </span>
                <Badge variant='outline' className='shrink-0 px-1.5 py-0 text-[9px] font-normal'>
                  {t('settings.providers.localModelsCount', { count: localModels.length })}
                </Badge>
              </div>
              <p className='mt-0.5 truncate text-[10px] text-muted-foreground'>
                {t('settings.providers.localModelsDescription')}
              </p>
            </div>
          </button>
          <label className='flex shrink-0 items-center gap-2 text-[11px] text-muted-foreground'>
            <span>{t('settings.providers.showLocalModels')}</span>
            <Switch
              size='sm'
              aria-label={t('settings.providers.showLocalModels')}
              checked={value.show_local_models}
              onCheckedChange={(show_local_models) => {
                const next = { ...valueRef.current, show_local_models }
                valueRef.current = next
                onChange(next)
                void refresh(modelsKey)
              }}
            />
          </label>
        </div>

        {localOpen && (
          <div className='grid gap-1.5 border-t border-border/70 px-5 py-3'>
            {localModels.map((model) => (
              <div
                key={model.reference}
                className='flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border/60 bg-background/50 px-3 py-2 text-[11px]'
              >
                <div className='min-w-0 flex-1'>
                  <div className='truncate font-medium'>{model.name}</div>
                  <div className='truncate font-mono text-[10px] text-muted-foreground'>
                    {model.reference}
                  </div>
                </div>
                <div className='flex shrink-0 items-center gap-1.5'>
                  {model.images && (
                    <Badge variant='outline' className='px-1.5 py-0 text-[9px] font-normal'>
                      {t('settings.providers.images')}
                    </Badge>
                  )}
                  {model.tools && (
                    <Badge variant='outline' className='px-1.5 py-0 text-[9px] font-normal'>
                      {t('settings.providers.tools')}
                    </Badge>
                  )}
                </div>
              </div>
            ))}
            <p className='pt-1 text-[10px] text-muted-foreground'>
              {t('settings.providers.quantizations')}
            </p>
          </div>
        )}
      </section>
    </PreferencePage>
  )
}

/** A vendor's sign-in with the user's plan: a button that signs in, showing the page and the code
 * the sign-in waits on, or signs out. The browser opens on the page unless the sign-in opened it. */
function SignInField({ vendor }: { vendor: Vendor }) {
  const { t } = useTranslation()
  const [prompt, setPrompt] = useState<SignInPrompt | null>(null)
  const name = vendorName(vendor.name, t)
  const signIn = useMutation({
    mutationFn: () => {
      const channel = new Channel<SignInPrompt>()
      channel.onmessage = (asked) => {
        setPrompt(asked)
        if (!asked.opened) void openUrl(asked.url).catch(() => undefined)
      }
      return commands.signIn(vendor.name, channel)
    },
    onSuccess: subscriptionsChanged,
    onSettled: () => setPrompt(null),
  })
  const signOut = useMutation({
    mutationFn: () => commands.signOut(vendor.name),
    onSuccess: subscriptionsChanged,
  })

  return (
    <div className='grid gap-1'>
      <span className='text-[10px] text-muted-foreground'>
        {t('settings.providers.subscription')}
      </span>
      {signIn.isPending ? (
        <SigningIn vendor={vendor} prompt={prompt} />
      ) : (
        <Button
          type='button'
          variant={vendor.connected ? 'destructive' : 'outline'}
          size='sm'
          className='justify-self-start'
          aria-label={
            vendor.connected
              ? t('settings.providers.signOutLabel', { provider: name })
              : t('settings.providers.signInLabel', { provider: name })
          }
          onClick={() => (vendor.connected ? signOut.mutate() : signIn.mutate())}
        >
          {vendor.connected ? t('settings.providers.signOut') : t('settings.providers.signIn')}
        </Button>
      )}
    </div>
  )
}

/** What a sign-in waits on, with a way to stop it: the download of the vendor's own program, which
 * signs the user in, or the user on the page it opened, with the code to enter there. */
function SigningIn({ vendor, prompt }: { vendor: Vendor; prompt: SignInPrompt | null }) {
  const { t } = useTranslation()
  const download = useKoharuStore((state) =>
    Object.values(state.downloads).find(
      ({ name, state }) => state === 'Running' && name.startsWith(vendor.name),
    ),
  )

  return (
    <div className='grid gap-2 rounded-md border bg-muted/40 p-2.5'>
      {prompt?.code && (
        <p className='font-mono text-base font-semibold tracking-[0.18em] select-text'>
          {prompt.code}
        </p>
      )}
      {download ? (
        <Downloads downloads={[download]} />
      ) : (
        <p className='text-[11px] leading-4 text-muted-foreground'>
          {prompt === null
            ? t('settings.providers.signingIn')
            : prompt.code
              ? t('settings.providers.deviceCodeHint')
              : t('settings.providers.browserHint')}
        </p>
      )}
      <div className='flex flex-wrap gap-2'>
        {prompt && (
          <Button
            type='button'
            variant='outline'
            size='sm'
            onClick={() => void openUrl(prompt.url).catch(() => undefined)}
          >
            {t('settings.providers.openPage')}
          </Button>
        )}
        <Button type='button' variant='ghost' size='sm' onClick={() => send(commands.stopSignIn)}>
          {t('common.cancel')}
        </Button>
      </div>
    </div>
  )
}
