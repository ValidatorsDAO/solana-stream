import assert from 'node:assert/strict'
import { EventEmitter } from 'node:events'
import { test, type TestContext } from 'node:test'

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

const accountUpdate = (slot: string, bankId?: string) => ({
  type: 'Update',
  update: { filters: ['accounts'], account: { slot, bankId, account: {} } },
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
    getSlot: async () => {
      throw new Error('unary calls are disabled')
    },
    subscribeWithReconnect: async (request: any) => stream(request),
  }) as any

/** Delays pass on the clock, without the wait. Timeouts as well: turn the watchdog off. */
const { setTimeout: realSetTimeout } = globalThis
const skipDelays = (t: TestContext) => {
  let clock = 1_000_000
  t.mock.method(Date, 'now', () => clock)
  t.mock.method(globalThis, 'setTimeout', (run: () => void, ms = 0) =>
    realSetTimeout(() => {
      clock += ms
      run()
    }, 1),
  )
}
const ping = { type: 'Update', update: { ping: {} } }

/**
 * Runs the runner on one scripted stream per subscription. The one after the last ends it.
 * Returns the `fromSlot` of each subscription and what the handlers saw.
 */
const runScript = async (
  streams: Array<(() => ScriptedStream) | 'unreachable'>,
  options: Partial<Parameters<typeof runGeyser>[0]> = {},
  getSlot?: () => Promise<{ slot: string }>,
) => {
  const fromSlots: Array<string | undefined> = []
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
      if (streams[0] === 'unreachable') {
        streams.shift()
        throw new Error('failed to connect to gRPC endpoint')
      }
      const client = fakeClient((request) => {
        fromSlots.push(request.fromSlot)
        const next = streams.shift() as (() => ScriptedStream) | undefined
        return next ? next() : new ScriptedStream([], napiResourceExhausted())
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

const napiOutOfRange = (message: string) =>
  napiStatus('Operation was attempted past the valid range', message)

test('a position the server no longer has moves to the oldest slot it has, then to the tip, and the handler is told', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  skipDelays(t)
  const refuse = (slot: number, oldest: number) => () =>
    new ScriptedStream(
      [],
      napiOutOfRange(
        `broadcast from ${slot} is not available, last available: ${oldest}`,
      ),
    )
  const { fromSlots, seen } = await runScript(
    [
      () => new ScriptedStream([accountUpdate('500')], napiUnavailable()),
      refuse(499, 700),
      refuse(710, 720),
      () => new ScriptedStream([accountUpdate('900')], napiUnavailable()),
    ],
    // The request's own fromSlot is for the first subscription only.
    { request: { ...REQUEST, fromSlot: '100' } },
  )
  assert.deepEqual(fromSlots, ['100', '499', '710', undefined, '899'])
  assert.deepEqual(seen, ['update:500', 'lost:710', 'lost:null', 'update:900'])
})

test('a drop before the first update resumes from where the chain was, or is told', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  skipDelays(t)
  const drop = () => new ScriptedStream([ping], napiUnavailable())
  const at1000 = async () => ({ slot: '1000' })
  const known = await runScript([drop], {}, at1000)
  assert.deepEqual(known.fromSlots, [undefined, '1000'])
  assert.deepEqual(known.seen, [])

  const unknown = await runScript([drop])
  assert.deepEqual(unknown.fromSlots, [undefined, undefined])
  assert.deepEqual(unknown.seen, ['lost:null'])

  // A server that never answers GetSlot does not hold the stream up.
  const noAnswer = await runScript([drop], {}, () => new Promise(() => {}))
  assert.deepEqual(noAnswer.fromSlots, [undefined, undefined])
  assert.deepEqual(noAnswer.seen, ['lost:null'])

  // Nothing was open yet, so nothing is lost.
  const neverOpened = await runScript([
    () => {
      throw napiUnavailable()
    },
    () =>
      new ScriptedStream(
        [],
        napiStatus('Client specified an invalid argument', 'no such filter'),
      ),
  ])
  assert.deepEqual(neverOpened.fromSlots, [undefined, undefined, undefined])
  assert.deepEqual(neverOpened.seen, [])

  // At confirmed, a processed slot says nothing about the content.
  const slotUpdate = { type: 'Update', update: { slot: { slot: '2000' } } }
  const confirmed = await runScript(
    [() => new ScriptedStream([slotUpdate], napiUnavailable())],
    { request: { ...REQUEST, commitment: 1 } },
    at1000,
  )
  assert.deepEqual(confirmed.fromSlots, [undefined, '1000'])

  // The stream reconnected by itself, at the tip.
  const early = await runScript(
    [() => new ScriptedStream([disconnected([])], napiUnavailable())],
    {},
    at1000,
  )
  assert.deepEqual(early.seen, ['disconnected::null', 'lost:null'])
})

test('a stream that never says anything resumes from where the chain was', async (t) => {
  t.mock.method(console, 'error', () => {})
  const { fromSlots } = await runScript(
    [
      () => new ScriptedStream([]),
      () => new ScriptedStream([accountUpdate('1100')], napiUnavailable()),
    ],
    { idleTimeoutMs: 100 },
    async () => ({ slot: '1000' }),
  )
  assert.deepEqual(fromSlots, [undefined, '1000', '1099'])
})

test('a silence long after an update does not report its bank', async (t) => {
  t.mock.method(console, 'error', () => {})
  let clock = 1_000_000
  t.mock.method(Date, 'now', () => clock)
  const { fromSlots, seen } = await runScript(
    [
      () => {
        const stream = new ScriptedStream([accountUpdate('500', '7')])
        setTimeout(() => {
          clock += 10_000
          stream.emit('data', { type: 'Update', update: { ping: {} } })
        }, 50)
        return stream
      },
      () => new ScriptedStream([accountUpdate('600')], napiUnavailable()),
    ],
    { idleTimeoutMs: 200 },
  )
  assert.deepEqual(fromSlots, [undefined, '499', '599'])
  assert.deepEqual(seen, ['update:500', 'update:600'])
})

test('a slot that the server refuses for 2 minutes is given up, whatever it says', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  skipDelays(t)
  // The client reports its own reconnects, and a server can ping before it refuses.
  const refuse = () =>
    new ScriptedStream(
      [disconnected([], '499'), ping],
      napiStatus('Internal error', 'some other words'),
    )
  const { fromSlots, seen } = await runScript([
    () => new ScriptedStream([accountUpdate('500')], napiUnavailable()),
    // Neither a network that is down nor a server that is says anything about the slot.
    ...Array(10).fill('unreachable'),
    ...Array(10).fill(() => new ScriptedStream([], napiUnavailable())),
    // The delay between attempts is 30 s by now: at 0, 30, 60, 90 and 120 s.
    ...Array(5).fill(refuse),
    () => new ScriptedStream([accountUpdate('900')], napiUnavailable()),
  ])
  assert.deepEqual(fromSlots, [
    undefined,
    ...Array(15).fill('499'),
    undefined,
    '899',
  ])
  assert.equal(seen.filter((event) => event === 'lost:null').length, 1)
})

test('an error that does not blame the position keeps it', async (t) => {
  t.mock.method(console, 'error', () => {})
  skipDelays(t)
  const { fromSlots, seen } = await runScript([
    () =>
      new ScriptedStream(
        [accountUpdate('500')],
        napiOutOfRange(
          'Error, decoded message length too large: found 5 bytes, the limit is: 4 bytes',
        ),
      ),
    // Richat, to a client that reads too slowly.
    () => new ScriptedStream([accountUpdate('501')], napiOutOfRange('lagged')),
  ])
  assert.deepEqual(fromSlots, [undefined, '499', '500'])
  assert.deepEqual(seen, ['update:500', 'update:501'])
})

test('a stream that falls silent is replaced; pings alone keep it', async (t) => {
  t.mock.method(console, 'error', () => {})
  let destroyed = 0
  let quietForMs = 0
  const { fromSlots, seen } = await runScript(
    [
      () => {
        const stream = new ScriptedStream([accountUpdate('500', '7')])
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
      // The server still counts the silent connection against a limit.
      () => new ScriptedStream([], napiResourceExhausted()),
      () => new ScriptedStream([accountUpdate('500')], napiUnavailable()),
    ],
    { idleTimeoutMs: 400 },
  )
  assert.deepEqual(fromSlots, [undefined, '499', '499', '499'])
  assert.deepEqual(seen, ['update:500', 'disconnected:500/7:499', 'update:500'])
  assert.equal(destroyed, 1, 'the silent stream was left open')
  assert.ok(quietForMs >= 390, `replaced ${quietForMs} ms after a ping`)
})

test('an attempt that the runner gave up on opens no stream later', async (t) => {
  t.mock.method(console, 'error', () => {})
  const late = new ScriptedStream([])
  let lateDestroyed = false
  late.destroy = () => {
    lateDestroyed = true
  }
  const after = <T>(ms: number, value: T) =>
    new Promise<T>((resolve) => setTimeout(resolve, ms, value))
  let subscriptions = 0
  let answered = false
  const startedBeforeTheAnswer: boolean[] = []
  const attempts = [
    // Answers getVersion too late: the next attempt starts before, and nothing may be
    // subscribed after.
    {
      getVersion: () =>
        after(3000, {}).then(() => {
          answered = true
        }),
    },
    // Opens the stream too late: it must be closed.
    { subscribeWithReconnect: () => after(300, late) },
    {},
  ]
  await assert.rejects(
    runGeyser({
      onUpdate: () => {},
      createClient: () => {
        startedBeforeTheAnswer.push(!answered)
        const client = fakeClient(
          () =>
            new ScriptedStream([accountUpdate('1')], napiResourceExhausted()),
        )
        Object.assign(client, attempts.shift())
        const { subscribeWithReconnect } = client
        client.subscribeWithReconnect = (request: any) => {
          subscriptions += 1
          return subscribeWithReconnect(request)
        }
        return client
      },
      request: REQUEST,
      idleTimeoutMs: 100,
      logSubscriptions: false,
    }),
    /RESOURCE_EXHAUSTED/,
  )
  // The runner's delays before the last attempt outlast both late answers.
  assert.deepEqual(startedBeforeTheAnswer, [true, true, false])
  assert.equal(subscriptions, 2)
  assert.ok(lateDestroyed, 'the late stream was left open')
})

test('a new subscription replays from the slot the stream named, not from the last update', async (t) => {
  t.mock.method(console, 'warn', () => {})
  t.mock.method(console, 'error', () => {})
  skipDelays(t)
  // Filters that match rarely: the last update is long gone, the chain is at 5000.
  const { fromSlots, seen } = await runScript([
    () =>
      new ScriptedStream(
        [
          accountUpdate('10', '7'),
          disconnected([{ slot: '10', bankId: '7' }], '5000'),
        ],
        napiUnavailable(),
      ),
  ])
  assert.deepEqual(fromSlots, [undefined, '5000'])
  assert.deepEqual(seen, ['update:10', 'disconnected:10/7:5000'])
})
