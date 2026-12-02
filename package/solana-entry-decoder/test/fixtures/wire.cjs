const { createPrivateKey, createPublicKey, sign } = require('node:crypto')

// Independent wire fixtures, signed with a deterministic test-only key.
// No RPC calls, production keys, or captured customer traffic are used.
const privateKey = createPrivateKey({
  key: Buffer.concat([
    Buffer.from('302e020100300506032b657004220420', 'hex'),
    Buffer.alloc(32, 7),
  ]),
  format: 'der',
  type: 'pkcs8',
})
const key = createPublicKey(privateKey)
  .export({ format: 'der', type: 'spki' })
  .subarray(-32)
const u64 = (value) => {
  const b = Buffer.alloc(8)
  b.writeBigUInt64LE(BigInt(value))
  return b
}
const u32 = (value) => {
  const b = Buffer.alloc(4)
  b.writeUInt32LE(value)
  return b
}

function signedV1Transfer(count, hash = Buffer.alloc(32)) {
  const keys = [key]
  for (let i = 1; i < count - 1; i++) keys.push(Buffer.alloc(32, i))
  keys.push(Buffer.alloc(32)) // System Program at the highest index
  const accounts = Buffer.from(Array.from({ length: count - 1 }, (_, i) => i))
  const transfer = Buffer.concat([u32(2), u64(1_000_000)])
  const message = Buffer.concat([
    Buffer.from([0x81, 1, 0, count - 2]),
    u32(12), // compute unit limit and loaded accounts data limit
    hash,
    Buffer.from([1, count]),
    ...keys,
    u32(200000),
    u32(64 * 1024 * 1024),
    Buffer.from([count - 1, accounts.length, transfer.length, 0]),
    accounts,
    transfer,
  ])
  const signature = sign(null, message, privateKey)
  return { keys, accounts, transfer, message, signature }
}

module.exports = { privateKey, key, u32, u64, signedV1Transfer }
