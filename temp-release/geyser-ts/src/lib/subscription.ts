import type { SubscribeRequest } from '@/utils/geyser'

/**
 * `request` with `fromSlot` set to `resumeSlot`, so a new subscription continues where the
 * last one stopped. Before anything was received (0), `request` keeps its own `fromSlot`.
 */
export const withResumeSlot = (
  request: SubscribeRequest,
  resumeSlot: number,
): SubscribeRequest =>
  resumeSlot > 0 ? { ...request, fromSlot: String(resumeSlot) } : request

/** Writes a request (a filter change or a ping) to an open stream. */
export const writeRequest = (
  stream: { write: (chunk: unknown, callback: (error?: unknown) => void) => unknown },
  request: Partial<SubscribeRequest>,
): Promise<void> =>
  new Promise<void>((resolve, reject) => {
    stream.write(request, (error) => (error ? reject(error) : resolve()))
  })
