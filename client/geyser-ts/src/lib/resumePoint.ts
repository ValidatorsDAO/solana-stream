import type { BankRef } from '@validators-dao/solana-stream-sdk'

import { getUpdateBank, getUpdateSlot } from '@/lib/updateSlots'

/** The oldest slots a server has are about to go: ask for the ones this far above them. */
const OLDEST_SLOT_MARGIN = 10

/** A position lost again within this time was outrun by the server's window. */
const CHASE_MS = 30_000

/**
 * How long a server may keep refusing a position, for a reason that does not name it, before it
 * is given up. Servers replay the last 1 to 2 minutes, so by then nothing is left to lose.
 */
const REFUSED_MS = 120_000

/** An attempt that lived longer was not refused. The stream retries for some seconds itself. */
const REFUSAL_MS = 30_000

/** The content of a bank arrives within a slot or two; what is older than this is whole. */
const BANK_COMPLETE_MS = 5_000

/** How a subscription ended. */
export interface FailedAttempt {
  startedAt: number
  /** It never got to the server, or the answer blames something other than the request. */
  notRefused: boolean
  /** It ended because nothing arrived. */
  silent: boolean
}

export interface ResumePoint {
  /** The slot a new subscription replays from; null: the live tip. */
  fromSlot: () => string | null
  /** The slot the chain was at when a stream without a position was opened. */
  onStart: (slot: number) => void
  /** Call for every message, pings included. */
  onMessage: (now: number) => void
  onUpdate: (update: any, now: number) => void
  /** The stream named the slot it replays from, and the banks it delivered in part. */
  onDisconnected: (replayFromSlot: string | null) => void
  /**
   * An attempt failed for a reason that does not name the position. Returns true when the
   * server has refused it for so long that asking for it again does not help.
   */
  onFailure: (attempt: FailedAttempt, now: number) => boolean
  /** The server no longer has the position. Moves to the oldest slot it has, or to the tip. */
  onLost: (oldestSlot: number | null, now: number) => void
  /** The banks that a drop left in part, unless `onDisconnected` reported them. Once. */
  takePartialBanks: () => BankRef[]
}

/**
 * Follows a stream, to know where a new one continues and what the old one left in part.
 * `commitment` is the one of the request (0 processed, 1 confirmed, 2 finalized).
 */
export const createResumePoint = (commitment = 0): ResumePoint => {
  let resumeSlot = 0
  let banks: BankRef[] = []
  let contentAt = 0
  let messageAt = 0
  let lostAt = -Infinity
  let refusedAt: number | null = null

  return {
    fromSlot: () => (resumeSlot > 0 ? String(resumeSlot) : null),
    onStart: (slot) => {
      if (resumeSlot === 0) resumeSlot = slot
    },
    onMessage: (now) => {
      messageAt = now
    },
    onUpdate: (update, now) => {
      const slot = getUpdateSlot(update)
      if (slot === null) return
      // A slot filter can report every status. One ahead of the commitment says nothing about
      // the content, which is still to come. (The two enums share their first three values.)
      if (update.slot != null && (update.slot.status ?? 0) !== commitment)
        return
      resumeSlot = Math.max(resumeSlot, slot - 1)
      refusedAt = null
      const bank = getUpdateBank(update)
      if (bank === null) return
      contentAt = now
      const { slot: bankSlot, bankId } = bank
      const isBank = (b?: BankRef) =>
        b?.slot === bankSlot && b.bankId === bankId
      if (isBank(banks[banks.length - 1]) || banks.some(isBank)) return
      banks = banks.filter((b) => Number(b.slot) >= resumeSlot)
      banks.push({ slot: bankSlot, bankId })
    },
    onDisconnected: (replayFromSlot) => {
      // The stream follows the confirmed slot even while the filters match nothing, and every
      // bank it lists as partial is at or above it.
      if (replayFromSlot !== null) resumeSlot = Number(replayFromSlot)
      banks = []
    },
    onFailure: ({ startedAt, notRefused, silent }, now) => {
      if (notRefused || (!silent && now - startedAt >= REFUSAL_MS)) {
        refusedAt = null
        return false
      }
      refusedAt ??= now
      return now - refusedAt >= REFUSED_MS
    },
    onLost: (oldestSlot, now) => {
      refusedAt = null
      const chasing = now - lostAt < CHASE_MS
      resumeSlot =
        oldestSlot === null || chasing ? 0 : oldestSlot + OLDEST_SLOT_MARGIN
      lostAt = now
    },
    takePartialBanks: () => {
      const partial = messageAt - contentAt < BANK_COMPLETE_MS ? banks : []
      banks = []
      return partial
    },
  }
}
