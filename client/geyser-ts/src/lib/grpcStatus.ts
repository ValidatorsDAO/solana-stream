// Yellowstone gRPC 17 ends a subscription whose request is larger than the server's
// max_decoding_message_size with RESOURCE_EXHAUSTED and a message that names the limit.
// Reconnecting sends the same request and gets the same answer, so the runner stops.
//
// @triton-one/yellowstone-grpc (napi) reports a stream status as
// Error('subscribe stream receive failed') whose `cause` carries tonic's text:
//   code: 'Some resource has been exhausted', message: "<server message>"
// @grpc/grpc-js errors carry `code: 8` and `details` instead.
const TONIC_RESOURCE_EXHAUSTED = "code: 'Some resource has been exhausted'"
const GRPC_RESOURCE_EXHAUSTED = 8
const QUOTED_MESSAGE = /^, message: ("(?:[^"\\]|\\.)*")/

const unquote = (quoted: string): string => {
  try {
    return JSON.parse(quoted)
  } catch {
    return quoted.slice(1, -1)
  }
}

/** The server's message when `error` is a RESOURCE_EXHAUSTED status, else null. */
export const resourceExhaustedMessage = (error: unknown): string | null => {
  let current: unknown = error
  for (let depth = 0; current != null && depth < 8; depth += 1) {
    const { code, details, message, cause } = current as {
      code?: unknown
      details?: unknown
      message?: unknown
      cause?: unknown
    }
    if (code === GRPC_RESOURCE_EXHAUSTED || code === 'RESOURCE_EXHAUSTED') {
      return String(details ?? message ?? '')
    }
    if (
      typeof message === 'string' &&
      message.startsWith(TONIC_RESOURCE_EXHAUSTED)
    ) {
      const quoted = message
        .slice(TONIC_RESOURCE_EXHAUSTED.length)
        .match(QUOTED_MESSAGE)
      return quoted ? unquote(quoted[1]) : message
    }
    current = cause
  }
  return null
}

// How servers refuse a `fromSlot` they cannot replay. The status code differs between them and
// between their versions, so the words decide. The group is the oldest slot they have.
const REFUSED_POSITION = [
  // Yellowstone gRPC, then without a replay window
  /is not available, last available: (\d+)/,
  /from_slot is not supported/,
  // Richat
  /first available slot: (\d+)/,
  /failed to get replay position for slot/,
  /replay `from_slot` available only for/,
  /blocks are not possible to replay/,
  // LaserStream. Richat uses this code for a client that reads too slowly, too.
  /code: 'Unrecoverable data loss or corruption'(?!.*"(lagged|closed)")/,
]

/** The server, or one behind it, is not there for now. That says nothing about the request. */
export const isUnavailable = (error: unknown): boolean =>
  /code: 'The service is currently unavailable'/.test(errorText(error))

/** The messages of `error` and its causes, in one line. */
export const errorText = (error: unknown): string => {
  const messages: string[] = []
  let current: any = error
  for (let depth = 0; current != null && depth < 8; depth += 1) {
    messages.push(String(current.details ?? current.message ?? current))
    current = current.cause
  }
  return messages.join(': ')
}

/**
 * Set when the server cannot replay from the `fromSlot` it was asked for, with the oldest slot
 * it has when it names one. It gives the same answer from then on.
 */
export const refusedPosition = (
  error: unknown,
): { oldestSlot: number | null } | null => {
  const text = errorText(error)
  for (const words of REFUSED_POSITION) {
    const match = text.match(words)
    if (match) return { oldestSlot: match[1] ? Number(match[1]) : null }
  }
  return null
}
