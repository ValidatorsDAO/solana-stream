import assert from 'node:assert/strict'
import test from 'node:test'
import {
  REQUEST,
  ScriptedStream,
  accountUpdate,
  disconnected,
  fakeClient,
  napiResourceExhausted,
  napiStatus,
  napiUnavailable,
  ping,
  runScript,
  skipDelays,
  napiOutOfRange,
} from './geyserRunner.helpers'
import { runGeyser } from '../src/lib/geyserRunner'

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
    () => new ScriptedStream([], napiStatus('Internal error', 'other')),
  ])
  assert.deepEqual(fromSlots, [undefined, '499', '500', '500'])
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
