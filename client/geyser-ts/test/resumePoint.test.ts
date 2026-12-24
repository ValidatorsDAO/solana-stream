import assert from 'node:assert/strict'
import { test } from 'node:test'

import { createResumePoint } from '../src/lib/resumePoint.ts'

const account = (slot: string) => ({ account: { slot, bankId: '7' } })

test('a position lost once moves to the oldest slot, lost again at once to the tip', () => {
  const point = createResumePoint()
  assert.equal(point.fromSlot(), null)
  point.onUpdate(account('500'), 0)
  assert.equal(point.fromSlot(), '499')

  point.onLost(700, 60_000)
  assert.equal(point.fromSlot(), '710')
  point.onLost(720, 62_000)
  assert.equal(point.fromSlot(), null)

  // The next cut, with no update in between: the server's oldest slot counts again.
  point.onLost(1000, 120_000)
  assert.equal(point.fromSlot(), '1010')
  point.onLost(null, 180_000)
  assert.equal(point.fromSlot(), null)
})

test('a position is given up after 2 minutes of refusals in a row', () => {
  const point = createResumePoint()
  const fail = (now: number, attempt = {}) =>
    point.onFailure(
      { startedAt: now - 5_000, notRefused: false, silent: false, ...attempt },
      now,
    )
  assert.equal(fail(10_000), false)
  assert.equal(fail(129_000), false)
  assert.equal(fail(130_000), true)

  // Each of these starts the 2 minutes over.
  for (const reset of [
    () => point.onUpdate(account('500'), 0),
    () => point.onLost(null, 0),
    () => fail(200_000, { notRefused: true }),
    () => fail(200_000, { startedAt: 100_000 }), // it lived for long
  ]) {
    fail(0)
    reset()
    assert.equal(fail(200_000), false, String(reset))
    reset()
  }

  // A server that says nothing at all to this position refuses it, too.
  fail(0)
  assert.equal(fail(130_000, { startedAt: 90_000, silent: true }), true)
})

test('every kind of update moves the position', () => {
  for (const kind of [
    'account',
    'slot',
    'transaction',
    'transactionStatus',
    'block',
    'blockMeta',
    'entry',
    'blockFooter',
    'entryUpdateParent',
  ]) {
    const point = createResumePoint()
    point.onUpdate({ [kind]: { slot: '500' } }, 0)
    assert.equal(point.fromSlot(), '499', kind)
  }
})

test('a slot status ahead of the commitment does not move the position', () => {
  const point = createResumePoint(1)
  point.onUpdate({ slot: { slot: '500', status: 1 } }, 0)
  point.onUpdate({ slot: { slot: '510', status: 0 } }, 0)
  assert.equal(point.fromSlot(), '499')
})

test('only banks that were still arriving are partial', () => {
  const point = createResumePoint()
  const receive = (slot: string, now: number) => {
    point.onMessage(now)
    point.onUpdate(account(slot), now)
  }
  receive('500', 0)
  receive('501', 400)
  assert.deepEqual(point.takePartialBanks(), [
    { slot: '500', bankId: '7' },
    { slot: '501', bankId: '7' },
  ])
  assert.deepEqual(point.takePartialBanks(), [], 'reported twice')

  receive('510', 10_000)
  point.onMessage(20_000) // a ping: the bank was complete long before
  assert.deepEqual(point.takePartialBanks(), [])

  receive('520', 30_000)
  point.onDisconnected('515') // the stream lists them itself
  assert.deepEqual(point.takePartialBanks(), [])
  assert.equal(point.fromSlot(), '515')
})
