'use client'

import { useMutation } from '@tanstack/react-query'
import { Plus, Save, Sparkles, Trash2, Wand2 } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'

import { Choice } from '@/components/controls/Choice'
import {
  useProject,
  useProjectTranslationProfile,
  useSaveProjectTranslationProfile,
} from '@/lib/queries'
import { languageName } from '@/lib/translation'
import {
  commands,
  type ChinesePunctuationConfig,
  type GlossaryCandidate,
  type GlossaryCategory,
  type GlossaryEntry,
  type GlossaryReplacement,
  type HonorificsPolicy,
  type ProjectTranslationProfile,
  type SfxPolicy,
  type TranslationStyle,
} from '@koharu/ipc/protocol'
import { Button } from '@koharu/ui/components/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@koharu/ui/components/dialog'
import { Input } from '@koharu/ui/components/input'
import { ScrollArea } from '@koharu/ui/components/scroll-area'
import { Switch } from '@koharu/ui/components/switch'
import { Textarea } from '@koharu/ui/components/textarea'
import { toast } from '@koharu/ui/components/toast'
import { cn } from '@koharu/ui/lib/utils'

interface NormalizedPunctuation {
  enabled: boolean
  strip_trailing_period: boolean
  normalize_ellipsis: boolean
  corner_quotes: boolean
  fullwidth_punctuation: boolean
}

interface NormalizedEntry {
  id: string
  language?: string | null
  source: string
  target: string
  category: GlossaryCategory
  note: string
  aliases: string[]
}

interface NormalizedProfile {
  style: TranslationStyle
  honorifics: HonorificsPolicy
  sfx: SfxPolicy
  instructions: string
  punctuation: NormalizedPunctuation
  glossary: NormalizedEntry[]
}

const defaultPunctuation: NormalizedPunctuation = {
  enabled: true,
  strip_trailing_period: true,
  normalize_ellipsis: true,
  corner_quotes: false,
  fullwidth_punctuation: true,
}

function emptyProfile(): NormalizedProfile {
  return {
    style: 'default',
    honorifics: 'auto',
    sfx: 'translate',
    instructions: '',
    punctuation: { ...defaultPunctuation },
    glossary: [],
  }
}

function makeEntryId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID()
  }
  return `term-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
}

function normalizePunctuation(raw?: ChinesePunctuationConfig | null): NormalizedPunctuation {
  return {
    enabled: raw?.enabled ?? defaultPunctuation.enabled,
    strip_trailing_period: raw?.strip_trailing_period ?? defaultPunctuation.strip_trailing_period,
    normalize_ellipsis: raw?.normalize_ellipsis ?? defaultPunctuation.normalize_ellipsis,
    corner_quotes: raw?.corner_quotes ?? defaultPunctuation.corner_quotes,
    fullwidth_punctuation: raw?.fullwidth_punctuation ?? defaultPunctuation.fullwidth_punctuation,
  }
}

function normalizeEntry(raw: GlossaryEntry, index: number): NormalizedEntry {
  return {
    id: raw.id && raw.id.length > 0 ? raw.id : `term-${index}`,
    language: raw.language,
    source: raw.source ?? '',
    target: raw.target ?? '',
    category: raw.category ?? 'other',
    note: raw.note ?? '',
    aliases: Array.isArray(raw.aliases) ? raw.aliases.filter((a) => typeof a === 'string') : [],
  }
}

function normalizeProfile(raw?: ProjectTranslationProfile | null): NormalizedProfile {
  if (!raw) return emptyProfile()
  return {
    style: raw.style ?? 'default',
    honorifics: raw.honorifics ?? 'auto',
    sfx: raw.sfx ?? 'translate',
    instructions: raw.instructions ?? '',
    punctuation: normalizePunctuation(raw.punctuation),
    glossary: Array.isArray(raw.glossary) ? raw.glossary.map(normalizeEntry) : [],
  }
}

function parseAliases(input: string): string[] {
  return input
    .split(/[,，]/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0)
}

function reasonKey(reason: string): 'honorific' | 'self_introduction' | 'self_introduction_part' {
  if (reason === 'self_introduction') return 'self_introduction'
  if (reason === 'self_introduction_part') return 'self_introduction_part'
  return 'honorific'
}

/** Per-project glossary, candidate discovery, translation rules, and Chinese punctuation
 * normalization panel inside the right sidebar. */
export function GlossaryPanel() {
  const { t, i18n } = useTranslation()
  const project = useProject().data
  const projectName = project?.name ?? null
  const activePage = project?.page ?? null
  const hasPages = (project?.pages.length ?? 0) > 0

  const profileQuery = useProjectTranslationProfile(projectName)
  const saveMutation = useSaveProjectTranslationProfile(projectName)

  const [section, setSection] = useState<'terms' | 'rules'>('terms')
  const [draft, setDraft] = useState<NormalizedProfile>(emptyProfile)
  const [dirty, setDirty] = useState(false)
  const [candidates, setCandidates] = useState<GlossaryCandidate[]>([])
  const [searchedCandidates, setSearchedCandidates] = useState(false)
  const [previewOpen, setPreviewOpen] = useState(false)
  const [previewItems, setPreviewItems] = useState<GlossaryReplacement[]>([])
  const syncedProject = useRef<string | null>(null)
  const knownIds = useRef<string[]>([])

  useEffect(() => {
    if (syncedProject.current !== projectName || !dirty) {
      knownIds.current = profileQuery.data?.glossary?.map((entry) => entry.id ?? '') ?? []
    }
    if (syncedProject.current !== projectName) {
      syncedProject.current = projectName
      setDraft(normalizeProfile(profileQuery.data))
      setDirty(false)
      setCandidates([])
      setSearchedCandidates(false)
      setPreviewOpen(false)
      setPreviewItems([])
      return
    }
    if (!dirty && profileQuery.data) {
      setDraft(normalizeProfile(profileQuery.data))
    }
  }, [projectName, profileQuery.data, dirty])

  const updateDraft = (updater: (prev: NormalizedProfile) => NormalizedProfile) => {
    setDraft((prev) => updater(prev))
    setDirty(true)
  }

  const saveDraft = async (next: NormalizedProfile = draft) => {
    const saved = await saveMutation.mutateAsync({ profile: next, knownIds: knownIds.current })
    setDraft(normalizeProfile(saved))
    setDirty(false)
    return saved
  }

  const handleSave = () => {
    void saveDraft().then(() => {
      toast.add({ type: 'success', title: t('glossary.saved') })
    })
  }

  const discoverMutation = useMutation({
    mutationFn: () => commands.discoverGlossaryCandidates(),
    onSuccess: (found) => {
      if (syncedProject.current !== projectName) return
      setCandidates(found)
      setSearchedCandidates(true)
    },
  })

  const previewMutation = useMutation({
    mutationFn: (entries: GlossaryEntry[]) => commands.previewGlossaryApply(entries),
    onSuccess: (items) => {
      setPreviewItems(items)
      setPreviewOpen(true)
    },
  })

  const applyMutation = useMutation({
    mutationFn: (entries: GlossaryEntry[]) => commands.applyGlossary(entries),
    onSuccess: (count) => {
      setPreviewOpen(false)
      toast.add({ type: 'success', title: t('glossary.preview.applied', { count }) })
    },
  })

  const normalizeMutation = useMutation({
    mutationFn: async (page: string | null) => {
      if (dirty) {
        await saveDraft(draft)
      }
      return commands.normalizeChinesePunctuation(page)
    },
    onSuccess: (count) => {
      toast.add({
        type: count > 0 ? 'success' : 'info',
        title:
          count > 0
            ? t('glossary.punctuation.normalized', { count })
            : t('glossary.punctuation.noneChanged'),
      })
    },
  })

  const addEntry = (source = '') => {
    updateDraft((prev) => ({
      ...prev,
      glossary: [
        {
          id: makeEntryId(),
          source,
          target: '',
          category: 'other',
          note: '',
          aliases: [],
        },
        ...prev.glossary,
      ],
    }))
  }

  const updateEntry = (id: string, patch: Partial<NormalizedEntry>) => {
    updateDraft((prev) => ({
      ...prev,
      glossary: prev.glossary.map((entry) => (entry.id === id ? { ...entry, ...patch } : entry)),
    }))
  }

  const removeEntry = (id: string) => {
    updateDraft((prev) => ({
      ...prev,
      glossary: prev.glossary.filter((entry) => entry.id !== id),
    }))
  }

  const adoptCandidate = (candidate: GlossaryCandidate) => {
    const suggestion = candidate.suggestion
    if (suggestion) {
      const proposed = normalizeEntry(suggestion, draft.glossary.length)
      const current = draft.glossary.find(
        (item) =>
          item.source.trim() === candidate.source &&
          (!item.language || item.language === proposed.language),
      )
      if (!current) {
        updateDraft((prev) => ({ ...prev, glossary: [proposed, ...prev.glossary] }))
      } else if (!current.target.trim()) {
        updateEntry(current.id, {
          target: proposed.target,
          language: proposed.language,
          category: current.category === 'other' ? proposed.category : current.category,
        })
      }
    } else if (!draft.glossary.some((item) => item.source.trim() === candidate.source)) {
      addEntry(candidate.source)
    }
    setCandidates((prev) => prev.filter((item) => item.source !== candidate.source))
  }

  const categoryChoices: Record<GlossaryCategory, string> = {
    character: t('glossary.categories.character'),
    organization: t('glossary.categories.organization'),
    place: t('glossary.categories.place'),
    'item-skill': t('glossary.categories.item-skill'),
    term: t('glossary.categories.term'),
    other: t('glossary.categories.other'),
  }

  const styleChoices: Record<TranslationStyle, string> = {
    default: t('glossary.rules.styles.default'),
    natural: t('glossary.rules.styles.natural'),
    faithful: t('glossary.rules.styles.faithful'),
    'light-novel': t('glossary.rules.styles.light-novel'),
  }

  const honorificsChoices: Record<HonorificsPolicy, string> = {
    auto: t('glossary.rules.honorificsOptions.auto'),
    keep: t('glossary.rules.honorificsOptions.keep'),
    localize: t('glossary.rules.honorificsOptions.localize'),
  }

  const sfxChoices: Record<SfxPolicy, string> = {
    translate: t('glossary.rules.sfxOptions.translate'),
    'keep-original': t('glossary.rules.sfxOptions.keep-original'),
    annotate: t('glossary.rules.sfxOptions.annotate'),
  }

  if (!projectName) {
    return (
      <p className='px-4 py-8 text-center text-[10px] leading-4 text-muted-foreground'>
        {t('inspector.selectPage')}
      </p>
    )
  }

  if (profileQuery.isLoading && !profileQuery.data) {
    return (
      <p className='px-4 py-8 text-center text-[10px] leading-4 text-muted-foreground'>
        {t('common.loading')}
      </p>
    )
  }

  return (
    <div className='flex min-h-0 flex-1 flex-col'>
      <div className='flex shrink-0 items-center justify-between gap-1.5 border-b border-border/80 px-2 py-1.5'>
        <div
          role='tablist'
          aria-label={t('glossary.title')}
          className='inline-flex rounded-md bg-muted/70 p-0.5'
        >
          {(['terms', 'rules'] as const).map((tab) => (
            <button
              key={tab}
              type='button'
              role='tab'
              aria-selected={section === tab}
              className={cn(
                'rounded px-2 py-0.5 text-[10px] font-medium transition-colors',
                section === tab
                  ? 'bg-background text-foreground shadow-xs'
                  : 'text-muted-foreground hover:text-foreground',
              )}
              onClick={() => setSection(tab)}
            >
              {t(`glossary.tabs.${tab}`)}
            </button>
          ))}
        </div>
        <Button
          type='button'
          variant={dirty ? 'default' : 'outline'}
          size='xs'
          className='h-6 gap-1 px-2 text-[10px]'
          disabled={saveMutation.isPending}
          onClick={handleSave}
        >
          <Save className='size-3' />
          {saveMutation.isPending ? t('glossary.saving') : t('glossary.save')}
        </Button>
      </div>

      {section === 'terms' ? (
        <>
          <div className='flex shrink-0 flex-wrap items-center gap-1 border-b border-border/60 px-2 py-1.5'>
            <Button
              type='button'
              variant='outline'
              size='xs'
              className='h-6 gap-1 px-1.5 text-[10px]'
              onClick={() => addEntry()}
            >
              <Plus className='size-3' />
              {t('glossary.addTerm')}
            </Button>
            <Button
              type='button'
              variant='outline'
              size='xs'
              className='h-6 gap-1 px-1.5 text-[10px]'
              disabled={discoverMutation.isPending}
              onClick={() => discoverMutation.mutate()}
            >
              <Sparkles className='size-3' />
              {discoverMutation.isPending ? t('glossary.discovering') : t('glossary.discover')}
            </Button>
            <Button
              type='button'
              variant='outline'
              size='xs'
              className='h-6 gap-1 px-1.5 text-[10px]'
              disabled={draft.glossary.length === 0 || previewMutation.isPending}
              onClick={() => previewMutation.mutate(draft.glossary)}
            >
              <Wand2 className='size-3' />
              {t('glossary.apply')}
            </Button>
          </div>

          <ScrollArea className='min-h-0 flex-1' viewportClassName='p-2'>
            <div className='grid gap-2'>
              {candidates.length > 0 ? (
                <section className='grid gap-1.5 rounded-md border border-primary/25 bg-primary/5 p-1.5'>
                  <div className='text-[10px] font-semibold text-primary'>
                    {t('glossary.candidatesTitle', { count: candidates.length })}
                  </div>
                  <div className='grid gap-1'>
                    {candidates.map((candidate) => (
                      <div
                        key={candidate.source}
                        className='grid gap-1 rounded bg-background/90 p-1.5 ring-1 ring-border/70'
                      >
                        <div className='flex items-center justify-between gap-1'>
                          <div className='flex min-w-0 items-center gap-1'>
                            <span className='truncate text-[11px] font-medium'>
                              {candidate.source}
                            </span>
                            <span className='shrink-0 rounded bg-muted px-1 py-px text-[9px] text-muted-foreground'>
                              {candidate.suggestion
                                ? categoryChoices[candidate.suggestion.category ?? 'other']
                                : t(`glossary.reasons.${reasonKey(candidate.reason)}`)}
                            </span>
                          </div>
                          <Button
                            type='button'
                            variant='secondary'
                            size='xs'
                            className='h-5 shrink-0 px-1.5 text-[10px]'
                            onClick={() => adoptCandidate(candidate)}
                          >
                            {t('glossary.adopt')}
                          </Button>
                        </div>
                        {candidate.suggestion?.target && (
                          <p className='text-[11px] font-medium break-words text-primary'>
                            {candidate.suggestion.target}
                          </p>
                        )}
                        {candidate.evidence[0]?.text && (
                          <p className='truncate text-[10px] text-muted-foreground'>
                            {candidate.evidence[0].text}
                          </p>
                        )}
                      </div>
                    ))}
                  </div>
                </section>
              ) : searchedCandidates ? (
                <p className='rounded-md bg-muted/50 px-2 py-1.5 text-[10px] text-muted-foreground'>
                  {t('glossary.noCandidates')}
                </p>
              ) : null}

              {draft.glossary.length === 0 ? (
                <p className='px-2 py-6 text-center text-[10px] leading-4 text-muted-foreground'>
                  {t('glossary.empty')}
                </p>
              ) : (
                draft.glossary.map((entry) => (
                  <div
                    key={entry.id}
                    className='grid gap-1.5 rounded-md border border-border/80 bg-background/70 p-1.5'
                  >
                    {entry.language && (
                      <span className='text-[10px] text-muted-foreground'>
                        {languageName(entry.language, i18n.language)}
                      </span>
                    )}
                    <div className='grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-center gap-1'>
                      <Input
                        value={entry.source}
                        aria-label={t('glossary.source')}
                        placeholder={t('glossary.source')}
                        className='h-6 px-1.5 text-[11px]'
                        onChange={(event) => updateEntry(entry.id, { source: event.target.value })}
                      />
                      <Input
                        value={entry.target}
                        aria-label={t('glossary.target')}
                        placeholder={t('glossary.target')}
                        className='h-6 px-1.5 text-[11px]'
                        onChange={(event) => updateEntry(entry.id, { target: event.target.value })}
                      />
                      <Button
                        type='button'
                        variant='ghost'
                        size='icon-xs'
                        aria-label={t('glossary.deleteTerm')}
                        className='size-6 text-muted-foreground hover:text-destructive'
                        onClick={() => removeEntry(entry.id)}
                      >
                        <Trash2 className='size-3' />
                      </Button>
                    </div>
                    <Choice<GlossaryCategory>
                      value={entry.category}
                      choices={categoryChoices}
                      label={t('glossary.category')}
                      size='sm'
                      className='h-6 w-full justify-between text-[10px]'
                      onChange={(category) => updateEntry(entry.id, { category })}
                    />
                    <Input
                      value={entry.aliases.join(', ')}
                      aria-label={t('glossary.aliases')}
                      placeholder={t('glossary.aliases')}
                      className='h-6 px-1.5 text-[10px]'
                      onChange={(event) =>
                        updateEntry(entry.id, { aliases: parseAliases(event.target.value) })
                      }
                    />
                    <Input
                      value={entry.note}
                      aria-label={t('glossary.note')}
                      placeholder={t('glossary.note')}
                      className='h-6 px-1.5 text-[10px]'
                      onChange={(event) => updateEntry(entry.id, { note: event.target.value })}
                    />
                  </div>
                ))
              )}
            </div>
          </ScrollArea>
        </>
      ) : (
        <ScrollArea className='min-h-0 flex-1' viewportClassName='p-2'>
          <div className='grid gap-3'>
            <section className='grid gap-2'>
              <div className='grid gap-1'>
                <span className='text-[10px] font-medium text-muted-foreground'>
                  {t('glossary.rules.style')}
                </span>
                <Choice<TranslationStyle>
                  value={draft.style}
                  choices={styleChoices}
                  label={t('glossary.rules.style')}
                  className='h-7 w-full text-[11px]'
                  onChange={(style) => updateDraft((prev) => ({ ...prev, style }))}
                />
              </div>
              <div className='grid gap-1'>
                <span className='text-[10px] font-medium text-muted-foreground'>
                  {t('glossary.rules.honorifics')}
                </span>
                <Choice<HonorificsPolicy>
                  value={draft.honorifics}
                  choices={honorificsChoices}
                  label={t('glossary.rules.honorifics')}
                  className='h-7 w-full text-[11px]'
                  onChange={(honorifics) => updateDraft((prev) => ({ ...prev, honorifics }))}
                />
              </div>
              <div className='grid gap-1'>
                <span className='text-[10px] font-medium text-muted-foreground'>
                  {t('glossary.rules.sfx')}
                </span>
                <Choice<SfxPolicy>
                  value={draft.sfx}
                  choices={sfxChoices}
                  label={t('glossary.rules.sfx')}
                  className='h-7 w-full text-[11px]'
                  onChange={(sfx) => updateDraft((prev) => ({ ...prev, sfx }))}
                />
              </div>
              <div className='grid gap-1'>
                <label
                  htmlFor='glossary-project-instructions'
                  className='text-[10px] font-medium text-muted-foreground'
                >
                  {t('glossary.rules.instructions')}
                </label>
                <Textarea
                  id='glossary-project-instructions'
                  value={draft.instructions}
                  placeholder={t('glossary.rules.instructionsPlaceholder')}
                  className='min-h-20 resize-y text-[11px]'
                  onChange={(event) =>
                    updateDraft((prev) => ({ ...prev, instructions: event.target.value }))
                  }
                />
              </div>
            </section>

            <section className='grid gap-2 border-t border-border/80 pt-3'>
              <h3 className='text-[11px] font-semibold'>{t('glossary.punctuation.title')}</h3>
              <label className='flex items-center justify-between gap-2 text-[11px]'>
                <span>{t('glossary.punctuation.enabled')}</span>
                <Switch
                  size='sm'
                  aria-label={t('glossary.punctuation.enabled')}
                  checked={draft.punctuation.enabled}
                  onCheckedChange={(enabled) =>
                    updateDraft((prev) => ({
                      ...prev,
                      punctuation: { ...prev.punctuation, enabled },
                    }))
                  }
                />
              </label>
              <label className='flex items-center justify-between gap-2 text-[10px] text-muted-foreground'>
                <span>{t('glossary.punctuation.stripTrailingPeriod')}</span>
                <Switch
                  size='sm'
                  aria-label={t('glossary.punctuation.stripTrailingPeriod')}
                  checked={draft.punctuation.strip_trailing_period}
                  disabled={!draft.punctuation.enabled}
                  onCheckedChange={(strip_trailing_period) =>
                    updateDraft((prev) => ({
                      ...prev,
                      punctuation: { ...prev.punctuation, strip_trailing_period },
                    }))
                  }
                />
              </label>
              <label className='flex items-center justify-between gap-2 text-[10px] text-muted-foreground'>
                <span>{t('glossary.punctuation.normalizeEllipsis')}</span>
                <Switch
                  size='sm'
                  aria-label={t('glossary.punctuation.normalizeEllipsis')}
                  checked={draft.punctuation.normalize_ellipsis}
                  disabled={!draft.punctuation.enabled}
                  onCheckedChange={(normalize_ellipsis) =>
                    updateDraft((prev) => ({
                      ...prev,
                      punctuation: { ...prev.punctuation, normalize_ellipsis },
                    }))
                  }
                />
              </label>
              <label className='flex items-center justify-between gap-2 text-[10px] text-muted-foreground'>
                <span>{t('glossary.punctuation.cornerQuotes')}</span>
                <Switch
                  size='sm'
                  aria-label={t('glossary.punctuation.cornerQuotes')}
                  checked={draft.punctuation.corner_quotes}
                  disabled={!draft.punctuation.enabled}
                  onCheckedChange={(corner_quotes) =>
                    updateDraft((prev) => ({
                      ...prev,
                      punctuation: { ...prev.punctuation, corner_quotes },
                    }))
                  }
                />
              </label>
              <label className='flex items-center justify-between gap-2 text-[10px] text-muted-foreground'>
                <span>{t('glossary.punctuation.fullwidthPunctuation')}</span>
                <Switch
                  size='sm'
                  aria-label={t('glossary.punctuation.fullwidthPunctuation')}
                  checked={draft.punctuation.fullwidth_punctuation}
                  disabled={!draft.punctuation.enabled}
                  onCheckedChange={(fullwidth_punctuation) =>
                    updateDraft((prev) => ({
                      ...prev,
                      punctuation: { ...prev.punctuation, fullwidth_punctuation },
                    }))
                  }
                />
              </label>
              <div className='grid gap-1 pt-1'>
                <Button
                  type='button'
                  variant='outline'
                  size='xs'
                  className='h-7 justify-center text-[10px]'
                  disabled={
                    !activePage || !draft.punctuation.enabled || normalizeMutation.isPending
                  }
                  onClick={() => activePage && normalizeMutation.mutate(activePage)}
                >
                  {t('glossary.punctuation.normalizePage')}
                </Button>
                <Button
                  type='button'
                  variant='outline'
                  size='xs'
                  className='h-7 justify-center text-[10px]'
                  disabled={!hasPages || !draft.punctuation.enabled || normalizeMutation.isPending}
                  onClick={() => normalizeMutation.mutate(null)}
                >
                  {t('glossary.punctuation.normalizeAll')}
                </Button>
              </div>
            </section>
          </div>
        </ScrollArea>
      )}

      <Dialog open={previewOpen} onOpenChange={setPreviewOpen}>
        <DialogContent className='sm:max-w-lg'>
          <DialogHeader>
            <DialogTitle>{t('glossary.preview.title')}</DialogTitle>
            <DialogDescription>{t('glossary.preview.description')}</DialogDescription>
          </DialogHeader>
          <ScrollArea
            className='max-h-72 rounded-md border border-border/80'
            viewportClassName='p-2'
          >
            {previewItems.length === 0 ? (
              <p className='py-6 text-center text-xs text-muted-foreground'>
                {t('glossary.preview.empty')}
              </p>
            ) : (
              <div className='grid gap-2'>
                {previewItems.map((item) => (
                  <div key={item.layer} className='grid gap-0.5 rounded bg-muted/40 p-2 text-xs'>
                    <div className='text-[10px] font-medium text-muted-foreground'>
                      {t('glossary.preview.pageLabel', { number: item.page_index + 1 })}
                    </div>
                    <div className='break-words text-muted-foreground line-through'>
                      {item.before}
                    </div>
                    <div className='font-medium break-words text-foreground'>{item.after}</div>
                  </div>
                ))}
              </div>
            )}
          </ScrollArea>
          <DialogFooter>
            <Button type='button' variant='outline' onClick={() => setPreviewOpen(false)}>
              {t('common.cancel')}
            </Button>
            <Button
              type='button'
              disabled={previewItems.length === 0 || applyMutation.isPending}
              onClick={() => applyMutation.mutate(draft.glossary)}
            >
              {applyMutation.isPending
                ? t('glossary.applying')
                : t('glossary.preview.confirm', { count: previewItems.length })}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  )
}
