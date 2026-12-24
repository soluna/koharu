import { act, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'

import { McpStatusBadge } from '@/components/app/McpStatusBadge'
import { receiveMcpStatus } from '@/lib/store'
import { TooltipProvider } from '@koharu/ui/components/tooltip'

describe('MCP status badge', () => {
  it('keeps the endpoint and startup errors available while keyboard focused', async () => {
    const user = userEvent.setup()
    render(
      <TooltipProvider>
        <McpStatusBadge />
      </TooltipProvider>,
    )
    const badge = screen.getByRole('button')
    await user.tab()
    expect(badge).toHaveFocus()
    const tooltip = await screen.findByRole('tooltip')
    act(() => receiveMcpStatus({ state: 'running', address: '127.0.0.1:7878' }))
    expect(tooltip).toHaveTextContent('http://127.0.0.1:7878/mcp')
    expect(badge).toHaveAccessibleName(/127\.0\.0\.1:7878\/mcp/)
    const error = '127.0.0.1:7878 address already in use'
    act(() => receiveMcpStatus({ state: 'failed', error }))
    expect(tooltip).toHaveTextContent(error)
    expect(tooltip).not.toHaveTextContent('http://')
  })
})
