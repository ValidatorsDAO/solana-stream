import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { test } from 'node:test'

import { runGeyser } from '../src/lib/geyserRunner.ts'

const SERVER_MESSAGE =
  'request too large: 70000 bytes exceeds max_decoding_message_size of 65536 bytes'

const REQUEST = {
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
const napiStatus = (description: string, message: string) => {
  const cause = Object.assign(
    new Error(`code: '${description}', message: ${JSON.stringify(message)}`),
    { code: 'GenericFailure' },
  )
  return Object.assign(
    new Error('reconnect stream receive failed', { cause }),
    { code: 'GenericFailure' },
  )
}

const napiResourceExhausted = () =>
  napiStatus('Some resource has been exhausted', SERVER_MESSAGE)
const napiUnavailable = () =>
  napiStatus('The service is currently unavailable', 'connection reset')

const disconnected = (
  partialBanks: Array<{ slot: string; bankId: string }>,
  replayFromSlot: string | null = null,
) => ({
  type: 'Disconnected',
  partialBanks,
  replayFromSlot,
})

const accountUpdate = (slot: string) => ({
  type: 'Update',
  update: { filters: ['accounts'], account: { slot, account: {} } },
})

/** A reconnect stream that emits `events` (or an error) once listeners are attached. */
class ScriptedStream extends EventEmitter {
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

const fakeClient = (stream: (request: any) => ScriptedStream) =>
  ({
    connect: async () => {},
    getVersion: async () => ({ version: 'test' }),
    subscribeWithReconnect: async (request: any) => stream(request),
  }) as any

/**
 * Runs the runner on one scripted stream per subscription, until the last one opened and its
 * events were handled. Returns the `fromSlot` of each subscription and what the handlers saw.
 */
const runScript = async (
  streams: Array<() => ScriptedStream>,
  idleTimeoutMs?: number,
) => {
  const fromSlots: Array<string | undefined> = []
  const seen: string[] = []
  const stopped = runGeyser({
    onUpdate: (update) => void seen.push(`update:${update.account.slot}`),
    onDisconnected: ({ replayFromSlot }) =>
      void seen.push(`disconnected:${replayFromSlot}`),
    createClient: () =>
      fakeClient((request) => {
        fromSlots.push(request.fromSlot)
        // One subscription too many: end the runner, so that a failing test reports it.
        const next = streams.shift()
        return next ? next() : new ScriptedStream([], napiResourceExhausted())
      }),
    request: REQUEST,
    idleTimeoutMs,
    logSubscriptions: false,
  })
  await Promise.race([
    assert.rejects(stopped, /RESOURCE_EXHAUSTED/),
    new Promise((resolve) => setTimeout(resolve, 10000).unref()),
  ])
  return { fromSlots, seen }
}

test('RESOURCE_EXHAUSTED stops the runner with the server message', async () => {
  let clients = 0
  const createClient = () => {
    clients += 1
    // The stream retries within its budget (two Disconnected events), then fails.
    return fakeClient(
      () =>
        new ScriptedStream(
          [disconnected([]), disconnected([])],
          napiResourceExhausted(),
        ),
    )
  }

  const outcome = await Promise.race([
    runGeyser({
      onUpdate: () => {},
      createClient,
      request: REQUEST,
      maxRetries: 1,
      logSubscriptions: false,
    }).then(
      () => 'returned',
      (error: unknown) => error,
    ),
    // A runner that subscribes again does so after its first backoff (2 s).
    new Promise((resolve) => setTimeout(resolve, 1000, 'still retrying')),
  ])

  assert.equal(
    clients,
    1,
    'the runner subscribed again after RESOURCE_EXHAUSTED',
  )
  assert.ok(
    outcome instanceof Error,
    `the runner did not stop on RESOURCE_EXHAUSTED: ${String(outcome)}`,
  )
  assert.match(outcome.message, /RESOURCE_EXHAUSTED/)
  assert.ok(
    outcome.message.includes(SERVER_MESSAGE),
    `the runner did not report the server message: ${outcome.message}`,
  )
})

test('Disconnected reaches onDisconnected in order, even when the queue is full', async () => {
  const seen: string[] = []
  // Captured from 10.0.0 for a connection dropped after one account write of bank
  // (42, 7). With a queue of one, the second update is dropped; the Disconnected
  // event after it must not be.
  const stream = new ScriptedStream([
    accountUpdate('41'),
    accountUpdate('42'),
    disconnected([{ slot: '42', bankId: '7' }]),
  ])
  let stopped: Promise<void> | undefined
  const done = new Promise<void>((resolve) => {
    stopped = runGeyser({
      onUpdate: (update) => {
        seen.push(`update:${update.account.slot}`)
      },
      onDisconnected: ({ partialBanks }) => {
        seen.push(
          `disconnected:${partialBanks.map((b) => `${b.slot}/${b.bankId}`).join(',')}`,
        )
        resolve()
      },
      createClient: () => fakeClient(() => stream),
      request: REQUEST,
      maxQueueSize: 1,
      logDrops: false,
      logSubscriptions: false,
    })
  })

  await Promise.race([
    done,
    new Promise((resolve) => setTimeout(resolve, 1000)),
  ])
  assert.deepEqual(seen, ['update:41', 'disconnected:42/7'])
  stream.emit('error', napiResourceExhausted())
  await assert.rejects(stopped!, /RESOURCE_EXHAUSTED/)
})

test('slow handlers serialize updates, disconnect cleanup and replay', async (t) => {
  const stream = new ScriptedStream([])
  const seen: string[] = []
  const first = Promise.withResolvers<void>()
  const cleanup = Promise.withResolvers<void>()
  const disconnectStarted = Promise.withResolvers<void>()
  const firstStarted = Promise.withResolvers<void>()
  const afterTurn = () => new Promise<void>((resolve) => setImmediate(resolve))
  const warnings = t.mock.method(console, 'warn', () => {})
  const setMetrics = t.mock.method(globalThis, 'setInterval')
  const clearMetrics = t.mock.method(globalThis, 'clearInterval')

  const terminal = assert.rejects(
    runGeyser({
      onUpdate: (update) => {
        const slot = update.account.slot
        if (slot === '1') {
          seen.push('start:1')
          firstStarted.resolve()
          return first.promise.then(() => {
            seen.push('finish:1')
          })
        }
        seen.push('update:' + slot)
        if (slot === '2') return Promise.reject(new Error('handler failure'))
        if (slot === '3') throw new Error('sync failure')
      },
      onDisconnected: async () => {
        seen.push('discard')
        disconnectStarted.resolve()
        await cleanup.promise
        seen.push('discarded')
      },
      createClient: () => fakeClient(() => stream),
      request: REQUEST,
      maxQueueSize: 2,
      logMetrics: true,
      logDrops: false,
      logSubscriptions: false,
    }),
    /RESOURCE_EXHAUSTED/,
  )

  await afterTurn()
  stream.emit('data', accountUpdate('1'))
  await firstStarted.promise
  stream.emit('data', accountUpdate('2'))
  stream.emit('data', accountUpdate('3'))
  stream.emit('data', accountUpdate('4')) // full, drops the newest update
  stream.emit('data', disconnected([{ slot: '2', bankId: '7' }]))
  await afterTurn()
  assert.deepEqual(seen, ['start:1'])
  first.resolve()
  await disconnectStarted.promise
  stream.emit('data', accountUpdate('2')) // replay while cleanup is pending
  await afterTurn()
  assert.deepEqual(seen, [
    'start:1',
    'finish:1',
    'update:2',
    'update:3',
    'discard',
  ])
  cleanup.resolve()
  await afterTurn()
  stream.emit('error', napiResourceExhausted())
  await terminal
  assert.equal(
    clearMetrics.mock.calls[0].arguments[0],
    setMetrics.mock.calls[0].result,
  )
  assert.deepEqual(seen.slice(-2), ['discarded', 'update:2'])
  assert.equal(
    warnings.mock.calls.filter(
      ({ arguments: args }) => args[0] === 'Update handler failed:',
    ).length,
    3,
  )
})

for (const overflow of [false, true]) {
  const reason = overflow ? 'disconnect reserve overflow' : 'RESOURCE_EXHAUSTED'
  test(
    reason + ' rejects promptly even when an update handler is stuck',
    async (t) => {
      t.mock.method(console, 'warn', () => {})
      const stream = new ScriptedStream([])
      const gate = Promise.withResolvers<void>()
      const started = Promise.withResolvers<void>()
      const afterTurn = () =>
        new Promise<void>((resolve) => setImmediate(resolve))
      const seen: string[] = []
      let subscriptions = 0
      const terminal = assert.rejects(
        runGeyser({
          createClient: () => {
            subscriptions++
            return fakeClient(() => stream)
          },
          request: REQUEST,
          maxQueueSize: 1,
          logDrops: false,
          logSubscriptions: false,
          onUpdate: (update) => {
            seen.push(update.account.slot)
            started.resolve()
            return gate.promise
          },
          onDisconnected: () => {
            seen.push('discard')
          },
        }),
        overflow ? /resync application state/i : /RESOURCE_EXHAUSTED/,
      )

      await afterTurn()
      stream.emit('data', accountUpdate('10'))
      await started.promise
      stream.emit('data', accountUpdate('11'))
      if (overflow) {
        // The first 64 control records fit above the ordinary queue limit.
        for (let i = 0; i < 65; i++) stream.emit('data', disconnected([]))
      } else {
        stream.emit('error', napiResourceExhausted())
      }
      stream.emit('data', accountUpdate('12'))
      // Terminal failures surface before the gate opens. The in-flight callback owns its promise.
      try {
        await Promise.race([
          terminal,
          afterTurn().then(() => {
            throw new Error('terminal error stalled')
          }),
        ])
      } finally {
        gate.resolve()
      }
      await afterTurn()
      assert.equal(subscriptions, 1)
      assert.deepEqual(seen, ['10'])
    },
  )
}

test('a position the server no longer has is given up, and the handler is told', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  const { fromSlots, seen } = await runScript([
    () => new ScriptedStream([accountUpdate('500')], napiUnavailable()),
    () =>
      new ScriptedStream(
        [],
        napiStatus(
          'Operation was attempted past the valid range',
          'broadcast from 499 is not available, last available: 700',
        ),
      ),
    () => new ScriptedStream([accountUpdate('900')], napiUnavailable()),
  ])
  assert.deepEqual(fromSlots, [undefined, '499', undefined, '899'])
  assert.deepEqual(seen, ['update:500', 'disconnected:null', 'update:900'])
})

test('a stream that falls silent is replaced; pings alone keep it', async (t) => {
  t.mock.method(console, 'error', () => {})
  let destroyed = 0
  let quietForMs = 0
  const { fromSlots } = await runScript(
    [
      () => {
        const stream = new ScriptedStream([accountUpdate('500')])
        let lastPing = 0
        for (let i = 1; i <= 5; i++) {
          setTimeout(() => {
            lastPing = Date.now()
            stream.emit('data', { type: 'Update', update: { ping: {} } })
          }, i * 150)
        }
        stream.destroy = () => {
          destroyed += 1
          quietForMs = Date.now() - lastPing
        }
        return stream
      },
    ],
    400,
  )
  assert.deepEqual(fromSlots, [undefined, '499'])
  assert.equal(destroyed, 1, 'the silent stream was left open')
  assert.ok(quietForMs >= 300, `replaced ${quietForMs} ms after a ping`)
})

test('a new subscription replays from the slot the stream named, not from the last update', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  // Filters that match rarely: the last update is long gone, the chain is at 5000.
  const { fromSlots } = await runScript([
    () =>
      new ScriptedStream(
        [accountUpdate('10'), disconnected([], '5000')],
        napiUnavailable(),
      ),
  ])
  assert.deepEqual(fromSlots, [undefined, '5000'])
})
