import {
  ShredsClient,
  ShredsClientCommitmentLevel,
  // decodeEntries,
} from '@validators-dao/solana-stream-sdk'
import 'dotenv/config'
// import { logDecodedEntries } from '@/utils/logDecodedEntries'

import { receivedSlots, startLatencyCheck } from '@/utils/checkLatency'
import { redactUrl } from '@/utils/redact'

const endpoint = process.env.SHREDS_ENDPOINT!

const client = new ShredsClient(endpoint)

// The filter is experimental
const request = {
  accounts: {},
  transactions: {},
  slots: {},
  commitment: ShredsClientCommitmentLevel.Processed,
}

console.log('Connecting to:', redactUrl(endpoint))

client.subscribeEntries(
  JSON.stringify(request),
  (_error, json) => {
    if (!json) return
    const receivedAt = new Date()
    const {
      slot,
      // entries
    } = JSON.parse(json)

    // You can decode entries as needed
    // logDecodedEntries(decodeEntries(new Uint8Array(entries)))

    if (!receivedSlots.has(slot)) {
      receivedSlots.set(slot, [{ receivedAt }])
    } else {
      receivedSlots.get(slot)!.push({ receivedAt })
    }
  },
  // Shreds are not replayed: what was sent while the stream was down is lost.
  ({ state, reason, retryInMs }) => {
    if (state === 'connected') console.log('Connected')
    else
      console.warn(`Disconnected: ${reason}. Next attempt in ${retryInMs} ms`)
  },
  { reconnect: true },
)

startLatencyCheck()
