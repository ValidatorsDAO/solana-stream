import { createRequire } from 'node:module'
import { type ShredsFilterInput, toShredsRequest } from './shreds-filter'
import type {
  ShredsRequest,
  ShredsStatus,
  ShredsSubscription,
} from './subscribe-shreds'

const nativeShreds = createRequire(import.meta.url)(
  '@validators-dao/solana-shreds-client',
) as {
  ShredsQuicNativeClient?: new (endpoint: string) => {
    subscribeTransactionsBinary: (
      requestJson: string,
      onTransaction: (
        error: null,
        update: ShredsQuicTransactionUpdate,
      ) => void,
      onStatus: ((status: ShredsStatus) => void) | undefined,
      options: Record<string, unknown>,
    ) => ShredsSubscription
  }
}

export type ShredsQuicTxFormat = 'legacy' | 'v0' | 'v1'
export type ShredsQuicDelivery = 'datagram' | 'uniStream'

/** One filter-matched Solana transaction delivered over Shreds QUIC (`0 ms` HOL blocking). */
export interface ShredsQuicTransactionUpdate {
  slot: number
  entryIndex: number
  txIndex: number
  format: ShredsQuicTxFormat
  isVote: boolean
  delivery: ShredsQuicDelivery
  /** Pass to `decodeTransaction(rawTx)` to inspect instructions, accounts, and signatures. */
  rawTx: Uint8Array
}

export interface SubscribeShredsQuicOptions {
  /**
   * Ergonomic server-side filter (e.g. `{ accountInclude: ['6EF8...'] }` or
   * `shredsFilter.forAccounts(['6EF8...'])`). When omitted alongside `request`, the QUIC server
   * strips consensus vote transactions by default.
   */
  filter?: ShredsFilterInput
  /** Explicit `ShredsRequest` filter (`{}` requests all transactions including votes). */
  request?: ShredsRequest
  /** Optional authentication token sent on the `SQ01` control stream. */
  token?: string
  /** Optional TLS SNI hostname override. */
  serverName?: string
  /** Accept self-signed TLS 1.3 Ed25519 certificates (for local test endpoints). */
  allowSelfSigned?: boolean
  /** Optional 64-character hex Ed25519 public key pin for self-signed endpoints. */
  pinnedEd25519PubkeyHex?: string
  /** Handshake + control-ack timeout in milliseconds (default: `5000`). */
  connectTimeoutMs?: number
  /** Reconnect with exponential backoff (`200 ms` .. `10 s`) on disconnect. Default: `false`. */
  reconnect?: boolean
  /** Close a silent stream after this many milliseconds (`0` disables). Default: `30000`. */
  idleTimeoutMs?: number
  onTransaction: (tx: ShredsQuicTransactionUpdate) => void
  onStatus?: (status: ShredsStatus) => void
}

/**
 * Streams server-filtered Solana transactions over **ERPC Shreds QUIC** (`erpc-shreds-quic-v1`).
 *
 * Compact transactions arrive as independent QUIC Datagrams (`1 tx = 1 UDP datagram`, `0 ms`
 * Head-of-Line blocking under packet loss), while oversized transactions spill automatically
 * onto dedicated unidirectional QUIC streams.
 */
export const subscribeShredsQuic = (
  endpoint: string,
  {
    filter,
    request,
    token,
    serverName,
    allowSelfSigned,
    pinnedEd25519PubkeyHex,
    connectTimeoutMs,
    reconnect,
    idleTimeoutMs,
    onTransaction,
    onStatus,
  }: SubscribeShredsQuicOptions,
): ShredsSubscription => {
  const requestJson =
    filter !== undefined
      ? JSON.stringify(toShredsRequest(filter))
      : request !== undefined
        ? JSON.stringify(request)
        : ''

  const NativeQuicClient = nativeShreds.ShredsQuicNativeClient
  if (typeof NativeQuicClient !== 'function') {
    throw new Error(
      'subscribeShredsQuic requires @validators-dao/solana-shreds-client with ShredsQuicNativeClient support (>= 2.4.0).',
    )
  }

  return new NativeQuicClient(endpoint).subscribeTransactionsBinary(
    requestJson,
    (_error: null, update: ShredsQuicTransactionUpdate) => onTransaction(update),
    onStatus,
    {
      token,
      serverName,
      allowSelfSigned,
      pinnedEd25519PubkeyHex,
      connectTimeoutMs,
      reconnect,
      idleTimeoutMs,
    },
  )
}
