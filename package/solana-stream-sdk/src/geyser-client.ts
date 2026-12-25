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
type Upstream = InstanceType<UpstreamClient>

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
 * When the server ends a stream, the upstream stream destroys itself, together with the updates
 * that the application has not taken yet: up to 16, which it reads ahead. With one read ahead,
 * the end comes after the last update. The updates themselves wait in the batch.
 */
const readOneAhead = <Stream extends object>(stream: Stream): Stream => {
  const { _readableState } = stream as unknown as {
    _readableState: { highWaterMark: number }
  }
  _readableState.highWaterMark = 1
  return stream
}

/**
 * Yellowstone client with throughput-oriented HTTP/2 receive windows. It is the upstream
 * `Client`, with the same constructor, methods and streams, on a connection that hands over
 * every update that has arrived at once. The upstream one asks for each update on its own.
 */
export class GeyserClient extends UpstreamClient {
  constructor(
    endpoint: string,
    xToken?: string,
    channelOptions?: ChannelOptions,
    reconnectOptions?: ReconnectOptions,
  ) {
    super(endpoint, xToken, geyserChannelOptions(channelOptions), reconnectOptions)
  }

  override async connect(): Promise<void> {
    // The upstream class keeps its options in private fields, and its methods pass encoded
    // messages to another one. This package pins the upstream version, and the tests compare
    // the two clients.
    const { _insecureEndpoint, _insecureXToken, _channelOptions, _reconnectOptions } =
      this as unknown as Record<string, unknown>
    const native = await connectGeyser(
      ...[_insecureEndpoint, _insecureXToken],
      ...[_channelOptions, _reconnectOptions],
    )
    Object.assign(this, { _grpcClient: native })
  }

  override async subscribe(
    ...request: Parameters<Upstream['subscribe']>
  ): ReturnType<Upstream['subscribe']> {
    return readOneAhead(await super.subscribe(...request))
  }

  override async subscribeWithReconnect(
    ...request: Parameters<Upstream['subscribeWithReconnect']>
  ): ReturnType<Upstream['subscribeWithReconnect']> {
    return readOneAhead(await super.subscribeWithReconnect(...request))
  }

  override async subscribeDeshred(): ReturnType<Upstream['subscribeDeshred']> {
    return readOneAhead(await super.subscribeDeshred())
  }
}
