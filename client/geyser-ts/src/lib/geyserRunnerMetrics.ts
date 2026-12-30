export interface RunnerMetricsSnapshot {
  queueSize: number
  receivedUpdates: number
  processedUpdates: number
  droppedUpdates: number
  lastSeenSlot: number
  lastReceivedAt: number
  lastProcessedAt: number
}

export const startMetricsTimer = (
  intervalMs: number,
  snapshot: () => RunnerMetricsSnapshot,
): ReturnType<typeof setInterval> => {
  let lastReceived = 0
  let lastProcessed = 0
  let lastDropped = 0

  return setInterval(() => {
    const state = snapshot()
    const receivedDelta = state.receivedUpdates - lastReceived
    const processedDelta = state.processedUpdates - lastProcessed
    const droppedDelta = state.droppedUpdates - lastDropped
    lastReceived = state.receivedUpdates
    lastProcessed = state.processedUpdates
    lastDropped = state.droppedUpdates

    const now = Date.now()
    const lastUpdateAge =
      state.lastReceivedAt > 0 ? now - state.lastReceivedAt : undefined
    const lastProcessedAge =
      state.lastProcessedAt > 0 ? now - state.lastProcessedAt : undefined
    const intervalSec = intervalMs / 1000
    const receivedRate = Math.round(receivedDelta / intervalSec)
    const processedRate = Math.round(processedDelta / intervalSec)
    const droppedRate = Math.round(droppedDelta / intervalSec)

    console.log(
      `metrics queue=${state.queueSize} ` +
        `receivedRate=${receivedRate}/s processedRate=${processedRate}/s ` +
        `droppedRate=${droppedRate}/s lastSeenSlot=${state.lastSeenSlot} ` +
        `lastUpdateMs=${lastUpdateAge ?? 'n/a'} ` +
        `lastProcessedMs=${lastProcessedAge ?? 'n/a'}`,
    )
  }, intervalMs)
}
