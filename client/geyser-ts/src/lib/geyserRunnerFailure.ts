import {
  errorText,
  refusedPosition,
  resourceExhaustedMessage,
} from '@/lib/grpcStatus'
import type { ResumePoint } from '@/lib/resumePoint'
import type { SubscribeRequest } from '@/utils/geyser'
import type { BankRef } from '@validators-dao/solana-stream-sdk'

/** A server can count a connection that went silent until it notices, too. */
export const SILENT_CONNECTION_COUNTS_MS = 120_000

export interface FailureContext {
  error: unknown
  now: number
  opened: boolean
  silent: boolean
  started: boolean
  sawUpdates: boolean
  retries: number
  maxRetries: number
  silentConnectionUntil: number
  currentRequest: SubscribeRequest
  resumePoint: ResumePoint
  onStart: () => void
  enqueueDisconnected: (event: {
    type: 'Disconnected'
    partialBanks: BankRef[]
    replayFromSlot: string | null
  }) => Error | undefined
}

export interface FailureOutcome {
  silentConnectionUntil: number
  currentRequest: SubscribeRequest
  retries: number
  delayMs: number
  overflow?: Error
}

export const handleStreamFailure = (ctx: FailureContext): FailureOutcome => {
  const { error, now, silent } = ctx
  let { silentConnectionUntil, currentRequest, retries } = ctx
  const exhausted = resourceExhaustedMessage(error)

  // Right after a silence, a limit on streams can still count the old connection.
  // The window restarts when the server answers again.
  if (silent || (exhausted === null && now < silentConnectionUntil)) {
    silentConnectionUntil = now + SILENT_CONNECTION_COUNTS_MS
  }

  if (exhausted !== null && now >= silentConnectionUntil) {
    throw new Error(
      `The gRPC server ended the subscription with RESOURCE_EXHAUSTED: ${exhausted}. ` +
        'Not reconnecting: the server rejects the same request again. Send a smaller ' +
        'request (fewer filters, accounts or owners), or split it across connections.',
      { cause: error },
    )
  }

  if (ctx.opened && silent && !ctx.started) ctx.onStart()
  const hadPosition =
    ctx.resumePoint.fromSlot() !== null || Boolean(currentRequest.fromSlot)
  const lost = hadPosition ? refusedPosition(error) : null
  if (lost) {
    ctx.resumePoint.onLost(lost.oldestSlot, now)
    currentRequest = { ...currentRequest, fromSlot: undefined }
  }

  const replayFromSlot = ctx.resumePoint.fromSlot()
  if (lost) {
    console.warn(
      'The server does not replay from the slot to resume from ' +
        `(${errorText(error)}). Continuing from slot ` +
        `${replayFromSlot ?? 'tip'}: updates may be missing.`,
    )
  } else {
    console.error('Connection failed. Retrying ...', error)
  }

  // A stream dropped, and nobody knows where it was.
  if (ctx.started && !hadPosition) ctx.resumePoint.onSkipped()

  // The stream did not report this drop itself (it fell silent, or gave up).
  let overflow: Error | undefined
  const partialBanks = ctx.resumePoint.takePartialBanks()
  if (partialBanks.length > 0) {
    overflow = ctx.enqueueDisconnected({
      type: 'Disconnected',
      partialBanks,
      replayFromSlot,
    })
  }
  if (overflow) {
    return { silentConnectionUntil, currentRequest, retries, delayMs: 0, overflow }
  }

  retries = ctx.sawUpdates || lost ? 0 : retries + 1
  if (retries > ctx.maxRetries) {
    throw error
  }

  const delayMs = Math.min(1000 * 2 ** Math.min(retries, 5), 30000)
  return { silentConnectionUntil, currentRequest, retries, delayMs }
}
