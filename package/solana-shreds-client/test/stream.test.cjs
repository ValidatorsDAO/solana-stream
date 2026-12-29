// The addon against a loopback Shredstream server.
// SHREDS_CLIENT_BINDING=/path/to/package node --test test/stream.test.cjs
const assert = require('node:assert/strict')
const { once } = require('node:events')
const http2 = require('node:http2')
const { resolve } = require('node:path')
const { after, test } = require('node:test')

const { ShredsClient, ShredsQuicNativeClient } = require(
  resolve(process.env.SHREDS_CLIENT_BINDING ?? `${__dirname}/../dist`),
)

/** One gRPC frame with an Entry of this slot (below 128) and no bytes. */
const frame = (slot) => Buffer.from([0, 0, 0, 0, 2, 8, slot])
const servers = []
after(() => servers.forEach((close) => close()))

/** Serves the n-th subscription (from 1) with `answer(stream, n)`; returns its address. */
const serve = async (answer) => {
  const server = http2.createServer()
  const sessions = new Set()
  servers.push(() => {
    for (const session of sessions) session.destroy()
    server.close()
  })
  let subscriptions = 0
  server.on('session', (session) => sessions.add(session))
  server.on('stream', (stream) => {
    stream.on('error', () => {})
    stream.respond(
      { ':status': 200, 'content-type': 'application/grpc' },
      { waitForTrailers: true },
    )
    stream.on('wantTrailers', () => stream.sendTrailers({ 'grpc-status': '0' }))
    stream.resume()
    answer(stream, ++subscriptions)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  return `http://127.0.0.1:${server.address().port}`
}

/**
 * Subscribes until it has this many entries and statuses. They are kept apart: the order
 * between the two callbacks is not guaranteed.
 */
const record = (t, endpoint, count, options) => {
  const slots = []
  const statuses = []
  let finish
  const done = new Promise((resolve) => (finish = resolve))
  const check = () => {
    if (slots.length + statuses.length >= count) finish()
  }
  const stream = new ShredsClient(endpoint).subscribeEntries(
    '{}',
    (error, json) => {
      slots.push(error ?? JSON.parse(json).slot)
      check()
    },
    (status) => {
      statuses.push(status)
      check()
    },
    options,
  )
  t.after(() => stream.close())
  return { slots, statuses, stream, done }
}
const connected = { state: 'connected' }
const ended = { state: 'disconnected', reason: 'the server ended the stream' }

test('the end of a stream, and a server that is not there, reach the application', async (t) => {
  const endpoint = await serve((stream) => stream.end(frame(1)))
  const open = record(t, endpoint, 3)
  await open.done
  assert.deepEqual(open.slots, [1])
  assert.deepEqual(open.statuses, [connected, ended])

  const refused = record(t, 'http://127.0.0.1:1', 1)
  await refused.done
  assert.match(refused.statuses[0].reason, /Connection error.*refused/i)
  assert.equal(refused.statuses[0].retryInMs, undefined)
})

test('subscribeEntriesBinary hands over the bytes, and the rest works as with JSON', async (t) => {
  // Slot 300, a length of 200: both take two bytes. Every value of a byte is in there.
  const entries = Buffer.from(
    Array.from({ length: 200 }, (_, i) => (i * 7) % 256),
  )
  const head = Buffer.from([0, 0, 0, 0, 206, 8, 0xac, 2, 18, 0xc8, 1])
  const endpoint = await serve((stream) =>
    stream.end(Buffer.concat([head, entries, frame(1)])),
  )
  const updates = []
  const statuses = []
  await new Promise((resolve) => {
    const stream = new ShredsClient(endpoint).subscribeEntriesBinary(
      '{}',
      (error, update) => {
        updates.push(error ?? update)
        if (updates.length + statuses.length === 4) resolve()
      },
      (status) => {
        statuses.push(status)
        if (updates.length + statuses.length === 4) resolve()
      },
    )
    t.after(() => stream.close())
  })
  assert.deepStrictEqual(updates, [
    { slot: 300, entries: new Uint8Array(entries) },
    { slot: 1, entries: new Uint8Array(0) },
  ])
  assert.deepEqual(statuses, [connected, ended])
  // The bytes are in memory of JavaScript: a buffer on loan could not move to a thread, and
  // a worker that ends with messages in the queue would leave them behind.
  const [{ entries: arrived }] = updates
  const moved = structuredClone(arrived, { transfer: [arrived.buffer] })
  assert.deepStrictEqual(moved, new Uint8Array(entries))
})

test('an argument in the wrong place throws', () => {
  const client = new ShredsClient('http://127.0.0.1:1')
  const options = { reconnect: true }
  assert.throws(
    () => client.subscribeEntries('{}', () => {}, options),
    /onStatusCallback must be a function/,
  )
  assert.throws(
    () => client.subscribeEntries('{}', options),
    /onReceiveCallback must be a function/,
  )
})

test('the delay doubles while a server ends every stream at once', async (t) => {
  const endpoint = await serve((stream) => stream.end())
  const { done, statuses } = record(t, endpoint, 6, { reconnect: true })
  await done
  const delays = statuses.map((status) => status.retryInMs).filter(Boolean)
  assert.deepEqual(delays, [200, 400, 800])
})

test('a server that does not answer ends the attempt', async (t) => {
  const server = require('node:net').createServer(() => {})
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => server.close())
  const endpoint = `http://127.0.0.1:${server.address().port}`
  const { done, statuses } = record(t, endpoint, 1, { idleTimeoutMs: 300 })
  await done
  assert.deepEqual(statuses, [
    { state: 'disconnected', reason: 'no answer for 300ms' },
  ])
})

test('with reconnect, it subscribes again', async (t) => {
  const endpoint = await serve((stream, n) => {
    if (n === 1) stream.end(frame(1))
    else stream.write(frame(2))
  })
  const { done, slots, statuses } = record(t, endpoint, 5, { reconnect: true })
  await done
  assert.deepEqual(slots, [1, 2])
  assert.deepEqual(statuses, [
    connected,
    { ...ended, retryInMs: 200 },
    connected,
  ])
})

test('a stream that falls silent ends', async (t) => {
  const endpoint = await serve((stream) => stream.write(frame(1)))
  const { done, statuses } = record(t, endpoint, 3, { idleTimeoutMs: 300 })
  await done
  assert.deepEqual(statuses, [
    connected,
    { state: 'disconnected', reason: 'nothing received for 300ms' },
  ])
})

test('close() ends the subscription and does not reconnect', async (t) => {
  let subscriptions = 0
  let closed
  const closedByClient = new Promise((resolve) => (closed = resolve))
  const endpoint = await serve((stream, n) => {
    subscriptions = n
    stream.on('close', closed)
    stream.write(frame(1))
  })
  const { done, statuses, stream } = record(t, endpoint, 2, {
    reconnect: true,
  })
  await done
  stream.close()
  await closedByClient
  await new Promise((resolve) => setTimeout(resolve, 500))
  assert.equal(subscriptions, 1)
  assert.deepEqual(statuses, [connected])
})

test('ShredsQuicNativeClient validates arguments and reports unreachable QUIC endpoints via onStatus', async (t) => {
  const quic = new ShredsQuicNativeClient('127.0.0.1:1')
  assert.throws(
    () => quic.subscribeTransactionsBinary('', { reconnect: true }),
    /onReceiveCallback must be a function/,
  )
  assert.throws(
    () =>
      quic.subscribeTransactionsBinary('', () => {}, null, {
        pinnedEd25519PubkeyHex: 'zz',
      }),
    /pinnedEd25519PubkeyHex must be exactly 64 hex characters/,
  )

  const statuses = []
  await new Promise((resolve) => {
    const stream = quic.subscribeTransactionsBinary(
      JSON.stringify({
        transactions: {
          target: { accountInclude: ['6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P'] },
        },
      }),
      () => {},
      (status) => {
        statuses.push(status)
        if (status.state === 'disconnected') resolve()
      },
      { connectTimeoutMs: 250 },
    )
    t.after(() => stream.close())
  })
  assert.equal(statuses.length, 1)
  assert.equal(statuses[0].state, 'disconnected')
  assert.equal(statuses[0].retryInMs, undefined)
})
