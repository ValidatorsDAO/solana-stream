import assert from 'node:assert/strict'
import { test } from 'node:test'

import { refusedPosition } from '../src/lib/grpcStatus.ts'

const napiError = (code: string, message: string) =>
  new Error('reconnect stream receive failed', {
    cause: new Error(`code: '${code}', message: ${JSON.stringify(message)}`),
  })

test('the words of each server for a slot it cannot replay from', () => {
  for (const [code, message, oldestSlot] of [
    [
      'Operation was attempted past the valid range',
      'broadcast from 100 is not available, last available: 250',
      250,
    ],
    ['Internal error', 'from_slot is not supported', null],
    ['Client specified an invalid argument', 'first available slot: 250', 250],
    [
      'Client specified an invalid argument',
      'failed to get replay position for slot 100',
      null,
    ],
    [
      'Client specified an invalid argument',
      'replay `from_slot` available only for `processed` commitment',
      null,
    ],
    [
      'Client specified an invalid argument',
      'blocks are not possible to replay',
      null,
    ],
    ['Unrecoverable data loss or corruption', '', null],
  ] as const) {
    const error = napiError(code, message)
    assert.deepEqual(refusedPosition(error), { oldestSlot }, message)
  }
  for (const [code, message] of [
    ['Internal error', 'other'],
    // Richat, to a client that reads too slowly.
    ['Unrecoverable data loss or corruption', 'lagged'],
    ['Operation was attempted past the valid range', 'lagged'],
  ]) {
    assert.equal(refusedPosition(napiError(code, message)), null, message)
  }
})
