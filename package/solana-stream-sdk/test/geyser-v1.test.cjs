const assert = require('node:assert/strict')

const { test } = require('node:test')

const {
  SubscribeUpdate,
  SubscribeUpdateAccountInfo,
  SubscribeUpdateDeshred,
} = require('@triton-one/yellowstone-grpc')

const {
  signedV1Transfer,
} = require('../../solana-entry-decoder/test/fixtures/wire.cjs')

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

for (const count of [64, 65, 96, 97]) {
  test(`Subscribe and SubscribeDeshred retain ${count} v1 account keys`, () => {
    const { keys, signature, accounts, transfer } = signedV1Transfer(count)

    const transaction = {
      signatures: [signature],
      message: {
        header: {
          numRequiredSignatures: 1,
          numReadonlyUnsignedAccounts: count - 2,
        },
        versioned: true,
        config: {
          computeUnitLimit: 200000,
          loadedAccountsDataSizeLimit: 64 * 1024 * 1024,
        },
        accountKeys: keys,
        recentBlockhash: Buffer.alloc(32),
        instructions: [{ programIdIndex: count - 1, accounts, data: transfer }],
      },
    }

    const update = SubscribeUpdate.fromPartial({
      transaction: {
        slot: '123',
        transaction: {
          signature,
          index: '9',
          transaction,
          meta: { fee: '5000' },
        },
      },
    })

    const deshred = SubscribeUpdateDeshred.fromPartial({
      deshredTransaction: {
        slot: '123',
        transaction: { signature, transaction },
      },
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
      assert.equal(message.config.computeUnitLimit, 200000)
      assert.equal(message.config.loadedAccountsDataSizeLimit, 64 * 1024 * 1024)
      assert.deepEqual(
        Buffer.from(stream.transaction.transaction.signatures[0]),
        signature,
      )
      assert.deepEqual(
        message.accountKeys.map((k) => Buffer.from(k)),
        keys,
      )

      const ix = message.instructions[0]
      assert.equal(ix.programIdIndex, count - 1)
      assert.deepEqual(Buffer.from(ix.accounts), accounts)
      assert.deepEqual(Buffer.from(ix.data), transfer)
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
