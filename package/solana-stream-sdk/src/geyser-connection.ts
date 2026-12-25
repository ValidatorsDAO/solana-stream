import { createRequire } from 'node:module'

const { GeyserConnection } = createRequire(import.meta.url)(
  '@validators-dao/solana-shreds-client',
)

interface Disconnected {
  type: 'Disconnected'
  partialBanks: { slot: string; bankId: string }[]
  replayFromSlot?: string
}

/** A stream of the native client: a read takes everything that has arrived. */
interface NativeStream {
  read(): Promise<{
    updates: Uint8Array
    disconnected?: Omit<Disconnected, 'type'>
  } | null>
  writeRaw(request: Buffer): Promise<void>
  close(): void
}

/**
 * Waits for a turn of the event loop. Each update of the upstream client comes from another
 * thread and takes one, and handlers, timers and I/O count on that. The tick is for a handler
 * that awaits setImmediate() itself: it asks for its turn first, and gets it first.
 */
const afterHandlers = () =>
  new Promise<void>((resolve) => process.nextTick(setImmediate, resolve))

/**
 * Gives the stream classes of the upstream package what they read from their own native
 * stream, one update at a time. `Item` is what they expect for an update.
 */
class Updates<Item> {
  private batch: Buffer = Buffer.alloc(0)
  private at = 0
  private disconnected?: Omit<Disconnected, 'type'>

  constructor(
    private readonly stream: NativeStream,
    private readonly item: (update: Buffer) => Item,
  ) {}

  async read(): Promise<Item | Disconnected | null> {
    try {
      return this.next() ?? (await this.nextBatch())
    } finally {
      await afterHandlers()
    }
  }

  private async nextBatch(): Promise<Item | Disconnected | null> {
    const batch = await this.stream.read()
    if (!batch) return null
    const { buffer, byteOffset, byteLength } = batch.updates
    this.batch = Buffer.from(buffer, byteOffset, byteLength)
    this.at = 0
    this.disconnected = batch.disconnected
    return this.next() ?? null
  }

  private next(): Item | Disconnected | undefined {
    if (this.at < this.batch.length) {
      const start = this.at + 4
      this.at = start + this.batch.readUInt32LE(this.at)
      // A copy in memory of its own: the bytes in a decoded update are views, and one key that
      // the application keeps holds on to what it is a view of. Buffer.from() would take that
      // from a pool, which has 64 KiB in new versions of Node.js.
      const update = Buffer.allocUnsafeSlow(this.at - start)
      this.batch.copy(update, 0, start, this.at)
      return this.item(update)
    }
    const { disconnected } = this
    this.disconnected = undefined
    return disconnected && { type: 'Disconnected', ...disconnected }
  }

  writeRaw(request: Uint8Array): Promise<void> {
    return this.stream.writeRaw(Buffer.from(request))
  }

  close(): void {
    this.stream.close()
  }
}

/** Connects, and returns what the upstream `Client` calls its native client. */
export const connectGeyser = async (...options: unknown[]) => {
  const connection = await GeyserConnection.connect(...options)
  const call = (method: string) => (request: Buffer) =>
    connection.call(method, request)
  const plain = (stream: NativeStream) =>
    new Updates(stream, (update) => update)
  return {
    getBlockHeight: call('getBlockHeight'),
    getLatestBlockhash: call('getLatestBlockhash'),
    getSlot: call('getSlot'),
    getVersion: call('getVersion'),
    isBlockhashValid: call('isBlockhashValid'),
    ping: call('ping'),
    subscribeReplayInfo: call('subscribeReplayInfo'),
    subscribe: async (request?: Buffer) =>
      plain(await connection.subscribe(request)),
    subscribeDeshred: async () => plain(await connection.subscribeDeshred()),
    subscribeWithReconnect: async (request?: Buffer) =>
      new Updates(
        await connection.subscribeWithReconnect(request),
        (update) => ({ type: 'Update', update }),
      ),
  }
}
