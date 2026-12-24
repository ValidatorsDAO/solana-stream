import { createRequire } from 'node:module'

const { ShredsClient } = createRequire(import.meta.url)(
  '@validators-dao/solana-shreds-client',
)

export enum ShredsClientCommitmentLevel {
  Processed = 'Processed',
  Finalized = 'Finalized',
  Confirmed = 'Confirmed',
}

/** Filters are experimental: leave them out, or check that nothing is missing. */
export interface ShredsRequest {
  accounts?: Record<
    string,
    {
      account?: string[]
      owner?: string[]
      /** Sent as false when left out. */
      nonemptyTxnSignature?: boolean
    }
  >
  transactions?: Record<
    string,
    {
      accountInclude?: string[]
      accountExclude?: string[]
      accountRequired?: string[]
    }
  >
  slots?: Record<
    string,
    { filterByCommitment?: boolean; interslotUpdates?: boolean }
  >
  commitment?: ShredsClientCommitmentLevel | `${ShredsClientCommitmentLevel}`
}

export interface ShredsUpdate {
  slot: number
  /** Pass it to `decodeEntries`, or to `classifyBlockMarker` first. */
  entries: Uint8Array
}

export type ShredsStatus =
  | { state: 'connected' }
  | {
      state: 'disconnected'
      /** Why the stream ended or could not be opened. */
      reason: string
      /** When the next attempt starts. Without it, the stream is over. */
      retryInMs?: number
    }

export interface SubscribeShredsOptions {
  request?: ShredsRequest
  onEntries: (update: ShredsUpdate) => void
  /**
   * Has a queue of its own: a status can arrive before or after the entries around it.
   * Without this callback, the reason goes to stderr.
   */
  onStatus?: (status: ShredsStatus) => void
  /**
   * Subscribe again when the stream ends or cannot be opened, after 200 ms, doubling up to
   * 10 s. Shreds are not replayed: what was sent in between is lost. Default: false.
   */
  reconnect?: boolean
  /**
   * End a stream that delivers nothing for this long. Raise it, or use 0 to turn it off, with
   * filters that match rarely. Default: 30000.
   */
  idleTimeoutMs?: number
}

export interface ShredsSubscription {
  /**
   * Closes the connection and stops reconnecting. Updates already on their way can still
   * arrive.
   */
  close(): void
}

/** Streams entries from a Shreds gRPC endpoint. */
export const subscribeShreds = (
  endpoint: string,
  {
    request = {},
    onEntries,
    onStatus,
    reconnect,
    idleTimeoutMs,
  }: SubscribeShredsOptions,
): ShredsSubscription =>
  new ShredsClient(endpoint).subscribeEntries(
    JSON.stringify(request),
    (_error: null, json: string) => {
      const { slot, entries } = JSON.parse(json)
      onEntries({ slot, entries: Uint8Array.from(entries) })
    },
    onStatus,
    { reconnect, idleTimeoutMs },
  )
