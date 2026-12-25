'use client'

import { Columns2, Image } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { InferenceControl } from '@/components/editor/InferenceControl'
import { send, usePage } from '@/lib/queries'
import { useKeyboard } from '@/lib/shortcuts'
import { pipelineStages, useComparison, useKoharuStore, type PipelineScope } from '@/lib/store'
import { commands, type Stage, type Target } from '@koharu/ipc/protocol'
import { Toggle } from '@koharu/ui/components/toggle'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'

export function CanvasCommandBar() {
  const { t } = useTranslation()
  const page = usePage().data
  const selectedPages = useKoharuStore((state) => state.selectedPages)
  const jobs = useKoharuStore((state) => state.jobs)
  const running = Object.values(jobs).find((job) => job.state === 'running')
  const { comparison, setComparison, canCompare, canShowOriginal } = useComparison(page)
  const keyboard = useKeyboard()

  const run = (selection: PipelineScope, stages: Stage[]) => {
    const target: Target = selection === 'project' ? 'project' : { pages: selectedPages }
    // A run takes its stages in the pipeline's order, whichever order they were picked in.
    const ordered = pipelineStages.filter((stage) => stages.includes(stage))
    send(commands.runPipeline, target, ordered)
  }

  return (
    <header className='flex h-10 shrink-0 items-center gap-2 border-b border-border/80 bg-[var(--surface-toolbar)] px-2.5'>
      <div className='flex min-w-0 flex-1 items-center gap-1'>
        <Tooltip>
          <TooltipTrigger
            render={
              <Toggle
                size='sm'
                aria-label={t('menu.original')}
                pressed={comparison === 'original'}
                onPressedChange={(pressed) => setComparison(pressed ? 'original' : 'edited')}
                disabled={!canShowOriginal}
                className='shrink-0 px-1.5 text-muted-foreground aria-pressed:bg-accent aria-pressed:text-accent-foreground'
              />
            }
          >
            <Image />
          </TooltipTrigger>
          <TooltipContent>
            {t('menu.original')}
            <span className='ml-2 opacity-60'>{keyboard.label('original')}</span>
          </TooltipContent>
        </Tooltip>
        <Toggle
          size='sm'
          title={t('canvas.compareView')}
          pressed={comparison === 'split'}
          onPressedChange={(pressed) => setComparison(pressed ? 'split' : 'edited')}
          disabled={!canCompare}
          className='gap-1.5 px-2 text-[11px] font-normal text-muted-foreground aria-pressed:bg-accent aria-pressed:text-accent-foreground'
        >
          <Columns2 />
          <span className='truncate'>{t('canvas.compareView')}</span>
        </Toggle>
      </div>
      <InferenceControl disabled={!page || Boolean(running)} onRun={run} />
    </header>
  )
}
