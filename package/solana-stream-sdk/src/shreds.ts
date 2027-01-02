// Shreds without Geyser: nothing here loads @triton-one/yellowstone-grpc, which has no
// binary for Linux ARM64.
import { createRequire } from 'node:module'
const require = createRequire(import.meta.url)
const { decodeSolanaEntries } = require('@validators-dao/solana-entry-decoder')

const {
  ShredsClient,
  ShredsQuicNativeClient,
} = require('@validators-dao/solana-shreds-client')

export { decodeEntries, decodeTransaction } from './decode-entries'
export type {
  DecodedAddressTableLookup,
  DecodedEntry,
  DecodedInstruction,
  DecodedMessage,
  DecodedTransaction,
  DecodedTransactionConfig,
} from './decode-entries'

export { bs58 } from './base58'
export { decodeSolanaEntries, ShredsClient, ShredsQuicNativeClient }

export { shredsFilter, toShredsRequest } from './shreds-filter'
export type { ShredsFilterInput, ShredsFilterShorthand } from './shreds-filter'

export {
  ShredsClientCommitmentLevel,
  subscribeShreds,
} from './subscribe-shreds'
export type {
  ShredsRequest,
  ShredsStatus,
  ShredsSubscription,
  ShredsUpdate,
  SubscribeShredsOptions,
} from './subscribe-shreds'

export { subscribeShredsQuic } from './subscribe-shreds-quic'
export type {
  ShredsQuicDelivery,
  ShredsQuicTransactionUpdate,
  ShredsQuicTxFormat,
  SubscribeShredsQuicOptions,
} from './subscribe-shreds-quic'

export { classifyBlockMarker } from './block-marker'
export type { BlockMarkerKind } from './block-marker'
