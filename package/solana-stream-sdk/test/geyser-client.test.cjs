// GeyserClient has a connection of its own. Everything an application sees has to be what the
// upstream Client shows, so each case plays the same server to both and compares.
const assert = require('node:assert/strict')

const { after, before, test } = require('node:test')

const pair = require('./both-clients.cjs')

const { both, listen, problem, serve, updates } = pair

before(pair.load)
after(pair.stop)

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
  const [, GeyserClient] = pair.clients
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
  const { SubscribeUpdate } = pair.upstream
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
  const { GetSlotResponse, GetVersionResponse, PongResponse } = pair.upstream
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
      pair.clients.map((Client) => new Client(...options).connect().catch(problem)),
    )
    assert.ok(first.message)
    assert.deepStrictEqual(second, first)
  }

  for (const Client of pair.clients) {
    await assert.rejects(new Client('http://127.0.0.1:1').getSlot(), {
      message: 'Client not connected. Call connect() first',
    })
  }
})
