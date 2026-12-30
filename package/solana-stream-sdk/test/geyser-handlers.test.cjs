// GeyserClient gets many updates at once and hands them over one by one. A handler must not
// notice: what it awaits, its timers and what it keeps are as with the upstream Client.
const assert = require('node:assert/strict')

const { once } = require('node:events')

const { after, before, test } = require('node:test')

const pair = require('./both-clients.cjs')

const { both, listen, serve, slots, updates } = pair

before(pair.load)
after(pair.stop)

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
  const [, GeyserClient] = pair.clients
  for (const [method, code] of [
    ['subscribe', 0],
    ['subscribe', 8],
    ['subscribeWithReconnect', 3],
  ]) {
    const endpoint = await serve((call) => {
      slots(100)(call)
      call.end(code, 'too many')
    })

    const client = new GeyserClient(endpoint)
    await client.connect()
    let seen = 0
    const read = async () => {
      for await (const event of await client[method]({ slots: { s: {} } })) {
        const { slot } = event.update ?? event
        await new Promise((resolve) => setTimeout(resolve, 1))
        assert.equal(slot.slot, String((seen += 1)))
      }
    }

    if (code === 0) await read()
    else await assert.rejects(read(), /stream receive failed/)
    assert.equal(seen, 100)
  }
})

test('a handler that awaits setImmediate() misses nothing', async () => {
  // Several batches, so that updates and the end also come as the first of a batch.
  const [, GeyserClient] = pair.clients
  const answer = async (call) => {
    for (let sent = 0; sent < 500; sent += 25) {
      slots(25, sent)(call)
      await new Promise(setImmediate)
    }
    call.end()
  }

  const open = async () => {
    const client = new GeyserClient(await serve(answer))
    await client.connect()
    return client.subscribe()
  }
  // Where the order is wrong only at the edge of a batch, most streams are lucky.
  for (let round = 0; round < 60; round += 1) {
    const stream = await open()
    for (let slot = 1; slot <= 500; slot += 1) {
      const [update] = await once(stream, 'data')
      assert.equal(update.slot.slot, String(slot))
      await new Promise(setImmediate)
    }

    const pausing = await open()
    pausing.on('data', () => {
      pausing.pause()
      setImmediate(() => pausing.resume())
    })

    const events = await listen(pausing)
    assert.equal(events.length, 501)
    assert.equal(events.at(-1), 'end')
  }
})

test('timers run while a slow handler works through many updates', async () => {
  for (const Client of pair.clients) {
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
