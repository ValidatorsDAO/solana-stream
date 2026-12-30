// Run from geyser-ts with node --import tsx bench/handlers.bench.ts.
// To interleave a baseline, set BASELINE_RUNNER to the prior geyserRunner.ts.
// Give that copy a relative import of its matching updateQueue.ts when the queue changes.
import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { pathToFileURL } from 'node:url'
import { setImmediate as turn } from 'node:timers/promises'
import { runGeyser } from '../src/lib/geyserRunner'
import type { GeyserClient } from '@validators-dao/solana-stream-sdk'

const baseline = process.env.BASELINE_RUNNER
const runners: [string, typeof runGeyser][] = [['current', runGeyser]]
if (baseline) {
  const prior = await import(pathToFileURL(baseline).href)
  runners.unshift(['baseline', prior.runGeyser ?? prior.default?.runGeyser])
}

async function measure(run: typeof runGeyser, slow: boolean) {
  const count = slow ? 4096 : 1_000_000
  const burst = slow ? 64 : 256
  const stream = new EventEmitter()
  let connected!: () => void
  const ready = new Promise<void>((resolve) => {
    connected = resolve
  })
  let release!: () => void
  const gate = new Promise<void>((resolve) => {
    release = resolve
  })
  let completed = 0
  let inFlight = 0
  let peak = 0
  const stopped = run({
    request: {
      accounts: {},
      slots: {},
      transactions: {},
      transactionsStatus: {},
      blocks: {},
      blocksMeta: {},
      entry: {},
      blockFooter: {},
      accountsDataSlice: [],
    },
    createClient: () =>
      ({
        connect: async () => {},
        getVersion: async () => 'bench',
        getSlot: async () => ({ slot: '1' }),
        subscribeWithReconnect: async () => {
          connected()

          return stream
        },
      }) as unknown as GeyserClient,
    maxQueueSize: slow ? 128 : 1024,
    logSubscriptions: false,
    logDrops: false,
    onUpdate: slow
      ? async () => {
          peak = Math.max(peak, ++inFlight)
          await gate
          inFlight--
          completed++
        }
      : () => {
          completed++
        },
  })

  const terminal = assert.rejects(stopped, /RESOURCE_EXHAUSTED/)
  await ready
  await turn()

  const event = { type: 'Update', update: { slot: { slot: '42' } } }

  const start = performance.now()
  for (let sent = 0; sent < count; ) {
    const end = Math.min(count, sent + burst)
    for (; sent < end; sent++) stream.emit('data', event)
    await turn()
  }
  release()
  await turn()
  stream.emit(
    'error',
    Object.assign(new Error('benchmark complete'), { code: 8 }),
  )
  await terminal
  const elapsed = performance.now() - start
  if (!slow) assert.equal(completed, count)

  return {
    completed,
    dropped: count - completed,
    peak: slow ? peak : 1,
    perSecond: Math.round((completed / elapsed) * 1000),
  }
}

for (const [, run] of runners) await measure(run, false)
for (let round = 0; round < 7; round++) {
  for (const [label, run] of round % 2 ? [...runners].reverse() : runners) {
    for (const slow of [false, true]) {
      console.log(
        JSON.stringify({ label, round, slow, ...(await measure(run, slow)) }),
      )
    }
  }
}
