import type {
  BankRef,
  GeyserClient,
  ReconnectEvent,
} from '@validators-dao/solana-stream-sdk'
import type { LostUpdates } from './resumePoint'
import type { SubscribeRequest } from '@/utils/geyser'

export type UpdateHandler = (update: any) => void | Promise<void>

/**
 * The connection dropped and the stream is reconnecting. Drop what you derived from
 * `partialBanks`; the replay from `replayFromSlot` resends the ones at or above it whole.
 */
export interface DisconnectedEvent {
  partialBanks: BankRef[]
  replayFromSlot: string | null
}

export type DisconnectedHandler = (
  event: DisconnectedEvent,
) => void | Promise<void>

/**
 * The server no longer has the slot to resume from, or the stream dropped before it had one,
 * so updates may be missing and nothing resends them. Sent when the stream continues: from
 * `replayFromSlot`, or at the live tip when it is null. Load the current state (over RPC, for
 * example), and keep what you load when a replayed update carries an older slot.
 */
export type UpdatesLostEvent = LostUpdates

export type UpdatesLostHandler = (
  event: UpdatesLostEvent,
) => void | Promise<void>

export type RunnerEvent = ReconnectEvent | ({ type: 'UpdatesLost' } & UpdatesLostEvent)

export interface GeyserRunnerOptions {
  onUpdate: UpdateHandler
  onDisconnected?: DisconnectedHandler
  onUpdatesLost?: UpdatesLostHandler
  /** Builds a client; pass reconnect options to its constructor (see createClient.ts). */
  createClient: () => GeyserClient
  request: SubscribeRequest
  /** New subscriptions in a row, after the stream gave up, before runGeyser throws. */
  maxRetries?: number
  /**
   * Subscribe again when nothing arrived for this long; 0 turns this off. Keep it at 20 s or
   * more, as the server pings every 10 s, and well below the window it replays (150 slots by
   * default, about 60 s).
   */
  idleTimeoutMs?: number
  maxQueueSize?: number
  dropLogIntervalMs?: number
  metricsIntervalMs?: number
  logMetrics?: boolean
  logDrops?: boolean
  logSubscriptions?: boolean
}

