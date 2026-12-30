import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { test, type TestContext } from 'node:test'

import { runGeyser } from '../src/lib/geyserRunner.ts'

export const SERVER_MESSAGE =
  'request too large: 70000 bytes exceeds max_decoding_message_size of 65536 bytes'

export const REQUEST = {
  accounts: {},
  slots: { slots: {} },
  transactions: {},
  transactionsStatus: {},
  blocks: {},
  blocksMeta: {},
  entry: {},
  blockFooter: {},
  accountsDataSlice: [],
}

// The error @triton-one/yellowstone-grpc 10.0.0 emits from subscribeWithReconnect() when
// the server ends the stream with a status and the retry budget is spent, as captured from
// the native client against a tonic server: an 'error' with the tonic status text in
// `cause`, then 'close'.
export const napiStatus = (description: string, message: string) => {
  const cause = Object.assign(
    new Error(`code: '${description}', message: ${JSON.stringify(message)}`),
    { code: 'GenericFailure' },
  )
  return Object.assign(
    new Error('reconnect stream receive failed', { cause }),
    { code: 'GenericFailure' },
  )
}

export const napiResourceExhausted = () =>
  napiStatus('Some resource has been exhausted', SERVER_MESSAGE)
export const napiUnavailable = () =>
  napiStatus('The service is currently unavailable', 'connection reset')

export const disconnected = (
  partialBanks: Array<{ slot: string; bankId: string }>,
  replayFromSlot: string | null = null,
) => ({
  type: 'Disconnected',
  partialBanks,
  replayFromSlot,
})

export const accountUpdate = (slot: string, bankId?: string) => ({
  type: 'Update',
  update: { filters: ['accounts'], account: { slot, bankId, account: {} } },
})

/** A reconnect stream that emits `events` (or an error) once listeners are attached. */
export class ScriptedStream extends EventEmitter {
  constructor(events: unknown[], error?: Error) {
    super()
    setImmediate(() => {
      for (const event of events) this.emit('data', event)
      if (error) {
        this.emit('error', error)
        this.emit('close')
      }
    })
  }
  destroy(error: Error) {
    this.emit('error', error)
    this.emit('close')
  }
  write(_request: unknown, callback: (error?: unknown) => void) {
    callback()
    return true
  }
}

export const fakeClient = (stream: (request: any) => ScriptedStream) =>
  ({
    connect: async () => {},
    getVersion: async () => ({ version: 'test' }),
    getSlot: async () => {
      throw new Error('unary calls are disabled')
    },
    subscribeWithReconnect: async (request: any) => stream(request),
  }) as any

/** Delays pass on the clock, without the wait. Timeouts as well: turn the watchdog off. */
export const { setTimeout: realSetTimeout } = globalThis
export const skipDelays = (t: TestContext) => {
  let clock = 1_000_000
  t.mock.method(Date, 'now', () => clock)
  t.mock.method(globalThis, 'setTimeout', (run: () => void, ms = 0) =>
    realSetTimeout(() => {
      clock += ms
      run()
    }, 1),
  )
}
export const ping = { type: 'Update', update: { ping: {} } }

/**
 * Runs the runner on one scripted stream per subscription. The one after the last ends it.
 * Returns the `fromSlot` of each subscription and what the handlers saw.
 */
export const runScript = async (
  streams: Array<() => ScriptedStream>,
  options: Partial<Parameters<typeof runGeyser>[0]> = {},
  getSlot?: () => Promise<{ slot: string }>,
) => {
  const fromSlots: Array<string | undefined> = []
  const startedAt: number[] = []
  const seen: string[] = []
  const stopped = runGeyser({
    onUpdate: ({ account }) =>
      void (account && seen.push(`update:${account.slot}`)),
    onDisconnected: ({ partialBanks, replayFromSlot }) =>
      void seen.push(
        `disconnected:${partialBanks.map((b) => `${b.slot}/${b.bankId}`)}:${replayFromSlot}`,
      ),
    onUpdatesLost: ({ replayFromSlot }) =>
      void seen.push(`lost:${replayFromSlot}`),
    createClient: () => {
      const client = fakeClient((request) => {
        fromSlots.push(request.fromSlot)
        startedAt.push(Date.now())
        const next = streams.shift()
        return next
          ? next()
          : new ScriptedStream([ping], napiResourceExhausted())
      })
      if (getSlot) client.getSlot = getSlot
      return client
    },
    request: REQUEST,
    logSubscriptions: false,
    idleTimeoutMs: 0,
    ...options,
  })
  await Promise.race([
    assert.rejects(stopped, /RESOURCE_EXHAUSTED/),
    new Promise((resolve) => realSetTimeout(resolve, 10000).unref()),
  ])
  return { fromSlots, startedAt, seen }
}


export const napiOutOfRange = (message: string) =>
  napiStatus('Operation was attempted past the valid range', message)
