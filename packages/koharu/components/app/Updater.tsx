'use client'

import { useIsMutating, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { getVersion } from '@tauri-apps/api/app'
import { openUrl } from '@tauri-apps/plugin-opener'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { CircleCheck, Download, LoaderCircle, RefreshCw } from 'lucide-react'
import { useEffect, useRef } from 'react'
import { Trans, useTranslation } from 'react-i18next'
import { create } from 'zustand'

import { Markdown } from '@/components/controls/Markdown'
import { useConversation } from '@/lib/agent'
import { projectKey, useProject } from '@/lib/queries'
import { useKoharuStore } from '@/lib/store'
import { commands } from '@koharu/ipc/protocol'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogMedia,
  AlertDialogTitle,
} from '@koharu/ui/components/alert-dialog'
import { Button } from '@koharu/ui/components/button'
import { Progress, ProgressValue } from '@koharu/ui/components/progress'
import { ScrollArea } from '@koharu/ui/components/scroll-area'

type UpdateState =
  | { kind: 'checking'; manual: boolean }
  | { kind: 'latest'; version: string }
  | { kind: 'notice' | 'available' | 'ready' | 'installing'; update: Update }
  | { kind: 'downloading'; update: Update; downloaded: number; total: number | null }
  | { kind: 'error'; stage: 'check' | 'download' | 'install'; message: string }

const useUpdater = create<{ state: UpdateState | null }>()(() => ({ state: null }))
const setState = (state: UpdateState | null) => useUpdater.setState({ state })

function fail(stage: 'check' | 'download' | 'install', error: unknown) {
  setState({
    kind: 'error',
    stage,
    message: error instanceof Error ? error.message : String(error),
  })
}

/** Help joins a pending startup check and asks to see its result, even on failure. */
export async function checkForUpdates(manual: boolean) {
  const { state } = useUpdater.getState()
  if (state) {
    if (manual && state.kind === 'notice') setState({ kind: 'available', update: state.update })
    if (manual && state.kind === 'checking') setState({ kind: 'checking', manual })
    return
  }

  setState({ kind: 'checking', manual })
  const requested = () => {
    const current = useUpdater.getState().state
    return current?.kind === 'checking' && current.manual
  }
  try {
    const update = await check({ timeout: 15000 })
    if (update) setState({ kind: requested() ? 'available' : 'notice', update })
    else if (requested()) setState({ kind: 'latest', version: await getVersion() })
    else setState(null)
  } catch (error) {
    if (requested()) fail('check', error)
    else setState(null)
  }
}

async function download(update: Update) {
  let downloaded = 0
  let total: number | null = null
  setState({ kind: 'downloading', update, downloaded, total })
  try {
    await update.download(
      (event) => {
        const current = useUpdater.getState().state
        if (current?.kind !== 'downloading' || current.update !== update) return
        if (event.event === 'Started') total = event.data.contentLength ?? null
        if (event.event === 'Progress') downloaded += event.data.chunkLength
        setState({ kind: 'downloading', update, downloaded, total })
      },
      { timeout: 15 * 60 * 1000 },
    )
    setState({ kind: 'ready', update })
  } catch (error) {
    void update.close().catch(() => {})
    fail('download', error)
  }
}

function activeWork({ jobs, downloads }: ReturnType<typeof useKoharuStore.getState>) {
  return (
    Object.values(jobs).some((job) => job.state === 'running') ||
    Object.values(downloads).some((transfer) => transfer.state === 'Running')
  )
}

function agentBusy({ running, turns }: ReturnType<typeof useConversation.getState>) {
  return (
    running !== null || turns.some((turn) => turn.role === 'assistant' && turn.state === 'running')
  )
}

async function install(update: Update, queryClient: QueryClient, blockedMessage: string) {
  setState({ kind: 'installing', update })
  try {
    // A desktop command can open a project before its change reaches the query cache.
    const open = await commands.getOpenProject()
    const project = queryClient.getQueryState(projectKey)
    if (
      open !== null ||
      project?.data !== null ||
      project.status !== 'success' ||
      project.fetchStatus !== 'idle' ||
      queryClient.isMutating() ||
      activeWork(useKoharuStore.getState()) ||
      agentBusy(useConversation.getState())
    ) {
      throw new Error(blockedMessage)
    }
    await update.install()
    await relaunch()
    setState(null)
  } catch (error) {
    // A failed Windows installer can already have released the resource. Retry checks afresh.
    void update.close().catch(() => {})
    fail('install', error)
  }
}

export function Updater() {
  const { t, i18n } = useTranslation()
  const state = useUpdater((updater) => updater.state)
  const popup = useRef<HTMLDivElement>(null)
  const queryClient = useQueryClient()
  const project = useProject()
  const mutations = useIsMutating()
  const busy = useKoharuStore(activeWork)
  const agent = useConversation(agentBusy)
  const blocked =
    project.data !== null || project.isFetching || project.isError || mutations > 0 || busy || agent

  useEffect(() => {
    if (process.env.NODE_ENV === 'production') void checkForUpdates(false)
  }, [])

  if (!state) return null
  if (state.kind === 'checking')
    return state.manual ? (
      <LoaderCircle aria-label={t('menu.checkForUpdates')} className='mr-2 size-4 animate-spin' />
    ) : null
  if (state.kind === 'notice')
    return (
      <Button
        className='relative z-10 mr-2'
        variant='secondary'
        size='icon-xs'
        title={t('updater.available.title')}
        aria-label={t('updater.available.title')}
        onClick={() => void checkForUpdates(true)}
      >
        <Download />
      </Button>
    )

  const downloading = state.kind === 'downloading'
  const locked = downloading || state.kind === 'installing'
  const offer = state.kind === 'available' || state.kind === 'ready'
  const percent =
    downloading && state.total ? Math.min(100, (state.downloaded / state.total) * 100) : null

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (open || locked || useUpdater.getState().state !== state) return
        if ('update' in state) void state.update.close().catch(() => {})
        setState(null)
      }}
    >
      {/* Focus starts on the dialog, not on the first link in the release notes. */}
      <AlertDialogContent
        ref={popup}
        initialFocus={state.kind === 'available' ? popup : true}
        className='flex max-h-[calc(100dvh-2rem)] flex-col overflow-hidden'
      >
        <AlertDialogHeader className='flex shrink-0 flex-row items-start gap-4 text-left'>
          <AlertDialogMedia className='mb-0 shrink-0'>
            {state.kind === 'latest' ? (
              <CircleCheck className='size-5' />
            ) : state.kind === 'error' ? (
              <RefreshCw className='size-5' />
            ) : (
              <Download className='size-5' />
            )}
          </AlertDialogMedia>
          <div className='min-w-0 space-y-0.5'>
            <AlertDialogTitle className='text-sm'>
              {t(`updater.${state.kind}.title`)}
            </AlertDialogTitle>
            <AlertDialogDescription className='text-xs'>
              {state.kind === 'latest' || offer ? (
                <Trans
                  i18n={i18n}
                  i18nKey={
                    state.kind === 'latest'
                      ? 'updater.latest.description'
                      : 'updater.available.description'
                  }
                  values={{
                    current: state.kind === 'latest' ? undefined : state.update.currentVersion,
                    version: state.kind === 'latest' ? state.version : state.update.version,
                  }}
                  components={{ strong: <strong className='font-medium text-foreground' /> }}
                />
              ) : 'update' in state ? (
                t('updater.downloading.subtitle', { version: state.update.version })
              ) : (
                t(`updater.error.${state.stage}`)
              )}
            </AlertDialogDescription>
          </div>
        </AlertDialogHeader>

        {state.kind === 'available' && (
          <ScrollArea
            className='h-64 max-h-[40dvh] min-h-0 rounded-lg bg-muted/45'
            viewportClassName='p-3'
          >
            {state.update.body ? (
              <Markdown className='text-muted-foreground'>{state.update.body}</Markdown>
            ) : (
              <p className='text-xs leading-5 text-muted-foreground'>{t('updater.noNotes')}</p>
            )}
          </ScrollArea>
        )}
        {state.kind === 'downloading' && (
          <Progress
            value={percent}
            locale={i18n.language}
            aria-label={t('updater.downloading.title')}
          >
            <ProgressValue className='text-xs'>{(formatted) => formatted || '…'}</ProgressValue>
          </Progress>
        )}
        {state.kind === 'error' && (
          <ScrollArea
            className='max-h-28'
            viewportClassName='text-xs leading-5 break-all text-muted-foreground'
          >
            <p>{state.message}</p>
          </ScrollArea>
        )}

        {offer && blocked && (
          <p className='text-xs text-muted-foreground'>{t('updater.blocked')}</p>
        )}
        {!locked && (
          <AlertDialogFooter className='m-0 shrink-0 flex-wrap border-0 bg-transparent p-0'>
            {state.kind === 'error' && (
              <Button
                variant='link'
                className='me-auto px-0'
                onClick={() =>
                  void openUrl('https://github.com/soluna/koharu/releases/tag/dev-latest').catch(
                    () => undefined,
                  )
                }
              >
                {t('updater.releasePage')}
              </Button>
            )}
            <AlertDialogCancel>{offer ? t('updater.later') : t('updater.close')}</AlertDialogCancel>
            {offer && (
              <AlertDialogAction
                disabled={blocked}
                onClick={() => {
                  if (useUpdater.getState().state !== state) return
                  if (state.kind === 'ready')
                    void install(state.update, queryClient, t('updater.blocked'))
                  else void download(state.update)
                }}
              >
                {state.kind === 'ready' ? t('updater.install') : t('updater.update')}
              </AlertDialogAction>
            )}
            {state.kind === 'error' && (
              <AlertDialogAction
                onClick={() => {
                  if (useUpdater.getState().state !== state) return
                  setState(null)
                  void checkForUpdates(true)
                }}
              >
                {t('updater.retry')}
              </AlertDialogAction>
            )}
          </AlertDialogFooter>
        )}
      </AlertDialogContent>
    </AlertDialog>
  )
}
