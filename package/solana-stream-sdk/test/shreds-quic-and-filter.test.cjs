const assert = require('node:assert/strict')
const { test } = require('node:test')

const loadFilter = () => import('../src/shreds-filter.ts')
const loadDecoder = () => import('../src/decode-entries.ts')

const PUMP = '6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P'
const VOTE = 'Vote111111111111111111111111111111111111111'
const TOKEN = 'TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA'

test('shredsFilter builders and toShredsRequest produce canonical SubscribeEntries filters', async () => {
  const { shredsFilter, toShredsRequest } = await loadFilter()

  assert.deepEqual(shredsFilter.nonVote(), {
    transactions: {
      nonVote: { vote: false },
    },
  })

  assert.deepEqual(
    shredsFilter.forAccounts([PUMP], {
      accountExclude: [VOTE],
      accountRequired: [TOKEN],
    }),
    {
      transactions: {
        target: {
          vote: false,
          accountInclude: [PUMP],
          accountExclude: [VOTE],
          accountRequired: [TOKEN],
        },
      },
    },
  )

  assert.deepEqual(
    toShredsRequest({
      excludeVotes: true,
      accountInclude: [PUMP],
      accounts: [TOKEN],
    }),
    {
      accounts: { default: { account: [TOKEN] } },
      transactions: {
        default: {
          vote: false,
          accountInclude: [PUMP],
        },
      },
    },
  )

  const raw = {
    transactions: { custom: { vote: false, accountExclude: [VOTE] } },
  }
  assert.deepEqual(toShredsRequest(raw), raw)

  // `excludeVotes: false` must NOT invert into `vote: true` (vote-only), whether standalone
  // (e.g. disabling QUIC's default vote stripping with `{}`) or combined with `accountInclude`.
  assert.deepEqual(toShredsRequest({ excludeVotes: false }), {})
  assert.equal(JSON.stringify(toShredsRequest({ excludeVotes: false })), '{}')
  assert.deepEqual(
    toShredsRequest({ excludeVotes: false, accountInclude: [PUMP] }),
    {
      transactions: {
        default: {
          accountInclude: [PUMP],
        },
      },
    },
  )
  assert.deepEqual(
    shredsFilter.forAccounts([PUMP], { excludeVotes: false }),
    {
      transactions: {
        target: {
          accountInclude: [PUMP],
        },
      },
    },
  )
  assert.deepEqual(shredsFilter.transactions({ excludeVotes: false }), {})
  assert.deepEqual(
    shredsFilter.transactions({ excludeVotes: false, accountInclude: [PUMP] }),
    {
      transactions: {
        default: {
          accountInclude: [PUMP],
        },
      },
    },
  )
  assert.deepEqual(shredsFilter.transactions({ vote: true }, 'votesOnly'), {
    transactions: {
      votesOnly: {
        vote: true,
      },
    },
  })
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
