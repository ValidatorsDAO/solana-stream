// Loopback Shredstream -> native addon -> the bytes of the entries in JavaScript.
// node bench/stream.cjs /absolute/path/to/addon.node [bytes] [messages] [burst] [binary]
// `binary` measures subscribeEntriesBinary. What an application does with the update is in
// both: with JSON, it has to parse the text to get at the bytes.
const assert = require('node:assert/strict')

const http2 = require('node:http2')

const { once } = require('node:events')

const { performance } = require('node:perf_hooks')

const { resolve } = require('node:path')

const { ShredsClient } = require(resolve(process.argv[2]))

const size = Number(process.argv[3] ?? 8192)

const count = Number(process.argv[4] ?? 8192)

const burst = Number(process.argv[5] ?? 32)

const binary = process.argv[6] === 'binary'
assert.ok(Number.isSafeInteger(size) && size >= 0)
for (const n of [count, burst]) assert.ok(Number.isSafeInteger(n) && n > 0)

// Frame one Entry with a slot and opaque bytes once per distinct slot.
// The callback checks the slot and every byte.
function varint(value) {
  const bytes = []
  do {
    const low = value % 128
    value = Math.floor(value / 128)
    bytes.push(value ? low + 128 : low)
  } while (value)
  return Buffer.from(bytes)
}

const entries = Buffer.from(Array.from({ length: size }, (_, i) => i % 256))

const encodedLength = varint(size)

function frame(slot) {
  const slotBytes = varint(slot)

  const header = Buffer.alloc(7 + slotBytes.length + encodedLength.length)
  header.writeUInt32BE(header.length - 5 + size, 1)
  header[5] = 8
  slotBytes.copy(header, 6)
  header[6 + slotBytes.length] = 18
  encodedLength.copy(header, 7 + slotBytes.length)
  return Buffer.concat([header, entries])
}

async function main() {
  const server = http2.createServer()

  const sessions = new Set()
  server.on('session', (session) => sessions.add(session))

  const started = new Float64Array(count)

  const latency = new Float64Array(count)
  let sendBurst
  const timer = setTimeout(() => {
    throw new Error('Timed out waiting for all callbacks')
  }, 120_000)
  try {
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')

    const client = new ShredsClient('http://127.0.0.1:' + server.address().port)
    let begin
    let cpuStart
    let received = 0
    // Warm up the same stream before measuring. Bound the outstanding messages so
    // that queue growth and process memory are comparable for both binaries.
    const warmup = Math.min(count, 256)
    server.on('stream', (stream, headers) => {
      assert.equal(headers[':path'], '/shredstream.ShredstreamProxy/SubscribeEntries')
      stream.respond({ ':status': 200, 'content-type': 'application/grpc' }, { waitForTrailers: true })
      stream.on('wantTrailers', () => stream.sendTrailers({ 'grpc-status': '0' }))
      let sent = 0
      sendBurst = () => {
        if (sent === warmup) {
          cpuStart = process.cpuUsage()
          begin = performance.now()
        }

        const end = Math.min(sent + burst, sent < warmup ? warmup : warmup + count)
        while (sent < end) {
          const message = frame(sent)
          if (sent >= warmup) started[sent - warmup] = performance.now()
          stream.write(message)
          sent++
        }

        if (sent === warmup + count) stream.end()
      }
      stream.resume()
      sendBurst()
    })
    await new Promise((done, reject) => {
      const method = binary ? 'subscribeEntriesBinary' : 'subscribeEntries'
      client[method]('{}', (error, update) => {
        if (error) return reject(error)

        const { slot, entries: bytes } = binary ? update : JSON.parse(update)

        const data = binary ? bytes : Uint8Array.from(bytes)

        const arrival = performance.now()
        assert.ok(slot === received && entries.equals(data))
        if (received >= warmup) latency[received - warmup] = arrival - started[received - warmup]
        received++
        if (received === warmup + count) return done()

        const inPhase = received <= warmup ? received : received - warmup
        if (received === warmup || inPhase % burst === 0) sendBurst()
      })
    })

    const elapsed = performance.now() - begin
    const cpu = process.cpuUsage(cpuStart)
    latency.sort()

    const percentile = (q) => Number(latency[Math.ceil(count * q) - 1].toFixed(3))
    console.log(JSON.stringify({
      binary, bytes: size, count, burst, received: received - warmup,
      messagesPerSecond: Math.round(count * 1000 / elapsed),
      p50Ms: percentile(.5), p95Ms: percentile(.95), p99Ms: percentile(.99),
      p999Ms: percentile(.999), cpuMs: (cpu.user + cpu.system) / 1000,
      maxRssKiB: process.resourceUsage().maxRSS,
    }))
  } finally {
    clearTimeout(timer)
    for (const session of sessions) session.destroy()
    server.close()
  }
}

main().catch((error) => { console.error(error); process.exitCode = 1 })
