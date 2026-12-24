// Yellowstone gRPC 17 ends a subscription whose request is larger than the server's
// max_decoding_message_size with RESOURCE_EXHAUSTED and a message that names the limit.
// Reconnecting sends the same request and gets the same answer, so the runner stops.
//
// @triton-one/yellowstone-grpc (napi) reports a stream status as
// Error('subscribe stream receive failed') whose `cause` carries tonic's text:
//   code: 'Some resource has been exhausted', message: "<server message>"
// @grpc/grpc-js errors carry `code: 8` and `details` instead.
interface GrpcStatus {
  code: number
  name: string
  tonic: string
}
const RESOURCE_EXHAUSTED: GrpcStatus = {
  code: 8,
  name: 'RESOURCE_EXHAUSTED',
  tonic: "code: 'Some resource has been exhausted'",
}
// The server no longer holds the slot that `fromSlot` asks for (it keeps a bounded window,
// 150 slots by default). The same position gets the same answer from then on.
const OUT_OF_RANGE: GrpcStatus = {
  code: 11,
  name: 'OUT_OF_RANGE',
  tonic: "code: 'Operation was attempted past the valid range'",
}
const QUOTED_MESSAGE = /^, message: ("(?:[^"\\]|\\.)*")/

const unquote = (quoted: string): string => {
  try {
    return JSON.parse(quoted)
  } catch {
    return quoted.slice(1, -1)
  }
}

/** The server's message when `error` carries `status`, else null. */
const statusMessage = (error: unknown, status: GrpcStatus): string | null => {
  let current: unknown = error
  for (let depth = 0; current != null && depth < 8; depth += 1) {
    const { code, details, message, cause } = current as {
      code?: unknown
      details?: unknown
      message?: unknown
      cause?: unknown
    }
    if (code === status.code || code === status.name) {
      return String(details ?? message ?? '')
    }
    if (typeof message === 'string' && message.startsWith(status.tonic)) {
      const quoted = message.slice(status.tonic.length).match(QUOTED_MESSAGE)
      return quoted ? unquote(quoted[1]) : message
    }
    current = cause
  }
  return null
}

/** The server's message when `error` is a RESOURCE_EXHAUSTED status, else null. */
export const resourceExhaustedMessage = (error: unknown): string | null =>
  statusMessage(error, RESOURCE_EXHAUSTED)

/**
 * Set when the server no longer has the slot that `fromSlot` asked for: its message, and the
 * oldest slot it still has when the message names one, as Yellowstone gRPC does ("broadcast
 * from 100 is not available, last available: 250").
 */
export const lostPosition = (
  error: unknown,
): { message: string; oldestSlot: number | null } | null => {
  const message = statusMessage(error, OUT_OF_RANGE)
  // The client reports an update over its size limit with the same status.
  if (message === null || message.includes('message length too large')) {
    return null
  }
  const oldest = message.match(/last available: (\d+)/)
  return { message, oldestSlot: oldest ? Number(oldest[1]) : null }
}
