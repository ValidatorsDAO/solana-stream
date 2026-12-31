import {
  // decodeEntries,
  subscribeShreds,
} from '@validators-dao/solana-stream-sdk/shreds'
import 'dotenv/config'
// import { logDecodedEntries } from '@/utils/logDecodedEntries'

import { receivedSlots, startLatencyCheck } from '@/utils/checkLatency'
import { redactUrl } from '@/utils/redact'

const endpoint = process.env.SHREDS_ENDPOINT!

console.log('Connecting to:', redactUrl(endpoint))

subscribeShreds(endpoint, {
  onEntries: ({
    slot,
    // entries,
  }) => {
    const receivedAt = new Date()

    // You can decode entries as needed
    // logDecodedEntries(decodeEntries(entries))

    if (!receivedSlots.has(slot)) {
      receivedSlots.set(slot, [{ receivedAt }])
    } else {
      receivedSlots.get(slot)!.push({ receivedAt })
    }
  },
  // Shreds are not replayed: what was sent while the stream was down is lost.
  onStatus: (status) => {
    if (status.state === 'connected') return console.log('Connected')
    const { reason, retryInMs } = status
    console.warn(`Disconnected: ${reason}. Next attempt in ${retryInMs} ms`)
  },
  reconnect: true,
})

startLatencyCheck()
