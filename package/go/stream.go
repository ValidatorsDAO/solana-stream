// Package solanastream streams Solana data to your application, as it happens.
//
// [SubscribeGeyser] brings transactions, accounts, slots and blocks from a Yellowstone (Geyser)
// gRPC server. It connects again after a cut or a silence, goes on where the stream stopped, and
// says so when updates may be missing.
//
// [SubscribeShreds] brings transactions as the leader sends them out, over QUIC or gRPC. They are
// earlier, and have no result yet. It connects again too, but nobody sends lost ones again.
package solanastream

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"math"
	"net/url"
	"strings"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/credentials"
	"google.golang.org/grpc/credentials/insecure"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

const (
	defaultIdleTimeout = 30 * time.Second

	// windowBytes is how much the server may send ahead of the application. The default of
	// gRPC, 64 KiB, stops a busy stream at every round trip.
	windowBytes = 16 << 20

	// maxUpdateBytes is the largest update to take. The default of gRPC is 4 MiB, and a block
	// can be larger.
	maxUpdateBytes = 64 << 20
)

// GeyserConfig says where a stream comes from. Only Endpoint is required.
type GeyserConfig struct {
	// Endpoint is the URL of the gRPC server: http://host:port, or https://host:port for TLS.
	Endpoint string
	// XToken is the token that your provider gave you, if it uses one.
	XToken string
	// IdleTimeout is how long nothing may arrive before the stream connects again, and 30
	// seconds when it is 0. A server sends a ping every 10 seconds, so keep it above 20.
	// Below 0 there is no limit, and a connection that died without a word goes unnoticed.
	IdleTimeout time.Duration
	// MaxRetries is how many times in a row the stream connects again without getting
	// anywhere, before Recv returns the error. 0 is no limit.
	MaxRetries int
	// DialOptions are added to the ones of the SDK, for a proxy or your own certificates.
	DialOptions []grpc.DialOption
}

// GeyserStream is an open subscription. Get its events with Recv, and Close it at the end.
type GeyserStream struct {
	ctx      context.Context
	cancel   context.CancelFunc
	done     chan struct{}
	target   string
	options  []grpc.DialOption
	idle     time.Duration
	retries  retries
	requests requests
	buffer   buffer[Event]
	taken    []Event
	takenErr error
}

// SubscribeGeyser subscribes to a Yellowstone gRPC server. It returns at once, with an error
// only if the config or the request cannot work. The connection is made in the background, and
// Recv says how it goes. The stream ends when ctx does.
func SubscribeGeyser(ctx context.Context, config GeyserConfig, request *geyser.SubscribeRequest) (*GeyserStream, error) {
	target, transport, err := parseEndpoint(config.Endpoint)
	if err != nil {
		return nil, err
	}
	stream := &GeyserStream{
		done:    make(chan struct{}),
		target:  target,
		idle:    config.IdleTimeout,
		retries: retries{max: config.MaxRetries},
		buffer:  newBuffer[Event](),
		options: append([]grpc.DialOption{
			grpc.WithTransportCredentials(transport),
			grpc.WithInitialWindowSize(windowBytes),
			grpc.WithInitialConnWindowSize(windowBytes),
			grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(maxUpdateBytes)),
		}, config.DialOptions...),
	}
	if stream.idle == 0 {
		stream.idle = defaultIdleTimeout
	} else if stream.idle < 0 {
		stream.idle = math.MaxInt64
	}
	stream.requests.token = strings.TrimSpace(config.XToken)
	if err := stream.requests.set(request); err != nil {
		return nil, err
	}
	stream.ctx, stream.cancel = context.WithCancel(ctx)
	go func() {
		defer close(stream.done)
		stream.buffer.close(stream.run(request.GetFromSlot()))
	}()
	return stream, nil
}

// Recv waits for the next event. After an error the stream is over: the server refuses the
// request, MaxRetries is used up, or the context ended. In the first two cases, everything that
// arrived before comes first. Call it from one goroutine at a time.
//
// Take your time with an event: the stream does not drop any. If you are slower than the
// updates for long, the server ends the connection, and the stream goes on where it was, or
// says that updates are lost.
func (s *GeyserStream) Recv() (Event, error) {
	if len(s.taken) == 0 {
		s.taken, s.takenErr = s.buffer.take()
	}
	if err := cmp.Or(s.ctx.Err(), s.takenErr); err != nil {
		return Event{}, err
	}
	event := s.taken[0]
	s.taken[0] = Event{}
	s.taken = s.taken[1:]
	return event, nil
}

// SetRequest replaces the filters of the open stream, without a new connection. Updates of the
// old ones can still come for a moment. FromSlot has no effect here. It can be called while
// another goroutine is in Recv.
func (s *GeyserStream) SetRequest(request *geyser.SubscribeRequest) error {
	return s.requests.set(request)
}

// Close ends the stream and waits until its connection is closed.
func (s *GeyserStream) Close() {
	s.cancel()
	<-s.done
}

// parseEndpoint returns where to connect. An error does not repeat the endpoint, because some
// have a token in them.
func parseEndpoint(endpoint string) (string, credentials.TransportCredentials, error) {
	parsed, err := url.Parse(strings.TrimSpace(endpoint))
	if err != nil || parsed.Hostname() == "" || (parsed.Scheme != "http" && parsed.Scheme != "https") {
		return "", nil, errors.New("the endpoint must be a URL such as http://host:10000 or https://host")
	}
	if strings.Trim(parsed.Path, "/") != "" || parsed.RawQuery != "" || parsed.User != nil {
		return "", nil, errors.New("the endpoint must have only a host and a port; a token goes into XToken")
	}
	port, transport := "80", insecure.NewCredentials()
	if parsed.Scheme == "https" {
		port, transport = "443", credentials.NewTLS(nil)
	}
	if parsed.Port() != "" {
		port = parsed.Port()
	}
	host := parsed.Hostname()
	if strings.Contains(host, ":") {
		host = "[" + host + "]"
	}
	return fmt.Sprintf("dns:///%s:%s", host, port), transport, nil
}
