import { createRequire } from 'node:module'
import type {
  ShredsStream,
  ShredsStreamOptions,
  ShredsStreamStatus,
} from '@validators-dao/solana-shreds-client'

export type { ShredsStream, ShredsStreamOptions, ShredsStreamStatus }

/** Streams entries from a Shreds gRPC endpoint. */
export interface ShredsClient {
  /**
   * Subscribes, and calls `onEntries` with `(error, json)` for each update. `json` holds
   * `slot` and `entries`; pass `new Uint8Array(entries)` to `decodeEntries`.
   *
   * `onStatus` learns when the stream connects, why it ended and when the next attempt
   * starts. With `{ reconnect: true }` the client subscribes again by itself; shreds sent in
   * between are lost. Without `onStatus` and `options`, a stream that ends only writes a
   * line to stderr, and nothing subscribes again.
   */
  subscribeEntries(
    // `ShredsClient` had no types before 4.2, so what existed then stays open here.
    request: any,
    onEntries: (error: any, json: any) => any,
    onStatus?: ((status: ShredsStreamStatus) => void) | null,
    options?: ShredsStreamOptions | null,
  ): ShredsStream
}

export const ShredsClient: { new (endpoint: any): ShredsClient } =
  createRequire(import.meta.url)(
    '@validators-dao/solana-shreds-client',
  ).ShredsClient
