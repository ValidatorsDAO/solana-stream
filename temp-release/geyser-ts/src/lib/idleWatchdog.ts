/** Checks per timeout. A blocked event loop runs one late check, so it is not taken for silence. */
const CHECKS_PER_TIMEOUT = 10

export interface IdleWatchdog {
  /** Call for every message, the server's pings included. */
  heard: () => void
  /** Rejects once nothing was heard for the timeout, at most a tenth of it later. */
  silence: Promise<never>
  stop: () => void
}

/**
 * A connection can stop delivering without an error (a NAT entry expired, a host went away).
 * Yellowstone gRPC servers ping every 10 s, so a longer silence means the connection is gone,
 * however rarely the filters match. A timeout of 0 turns the watchdog off.
 */
export const createIdleWatchdog = (timeoutMs: number): IdleWatchdog => {
  let quietChecks = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  const silence = new Promise<never>((_, reject) => {
    if (!(timeoutMs > 0 && Number.isFinite(timeoutMs))) return
    const interval = timeoutMs / CHECKS_PER_TIMEOUT
    const check = () => {
      quietChecks += 1
      // The last message came at any time before the first quiet check.
      if (quietChecks > CHECKS_PER_TIMEOUT) {
        reject(
          new Error(`Nothing received for ${timeoutMs} ms, not even a ping`),
        )
        return
      }
      timer = setTimeout(check, interval)
    }
    timer = setTimeout(check, interval)
  })

  return {
    heard: () => {
      quietChecks = 0
    },
    silence,
    stop: () => clearTimeout(timer),
  }
}
