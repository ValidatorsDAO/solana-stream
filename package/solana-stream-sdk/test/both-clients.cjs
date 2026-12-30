// Plays the same server to the upstream Client and to GeyserClient, for the tests that compare
// the two.
const assert = require('node:assert/strict')

const { once } = require('node:events')

const http2 = require('node:http2')

let clients
let upstream
const load = async () => {
  upstream = await import('@triton-one/yellowstone-grpc')

  const { GeyserClient } = await import('../dist/geyser-client.js')
  clients = [upstream.default, GeyserClient]
}

const servers = []
const stop = () => servers.forEach((close) => close())

/** Serves the n-th call (from 1) with `answer(call, n)`; `call.received` has the messages. */
const serve = async (answer) => {
  const server = http2.createServer()

  const sessions = new Set()
  servers.push(() => {
    for (const session of sessions) session.destroy()
    server.close()
  })
  let calls = 0
  server.on('session', (session) => sessions.add(session))
  server.on('stream', (stream, headers) => {
    const call = {
      method: headers[':path'].split('/').pop(),
      token: headers['x-token'],
      window: stream.session.remoteSettings.initialWindowSize,
      closed: once(stream, 'close'),
      received: [],
      send: (...messages) => stream.write(Buffer.concat(messages.map(frame))),
      end: (code = 0, message = '') => {
        stream.trailers = { 'grpc-status': code, 'grpc-message': message }
        stream.end()
      },
    }
    stream.on('error', () => {})
    stream.on('wantTrailers', () => stream.sendTrailers(stream.trailers))
    let bytes = Buffer.alloc(0)
    stream.on('data', (chunk) => {
      bytes = Buffer.concat([bytes, chunk])
      while (bytes.length >= 5 && bytes.length >= 5 + bytes.readUInt32BE(1)) {
        const end = 5 + bytes.readUInt32BE(1)
        call.received.push(bytes.subarray(5, end))
        bytes = bytes.subarray(end)
        call.onMessage?.()
      }
    })
    stream.respond(
      { ':status': 200, 'content-type': 'application/grpc' },
      { waitForTrailers: true },
    )
    answer(call, ++calls)
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  return `http://127.0.0.1:${server.address().port}`
}

const frame = (message) => {
  const head = Buffer.alloc(5)
  head.writeUInt32BE(message.length, 1)
  return Buffer.concat([head, message])
}

/** An error and its causes, without what differs from run to run. */
const problem = (error) =>
  error && {
    code: error.code,
    message: error.message.replace(/127\.0\.0\.1:\d+/, 'server'),
    cause: problem(error.cause),
  }
/** Everything a stream emits, in order. */
const listen = async (stream) => {
  const events = []
  stream.on('data', (update) => events.push(update))
  stream.on('end', () => events.push('end'))
  stream.on('error', (error) => events.push(problem(error)))
  await new Promise((resolve) => stream.on('close', resolve))
  return events
}
/** Runs `play(client)` with each of the two clients, and returns what both gave. */
const both = async (answer, play, ...options) => {
  const results = []
  for (const Client of clients) {
    const client = new Client(await serve(answer), ...options)
    await client.connect()
    results.push(await play(client))
  }
  // Strict: a Buffer is not a Uint8Array here.
  assert.deepStrictEqual(results[1], results[0])
  return results[1]
}

const bytes = (length, value) => Buffer.alloc(length, value)
/** One update of each kind, and enough transactions for several batches. */
const updates = () => {
  const transaction = (index) => ({
    filters: ['mine', 'all'],
    createdAt: new Date(1766620800123),
    transaction: {
      slot: '18446744073709551615',
      transaction: {
        signature: bytes(64, index),
        index: String(index),
        transaction: {
          signatures: [bytes(64, index)],
          message: {
            header: { numRequiredSignatures: 1 },
            accountKeys: [bytes(32, 1), bytes(32, 2)],
            recentBlockhash: bytes(32, 3),
            instructions: [
              { programIdIndex: 1, accounts: bytes(1, 0), data: bytes(300, 4) },
            ],
            versioned: true,
          },
        },
        meta: { err: { err: bytes(4, 5) }, fee: '5000', logMessages: ['ok'] },
      },
    },
  })

  const all = [
    { slot: { slot: '7', parent: '6', status: 2 } },
    { account: { account: { pubkey: bytes(32, 9), data: bytes(0) } } },
    { account: { account: { data: bytes(200_000, 8), lamports: '1' } } },
    { blockMeta: { slot: '7', blockhash: 'hash' } },
    { ping: {} },
    ...Array.from({ length: 500 }, (_, index) => transaction(index % 256)),
    { pong: { id: 3 } },
  ]
  const { SubscribeUpdate } = upstream
  return all.map((update) =>
    Buffer.from(
      SubscribeUpdate.encode(SubscribeUpdate.fromPartial(update)).finish(),
    ),
  )
}

/** Sends this many updates at once, with the numbers after `last` as their slots. */
const slots = (count, last = 0) => (call) => {
  const { SubscribeUpdate } = upstream
  const update = (slot) =>
    SubscribeUpdate.encode(
      SubscribeUpdate.fromPartial({ slot: { slot: String(slot) } }),
    ).finish()
  call.send(...Array.from({ length: count }, (_, i) => update(last + i + 1)))
}

module.exports = {
  ...{ both, bytes, listen, load, problem, serve, slots, stop, updates },
  // Both are there after load().
  get clients() {
    return clients
  },
  get upstream() {
    return upstream
  },
}
