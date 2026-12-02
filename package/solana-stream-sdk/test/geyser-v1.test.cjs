const assert = require('node:assert/strict')
const { test } = require('node:test')
const { SubscribeUpdate } = require('@triton-one/yellowstone-grpc')

for (const config of [
  {},
  {
    priorityFee: '12345',
    computeUnitLimit: 200000,
    loadedAccountsDataSizeLimit: 64000,
    heapSize: 32768,
  },
]) {
  test(`Geyser preserves v1 config ${Object.keys(config).length ? 'values' : 'presence'}`, () => {
    const update = SubscribeUpdate.fromPartial({
      transaction: {
        slot: '123',
        transaction: {
          transaction: { message: { versioned: true, config } },
        },
      },
    })
    const decoded = SubscribeUpdate.decode(
      SubscribeUpdate.encode(update).finish(),
    )
    const actual = decoded.transaction.transaction.transaction.message.config
    assert.ok(actual, 'empty config must still distinguish v1 from v0')
    for (const [key, value] of Object.entries(config))
      assert.equal(actual[key], value)
  })
}

const {
  SubscribeUpdateAccountInfo,
  SubscribeUpdateDeshred,
} = require('@triton-one/yellowstone-grpc')

for (const count of [64, 65, 96, 97]) {
  test(`Subscribe and SubscribeDeshred retain ${count} v1 account keys`, () => {
    const accountKeys = Array.from({ length: count }, (_, i) =>
      Buffer.alloc(32, i),
    )
    const transaction = {
      signatures: [Buffer.alloc(64, 1)],
      message: {
        header: {
          numRequiredSignatures: 1,
          numReadonlyUnsignedAccounts: count - 2,
        },
        versioned: true,
        config: {},
        accountKeys,
        recentBlockhash: Buffer.alloc(32),
        instructions: [
          { programIdIndex: count - 1, accounts: Buffer.from([count - 2]) },
        ],
      },
    }
    const update = SubscribeUpdate.fromPartial({
      transaction: {
        slot: '123',
        transaction: { index: '9', transaction, meta: { fee: '5000' } },
      },
    })
    const deshred = SubscribeUpdateDeshred.fromPartial({
      deshredTransaction: { slot: '123', transaction: { transaction } },
    })
    const confirmed = SubscribeUpdate.decode(
      SubscribeUpdate.encode(update).finish(),
    ).transaction
    const observed = SubscribeUpdateDeshred.decode(
      SubscribeUpdateDeshred.encode(deshred).finish(),
    ).deshredTransaction
    assert.equal(confirmed.transaction.meta.fee, '5000')
    assert.equal(confirmed.transaction.index, '9')
    for (const stream of [confirmed, observed]) {
      assert.equal(stream.slot, '123')
      const message = stream.transaction.transaction.message
      assert.ok(message.config)
      assert.deepEqual(
        message.accountKeys.map((k) => Buffer.from(k)),
        accountKeys,
      )
      assert.equal(message.instructions[0].programIdIndex, count - 1)
    }
  })
}

test('client 10 reads the known account fields in Yellowstone 18 updates', () => {
  // SubscribeUpdateAccountInfo: lamports (field 2) and optional txn_index
  // (field 9) per v18.0.0-rc5+solana.4.5.0.rc.1, eed7b3ce.
  const account = SubscribeUpdateAccountInfo.decode(
    Buffer.from([0x10, 42, 0x48, 9]),
  )
  assert.equal(account.lamports, '42')
  assert.equal(account.txnIndex, undefined)
})

test('block metadata retains the numeric Yellowstone 18 reward type on the wire', () => {
  const block = SubscribeUpdate.fromPartial({
    blockMeta: {
      slot: '123',
      rewards: { rewards: [{ pubkey: 'recipient', rewardType: 7 }] },
    },
  })
  const decoded = SubscribeUpdate.decode(SubscribeUpdate.encode(block).finish())
  assert.equal(decoded.blockMeta.rewards.rewards[0].rewardType, 7)
  const json = SubscribeUpdate.toJSON(decoded)
  assert.equal(json.blockMeta.rewards.rewards[0].rewardType, 'UNRECOGNIZED')
})
