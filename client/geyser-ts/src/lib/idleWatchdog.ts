/** Checks per timeout. A blocked event loop runs one late check, so it is not taken for silence. */
const CHECKS = 10

export interface IdleWatchdog {
  /** Call for every message, the server's pings included. */
  heard: () => void
  /** Rejects once nothing was heard for the timeout. */
  silence: Promise<never>
  stop: () => void
}

/**
 * A connection can stop delivering without an error (a NAT entry expired, a host went away).
 * Yellowstone gRPC servers ping every 10 s, so a longer silence means the connection is gone,
 * however rarely the filters match.
 */
export const createIdleWatchdog = (timeoutMs: number): IdleWatchdog => {
  let quietChecks = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  const silence = new Promise<never>((_, reject) => {
    const check = () => {
      quietChecks += 1
      if (quietChecks >= CHECKS) {
        reject(
          new Error(`Nothing received for ${timeoutMs} ms, not even a ping`),
        )
        return
      }
      timer = setTimeout(check, timeoutMs / CHECKS)
    }
    timer = setTimeout(check, timeoutMs / CHECKS)
  })
  return {
    heard: () => {
      quietChecks = 0
    },
    silence,
    stop: () => clearTimeout(timer),
  }
}
