import type {
  BankRef,
  GeyserClient,
  ReconnectEvent,
} from '@validators-dao/solana-stream-sdk'

import { lostPosition, resourceExhaustedMessage } from '@/lib/grpcStatus'
import { createIdleWatchdog } from '@/lib/idleWatchdog'
import { createUpdateQueue } from '@/lib/updateQueue'
import { getUpdateBank, getUpdateSlot } from '@/lib/updateSlots'
import { withResumeSlot, writeRequest } from '@/lib/subscription'
import type { SubscribeRequest } from '@/utils/geyser'

const YIELD_EVERY = 1024

/** The oldest slots a server has are about to go: ask for the ones this far above them. */
const OLDEST_SLOT_MARGIN = 10

/** A server can count a connection that went silent until it notices, too. */
const SILENT_CONNECTION_COUNTS_MS = 120_000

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
 * The server no longer has the slot to resume from, so updates may be missing and nothing
 * resends them. The stream continues from `replayFromSlot`, or at the live tip when it is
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
  // Where the next subscription replays from; 0 before anything was received.
  let resumeSlot = 0
  // Banks from there on that delivered content since the last Disconnected event.
  let banks: BankRef[] = []

  const trackPosition = (update: any) => {
    const slot = getUpdateSlot(update)
    if (slot === null) return
    lastSeenSlot = Math.max(lastSeenSlot, slot)
    resumeSlot = Math.max(resumeSlot, slot - 1)
    const bank = getUpdateBank(update)
    if (bank === null) return
    const { slot: bankSlot, bankId } = bank
    const isBank = (b?: BankRef) => b?.slot === bankSlot && b.bankId === bankId
    if (isBank(banks[banks.length - 1]) || banks.some(isBank)) return
    banks = banks.filter((b) => Number(b.slot) >= resumeSlot)
    banks.push({ slot: bankSlot, bankId })
  }

  const enqueueUpdate = (event: ReconnectEvent & { type: 'Update' }) => {
    if (eventQueue.enqueue(event)) {
      trackPosition(event.update)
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
    let triedOldestSlot = false
    let silentConnectionUntil = 0
    while (retries <= maxRetries) {
      let sawUpdates = false
      let overflow: Error | undefined
      let silent = false
      const watchdog = createIdleWatchdog(idleTimeoutMs)
      watchdog.silence.catch(() => {
        silent = true
      })
      // The runner gave up on this attempt: it must not open a stream any more.
      const checkGivenUp = () => {
        if (silent) throw new Error('Given up after a silence')
      }
      const subscribe = async () => {
        const client = createClient()
        await client.connect()
        checkGivenUp()
        const version = await client.getVersion()
        checkGivenUp()
        console.log('version: ', version)
        if (logSubscriptions) {
          console.log('Sending subscription request...')
        }
        // The server replays only from the first request of a stream (Yellowstone gRPC 17),
        // so the resume point goes into this one. The stream keeps track of it from here on.
        const stream = await client.subscribeWithReconnect(
          withResumeSlot(currentRequest, resumeSlot),
        )
        // Too late: nobody would read or close it.
        if (silent) stream.destroy()
        return stream
      }
      try {
        const stream = await Promise.race([subscribe(), watchdog.silence])

        const streamClosed = new Promise<void>((_, reject) => {
          stream.on('error', (error: any) => reject(error))
          stream.on('end', () => reject(new Error('Stream ended')))
          stream.on('close', () => reject(new Error('Stream closed')))
        })

        const onData = (event: ReconnectEvent) => {
          watchdog.heard()
          if (event.type === 'Disconnected') {
            console.warn(
              `Geyser connection dropped; reconnecting from slot ${event.replayFromSlot ?? 'tip'}, ${event.partialBanks.length} partial bank(s) to discard`,
            )
            // The stream follows the confirmed slot even while the filters match nothing,
            // and every bank it lists as partial is at or above it.
            if (event.replayFromSlot !== null) {
              resumeSlot = Number(event.replayFromSlot)
            }
            banks = []
            overflow = enqueueControl(event)
            if (overflow) stream.destroy(overflow)
            return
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
          triedOldestSlot = false
          silentConnectionUntil = 0
          if (logMetrics) {
            receivedUpdates += 1
            lastReceivedAt = Date.now()
          }
          enqueueUpdate(event)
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
        if (silent) {
          silentConnectionUntil = Date.now() + SILENT_CONNECTION_COUNTS_MS
        }
        const exhausted = resourceExhaustedMessage(error)
        // Right after a silence, a limit on streams can still count the old connection.
        if (exhausted !== null && Date.now() >= silentConnectionUntil) {
          throw new Error(
            `The gRPC server ended the subscription with RESOURCE_EXHAUSTED: ${exhausted}. ` +
              'Not reconnecting: the server rejects the same request again. Send a smaller ' +
              'request (fewer filters, accounts or owners), or split it across connections.',
            { cause: error },
          )
        }
        // Without a position to give up, OUT_OF_RANGE has another cause: retry as usual.
        const hadPosition = resumeSlot > 0 || Boolean(currentRequest.fromSlot)
        const lost = hadPosition ? lostPosition(error) : null
        if (lost) {
          // The window moves on while the runner reconnects. When it outran this attempt as
          // well, do not chase it.
          triedOldestSlot = !triedOldestSlot && lost.oldestSlot !== null
          resumeSlot = triedOldestSlot
            ? lost.oldestSlot! + OLDEST_SLOT_MARGIN
            : 0
          currentRequest = { ...currentRequest, fromSlot: undefined }
        }
        const replayFromSlot = resumeSlot > 0 ? String(resumeSlot) : null
        if (lost) {
          console.warn(
            `The server no longer has the slot to resume from (${lost.message}). Continuing from slot ${replayFromSlot ?? 'tip'}: updates may be missing.`,
          )
        } else {
          console.error(`Connection failed. Retrying ...`, error)
        }
        // The stream did not report this drop itself (it fell silent, or gave up).
        if (banks.length > 0) {
          const partialBanks = banks
          banks = []
          overflow = enqueueControl({
            type: 'Disconnected',
            partialBanks,
            replayFromSlot,
          })
        }
        if (lost && !overflow) {
          overflow = enqueueControl({ type: 'UpdatesLost', replayFromSlot })
        }
        if (overflow) throw overflow
        retries = sawUpdates || lost ? 0 : retries + 1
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
