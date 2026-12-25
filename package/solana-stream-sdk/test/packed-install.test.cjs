// Installs the packed SDK, with its dependencies from the npm registry, into an empty project
// as a user would, and checks the native addons that come with it. The workspace links its
// own packages, so the other tests do not see the published versions the SDK depends on.
const assert = require('node:assert/strict')
const { execFileSync } = require('node:child_process')
const { sign } = require('node:crypto')
const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const { after, before, test } = require('node:test')
const {
  privateKey,
  key,
  u32,
  u64,
  signedV1Transfer,
} = require('../../solana-entry-decoder/test/fixtures/wire.cjs')

const MACH_O_64 = 0xfeedfacf
const LC_SYMTAB = 0x2

/** The file offset of a Mach-O string table, or null when `file` is not a 64-bit Mach-O. */
const stringTableOffset = (file) => {
  const data = fs.readFileSync(file)
  if (data.readUInt32LE(0) !== MACH_O_64) return null
  let command = 32
  for (let left = data.readUInt32LE(16); left > 0; left -= 1) {
    if (data.readUInt32LE(command) === LC_SYMTAB) {
      return data.readUInt32LE(command + 16)
    }
    command += data.readUInt32LE(command + 4)
  }
  return null
}

const project = fs.mkdtempSync(path.join(os.tmpdir(), 'packed-sdk-'))
const run = (command, args, options) =>
  execFileSync(command, args, { cwd: project, encoding: 'utf8', ...options })
/** Runs an ES module in the project and parses what it prints. */
const runModule = (code, input, timeout = 20_000) =>
  JSON.parse(
    run('node', ['--input-type=module', '-e', code], { input, timeout }),
  )

before(() => {
  run('pnpm', ['pack', '--pack-destination', project], {
    cwd: path.join(__dirname, '..'),
  })
  const [tarball] = fs.readdirSync(project)
  fs.writeFileSync(
    path.join(project, 'package.json'),
    JSON.stringify({ private: true, type: 'module' }),
  )
  run('npm', ['install', '--no-audit', '--no-fund', `./${tarball}`])
})
after(() => fs.rmSync(project, { recursive: true, force: true }))

test('the packed SDK loads in an empty project, and its macOS addons load on macOS 27', () => {
  // macOS 27 refuses a library whose string table is not 8-byte aligned ("mis-aligned
  // LINKEDIT string pool"). The packages carry every platform's addon, so any host sees it.
  const scope = path.join(project, 'node_modules/@validators-dao')
  const addons = fs
    .readdirSync(scope, { recursive: true })
    .filter((file) => /darwin.*\.node$/.test(file))
  assert.ok(addons.length >= 4, `macOS addons found: ${addons.join(', ')}`)
  for (const addon of addons) {
    const offset = stringTableOffset(path.join(scope, addon))
    assert.equal(offset % 8, 0, `macOS 27 cannot load ${addon}`)
  }

  const loaded = runModule(`
    import { GeyserClient, ShredsClient, decodeSolanaEntries } from '@validators-dao/solana-stream-sdk'
    console.log(JSON.stringify([typeof GeyserClient, typeof ShredsClient, decodeSolanaEntries(Buffer.alloc(8)).length]))
  `)
  assert.deepEqual(loaded, ['function', 'function', 0])
})

/** An entry with a legacy, a v0 and two v1 transactions, and the parts it is made of. */
const everyVersion = () => {
  const hash = Buffer.alloc(32, 9)
  const [account, program, table] = [1, 2, 3].map((n) => Buffer.alloc(32, n))
  // 200 bytes of data: its length takes two bytes on the wire.
  const data = Buffer.alloc(200, 7)
  const body = Buffer.concat([
    Buffer.from([1, 0, 1, 3]),
    ...[key, account, program, hash],
    Buffer.from([1, 2, 2, 0, 1, 200, 1]),
    data,
  ])
  // One lookup table: writable index 5, read-only indexes 6 and 7.
  const lookups = Buffer.concat([
    Buffer.from([1]),
    table,
    Buffer.from([1, 5, 2, 6, 7]),
  ])
  const v0 = Buffer.concat([Buffer.from([0x80]), body, lookups])
  const v1 = signedV1Transfer(3, hash)
  // Every setting, a fee above Number.MAX_SAFE_INTEGER, and an instruction without accounts.
  const v1Full = Buffer.concat([
    ...[Buffer.from([0x81, 1, 0, 1]), u32(0b11111), hash, Buffer.from([1, 2])],
    ...[key, program, u64(2n ** 63n + 1n), u32(1), u32(2), u32(65536)],
    ...[Buffer.from([1, 0, 1, 0]), Buffer.from([5])],
  ])
  const signed = (message) => [
    Buffer.from([1]),
    sign(null, message, privateKey),
    message,
  ]
  const wire = Buffer.concat([
    ...[u64(1), u64(4), hash, u64(4)],
    ...[...signed(body), ...signed(v0), v1.message, v1.signature],
    ...[v1Full, sign(null, v1Full, privateKey)],
  ])
  return { hash, account, program, table, data, body, v0, v1, v1Full, wire }
}

test('decodeEntries gives every message version the same shape, with indexes that fit accountKeys', () => {
  const { hash, account, program, table, data, body, v0, v1, v1Full, wire } =
    everyVersion()
  const [entry] = runModule(
    `
    import assert from 'node:assert/strict'
    import { readFileSync } from 'node:fs'
    import { decodeEntries } from '@validators-dao/solana-stream-sdk'
    const bytes = readFileSync(0)
    // A view of another kind has fewer elements than bytes. A zero makes the bytes even.
    const words = new Uint8Array([...bytes, 0]).buffer
    const count = Math.floor(words.byteLength / 2)
    const entries = decodeEntries(new Uint16Array(words, 0, count))
    assert.deepEqual(entries, decodeEntries(new Uint8Array(bytes)))
    console.log(JSON.stringify(entries, (_, value) =>
      value instanceof Uint8Array ? Buffer.from(value).toString('hex')
      : typeof value === 'bigint' ? value + 'n' : value))
    `,
    wire,
  )
  const hex = (bytes) => Buffer.from(bytes).toString('hex')
  const old = {
    header: {
      numRequiredSignatures: 1,
      numReadonlySignedAccounts: 0,
      numReadonlyUnsignedAccounts: 1,
    },
    accountKeys: [key, account, program].map(hex),
    recentBlockhash: hex(hash),
    instructions: [{ programIdIndex: 2, accounts: [0, 1], data: hex(data) }],
    config: null,
  }
  assert.equal(entry.numHashes, 4)
  assert.equal(entry.hash, hex(hash))
  assert.deepEqual(entry.transactions, [
    {
      signatures: [hex(sign(null, body, privateKey))],
      message: { version: 'legacy', ...old, addressTableLookups: [] },
    },
    {
      signatures: [hex(sign(null, v0, privateKey))],
      message: {
        version: 0,
        ...old,
        addressTableLookups: [
          {
            accountKey: hex(table),
            writableIndexes: [5],
            readonlyIndexes: [6, 7],
          },
        ],
      },
    },
    {
      signatures: [hex(v1.signature)],
      message: {
        version: 1,
        header: old.header,
        accountKeys: v1.keys.map(hex),
        recentBlockhash: hex(hash),
        instructions: [
          { programIdIndex: 2, accounts: [0, 1], data: hex(v1.transfer) },
        ],
        addressTableLookups: [],
        config: {
          priorityFee: null,
          computeUnitLimit: 200000,
          loadedAccountsDataSizeLimit: 64 * 1024 * 1024,
          heapSize: null,
        },
      },
    },
    {
      signatures: [hex(sign(null, v1Full, privateKey))],
      message: {
        version: 1,
        header: old.header,
        accountKeys: [key, program].map(hex),
        recentBlockhash: hex(hash),
        instructions: [{ programIdIndex: 1, accounts: [], data: '05' }],
        addressTableLookups: [],
        config: {
          priorityFee: '9223372036854775809n',
          computeUnitLimit: 1,
          loadedAccountsDataSizeLimit: 2,
          heapSize: 65536,
        },
      },
    },
  ])
})

test('decodeEntries reads and refuses the same bytes as the native decoder', () => {
  const code = fs.readFileSync(
    path.join(__dirname, 'fixtures/damaged-entries.mjs'),
    'utf8',
  )
  const { decoded, refused } = runModule(code, everyVersion().wire, 60_000)
  // Both have to happen, or the comparison says little.
  assert.ok(decoded > 1000 && refused > 1000, `${decoded}, ${refused}`)
})

test('subscribeShreds delivers entries, tells why a stream ended, reconnects and closes', () => {
  // The server ends each stream after one update. The process ends only if close() works.
  const events = runModule(`
    import http2 from 'node:http2'
    import { subscribeShreds } from '@validators-dao/solana-stream-sdk'
    const server = http2.createServer().listen(0, '127.0.0.1', () => {
      const updates = [], statuses = []
      const stream = subscribeShreds('http://127.0.0.1:' + server.address().port, {
        onEntries: ({ slot, entries }) => {
          updates.push([slot, entries instanceof Uint8Array, [...entries]])
          if (updates.length < 2) return
          stream.close()
          console.log(JSON.stringify({ updates, statuses }))
          process.exitCode = 0
          server.close()
          for (const session of sessions) session.destroy()
        },
        onStatus: (status) => statuses.push(status),
        reconnect: true,
      })
    })
    const sessions = new Set()
    server.on('session', (session) => sessions.add(session))
    let slot = 6
    server.on('stream', (stream) => {
      stream.respond({ ':status': 200, 'content-type': 'application/grpc' }, { waitForTrailers: true })
      stream.on('wantTrailers', () => stream.sendTrailers({ 'grpc-status': '0' }))
      stream.on('error', () => {})
      stream.resume()
      // A gRPC frame with an Entry: slot, then 3 bytes of entries.
      stream.end(Buffer.from([0, 0, 0, 0, 7, 8, ++slot, 18, 3, 1, 2, 255]))
    })
  `)
  assert.deepEqual(events.updates, [
    [7, true, [1, 2, 255]],
    [8, true, [1, 2, 255]],
  ])
  assert.deepEqual(
    events.statuses.find(({ state }) => state === 'disconnected'),
    {
      state: 'disconnected',
      reason: 'the server ended the stream',
      retryInMs: 200,
    },
  )
})

test('GeyserClient has its types with module nodenext and with a bundler', () => {
  fs.writeFileSync(
    path.join(project, 'types.ts'),
    `import { GeyserClient } from '@validators-dao/solana-stream-sdk'
     const stream = await new GeyserClient('http://localhost').subscribe()
     stream.on('data', (update) => { const slot: string | undefined = update.slot?.slot; void slot })`,
  )
  // A project can have this line to get past the error of 4.1.0. The types are any then.
  fs.writeFileSync(
    path.join(project, 'workaround.d.ts'),
    `declare module '@triton-one/yellowstone-grpc'`,
  )
  fs.writeFileSync(
    path.join(project, 'worked-around.ts'),
    `/// <reference path="./workaround.d.ts" />
     import { GeyserClient } from '@validators-dao/solana-stream-sdk'
     const stream = await new GeyserClient('http://localhost').subscribe()
     stream.on('data', (update: any) => void update.slot)`,
  )
  const typeRoots = path.resolve(
    require.resolve('@types/node/package.json'),
    '../..',
  )
  for (const file of ['types.ts', 'worked-around.ts']) {
    for (const mode of [
      ['nodenext'],
      ['esnext', '--moduleResolution', 'bundler'],
    ]) {
      run(process.execPath, [
        require.resolve('typescript/lib/tsc.js'),
        ...['--noEmit', '--strict', '--skipLibCheck', '--target', 'es2024'],
        ...['--typeRoots', typeRoots, '--types', 'node'],
        ...['--module', ...mode, file],
      ])
    }
  }
})
