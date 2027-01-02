const assert = require('node:assert/strict')
const { test } = require('node:test')
const { default: library } = require('bs58')

test('bs58.encode gives the text of the bs58 package for every size', async () => {
  const { bs58 } = await import('../src/base58.ts')
  for (let size = 0; size <= 64; size++) {
    for (let zeros = 0; zeros <= size; zeros++) {
      const data = new Uint8Array(size).map((_, at) =>
        at < zeros ? 0 : 255 - 7 * (at - zeros) * size,
      )
      assert.equal(bs58.encode(data), library.encode(data))
    }
  }
  assert.equal(bs58.encode([0, 1, 2]), library.encode([0, 1, 2]))
})
