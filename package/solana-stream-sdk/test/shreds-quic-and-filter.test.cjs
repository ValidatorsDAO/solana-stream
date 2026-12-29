const assert = require('node:assert/strict')
const { test } = require('node:test')

const loadFilter = () => import('../src/shreds-filter.ts')
const loadDecoder = () => import('../src/decode-entries.ts')

const PUMP = '6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P'
const METADATA = 'metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s'
const TOKEN = 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA'

test('shredsFilter builders and toShredsRequest produce canonical SubscribeEntries filters', async () => {
  const { shredsFilter, toShredsRequest } = await loadFilter()

  assert.deepEqual(
    shredsFilter.forAccounts([PUMP], {
      accountExclude: [METADATA],
      accountRequired: [TOKEN],
    }),
    {
      transactions: {
        target: {
          accountInclude: [PUMP],
          accountExclude: [METADATA],
          accountRequired: [TOKEN],
        },
      },
    },
  )

  assert.deepEqual(shredsFilter.forAccounts([]), {})

  assert.deepEqual(
    toShredsRequest({
      accountInclude: [PUMP],
      accounts: [TOKEN],
    }),
    {
      accounts: { default: { account: [TOKEN] } },
      transactions: {
        default: {
          accountInclude: [PUMP],
        },
      },
    },
  )

  // Geyser-compatible `vote` field passes through when explicitly provided (alone or combined), and stays omitted otherwise:
  assert.deepEqual(toShredsRequest({}), {})
  assert.deepEqual(
    toShredsRequest({ vote: false }),
    {
      transactions: {
        default: {
          vote: false,
        },
      },
    },
  )
  assert.deepEqual(
    toShredsRequest({ vote: false, accountInclude: [PUMP] }),
    {
      transactions: {
        default: {
          vote: false,
          accountInclude: [PUMP],
        },
      },
    },
  )
  assert.deepEqual(shredsFilter.transactions({}), {})
  assert.deepEqual(
    shredsFilter.transactions({ accountInclude: [PUMP] }),
    {
      transactions: {
        default: {
          accountInclude: [PUMP],
        },
      },
    },
  )
  assert.deepEqual(
    shredsFilter.transactions({ accountInclude: [PUMP] }, 'pump'),
    {
      transactions: {
        pump: {
          accountInclude: [PUMP],
        },
      },
    },
  )

  const raw = {
    transactions: { custom: { accountInclude: [PUMP], accountExclude: [METADATA] } },
  }
  assert.deepEqual(toShredsRequest(raw), raw)
})

test('decodeTransaction decodes single Legacy raw transactions matching decodeEntries', async () => {
  const { decodeEntries, decodeTransaction } = await loadDecoder()

  const sig = new Uint8Array(64).fill(0x5a)
  const payer = new Uint8Array(32).fill(0x11)
  const prog = new Uint8Array(32).fill(0x22)
  const blockhash = new Uint8Array(32).fill(0x33)

  const legacyRaw = Buffer.concat([
    Buffer.from([1]),
    Buffer.from(sig),
    Buffer.from([1, 0, 1, 2]),
    Buffer.from(payer),
    Buffer.from(prog),
    Buffer.from(blockhash),
    Buffer.from([1, 1, 1, 0, 2, 0xde, 0xad]),
  ])

  const decodedTx = decodeTransaction(legacyRaw)
  assert.equal(decodedTx.message.version, 'legacy')
  assert.equal(decodedTx.signatures.length, 1)
  assert.deepEqual(decodedTx.signatures[0], sig)
  assert.equal(decodedTx.message.accountKeys.length, 2)
  assert.deepEqual(
    decodedTx.message.instructions[0].data,
    new Uint8Array([0xde, 0xad]),
  )

  const u64le = (n) => {
    const b = Buffer.alloc(8)
    b.writeBigUInt64LE(BigInt(n))
    return b
  }
  const entryBatch = Buffer.concat([
    u64le(1),
    u64le(42),
    Buffer.alloc(32, 0x77),
    u64le(1),
    legacyRaw,
  ])
  const [entry] = decodeEntries(entryBatch)
  assert.deepEqual(decodedTx, entry.transactions[0])

  assert.throws(
    () => decodeTransaction(Buffer.concat([legacyRaw, Buffer.from([0])])),
    /Trailing bytes/,
  )
})
