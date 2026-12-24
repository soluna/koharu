'use client'

import { CircleAlert, CircleCheck, LoaderCircle } from 'lucide-react'
import { useTranslation } from 'react-i18next'

import { useKoharuStore } from '@/lib/store'
import { Tooltip, TooltipContent, TooltipTrigger } from '@koharu/ui/components/tooltip'

export function McpStatusBadge() {
  const { t } = useTranslation()
  const status = useKoharuStore((state) => state.mcpStatus)
  const details =
    status.state === 'starting'
      ? { label: t('mcp.starting'), Icon: LoaderCircle, color: 'text-muted-foreground' }
      : status.state === 'running'
        ? {
            label: t('mcp.running', { address: `http://${status.address}/mcp` }),
            Icon: CircleCheck,
            color: 'text-emerald-600 dark:text-emerald-400',
          }
        : {
            label: t('mcp.failed', { error: status.error }),
            Icon: CircleAlert,
            color: 'text-destructive',
          }

  return (
    <Tooltip>
      <TooltipTrigger
        type='button'
        aria-label={details.label}
        className='relative z-10 mr-2 flex h-6 shrink-0 items-center gap-1 rounded-md px-1.5 text-[10px] text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring'
      >
        <details.Icon className={`size-3 ${details.color}`} aria-hidden='true' />
        <span>{t('mcp.label')}</span>
      </TooltipTrigger>
      <TooltipContent role='tooltip' side='bottom'>
        {details.label}
      </TooltipContent>
    </Tooltip>
  )
}
