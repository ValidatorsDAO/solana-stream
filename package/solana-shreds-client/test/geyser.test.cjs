// The Geyser part of the addon against a loopback server.
// SHREDS_CLIENT_BINDING=/path/to/package node --test test/geyser.test.cjs
const assert = require('node:assert/strict')
const { once } = require('node:events')
const http2 = require('node:http2')
const { resolve } = require('node:path')
const { after, test } = require('node:test')
const { setTimeout: sleep } = require('node:timers/promises')
const { setFlagsFromString } = require('node:v8')
const { runInNewContext } = require('node:vm')

const { GeyserConnection } = require(
  resolve(process.env.SHREDS_CLIENT_BINDING ?? `${__dirname}/../dist`),
)

const servers = []
after(() => servers.forEach((close) => close()))

/** Answers the n-th call (from 1) of any method with `answer(stream, headers, n)`. */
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
    stream.on('error', () => {})
    stream.respond(
      { ':status': 200, 'content-type': 'application/grpc' },
      { waitForTrailers: true },
    )
    stream.trailers = { 'grpc-status': '0' }
    stream.on('wantTrailers', () => stream.sendTrailers(stream.trailers))
    answer(stream, headers, ++calls)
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
/** A SubscribeUpdate with one filter of this name. */
const update = (name) => {
  const size = []
  for (let rest = name.length; rest > 0; rest >>= 7) {
    size.push((rest & 127) | (rest > 127 ? 128 : 0))
  }
  return Buffer.concat([Buffer.from([10, ...size]), Buffer.from(name)])
}
const named = (number) => update(String(number).padEnd(200, '.'))

/** Takes a batch apart. */
const updatesOf = ({ updates }) => {
  const bytes = Buffer.from(updates)
  const list = []
  for (let at = 0; at < bytes.length; ) {
    const end = at + 4 + bytes.readUInt32LE(at)
    list.push(bytes.subarray(at + 4, end))
    at = end
  }
  return list
}
const readAll = async (stream) => {
  const batches = []
  for (let batch; (batch = await stream.read()); ) batches.push(batch)
  return batches
}

test('every update arrives whole and in order, in a few batches', async () => {
  const sent = Array.from({ length: 5000 }, (_, number) => named(number))
  // More than the 4 MiB that a gRPC client takes by default.
  sent.push(update('x'.repeat(5_000_000)))
  const endpoint = await serve((stream) =>
    stream.end(Buffer.concat(sent.map(frame))),
  )
  const connection = await GeyserConnection.connect(endpoint)
  const batches = await readAll(await connection.subscribe())
  assert.deepEqual(batches.flatMap(updatesOf), sent)
  // 1 MB in batches of 64 KiB, and an update that crosses the limit is still in.
  assert.ok(batches.length < sent.length / 10, `${batches.length} batches`)
  const small = batches.slice(0, -1)
  assert.ok(small.every(({ updates }) => updates.length < 66_000))
})

test('an update does not wait for the next one', async () => {
  const endpoint = await serve((stream) => stream.write(frame(named(1))))
  const connection = await GeyserConnection.connect(endpoint)
  const stream = await connection.subscribe()
  assert.deepEqual(updatesOf(await stream.read()), [named(1)])
  stream.close()
})

test('a server that sends faster than the application reads has to wait', async () => {
  const big = frame(update('x'.repeat(16_000)))
  let written = 0
  const endpoint = await serve((stream) => {
    const write = () => {
      while (written < 4000) {
        written += 1
        if (!stream.write(big)) return stream.once('drain', write)
      }
      stream.end()
    }
    write()
  })
  const windows = {
    grpcInitialStreamWindowSize: 1 << 20,
    grpcInitialConnectionWindowSize: 1 << 20,
    grpcHttp2AdaptiveWindow: false,
  }
  const connection = await GeyserConnection.connect(endpoint, null, windows)
  const stream = await connection.subscribe()
  await sleep(500)
  // 64 MB in all. The window, the batch and the buffers of the sockets hold a few of them.
  const waiting = written
  assert.ok(waiting < 2000, `${waiting} updates sent`)
  assert.equal((await readAll(stream)).flatMap(updatesOf).length, 4000)
})

test('the end of a stream comes after its updates, with the causes of an error', async () => {
  const endpoint = await serve((stream) => {
    stream.trailers = { 'grpc-status': '8', 'grpc-message': 'too many' }
    stream.end(frame(named(1)))
  })
  const connection = await GeyserConnection.connect(endpoint)
  const stream = await connection.subscribe()
  assert.deepEqual(updatesOf(await stream.read()), [named(1)])
  await assert.rejects(stream.read(), ({ message, cause }) => {
    assert.equal(message, 'subscribe stream receive failed')
    assert.match(cause.message, /resource has been exhausted.*too many/)
    return true
  })
  assert.equal(await stream.read(), null)

  await assert.rejects(
    GeyserConnection.connect('http://127.0.0.1:1'),
    ({ message, cause }) =>
      message === 'failed to connect to gRPC endpoint' && cause !== undefined,
  )
})

test('close() ends the subscription at the server, a read that waits, and writing', async () => {
  let closed
  const gone = new Promise((resolve) => (closed = resolve))
  const endpoint = await serve((stream) => stream.on('close', closed))
  const connection = await GeyserConnection.connect(endpoint)
  const stream = await connection.subscribe()
  const waiting = stream.read()
  await sleep(100)
  stream.close()
  assert.equal(await waiting, null)
  await gone
  await assert.rejects(
    stream.writeRaw(Buffer.alloc(0)),
    /Cannot write to a closed subscription stream/,
  )
})

test('nothing arrives after close(), however busy the stream is', async () => {
  const updates = Buffer.concat(Array(500).fill(frame(named(1))))
  const endpoint = await serve((stream) => {
    const write = () => {
      while (stream.writable && stream.write(updates));
      stream.once('drain', write)
    }
    write()
  })
  for (let round = 0; round < 200; round += 1) {
    // One for each round: the server of Node.js before 24.24 refuses new streams on a connection
    // where many were cancelled.
    const connection = await GeyserConnection.connect(endpoint)
    const stream = await connection.subscribe()
    assert.ok(await stream.read())
    // The task fills the next batch now. Close at another moment of that in each round.
    const moment = performance.now() + (round % 20) / 100
    while (performance.now() < moment);
    stream.close()
    // Not assert.equal(): its message would compare a batch with null, line by line.
    assert.ok((await stream.read()) === null, `round ${round}`)
  }
})

test('a stream that the application lets go of ends at the server', async () => {
  let closed
  const gone = new Promise((resolve) => (closed = resolve))
  const endpoint = await serve((stream) => stream.on('close', closed))
  const connection = await GeyserConnection.connect(endpoint)
  await connection.subscribe()
  setFlagsFromString('--expose-gc')
  const collect = setInterval(runInNewContext('gc'), 20)
  await gone
  clearInterval(collect)
})

test('writeRaw sends another request, and the token and the first request arrive', async () => {
  const request = Buffer.from([48, 1]) // commitment: confirmed
  const bytes = []
  let arrived
  const both = new Promise((resolve) => (arrived = resolve))
  let token
  const endpoint = await serve((stream, headers) => {
    token = headers['x-token']
    stream.on('data', (chunk) => {
      bytes.push(chunk)
      const all = Buffer.concat(bytes)
      if (all.length === 14) arrived(all)
    })
  })
  const connection = await GeyserConnection.connect(endpoint, 'token')
  const stream = await connection.subscribe(request)
  await stream.writeRaw(request)
  assert.deepEqual(await both, Buffer.concat([frame(request), frame(request)]))
  assert.equal(token, 'token')
  await assert.rejects(stream.writeRaw(Buffer.from([255])), /invalid request/)
  stream.close()
})

test('a stream that reconnects tells where the connection dropped', async () => {
  const endpoint = await serve((stream, _, call) => {
    if (call === 1) return stream.end(frame(named(1)))
    stream.write(frame(named(2)))
  })
  const connection = await GeyserConnection.connect(endpoint, null, null, {
    backoff: { initialIntervalMs: 1 },
    policy: 'NoReplay',
  })
  const stream = await connection.subscribeWithReconnect()
  // All of it is there before the first read, and still comes in its order.
  await sleep(300)
  const seen = []
  while (seen.length < 3) {
    const batch = await stream.read()
    seen.push(...updatesOf(batch))
    if (batch.disconnected) seen.push(batch.disconnected)
  }
  assert.deepEqual(seen, [named(1), { partialBanks: [] }, named(2)])
  stream.close()

  for (const options of [
    { enabled: true },
    { policy: 'NoReplay', slotsBehind: 1 },
    { policy: 'Never' },
    { backoff: { multiplier: 0.5 } },
  ]) {
    await assert.rejects(
      GeyserConnection.connect(endpoint, null, null, options),
      { code: 'InvalidArg' },
    )
  }
})

test('a read ends when the task that receives fails', async () => {
  const endpoint = await serve((stream) => stream.end())
  // Too long for a duration: yellowstone-grpc-client 17.0.0 panics when it computes the next
  // delay.
  const backoff = { initialIntervalMs: 1000, multiplier: 1e300 }
  const connection = await GeyserConnection.connect(endpoint, null, null, {
    backoff,
  })
  const stream = await connection.subscribeWithReconnect()
  const readToTheEnd = async () => {
    while (await stream.read());
  }
  await assert.rejects(readToTheEnd(), /reconnect stream receive panicked/)
})

test('call() asks a method with one answer', async () => {
  const endpoint = await serve((stream, headers) => {
    assert.equal(headers[':path'], '/geyser.Geyser/GetSlot')
    stream.end(frame(Buffer.from([8, 42]))) // slot: 42
  })
  const connection = await GeyserConnection.connect(endpoint)
  const answer = await connection.call('getSlot', Buffer.alloc(0))
  assert.deepEqual([...answer], [8, 42])
  await assert.rejects(connection.call('getGold', Buffer.alloc(0)), {
    code: 'InvalidArg',
  })
})
