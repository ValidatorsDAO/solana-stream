import assert from 'node:assert/strict'
import test from 'node:test'
import {
  REQUEST,
  SERVER_MESSAGE,
  ScriptedStream,
  accountUpdate,
  disconnected,
  fakeClient,
  napiResourceExhausted,
  napiStatus,
  napiUnavailable,
  runScript,
  skipDelays,
  napiOutOfRange,
} from './geyserRunner.helpers'

import { runGeyser } from '../src/lib/geyserRunner'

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


test('a position the server no longer has moves to the oldest slot it has, and the handler is told', async (t) => {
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
  const drop = (slot: string) => () =>
    new ScriptedStream([accountUpdate(slot)], napiUnavailable())
  // The request's own fromSlot is for the first subscription only.
  const request = { ...REQUEST, fromSlot: '100' }
  const away = () => new ScriptedStream([], napiUnavailable())
  const oldest = await runScript(
    [drop('500'), away, away, away, refuse(499, 700), drop('900')],
    { request },
  )
  const kept = Array(4).fill('499')
  assert.deepEqual(oldest.fromSlots, ['100', ...kept, '710', '899'])
  // The oldest slots go while the runner waits: the long delays of the cut are over.
  assert.equal(oldest.startedAt[5] - oldest.startedAt[4], 1000)
  // Told when the stream continues, so that what the handler loads reaches into it.
  assert.deepEqual(oldest.seen, ['update:500', 'lost:710', 'update:900'])

  // The server moved on in the meantime: do not chase it.
  const tip = await runScript(
    [drop('500'), refuse(499, 700), refuse(710, 720), drop('900')],
    { request },
  )
  assert.deepEqual(tip.fromSlots, ['100', '499', '710', undefined, '899'])
  assert.deepEqual(tip.seen, ['update:500', 'lost:null', 'update:900'])
})

