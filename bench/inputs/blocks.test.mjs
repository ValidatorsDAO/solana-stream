import assert from 'node:assert/strict'
import { execFile } from 'node:child_process'
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { promisify } from 'node:util'

test('the same block gives the same file, and another answer is refused', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'bench-inputs-'))
  let transactions = ['one', 'two', 'three', 'not taken']
  const rpc = createServer((_, response) => {
    const result = {
      blockhash: 'hash',
      transactions: transactions.map((data) => ({
        transaction: [Buffer.from(data).toString('base64'), 'base64'],
        version: 0,
      })),
    }
    response.end(JSON.stringify({ result }))
  })
  t.after(() => {
    rpc.close()
    rmSync(dir, { recursive: true })
  })
  await new Promise((resolve) => rpc.listen(0, '127.0.0.1', resolve))
  const manifest = join(dir, 'blocks.json')

  const run = (out, ...more) =>
    promisify(execFile)(process.execPath, [
      join(import.meta.dirname, 'blocks.mjs'),
      ...['--rpc', `http://127.0.0.1:${rpc.address().port}`],
      ...['--manifest', manifest, '--out', join(dir, out), ...more],
    ])
  writeFileSync(
    manifest,
    JSON.stringify({
      transactionsPerEntry: 2,
      blocks: [{ slot: 7, first: 3 }],
    }),
  )
  await run('recorded', '--record')
  await run('again')

  // A length, one entry, num_hashes 1, a zero hash, the number of transactions, the bytes.
  const message = (...data) => {
    const body = Buffer.concat([
      Buffer.from([1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]),
      Buffer.alloc(32),
      Buffer.from([data.length, 0, 0, 0, 0, 0, 0, 0]),
      Buffer.from(data.join('')),
    ])
    return Buffer.concat([Buffer.from([body.length, 0, 0, 0]), body])
  }

  assert.deepEqual(
    readFileSync(join(dir, 'again', '7.entries')),
    Buffer.concat([message('one', 'two'), message('three')]),
  )

  transactions = ['one', 'two', 'four', 'not taken']
  await assert.rejects(run('changed'), /slot 7: expected SHA-256/)
  assert.equal(existsSync(join(dir, 'changed', '7.entries')), false)
})
