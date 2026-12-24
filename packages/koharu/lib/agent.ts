'use client'

import { create } from 'zustand'

/** What a turn of the agent's showed, in the order it came. */
export type Part =
  | { type: 'text'; text: string }
  /** Its reasoning, with when it began and, once text or a tool follows, ended. */
  | { type: 'thinking'; text: string; started: number; ended: number | null }
  | {
      type: 'tool'
      tool: string
      arguments: unknown
      state: 'running' | 'done' | 'failed'
      error: string | null
    }

export type Turn =
  | { id: string; role: 'user'; text: string }
  | {
      id: string
      role: 'assistant'
      parts: Part[]
      state: 'running' | 'done' | 'failed' | 'cancelled'
      error?: string
    }

interface Conversation {
  homeOpen: boolean
  turns: Turn[]
  /** The message being written. */
  prompt: string
  /** The run going on, once the desktop answers its id. */
  running: number | null
}

/** Shared by the start dialog and editor, even when an agent tool switches projects. */
export const useConversation = create<Conversation>()(() => ({
  homeOpen: false,
  turns: [],
  prompt: '',
  running: null,
}))
