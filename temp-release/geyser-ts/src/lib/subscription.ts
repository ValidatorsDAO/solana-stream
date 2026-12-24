import type { SubscribeRequest } from '@/utils/geyser'

/**
 * `request` with this `fromSlot`, so a new subscription continues where the last one stopped.
 * With null, `request` keeps its own `fromSlot`.
 */
export const withResumeSlot = (
  request: SubscribeRequest,
  fromSlot: string | null,
): SubscribeRequest => (fromSlot === null ? request : { ...request, fromSlot })

/** Writes a request (a filter change or a ping) to an open stream. */
export const writeRequest = (
  stream: { write: (chunk: unknown, callback: (error?: unknown) => void) => unknown },
  request: Partial<SubscribeRequest>,
): Promise<void> =>
  new Promise<void>((resolve, reject) => {
    stream.write(request, (error) => (error ? reject(error) : resolve()))
  })
