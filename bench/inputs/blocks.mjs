#!/usr/bin/env node
// Makes the benchmark inputs from mainnet blocks. Needs Node.js 22 or later, no packages.
//
//   node bench/inputs/blocks.mjs            every block of blocks.json, into bench/inputs/data/
//   node bench/inputs/blocks.mjs --sample   sample.entries, the small input kept in git
//
// --rpc <url> takes another RPC endpoint, --manifest <file> another list, --out <dir> another
// directory. --record writes what it got into the list instead of comparing with it.
import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { setTimeout as sleep } from 'node:timers/promises'
import { parseArgs } from 'node:util'

const here = import.meta.dirname
const { values: args } = parseArgs({
  options: {
    rpc: { type: 'string', default: 'https://api.mainnet-beta.solana.com' },
    manifest: { type: 'string', default: join(here, 'blocks.json') },
    out: { type: 'string' },
    sample: { type: 'boolean', default: false },
    record: { type: 'boolean', default: false },
  },
})

const u32 = (n) => {
  const b = Buffer.alloc(4)
  b.writeUInt32LE(n)
  return b
}

const u64 = (n) => {
  const b = Buffer.alloc(8)
  b.writeBigUInt64LE(BigInt(n))
  return b
}

async function getBlock(slot) {
  for (let attempt = 1; ; attempt++) {
    const response = await fetch(args.rpc, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        jsonrpc: '2.0',
        id: 1,
        method: 'getBlock',
        params: [
          slot,
          {
            commitment: 'finalized',
            encoding: 'base64',
            maxSupportedTransactionVersion: 1,
            rewards: false,
            transactionDetails: 'full',
          },
        ],
      }),
    })
    if (response.status === 429 && attempt < 6) {
      await sleep(3000 * attempt)
      continue
    }

    if (!response.ok) throw new Error(`slot ${slot}: HTTP ${response.status}`)
    const { result, error } = await response.json()
    if (!result) throw new Error(`slot ${slot}: ${JSON.stringify(error)}`)
    return result
  }
}

/**
 * The transactions of a block as Shreds messages: each is a u32 length and then a serialized
 * `Vec<Entry>` with one entry. The RPC answer does not say where the entries of the block
 * began, so every entry here has `perEntry` transactions, `num_hashes` 1 and a zero hash.
 */
function toMessages(transactions, perEntry) {
  const messages = []
  for (let i = 0; i < transactions.length; i += perEntry) {
    const part = transactions.slice(i, i + perEntry)
    const message = [
      u64(1),
      u64(1),
      Buffer.alloc(32),
      u64(part.length),
      ...part,
    ]
    messages.push(u32(message.reduce((n, b) => n + b.length, 0)), ...message)
  }

  return Buffer.concat(messages)
}

const manifest = JSON.parse(readFileSync(args.manifest, 'utf8'))
const out = args.out ?? (args.sample ? here : join(here, 'data'))
mkdirSync(out, { recursive: true })
for (const want of args.sample ? [manifest.sample] : manifest.blocks) {
  const block = await getBlock(want.slot)
  const taken = block.transactions.slice(0, want.first)
  const file = toMessages(
    taken.map(({ transaction: [data] }) => Buffer.from(data, 'base64')),
    manifest.transactionsPerEntry,
  )
  const got = {
    blockhash: block.blockhash,
    transactions: taken.length,
    versions: { legacy: 0, 0: 0, 1: 0 },
    bytes: file.length,
    sha256: createHash('sha256').update(file).digest('hex'),
  }

  for (const { version } of taken) got.versions[version]++
  if (args.record) Object.assign(want, got)
  else if (got.sha256 !== want.sha256)
    throw new Error(
      `slot ${want.slot}: expected SHA-256 ${want.sha256}, got ${got.sha256}`,
    )
  const name = args.sample ? 'sample.entries' : `${want.slot}.entries`
  writeFileSync(join(out, name), file)
  console.log(`${name}: ${got.transactions} transactions, ${got.bytes} bytes`)
}

if (args.record)
  writeFileSync(args.manifest, `${JSON.stringify(manifest, null, 2)}\n`)
