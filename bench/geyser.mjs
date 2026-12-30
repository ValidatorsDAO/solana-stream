// From a Geyser server to the handler of an application: GeyserClient of the SDK and the
// official client it stands on, one after the other, each in a process of its own.
//
//   cargo build --release -p stream-cases
//   pnpm --filter @validators-dao/solana-stream-sdk build
//   node bench/geyser.mjs [updates a second] [rounds] [subscribe|subscribeWithReconnect]
//
// Without a number of updates, or with 0, the server sends as fast as the client takes them.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { cpus, loadavg, tmpdir } from 'node:os'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

const SECONDS = 4
/** A slot of the server has three transactions. */
const TRANSACTIONS = 3
const root = fileURLToPath(new URL('..', import.meta.url))
const {
  SDK = join(root, 'package/solana-stream-sdk'),
  SERVER = join(root, 'target/release/stream-cases'),
} = process.env

const [role, ...args] = process.argv.slice(2)
await (role === 'client' ? client(...args) : main(role, ...args))

async function main(rate = 0, rounds = 3, method = 'subscribe') {
  const folder = mkdtempSync(join(tmpdir(), 'geyser-bench-'))
  const file = join(folder, 'case.json')
  const live = { live: 1, until: 5_000_000 }

  if (+rate) live.per_second = Math.ceil(rate / TRANSACTIONS)
  const result = { slots: [[1, 1]], missed: false }
  const about = 'Transactions at a fixed rate, or as fast as they are taken.'
  writeFileSync(
    file,
    JSON.stringify({ about, service: 'geyser', streams: [live], result }),
  )
  try {
    for (let round = 1; round <= rounds; round += 1) {
      for (const name of ['official', 'sdk']) {
        const server = spawn(SERVER, [file], {
          stdio: ['ignore', 'pipe', 'inherit'],
        })
        const [line] = await once(createInterface(server.stdout), 'line')
        const { listening } = JSON.parse(line)
        const self = fileURLToPath(import.meta.url)

        const run = [self, 'client', name, method, listening]
        const child = spawn(process.execPath, run, { stdio: 'inherit' })
        const [code] = await once(child, 'exit')
        server.kill()
        assert.equal(code, 0)
      }
    }
  } finally {
    rmSync(folder, { recursive: true })
  }
}

async function client(name, method, address) {
  const official = createRequire(join(SDK, 'package.json'))(
    '@triton-one/yellowstone-grpc',
  ).default
  const { GeyserClient, geyserChannelOptions } = await import(
    join(SDK, 'dist/geyser-client.js')
  )
  const Client = name === 'sdk' ? GeyserClient : official
  // The same windows for both, so that the difference is the client.
  const options = [`http://${address}`, undefined, geyserChannelOptions()]
  const connection = new Client(...options)
  await connection.connect()
  const stream = await connection[method]({ transactions: { all: {} } })

  const delays = []
  let last = 0
  let start
  stream.on('data', (event) => {
    const { createdAt, transaction } = event.update ?? event
    const { slot, transaction: info } = transaction
    const number = Number(slot) * TRANSACTIONS + Number(info.index)
    assert.ok(last === 0 || number === last + 1, `${number} after ${last}`)
    last = number
    if (!start) return
    // The date has whole milliseconds, so it is half of one early on average.
    const now = performance.timeOrigin + performance.now()
    delays.push(now - createdAt.getTime() - 0.5)
  })
  // The first second is for the compiler.
  setTimeout(() => {
    start = [performance.now(), process.cpuUsage()]
    start.push(performance.eventLoopUtilization())
  }, 1000)
  setTimeout(
    () => {
      const [time, cpu, loop] = start
      const seconds = (performance.now() - time) / 1000
      const { user, system } = process.cpuUsage(cpu)
      const { active } = performance.eventLoopUtilization(loop)
      const count = delays.length
      const round = (value) => Number(value.toFixed(2))
      delays.sort((a, b) => a - b)
      console.log(
        JSON.stringify({
          client: name,
          updatesPerSecond: Math.round(count / seconds),
          cpuMicrosPerUpdate: round((user + system) / count),
          mainThreadMicrosPerUpdate: round((active * 1000) / count),
          meanDelayMs: round(delays.reduce((a, b) => a + b, 0) / count),
          p99DelayMs: round(delays[Math.floor(count * 0.99)]),
          rssMiB: Math.round(process.memoryUsage().rss / 2 ** 20),
          load: round(loadavg()[0]),
          cpu: cpus()[0].model,
          node: process.version,
        }),
      )
      process.exit(0)
    },
    1000 + SECONDS * 1000,
  )
}
