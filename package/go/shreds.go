package solanastream

import (
	"cmp"
	"context"
	"crypto/tls"
	"errors"
	"strings"
	"sync"
	"time"

	"google.golang.org/protobuf/proto"

	"github.com/ValidatorsDAO/solana-stream/package/go/shredstream"
)

// ShredsConfig says where a stream of Shreds comes from. Only Endpoint is required.
type ShredsConfig struct {
	// Endpoint is the URL of the server: quic://host for Shreds QUIC, whose port is 443 when
	// there is none, and http://host:port or https://host:port for Shreds gRPC.
	Endpoint string
	// XToken is the token that your provider gave you, if it uses one.
	XToken string
	// IdleTimeout is how long nothing may arrive before the stream connects again. When it is 0,
	// it is 30 seconds over gRPC, and there is no limit over QUIC, which notices by itself when a
	// connection is dead. Below 0 there is no limit.
	//
	// What the server sends between two connections is lost. So over gRPC, take a longer time if
	// your filters match rarely.
	IdleTimeout time.Duration
	// MaxRetries is how many times in a row the stream connects again without getting
	// anywhere, before Recv returns the error. 0 is no limit.
	MaxRetries int
	// TLS is for your own certificates, for example. Shreds QUIC always uses TLS.
	TLS *tls.Config
}

// ShredsEvent is what [ShredsStream.Recv] returns. One of its fields is set.
type ShredsEvent struct {
	// Transaction is a transaction that your filters asked for.
	Transaction *ShredsTransaction
	// Disconnected says that a connection ended or could not be opened.
	Disconnected *Disconnected
	// UpdatesLost says that transactions may be missing. Shreds have no replay, so it comes
	// after every cut, when the stream goes on. It comes too when the application is so slow
	// that the SDK has no room for what arrives.
	UpdatesLost *UpdatesLost
}

// ShredsTransaction is a transaction as the leader sent it out, before it ran. Nobody knows yet
// whether it succeeds, or whether its block becomes part of the chain.
type ShredsTransaction struct {
	// Slot is the slot of the block that the transaction is in.
	Slot uint64
	// EntryIndex and Index say where it is: the entry in its batch, and the place in the entry.
	EntryIndex uint32
	Index      uint16
	// Vote says that it is a vote of a validator.
	Vote bool
	// Raw is the transaction in the wire format of Solana.
	Raw []byte

	decoded *Transaction
}

// Signature is the first signature, which names the transaction, or nil when Raw is not a
// transaction. [Base58] writes it the usual way. It does not decode the rest.
func (t *ShredsTransaction) Signature() []byte {
	return firstSignature(t.Raw)
}

// Decode reads the accounts and the instructions. See [DecodeTransaction].
func (t *ShredsTransaction) Decode() (*Transaction, error) {
	if t.decoded != nil {
		return t.decoded, nil
	}
	return DecodeTransaction(t.Raw)
}

// ShredsFor asks for the transactions that name at least one of these addresses. An address in a
// lookup table is not in a transaction itself, so the server does not see it.
func ShredsFor(addresses ...string) *shredstream.SubscribeEntriesRequest {
	return &shredstream.SubscribeEntriesRequest{
		Transactions: map[string]*shredstream.SubscribeRequestFilterTransactions{
			"addresses": {AccountInclude: addresses},
		},
		Commitment: shredstream.CommitmentLevel_PROCESSED.Enum(),
	}
}

// ShredsStream is an open subscription. Get its events with Recv, and Close it at the end.
type ShredsStream struct {
	ctx     context.Context
	cancel  context.CancelFunc
	done    chan struct{}
	retries retries
	idle    time.Duration
	// connect makes one connection, and reads it to its end.
	connect  func(ctx context.Context, got *shredsReceiver) error
	buffer   buffer[ShredsEvent]
	taken    []ShredsEvent
	takenErr error
}

// SubscribeShreds subscribes to the transactions of a Shreds server. They come before the block
// is done, earlier than over Geyser, and have no result and no logs. A nil request leaves the
// filters to the server.
//
// It returns at once, with an error only if the config or the request cannot work. The
// connection is made in the background, and Recv says how it goes. The stream ends when ctx does.
func SubscribeShreds(ctx context.Context, config ShredsConfig, request *shredstream.SubscribeEntriesRequest) (*ShredsStream, error) {
	stream := &ShredsStream{
		done:    make(chan struct{}),
		retries: retries{max: config.MaxRetries},
		idle:    config.IdleTimeout,
		buffer:  newBuffer[ShredsEvent](),
	}
	if request != nil {
		request = proto.CloneOf(request)
	}
	var err error
	scheme, _, _ := strings.Cut(strings.TrimSpace(config.Endpoint), "://")
	switch strings.ToLower(scheme) {
	case "quic":
		stream.connect, err = shredsOverQUIC(config, request)
	case "http", "https":
		stream.connect, err = shredsOverGRPC(config, request)
		stream.idle = cmp.Or(stream.idle, defaultIdleTimeout)
	default:
		err = errors.New("the endpoint must be a URL: quic://host for Shreds QUIC, and http://host:port or https://host for Shreds gRPC")
	}
	if err != nil {
		return nil, err
	}
	stream.ctx, stream.cancel = context.WithCancel(ctx)
	go func() {
		defer close(stream.done)
		stream.buffer.close(stream.run())
	}()
	return stream, nil
}

// Recv waits for the next event. After an error the stream is over: the server refuses the
// request, MaxRetries is used up, or the context ended. In the first two cases, everything that
// arrived before comes first. Call it from one goroutine at a time.
func (s *ShredsStream) Recv() (ShredsEvent, error) {
	if len(s.taken) == 0 {
		s.taken, s.takenErr = s.buffer.take()
	}
	if err := cmp.Or(s.ctx.Err(), s.takenErr); err != nil {
		return ShredsEvent{}, err
	}
	event := s.taken[0]
	s.taken[0] = ShredsEvent{}
	s.taken = s.taken[1:]
	return event, nil
}

// Close ends the stream and waits until its connection is closed.
func (s *ShredsStream) Close() {
	s.cancel()
	<-s.done
}

// run makes one connection after the other, until there is no point in another one.
func (s *ShredsStream) run() error {
	got := &shredsReceiver{buffer: &s.buffer}
	for {
		end, progress := s.receive(got)
		if err := s.ctx.Err(); err != nil {
			return err
		}
		delay, again := s.retries.next(end, progress, time.Now())
		if !again {
			return end.err
		}
		event := ShredsEvent{Disconnected: &Disconnected{Err: end.err}}
		if err := s.buffer.put(s.ctx, event, 0); err != nil {
			return err
		}
		select {
		case <-time.After(delay):
		case <-s.ctx.Done():
			return s.ctx.Err()
		}
	}
}

// receive reads one connection to its end. It is progress when it brought a transaction, or
// stayed until the idle timeout or for a while: with a filter that matches rarely, nothing else
// tells.
func (s *ShredsStream) receive(got *shredsReceiver) (end outcome, progress bool) {
	ctx, cancel := context.WithCancelCause(s.ctx)
	defer cancel(nil)
	got.reset(s.idle, func() { cancel(errNoShreds) })
	defer got.stop()
	end.err = s.connect(ctx, got)
	quiet := context.Cause(ctx) == errNoShreds
	if quiet {
		end.err = errNoShreds
	}
	got.mu.Lock()
	defer got.mu.Unlock()
	if got.accepted {
		got.lost = true
	}
	// Over gRPC a server can send its headers and then refuse the request.
	end.accepted = got.any || got.accepted && !refusesRequest(end.err)
	end.started = end.accepted
	return end, got.any || end.accepted && (quiet || time.Since(got.since) > maxDelay)
}

// shredsReceiver takes what the connection brings, from more than one goroutine.
type shredsReceiver struct {
	buffer *buffer[ShredsEvent]

	mu       sync.Mutex
	lost     bool // Transactions are missing, and the application has not heard it yet.
	accepted bool // The server took the request of this connection.
	any      bool // This connection brought a transaction.
	since    time.Time
	idle     time.Duration
	silence  *time.Timer
}

func (r *shredsReceiver) reset(idle time.Duration, silent func()) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.accepted, r.any, r.idle, r.silence = false, false, idle, nil
	if idle > 0 {
		r.silence = time.AfterFunc(idle, silent)
	}
}

func (r *shredsReceiver) stop() {
	if r.silence != nil {
		r.silence.Stop()
	}
}

// alive says that something arrived.
func (r *shredsReceiver) alive() {
	if r.silence != nil {
		r.silence.Reset(r.idle)
	}
}

// start says that the server took the request, so the stream goes on from here.
func (r *shredsReceiver) start() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.accepted, r.since = true, time.Now()
	r.tell()
}

// add hands a transaction to the application. A server of Shreds does not wait for a client, so
// when there is no room the transaction is lost, and the application hears that.
func (r *shredsReceiver) add(transaction *ShredsTransaction) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.any = true
	if !r.tell() || !r.buffer.offer(ShredsEvent{Transaction: transaction}, len(transaction.Raw)) {
		r.lost = true
	}
}

// lose says that a transaction did not arrive whole.
func (r *shredsReceiver) lose() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.lost = true
	r.tell()
}

// tell lets the application know of a loss. It returns false when there is no room even for that.
func (r *shredsReceiver) tell() bool {
	if r.lost {
		r.lost = !r.buffer.offer(ShredsEvent{UpdatesLost: &UpdatesLost{}}, 0)
	}
	return !r.lost
}
