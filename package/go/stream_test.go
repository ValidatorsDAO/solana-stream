package solanastream

import (
	"context"
	"errors"
	"io"
	"net"
	"strings"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

// script plays one subscription, with its number from 0 and its first request.
type script func(number int, first *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error

type fakeServer struct {
	geyser.UnimplementedGeyserServer
	script script
	count  atomic.Int32
}

func (s *fakeServer) Subscribe(stream geyser.Geyser_SubscribeServer) error {
	number := int(s.count.Add(1)) - 1
	first, err := stream.Recv()
	if err != nil {
		return err
	}
	return s.script(number, first, stream)
}

func serve(t *testing.T, script script) string {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	geyser.RegisterGeyserServer(server, &fakeServer{script: script})
	go server.Serve(listener)
	t.Cleanup(server.Stop)
	return listener.Addr().String()
}

func subscribe(t *testing.T, config GeyserConfig) *GeyserStream {
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	t.Cleanup(cancel)
	stream, err := SubscribeGeyser(ctx, config, transactions())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(stream.Close)
	return stream
}

func next(t *testing.T, stream *GeyserStream) Event {
	t.Helper()
	event, err := stream.Recv()
	if err != nil {
		t.Fatal(err)
	}
	return event
}

func TestTheServerGetsTheTokenAndAnswersToItsPings(t *testing.T) {
	address := serve(t, func(_ int, _ *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		sent, _ := metadata.FromIncomingContext(stream.Context())
		if token := strings.Join(sent.Get("x-token"), ","); token != "secret" {
			return status.Error(codes.Unauthenticated, "token "+token)
		}
		ping := &geyser.SubscribeUpdate_Ping{Ping: &geyser.SubscribeUpdatePing{}}
		if err := stream.Send(&geyser.SubscribeUpdate{UpdateOneof: ping}); err != nil {
			return err
		}
		if answer, err := stream.Recv(); err != nil || answer.Ping == nil {
			return status.Errorf(codes.InvalidArgument, "%v %v", answer, err)
		}
		return errors.Join(stream.Send(transaction(1)), stream.Context().Err(), wait(stream))
	})
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + address, XToken: " secret\n"})
	if event := next(t, stream); event.Update == nil {
		t.Fatalf("%+v", event)
	}
}

func wait(stream geyser.Geyser_SubscribeServer) error {
	<-stream.Context().Done()
	return stream.Context().Err()
}

// ERPC does not pass on what the server behind it says.
func TestARefusedPositionWithoutTheOldestSlot(t *testing.T) {
	starts := make(chan uint64, 3)
	address := serve(t, func(number int, first *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		starts <- first.GetFromSlot()
		switch number {
		case 0:
			return stream.Send(transaction(100))
		case 1:
			return status.Error(codes.OutOfRange, "ERPC [ERPC_GRPC_REQUEST_FAILED]: The requested range cannot be served.")
		}
		return errors.Join(stream.Send(transaction(900)), wait(stream))
	})
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + address})
	next(t, stream)
	if cut := next(t, stream).Disconnected; cut == nil || cut.ReplayFromSlot != 100 {
		t.Fatalf("%+v", cut)
	}
	if refused := next(t, stream).Disconnected; refused == nil || refused.ReplayFromSlot != 0 {
		t.Fatalf("%+v", refused)
	}
	if lost := next(t, stream).UpdatesLost; lost == nil || lost.ReplayFromSlot != 0 {
		t.Fatalf("%+v", lost)
	}
	if event := next(t, stream); event.Update.GetTransaction().GetSlot() != 900 {
		t.Fatalf("%+v", event)
	}
	for _, wanted := range []uint64{0, 100, 0} {
		if start := <-starts; start != wanted {
			t.Errorf("asked for %d, not %d", start, wanted)
		}
	}
}

func TestANewRequestReachesTheOpenConnectionAndTheNextOne(t *testing.T) {
	seen := make(chan *geyser.SubscribeRequest, 3)
	address := serve(t, func(number int, first *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		seen <- first
		if err := stream.Send(transaction(7)); err != nil || number > 0 {
			return errors.Join(err, wait(stream))
		}
		second, err := stream.Recv()
		seen <- second
		return errors.Join(err, status.Error(codes.Unavailable, "cut"))
	})
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + address})
	next(t, stream)
	changed := transactions()
	changed.Transactions["more"] = &geyser.SubscribeRequestFilterTransactions{}
	if err := stream.SetRequest(changed); err != nil {
		t.Fatal(err)
	}
	if cut := next(t, stream).Disconnected; cut == nil || cut.ReplayFromSlot != 7 || len(cut.PartialBanks) != 1 {
		t.Fatalf("%+v", cut)
	}
	next(t, stream)
	for number, wanted := range []struct {
		filters int
		from    uint64
	}{{1, 0}, {2, 0}, {2, 7}} {
		request := <-seen
		if len(request.Transactions) != wanted.filters || request.GetFromSlot() != wanted.from || request.Slots[reconnectFilter] == nil {
			t.Errorf("request %d: %v", number, request)
		}
	}
	if len(changed.Slots) != 0 {
		t.Error("the request of the application was changed")
	}
}

// A connection can die without a word, when a router forgets it for example. gRPC does not know,
// so a new subscription has to have a new connection.
func TestADeadConnectionIsNotUsedAgain(t *testing.T) {
	address := serve(t, func(number int, _ *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		return errors.Join(stream.Send(transaction(uint64(number)+1)), wait(stream))
	})
	proxy, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { proxy.Close() })
	go func() {
		for number := 0; ; number++ {
			client, err := proxy.Accept()
			if err != nil {
				return
			}
			server, err := net.Dial("tcp", address)
			if err != nil {
				return
			}
			go io.Copy(client, server)
			if number > 0 {
				go io.Copy(server, client)
				continue
			}
			go func() {
				// It lets the first request through, and nothing after half a second.
				client.SetReadDeadline(time.Now().Add(500 * time.Millisecond))
				io.Copy(server, client)
			}()
		}
	}()
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + proxy.Addr().String(), IdleTimeout: 700 * time.Millisecond})
	next(t, stream)
	if cut := next(t, stream).Disconnected; cut == nil || status.Code(cut.Err) != codes.DeadlineExceeded {
		t.Fatalf("%+v", cut)
	}
	if event := next(t, stream); event.Update == nil {
		t.Fatalf("%+v", event)
	}
}

func TestASlowApplicationGetsEveryUpdate(t *testing.T) {
	const updates = 500
	rested := make(chan struct{})
	address := serve(t, func(_ int, _ *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		for slot := range uint64(updates) {
			if slot == updates-1 {
				<-rested
			}
			if err := stream.Send(transaction(slot + 1)); err != nil {
				return err
			}
		}
		return wait(stream)
	})
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + address, IdleTimeout: 500 * time.Millisecond})
	stream.buffer.mu.Lock()
	stream.buffer.limit = 100
	stream.buffer.mu.Unlock()
	time.Sleep(time.Second) // Longer than the silence that ends a connection.
	close(rested)
	for slot := range uint64(updates) {
		if event := next(t, stream); event.Update.GetTransaction().GetSlot() != slot+1 {
			t.Fatalf("%+v at %d", event, slot+1)
		}
	}
}

func TestRecvReturnsWhenTheStreamIsClosed(t *testing.T) {
	address := serve(t, func(_ int, _ *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		return wait(stream)
	})
	stream := subscribe(t, GeyserConfig{Endpoint: "http://" + address})
	time.AfterFunc(50*time.Millisecond, stream.Close)
	if _, err := stream.Recv(); !errors.Is(err, context.Canceled) {
		t.Fatal(err)
	}
}

func TestTheErrorComesAfterEverythingThatArrived(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		buffer := newBuffer[Event]()
		buffer.limit = 1
		put := make(chan error, 1)
		go func() {
			err := buffer.put(t.Context(), Event{Update: transaction(1)}, 10)
			put <- errors.Join(err, buffer.put(t.Context(), Event{Update: transaction(2)}, 10))
			buffer.close(io.ErrUnexpectedEOF)
		}()
		synctest.Wait()
		if len(put) != 0 {
			t.Error("the buffer is full, and took more")
		}
		for range 2 {
			if events, err := buffer.take(); len(events) != 1 || err != nil {
				t.Errorf("%v %v", events, err)
			}
		}
		for range 2 {
			if _, err := buffer.take(); err != io.ErrUnexpectedEOF {
				t.Error(err)
			}
		}
	})
}
