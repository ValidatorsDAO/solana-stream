import type { ReconnectEvent } from '@validators-dao/solana-stream-sdk'

import { handleStreamFailure } from './geyserRunnerFailure'
import { startMetricsTimer } from './geyserRunnerMetrics'
import { createIdleWatchdog } from '@/lib/idleWatchdog'
import { createResumePoint } from '@/lib/resumePoint'
import { createUpdateQueue } from '@/lib/updateQueue'
import { getUpdateSlot } from '@/lib/updateSlots'
import { withResumeSlot, writeRequest } from '@/lib/subscription'
import type { SubscribeRequest } from '@/utils/geyser'

const YIELD_EVERY = 1024

/** Some servers do not answer GetSlot, and the stream should not wait for it. */
const GET_SLOT_TIMEOUT_MS = 3_000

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

export type {
  DisconnectedEvent,
  DisconnectedHandler,
  GeyserRunnerOptions,
  UpdateHandler,
  UpdatesLostEvent,
  UpdatesLostHandler,
} from './geyserRunnerTypes'
import type { GeyserRunnerOptions, RunnerEvent } from './geyserRunnerTypes'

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

  const metricsTimer = logMetrics
    ? startMetricsTimer(metricsIntervalMs, () => ({
        queueSize: eventQueue.size(),
        receivedUpdates,
        processedUpdates,
        droppedUpdates,
        lastSeenSlot,
        lastReceivedAt,
        lastProcessedAt,
      }))
    : undefined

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
      const watchdog = createIdleWatchdog(idleTimeoutMs)
      watchdog.silence.catch(() => {
        silent = true
      })
      const subscribe = async () => {
        const client = createClient()
        await client.connect()
        const version = await client.getVersion()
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
              'Geyser connection dropped; ' +
                `reconnecting from slot ${event.replayFromSlot ?? 'tip'}, ` +
                `${event.partialBanks.length} partial bank(s) to discard`,
            )
            resumePoint.onDisconnected(event.replayFromSlot)
            overflow = enqueueControl(event)
            // Within seconds of the start the stream has no position of its own.
            if (event.replayFromSlot === null) resumePoint.onSkipped()
            if (overflow) stream.destroy(overflow)
            return
          }
          if (!started) start()
          // Told now, not at the drop: what the handler loads must not end before the stream
          // begins.
          const lostUpdates = resumePoint.takeLostUpdates()
          if (lostUpdates) {
            overflow = enqueueControl({ type: 'UpdatesLost', ...lostUpdates })
            if (overflow) {
              stream.destroy(overflow)
              return
            }
          }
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
        const outcome = handleStreamFailure({
          error,
          now: Date.now(),
          opened,
          silent,
          started,
          sawUpdates,
          retries,
          maxRetries,
          silentConnectionUntil,
          currentRequest,
          resumePoint,
          onStart: start,
          enqueueDisconnected: enqueueControl,
        })
        silentConnectionUntil = outcome.silentConnectionUntil
        currentRequest = outcome.currentRequest
        retries = outcome.retries
        if (outcome.overflow) throw outcome.overflow
        await sleep(outcome.delayMs)
      } finally {
        watchdog.stop()
      }
    }
  } finally {
    clearInterval(metricsTimer)
    eventQueue.close()
  }
}
