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

  read(): Promise<Item | Disconnected | null> {
    const next = this.next()
    return next ? Promise.resolve(next) : this.nextBatch()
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
      // A copy: the bytes in a decoded update are views, and one key that the application
      // keeps would hold on to the whole batch.
      return this.item(Buffer.from(this.batch.subarray(start, this.at)))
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
