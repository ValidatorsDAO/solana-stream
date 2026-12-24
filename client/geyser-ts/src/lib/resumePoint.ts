import type { BankRef } from '@validators-dao/solana-stream-sdk'

import { getUpdateBank, getUpdateSlot } from '@/lib/updateSlots'

/** The oldest slots a server has are about to go: ask for the ones this far above them. */
const OLDEST_SLOT_MARGIN = 10

/** A position lost again within this time was outrun by the server's window. */
const CHASE_MS = 30_000

/** The content of a bank arrives within a slot or two; what is older than this is whole. */
const BANK_COMPLETE_MS = 5_000

/** Updates may be missing. The stream continues from this slot, or at the live tip (null). */
export interface LostUpdates {
  replayFromSlot: string | null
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
  /** The server no longer has the position. Moves to the oldest slot it has, or to the tip. */
  onLost: (oldestSlot: number | null, now: number) => void
  /** The stream continues at the live tip, and nobody knows what came in between. */
  onSkipped: () => void
  /** What to tell the handler once the stream continues. Once. */
  takeLostUpdates: () => LostUpdates | null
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
  let lost: LostUpdates | null = null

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
    onLost: (oldestSlot, now) => {
      const chasing = now - lostAt < CHASE_MS
      resumeSlot =
        oldestSlot === null || chasing ? 0 : oldestSlot + OLDEST_SLOT_MARGIN
      lostAt = now
      lost = { replayFromSlot: resumeSlot > 0 ? String(resumeSlot) : null }
    },
    onSkipped: () => {
      lost = { replayFromSlot: null }
    },
    takeLostUpdates: () => {
      const updates = lost
      lost = null
      return updates
    },
    takePartialBanks: () => {
      const partial = messageAt - contentAt < BANK_COMPLETE_MS ? banks : []
      banks = []
      return partial
    },
  }
}
