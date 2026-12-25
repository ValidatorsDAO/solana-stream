import Client from '@triton-one/yellowstone-grpc'
import type {
  ChannelOptions,
  ReconnectOptions,
} from '@triton-one/yellowstone-grpc'
import { connectGeyser } from './geyser-connection'

/**
 * The class the upstream package exports by default. With `module: nodenext`, TypeScript takes
 * that package for CommonJS and finds the class one level deeper than Node.js does.
 */
type UpstreamClient = typeof Client extends { default: infer Class }
  ? Class
  : typeof Client
const UpstreamClient = Client as unknown as UpstreamClient

// A fixed 16 MiB window on BOTH levels avoids a client-side HTTP/2
// throughput ceiling on high-volume streams. Adaptive mode ignores the fixed
// sizes, so keep it off unless the caller explicitly opts back in.
export const HIGH_THROUGHPUT_GRPC_WINDOW_BYTES = 16 * 1024 * 1024

export const DEFAULT_GEYSER_CHANNEL_OPTIONS: Readonly<ChannelOptions> = {
  grpcInitialStreamWindowSize: HIGH_THROUGHPUT_GRPC_WINDOW_BYTES,
  grpcInitialConnectionWindowSize: HIGH_THROUGHPUT_GRPC_WINDOW_BYTES,
  grpcHttp2AdaptiveWindow: false,
}

/** Return independent channel options. Overrides win; the caller's object is not mutated. */
export function geyserChannelOptions(overrides?: ChannelOptions): ChannelOptions {
  return { ...DEFAULT_GEYSER_CHANNEL_OPTIONS, ...overrides }
}

/**
 * Yellowstone client with throughput-oriented HTTP/2 receive windows. It is the upstream
 * `Client`, with the same constructor, methods and streams, on a connection that hands over
 * every update that has arrived at once. The upstream one asks for each update on its own.
 */
export class GeyserClient extends UpstreamClient {
  readonly #options: unknown[]

  constructor(
    endpoint: string,
    xToken?: string,
    channelOptions?: ChannelOptions,
    reconnectOptions?: ReconnectOptions,
  ) {
    const channel = geyserChannelOptions(channelOptions)
    super(endpoint, xToken, channel, reconnectOptions)
    this.#options = [endpoint, xToken, channel, reconnectOptions]
  }

  override async connect(): Promise<void> {
    // The methods of the upstream class pass encoded messages to this private field. The
    // package pins the upstream version, and the tests compare the two clients.
    Object.assign(this, { _grpcClient: await connectGeyser(...this.#options) })
  }
}
