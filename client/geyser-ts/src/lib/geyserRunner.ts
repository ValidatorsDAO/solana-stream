import type {
  BankRef,
  GeyserClient,
  ReconnectEvent,
} from '@validators-dao/solana-stream-sdk'

import {
  errorText,
  isUnavailable,
  refusedPosition,
  resourceExhaustedMessage,
} from '@/lib/grpcStatus'
import { createIdleWatchdog } from '@/lib/idleWatchdog'
import { createResumePoint } from '@/lib/resumePoint'
import { createUpdateQueue } from '@/lib/updateQueue'
import { getUpdateSlot } from '@/lib/updateSlots'
import { withResumeSlot, writeRequest } from '@/lib/subscription'
import type { SubscribeRequest } from '@/utils/geyser'

const YIELD_EVERY = 1024

/** Some servers do not answer GetSlot, and the stream should not wait for it. */
const GET_SLOT_TIMEOUT_MS = 3_000

/** A server can count a connection that went silent until it notices, too. */
const SILENT_CONNECTION_COUNTS_MS = 120_000

/** The answer, or null when there is none in time or it is an error. */
const answerWithin = async <T>(
  timeoutMs: number,
  answer: Promise<T>,
): Promise<T | null> => {
  let timer: ReturnType<typeof setTimeout> | undefined
  const timeout = new Promise<null>((resolve) => {
    timer = setTimeout(resolve, timeoutMs, null)
  })
  try {
    return await Promise.race([answer, timeout])
  } catch {
    return null
  } finally {
    clearTimeout(timer)
  }
}

export type UpdateHandler = (update: any) => void | Promise<void>

/**
 * The connection dropped and the stream is reconnecting. Drop what you derived from
 * `partialBanks`; the replay from `replayFromSlot` resends the ones at or above it whole.
 */
export interface DisconnectedEvent {
  partialBanks: BankRef[]
  replayFromSlot: string | null
}

export type DisconnectedHandler = (
  event: DisconnectedEvent,
) => void | Promise<void>

/**
 * The server no longer has the slot to resume from, or the stream dropped before it had one,
 * so updates may be missing and nothing resends them. The stream continues from `replayFromSlot`, or at the live tip when it is
 * null. Load the current state (over RPC, for example), and keep what you load when a
 * replayed update carries an older slot.
 */
export interface UpdatesLostEvent {
  replayFromSlot: string | null
}

export type UpdatesLostHandler = (
  event: UpdatesLostEvent,
) => void | Promise<void>

type RunnerEvent = ReconnectEvent | ({ type: 'UpdatesLost' } & UpdatesLostEvent)

export interface GeyserRunnerOptions {
  onUpdate: UpdateHandler
  onDisconnected?: DisconnectedHandler
  onUpdatesLost?: UpdatesLostHandler
  /** Builds a client; pass reconnect options to its constructor (see createClient.ts). */
  createClient: () => GeyserClient
  request: SubscribeRequest
  /** New subscriptions in a row, after the stream gave up, before runGeyser throws. */
  maxRetries?: number
  /**
   * Subscribe again when nothing arrived for this long; 0 turns this off. Keep it at 20 s or
   * more, as the server pings every 10 s, and well below the window it replays (150 slots by
   * default, about 60 s).
   */
  idleTimeoutMs?: number
  maxQueueSize?: number
  dropLogIntervalMs?: number
  metricsIntervalMs?: number
  logMetrics?: boolean
  logDrops?: boolean
  logSubscriptions?: boolean
}

/**
 * Streams with `subscribeWithReconnect()`: the stream reconnects by itself and replays from
 * the last confirmed slot. When it gives up (its retry budget is spent) or falls silent,
 * the runner subscribes again with `fromSlot`. When the server no longer has that slot
 * (OUT_OF_RANGE), it continues from the oldest one the server has, or at the live tip, and
 * tells `onUpdatesLost`. Throws when the server rejects the request with RESOURCE_EXHAUSTED,
 * or after `maxRetries` failed subscriptions.
 */
export const runGeyser = async ({
  onUpdate,
  onDisconnected,
  onUpdatesLost,
  createClient,
  request,
  maxRetries = 2000000,
  idleTimeoutMs = 30000,
  maxQueueSize = 10000,
  dropLogIntervalMs = 10000,
  metricsIntervalMs = 10000,
  logMetrics = false,
  logDrops = true,
  logSubscriptions = true,
}: GeyserRunnerOptions): Promise<void> => {
  console.log('Starting geyser client...')

  const eventQueue = createUpdateQueue<RunnerEvent>(maxQueueSize)
  let droppedUpdates = 0
  let receivedUpdates = 0
  let processedUpdates = 0
  let lastDropLog = 0
  let lastSeenSlot = 0
  let lastReceivedAt = 0
  let lastProcessedAt = 0
  let lastMetricsReceived = 0
  let lastMetricsProcessed = 0
  let lastMetricsDropped = 0

  let currentRequest: SubscribeRequest = request
  const resumePoint = createResumePoint(request.commitment)

  const enqueueUpdate = (
    event: ReconnectEvent & { type: 'Update' },
    now: number,
  ) => {
    if (eventQueue.enqueue(event)) {
      resumePoint.onUpdate(event.update, now)
      lastSeenSlot = Math.max(lastSeenSlot, getUpdateSlot(event.update) ?? 0)
    } else {
      droppedUpdates += 1
      if (logDrops) {
        const now = Date.now()
        if (now - lastDropLog >= dropLogIntervalMs) {
          console.warn(
            `Dropping updates (queue full). dropped=${droppedUpdates}`,
          )
          lastDropLog = now
        }
      }
    }
  }

  /** Never drops the event: returns the error to stop with when even the reserve is full. */
  const enqueueControl = (
    event: Exclude<RunnerEvent, { type: 'Update' }>,
  ): Error | undefined => {
    if (eventQueue.enqueueReserved(event)) return undefined
    eventQueue.close()
    return new Error(
      'Disconnected event reserve exhausted. Resync application state before restarting the stream.',
    )
  }

  const processEvent = (event: RunnerEvent) => {
    if (event.type === 'UpdatesLost') {
      return onUpdatesLost?.({ replayFromSlot: event.replayFromSlot })
    }
    if (event.type === 'Disconnected') {
      const { partialBanks, replayFromSlot } = event
      return onDisconnected?.({ partialBanks, replayFromSlot })
    }
    return onUpdate(event.update)
  }

  // Synchronous handlers drain in a batch. Await asynchronous handlers in FIFO order,
  // and yield to the event loop every YIELD_EVERY events so the stream keeps being read.
  // About 4x the throughput of awaiting next() per event (bench/queue.bench.ts).
  const processEvents = async (): Promise<void> => {
    let sinceYield = 0
    while (true) {
      const event = eventQueue.shift()
      if (event === undefined) {
        if (eventQueue.closed) return
        sinceYield = 0
        await eventQueue.wait()
        continue
      }
      try {
        const pending = processEvent(event)
        if (pending && typeof pending.then === 'function') await pending
      } catch (error) {
        console.warn('Update handler failed:', error)
      }
      if (logMetrics && event.type === 'Update') {
        processedUpdates += 1
        lastProcessedAt = Date.now()
      }
      if (++sinceYield >= YIELD_EVERY) {
        sinceYield = 0
        await new Promise((resolve) => setImmediate(resolve))
      }
    }
  }

  void processEvents()

  let metricsTimer: ReturnType<typeof setInterval> | undefined
  if (logMetrics) {
    metricsTimer = setInterval(() => {
      const receivedDelta = receivedUpdates - lastMetricsReceived
      const processedDelta = processedUpdates - lastMetricsProcessed
      const droppedDelta = droppedUpdates - lastMetricsDropped
      lastMetricsReceived = receivedUpdates
      lastMetricsProcessed = processedUpdates
      lastMetricsDropped = droppedUpdates

      const now = Date.now()
      const lastUpdateAge =
        lastReceivedAt > 0 ? now - lastReceivedAt : undefined
      const lastProcessedAge =
        lastProcessedAt > 0 ? now - lastProcessedAt : undefined
      const intervalSec = metricsIntervalMs / 1000
      const receivedRate = Math.round(receivedDelta / intervalSec)
      const processedRate = Math.round(processedDelta / intervalSec)
      const droppedRate = Math.round(droppedDelta / intervalSec)

      console.log(
        `metrics queue=${eventQueue.size()} receivedRate=${receivedRate}/s processedRate=${processedRate}/s droppedRate=${droppedRate}/s lastSeenSlot=${lastSeenSlot} lastUpdateMs=${lastUpdateAge ?? 'n/a'} lastProcessedMs=${lastProcessedAge ?? 'n/a'}`,
      )
    }, metricsIntervalMs)
  }

  const sleep = (ms: number) =>
    new Promise((resolve) => setTimeout(resolve, ms))

  try {
    let retries = 0
    let silentConnectionUntil = 0
    while (retries <= maxRetries) {
      let sawUpdates = false
      let overflow: Error | undefined
      let silent = false
      let startSlot: number | null = null
      let opened = false
      let reached = false
      const startedAt = Date.now()
      const watchdog = createIdleWatchdog(idleTimeoutMs)
      watchdog.silence.catch(() => {
        silent = true
      })
      const subscribe = async () => {
        const client = createClient()
        await client.connect()
        const version = await client.getVersion()
        reached = true
        const position = resumePoint.fromSlot()
        // A drop before the first update would leave no position. The server knows one; some
        // servers do not answer this.
        if (position === null && !currentRequest.fromSlot) {
          const answer = await answerWithin(
            GET_SLOT_TIMEOUT_MS,
            client.getSlot(currentRequest.commitment),
          )
          startSlot = answer && Number(answer.slot)
        }
        // The runner gave up on this attempt: it must not open a stream any more.
        if (silent) throw new Error('Given up after a silence')
        console.log('version: ', version)
        if (logSubscriptions) {
          console.log('Sending subscription request...')
        }
        // The server replays only from the first request of a stream (Yellowstone gRPC 17),
        // so the resume point goes into this one. The stream keeps track of it from here on.
        const stream = await client.subscribeWithReconnect(
          withResumeSlot(currentRequest, position),
        )
        opened = true
        // Too late: nobody would read or close it.
        if (silent) stream.destroy()
        return stream
      }
      // The stream started once the server sent something. Yellowstone pings at once.
      let started = false
      const start = () => {
        started = true
        if (startSlot !== null) resumePoint.onStart(startSlot)
        startSlot = null
      }
      try {
        const stream = await Promise.race([subscribe(), watchdog.silence])

        const streamClosed = new Promise<void>((_, reject) => {
          stream.on('error', (error: any) => reject(error))
          stream.on('end', () => reject(new Error('Stream ended')))
          stream.on('close', () => reject(new Error('Stream closed')))
        })

        const onData = (event: ReconnectEvent) => {
          const now = Date.now()
          watchdog.heard()
          resumePoint.onMessage(now)
          if (event.type === 'Disconnected') {
            console.warn(
              `Geyser connection dropped; reconnecting from slot ${event.replayFromSlot ?? 'tip'}, ${event.partialBanks.length} partial bank(s) to discard`,
            )
            resumePoint.onDisconnected(event.replayFromSlot)
            overflow = enqueueControl(event)
            // Within seconds of the start the stream has no position of its own.
            if (event.replayFromSlot === null && !overflow) {
              overflow = enqueueControl({
                type: 'UpdatesLost',
                replayFromSlot: null,
              })
            }
            if (overflow) stream.destroy(overflow)
            return
          }
          if (!started) start()
          const update = event.update as any
          if (update?.ping != undefined) {
            writeRequest(stream, { ping: { id: 1 } }).catch((error) =>
              console.warn('Ping response failed:', error),
            )
            return
          }
          if (update?.pong != undefined) {
            return
          }
          sawUpdates = true
          silentConnectionUntil = 0
          if (logMetrics) {
            receivedUpdates += 1
            lastReceivedAt = now
          }
          enqueueUpdate(event, now)
        }

        stream.on('data', onData)
        try {
          await Promise.race([streamClosed, watchdog.silence])
        } finally {
          stream.off('data', onData)
          if (silent) stream.destroy()
        }
      } catch (error) {
        if (overflow) throw overflow
        const now = Date.now()
        const exhausted = resourceExhaustedMessage(error)
        // Right after a silence, a limit on streams can still count the old connection. The
        // time starts when the server answers again.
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
        if (opened && silent && !started) start()
        const hadPosition =
          resumePoint.fromSlot() !== null || Boolean(currentRequest.fromSlot)
        const named = hadPosition ? refusedPosition(error) : null
        // Whatever the reason, do not ask for the same slot forever.
        const notRefused =
          !hadPosition || !reached || exhausted !== null || isUnavailable(error)
        const lost =
          named ??
          (resumePoint.onFailure({ startedAt, notRefused, silent }, now)
            ? { oldestSlot: null }
            : null)
        if (lost) {
          resumePoint.onLost(lost.oldestSlot, now)
          currentRequest = { ...currentRequest, fromSlot: undefined }
        }
        const replayFromSlot = resumePoint.fromSlot()
        if (lost) {
          console.warn(
            `The server does not replay from the slot to resume from (${errorText(error)}). Continuing from slot ${replayFromSlot ?? 'tip'}: updates may be missing.`,
          )
        } else {
          console.error(`Connection failed. Retrying ...`, error)
        }
        // A stream dropped, and nobody knows where it was.
        const unknownPosition = started && !hadPosition
        // The stream did not report this drop itself (it fell silent, or gave up).
        const partialBanks = resumePoint.takePartialBanks()
        if (partialBanks.length > 0) {
          overflow = enqueueControl({
            type: 'Disconnected',
            partialBanks,
            replayFromSlot,
          })
        }
        if ((lost || unknownPosition) && !overflow) {
          overflow = enqueueControl({ type: 'UpdatesLost', replayFromSlot })
        }
        if (overflow) throw overflow
        retries = sawUpdates || named ? 0 : retries + 1
        if (retries > maxRetries) {
          throw error
        }
        const delayMs = Math.min(1000 * 2 ** Math.min(retries, 5), 30000)
        await sleep(delayMs)
      } finally {
        watchdog.stop()
      }
    }
  } finally {
    clearInterval(metricsTimer)
    eventQueue.close()
  }
}
