// Damages the entries of stdin in every place, and compares decodeEntries with the native
// decoder, which decodes with Agave's own types.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import {
  decodeEntries,
  decodeSolanaEntries,
} from '@validators-dao/solana-stream-sdk/shreds'

/** The native output has the encoded length of a compact array, 1 to 3 bytes, in front. */
const items = (list) =>
  Array.isArray(list[0]) && list[0].length <= 3 ? list.slice(1) : list
const bytes = (list) => Uint8Array.from(list)

const fromNative = (raw) =>
  raw.map((entry) => ({
    numHashes: Number(entry.num_hashes),
    hash: bytes(entry.hash),
    transactions: entry.transactions.map(({ signatures, message: tagged }) => {
      const versioned = typeof tagged[0] === 'number'
      const message = versioned ? tagged[1] : tagged[0]
      const { config } = message
      return {
        signatures: items(signatures).map(bytes),
        message: {
          version: versioned ? tagged[0] - 0x80 : 'legacy',
          header: { ...message.header },
          accountKeys: items(message.accountKeys).map(bytes),
          recentBlockhash: bytes(
            message.recentBlockhash ?? message.lifetimeSpecifier,
          ),
          instructions: items(message.instructions).map((instruction) => ({
            programIdIndex: instruction.programIdIndex,
            accounts: items(instruction.accounts),
            data: bytes(items(instruction.data)),
          })),
          addressTableLookups: items(message.addressTableLookups ?? []).map(
            (lookup) => ({
              accountKey: bytes(lookup.accountKey),
              writableIndexes: items(lookup.writableIndexes),
              readonlyIndexes: items(lookup.readonlyIndexes),
            }),
          ),
          config: config
            ? {
                ...config,
                priorityFee: config.priorityFee && BigInt(config.priorityFee),
              }
            : null,
        },
      }
    }),
  }))

const attempt = (decode) => {
  try {
    return decode()
  } catch {
    return 'refused'
  }
}

const counts = { decoded: 0, refused: 0 }

const compare = (data, damage) => {
  const decoded = attempt(() => decodeEntries(data))

  const native = attempt(() => fromNative(decodeSolanaEntries(data)))
  assert.deepStrictEqual(decoded, native, damage)
  counts[decoded === 'refused' ? 'refused' : 'decoded']++
}

const wire = readFileSync(0)
// Bytes after the entries are allowed. With them, a wrong length finds something to read.
const tail = Buffer.alloc(9_000, 1)
compare(wire, 'none')
compare(Buffer.concat([wire, tail]), 'tail')
for (let at = 0; at < wire.length; at++) {
  compare(wire.subarray(0, at), `cut at ${at}`)
  for (const bit of [0x01, 0x80]) {
    const damaged = Buffer.from(wire)
    damaged[at] ^= bit
    compare(damaged, `bit ${bit} at ${at}`)
    compare(Buffer.concat([damaged, tail]), `bit ${bit} at ${at}, tail`)
  }
  // Where this byte is the length of a list, the same length in one byte more than it needs.
  const longer = [
    wire.subarray(0, at),
    [wire[at] | 0x80, 0],
    wire.subarray(at + 1),
  ]
  compare(
    Buffer.concat(longer.map((part) => Buffer.from(part))),
    `longer at ${at}`,
  )
}

// Every way a transaction can start. The first one comes after the count of entries, the
// num_hashes and hash of the entry, and the count of its transactions.
const FIRST = 8 + 8 + 32 + 8
for (let start = 0; start < 256; start++) {
  for (const next of [0, 1]) {
    const damaged = Buffer.concat([wire, tail])
    damaged.set([start, next], FIRST)
    compare(damaged, `transaction starts with ${start} ${next}`)
  }
}
// The longest list has 65,535 items. One more, written in three bytes, is not a length.
for (const length of [
  [0xff, 0xff, 3],
  [0x80, 0x80, 4],
]) {
  // The data of the first instruction: 200 bytes, a length in two bytes.
  const at = wire.indexOf(Buffer.from([200, 1, 7, 7]))

  const long = Buffer.alloc(70_000, 1)

  const parts = [wire.subarray(0, at), Buffer.from(length), long]
  compare(Buffer.concat(parts), `data length ${length}`)
}

// What decodeEntries returns does not change when the caller reuses the buffer.
const reused = Buffer.from(wire)

const decoded = decodeEntries(reused)
reused.fill(0)
assert.deepStrictEqual(decoded, decodeEntries(wire))
console.log(JSON.stringify(counts))
