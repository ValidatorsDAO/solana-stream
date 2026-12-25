// GeyserClient has a connection of its own. Everything an application sees has to be what the
// upstream Client shows, so each case plays the same server to both and compares.
const assert = require('node:assert/strict')
const { once } = require('node:events')
const http2 = require('node:http2')
const { after, before, test } = require('node:test')

let clients, upstream
before(async () => {
  upstream = await import('@triton-one/yellowstone-grpc')
  const { GeyserClient } = await import('../dist/geyser-client.js')
  clients = [upstream.default, GeyserClient]
})
const servers = []
after(() => servers.forEach((close) => close()))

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

test('a stream has the same updates, then the same end', async () => {
  const sent = updates()
  const answer = (code, message) => (call) => {
    call.send(...sent)
    call.end(code, message)
  }
  const play = async (client) => listen(await client.subscribe())
  const ended = await both(answer(), play)
  assert.equal(ended.length, sent.length + 1)
  assert.equal(ended.at(-1), 'end')
  const failed = await both(answer(8, 'too many streams'), play)
  assert.match(failed.at(-1).cause.message, /too many streams/)
})

test('a stream can be read with for await, and ends early', async () => {
  const sent = updates()
  const answer = (call) => {
    call.send(...sent)
    call.end()
  }
  const whole = await both(answer, async (client) => {
    const seen = []
    for await (const update of await client.subscribe()) seen.push(update)
    return seen
  })
  assert.equal(whole.length, sent.length)
  await both(answer, async (client) => {
    const stream = await client.subscribe()
    for await (const update of stream) {
      assert.ok(update)
      break
    }
    const error = await new Promise((resolve) => stream.write({}, resolve))
    return [stream.destroyed, problem(error)]
  })
})

/** Sends this many updates at once, with the numbers from 1 on as their slots. */
const slots = (count) => (call) => {
  const { SubscribeUpdate } = upstream
  const update = (slot) =>
    SubscribeUpdate.encode(
      SubscribeUpdate.fromPartial({ slot: { slot: String(slot) } }),
    ).finish()
  call.send(...Array.from({ length: count }, (_, i) => update(i + 1)))
}

test('what a handler awaits is done before the next update', async () => {
  const [total, seen] = await both(slots(1000), async (client) => {
    const stream = await client.subscribe()
    // Keeps the count over two awaits, like a handler that looks something up in a cache.
    const lookUp = async () => (async () => {})()
    let total = 0
    stream.on('data', async () => {
      const before = total
      await lookUp()
      total = before + 1
    })
    const seen = []
    while (seen.at(-1) !== '1000') {
      const [{ slot }] = await once(stream, 'data')
      seen.push(slot.slot)
    }
    await new Promise(setImmediate)
    stream.destroy()
    return [total, seen]
  })
  assert.equal(total, 1000)
  assert.equal(seen.length, 1000)
})

test('a slow reader gets every update before the end or the error', async () => {
  // The upstream client drops up to 15 updates here, and throws even after a clean end.
  const [, GeyserClient] = clients
  for (const code of [0, 8]) {
    const endpoint = await serve((call) => {
      slots(100)(call)
      call.end(code, 'too many')
    })
    const client = new GeyserClient(endpoint)
    await client.connect()
    let seen = 0
    const read = async () => {
      for await (const { slot } of await client.subscribe()) {
        await new Promise((resolve) => setTimeout(resolve, 1))
        assert.equal(slot.slot, String((seen += 1)))
      }
    }
    if (code === 0) await read()
    else await assert.rejects(read(), /subscribe stream receive failed/)
    assert.equal(seen, 100)
  }
})

test('timers run while a slow handler works through many updates', async () => {
  for (const Client of clients) {
    const client = new Client(await serve(slots(200)))
    await client.connect()
    const stream = await client.subscribe()
    let ticks = 0
    const timer = setInterval(() => (ticks += 1), 1)
    await new Promise((resolve) => {
      stream.on('data', ({ slot }) => {
        const end = performance.now() + 1
        while (performance.now() < end);
        if (slot.slot === '200') resolve()
      })
    })
    clearInterval(timer)
    stream.destroy()
    assert.ok(ticks > 50, `${Client.name}: ${ticks} ticks in 200 ms`)
  }
})

test('what an application keeps of an update holds no more than the update', async () => {
  const sent = updates()
  const largest = Math.max(...sent.map(({ length }) => length))
  const small = sent.at(-2).length
  await both(
    (call) => {
      call.send(...sent)
      call.end()
    },
    async (client) => {
      for await (const { account, transaction } of await client.subscribe()) {
        const bytes = account?.account.data ?? transaction?.transaction.signature
        const held = bytes?.buffer.byteLength ?? 0
        assert.ok(held <= (account ? largest : small), `${held} bytes`)
      }
    },
  )
})

test('channel options reach the connection, and destroy() the server', async () => {
  const windows = { grpcInitialStreamWindowSize: 3 << 20 }
  await both(
    (call) => {
      call.send(Buffer.from([8, call.window >> 20]))
      call.end()
    },
    async (client) => {
      const { slot } = await client.getSlot()
      assert.equal(slot, '3') // MiB
    },
    undefined,
    { ...windows, grpcHttp2AdaptiveWindow: false },
  )
  let closed
  const [, GeyserClient] = clients
  const client = new GeyserClient(await serve((call) => (closed = call.closed)))
  // A proxy around the client, as some tools for tracing make one, works too.
  await new Proxy(client, {}).connect()
  const stream = await client.subscribe()
  stream.destroy()
  await closed
})

test('the token and the requests reach the server, and a wrong one does not', async () => {
  const request = { slots: { s: { filterByCommitment: true } }, commitment: 1 }
  const memcmp = { a: { filters: [{ memcmp: { offset: '0' } }] } }
  const wrong = [
    { accounts: memcmp },
    { accounts: { a: { filters: [{}] } } },
    { accounts: { a: { filters: [{ lamports: {} }] } } },
    { slots: { __reconn: {} } },
    { transactions: { t: { cuckooAccountInclude: { bucketCount: 3 } } } },
    { blocks: { b: { cuckooAccountInclude: { entriesPerBucket: 4 } } } },
  ]
  const [, ...problems] = await both(
    (call) => {
      call.onMessage = () => {
        if (call.received.length < 2) return
        const got = [call.token, ...call.received.map(String)]
        call.end(3, JSON.stringify(got))
      }
    },
    async (client) => {
      const stream = await client.subscribe(request)
      const events = listen(stream)
      stream.write(request)
      const results = [await events]
      for (const request of wrong) {
        results.push(await client.subscribe(request).catch(problem))
      }
      return results
    },
    'secret',
  )
  for (const { code, message } of problems) {
    assert.equal(code, 'InvalidArg')
    assert.match(message, /^invalid subscribe request/)
  }
})

test('a stream that reconnects has the same events', async () => {
  const { SubscribeUpdate } = upstream
  const slot = (slot) =>
    Buffer.from(
      SubscribeUpdate.encode(
        SubscribeUpdate.fromPartial({
          filters: ['s'],
          transaction: { slot, bankId: slot, transaction: {} },
        }),
      ).finish(),
    )
  const events = await both(
    (call, number) => {
      call.send(slot(String(number)), slot(String(number + 1)))
      call.end(number < 3 ? 14 : 3, 'gone')
    },
    async (client) =>
      listen(
        await client.subscribeWithReconnect({
          transactions: { s: {} },
          fromSlot: '1',
        }),
      ),
    undefined,
    undefined,
    { backoff: { initialIntervalMs: 1, maxRetries: 5 } },
  )
  const drops = events.filter(({ type }) => type === 'Disconnected')
  assert.deepEqual(
    drops.map(({ replayFromSlot }) => replayFromSlot),
    ['1', '1'],
  )
})

test('the methods with one answer, and their errors, are the same', async () => {
  const { GetSlotResponse, GetVersionResponse, PongResponse } = upstream
  const answers = {
    GetSlot: GetSlotResponse.encode({ slot: '42' }).finish(),
    GetVersion: GetVersionResponse.encode({ version: 'v' }).finish(),
    Ping: PongResponse.encode({ count: 7 }).finish(),
    GetBlockHeight: Buffer.from([8, 41]),
    GetLatestBlockhash: Buffer.from([8, 40, 18, 1, 104, 24, 39]),
    IsBlockhashValid: Buffer.from([8, 40, 16, 1]),
    SubscribeReplayInfo: Buffer.from([8, 30]),
  }
  const play = async (client) => [
    await client.getSlot(1).catch(problem),
    await client.getVersion().catch(problem),
    await client.ping(7).catch(problem),
    await client.getBlockHeight().catch(problem),
    await client.getLatestBlockhash(2).catch(problem),
    await client.isBlockhashValid('hash').catch(problem),
    await client.subscribeReplayInfo().catch(problem),
    await client
      .subscribeDeshred()
      .then((stream) => listen(stream))
      .catch(problem),
  ]
  const answered = await both((call) => {
    if (answers[call.method]) call.send(Buffer.from(answers[call.method]))
    call.end()
  }, play)
  assert.deepEqual(answered[0], { slot: '42' })
  await both((call) => call.end(12, 'not here'), play)
})

test('a server that is not there is the same error, and so are wrong options', async () => {
  for (const options of [
    ['http://127.0.0.1:1'],
    ['not a url'],
    ['http://127.0.0.1:1', 'line\nbreak'],
    ['http://127.0.0.1:1', undefined, undefined, { enabled: true }],
    ['http://127.0.0.1:1', undefined, undefined, { slotsBehind: 1, policy: 'NoReplay' }],
    ['http://127.0.0.1:1', undefined, undefined, { backoff: { multiplier: 0 } }],
  ]) {
    const [first, second] = await Promise.all(
      clients.map((Client) => new Client(...options).connect().catch(problem)),
    )
    assert.ok(first.message)
    assert.deepStrictEqual(second, first)
  }
  for (const Client of clients) {
    await assert.rejects(new Client('http://127.0.0.1:1').getSlot(), {
      message: 'Client not connected. Call connect() first',
    })
  }
})
