package solanastream

import (
	"bytes"
	"context"
	"crypto/ecdsa"
	"crypto/elliptic"
	"crypto/rand"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"io"
	"math/big"
	"net"
	"strings"
	"testing"
	"time"

	"github.com/quic-go/quic-go"
	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	"github.com/ValidatorsDAO/solana-stream/package/go/shredstream"
)

// shredsConnection is what a server does with one connection, from the number 0 on. It gets what
// the client asked for.
type shredsConnection func(number int, asked []byte, answer io.WriteCloser, connection *quic.Conn)

// serveShreds starts a QUIC server in this process, for what the one of the cases does not do.
func serveShreds(t *testing.T, serve shredsConnection) ShredsConfig {
	key, err := ecdsa.GenerateKey(elliptic.P256(), rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	template := &x509.Certificate{
		SerialNumber: big.NewInt(1),
		IPAddresses:  []net.IP{net.IPv4(127, 0, 0, 1)},
		NotAfter:     time.Now().Add(time.Hour),
	}
	der, err := x509.CreateCertificate(rand.Reader, template, template, key.Public(), key)
	if err != nil {
		t.Fatal(err)
	}
	certificate, err := x509.ParseCertificate(der)
	if err != nil {
		t.Fatal(err)
	}
	listener, err := quic.ListenAddr("127.0.0.1:0", &tls.Config{
		Certificates: []tls.Certificate{{Certificate: [][]byte{der}, PrivateKey: key}},
		NextProtos:   []string{shredsProtocol},
	}, &quic.Config{EnableDatagrams: true})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { listener.Close() })
	go func() {
		for number := 0; ; number++ {
			connection, err := listener.Accept(context.Background())
			if err != nil {
				return
			}
			go func() {
				control, err := connection.AcceptStream(connection.Context())
				if err != nil {
					return
				}
				asked, _ := io.ReadAll(control)
				serve(number, asked, control, connection)
			}()
		}
	}()
	trusted := x509.NewCertPool()
	trusted.AddCert(certificate)
	return ShredsConfig{
		Endpoint: "quic://" + listener.Addr().String(),
		TLS:      &tls.Config{RootCAs: trusted},
	}
}

func accept(answer io.WriteCloser) {
	refuse(answer, codes.OK, "")
}

func refuse(answer io.WriteCloser, code codes.Code, message string) {
	text := append([]byte("SQA1"), byte(code), 0, 0, 0)
	text = binary.LittleEndian.AppendUint16(text, uint16(len(message)))
	_, _ = answer.Write(append(text, message...))
	_ = answer.Close()
}

// shredsFrameOf is the transaction of a slot, as a server sends it.
func shredsFrameOf(slot uint64, raw []byte) []byte {
	frame := binary.LittleEndian.AppendUint64([]byte{1, 0}, slot)
	frame = binary.LittleEndian.AppendUint32(frame, 2)
	frame = binary.LittleEndian.AppendUint16(frame, 3)
	frame = binary.LittleEndian.AppendUint16(frame, uint16(len(raw)))
	return append(frame, raw...)
}

func subscribeShreds(t *testing.T, config ShredsConfig, request *shredstream.SubscribeEntriesRequest) *ShredsStream {
	ctx, cancel := context.WithTimeout(t.Context(), 20*time.Second)
	t.Cleanup(cancel)
	stream, err := SubscribeShreds(ctx, config, request)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(stream.Close)
	return stream
}

// nextShreds says in a word what the next event is: the slot, "lost" or the status of a cut.
func nextShreds(t *testing.T, stream *ShredsStream) string {
	t.Helper()
	event, err := stream.Recv()
	switch {
	case err != nil:
		t.Fatal(err)
	case event.UpdatesLost != nil:
		return "lost"
	case event.Disconnected != nil:
		return status.Code(event.Disconnected.Err).String()
	}
	return string(rune('0' + event.Transaction.Slot))
}

func TestShredsSaysWhenTransactionsAreMissing(t *testing.T) {
	config := serveShreds(t, func(number int, _ []byte, answer io.WriteCloser, connection *quic.Conn) {
		accept(answer)
		switch number {
		case 0:
			// A large transaction that stops in the middle.
			stream, _ := connection.OpenUniStream()
			_, _ = stream.Write(shredsFrameOf(1, make([]byte, 2000))[:1500])
			stream.CancelWrite(1)
			time.Sleep(50 * time.Millisecond)
			_ = connection.SendDatagram(shredsFrameOf(2, []byte{0}))
			time.Sleep(50 * time.Millisecond)
			_ = connection.SendDatagram(append(shredsFrameOf(3, []byte{0}), 0))
		default:
			_ = connection.SendDatagram(shredsFrameOf(4, []byte{0}))
		}
	})
	stream := subscribeShreds(t, config, nil)
	// After the frame that is none, the next connection goes on, and what came between is missing.
	for _, wanted := range []string{"lost", "2", "Internal", "lost", "4"} {
		if got := nextShreds(t, stream); got != wanted {
			t.Fatalf("%s instead of %s", got, wanted)
		}
	}
}

func TestCloseDoesNotWaitForATransactionOnItsWay(t *testing.T) {
	config := serveShreds(t, func(_ int, _ []byte, answer io.WriteCloser, connection *quic.Conn) {
		accept(answer)
		stream, _ := connection.OpenUniStream()
		_, _ = stream.Write(shredsFrameOf(1, make([]byte, 2000))[:1500])
		time.Sleep(50 * time.Millisecond)
		_ = connection.SendDatagram(shredsFrameOf(2, []byte{0}))
	})
	stream := subscribeShreds(t, config, nil)
	if got := nextShreds(t, stream); got != "2" {
		t.Fatal(got)
	}
	start := time.Now()
	stream.Close()
	if took := time.Since(start); took > 5*time.Second {
		t.Fatal(took)
	}
}

func TestASlowApplicationHearsThatShredsAreMissing(t *testing.T) {
	buffer := newBuffer[ShredsEvent]()
	buffer.limit = 2
	receiver := shredsReceiver{buffer: &buffer}
	for slot := range uint64(4) {
		receiver.add(&ShredsTransaction{Slot: slot, Raw: []byte{0}})
	}
	if events, _ := buffer.take(); len(events) != 2 || events[1].Transaction.Slot != 1 {
		t.Fatalf("%+v", events)
	}
	receiver.add(&ShredsTransaction{Slot: 4, Raw: []byte{0}})
	events, _ := buffer.take()
	if len(events) != 2 || events[0].UpdatesLost == nil || events[1].Transaction.Slot != 4 {
		t.Fatalf("%+v", events)
	}
}

// What the server says to a request without a contract ends the stream, over both transports. It
// gets the token.
func TestARefusalOfShredsEndsTheStream(t *testing.T) {
	check := func(t *testing.T, config ShredsConfig) {
		config.XToken = " secret "
		stream := subscribeShreds(t, config, ShredsFor("a", "b"))
		event, err := stream.Recv()
		if status.Code(err) != codes.PermissionDenied || status.Convert(err).Message() != "no contract for secret" {
			t.Fatalf("%+v %v", event, err)
		}
	}
	t.Run("quic", func(t *testing.T) {
		check(t, serveShreds(t, func(_ int, asked []byte, answer io.WriteCloser, _ *quic.Conn) {
			_, token, _ := bytes.Cut(asked, []byte{0, 0, 0, 6, 0})
			refuse(answer, codes.PermissionDenied, "no contract for "+string(token[4:10]))
		}))
	})
	t.Run("grpc", func(t *testing.T) {
		check(t, serveShredsGRPC(t, func(stream shredsGRPC) error {
			// Some servers send their headers before they look at the request.
			_ = stream.SendHeader(nil)
			token := metadata.ValueFromIncomingContext(stream.Context(), "x-token")
			return status.Error(codes.PermissionDenied, "no contract for "+strings.Join(token, ","))
		}))
	})
}

type shredsGRPC = shredstream.ShredstreamProxy_SubscribeEntriesServer

// shredsService is what a server does with one subscription.
type shredsService struct {
	shredstream.UnimplementedShredstreamProxyServer
	serve func(stream shredsGRPC) error
}

func (s shredsService) SubscribeEntries(_ *shredstream.SubscribeEntriesRequest, stream shredsGRPC) error {
	return s.serve(stream)
}

func serveShredsGRPC(t *testing.T, serve func(stream shredsGRPC) error) ShredsConfig {
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	server := grpc.NewServer()
	shredstream.RegisterShredstreamProxyServer(server, shredsService{serve: serve})
	go server.Serve(listener)
	t.Cleanup(server.Stop)
	return ShredsConfig{Endpoint: "http://" + listener.Addr().String()}
}

// With a filter that matches rarely, a healthy connection ends by the idle timeout again and
// again. That is no failure, so it does not use up MaxRetries, and the next one comes at once.
func TestQuietShredsAreNoFailure(t *testing.T) {
	config := serveShredsGRPC(t, func(stream shredsGRPC) error {
		time.Sleep(20 * time.Millisecond)
		_ = stream.SendHeader(nil)
		<-stream.Context().Done()
		return nil
	})
	config.IdleTimeout, config.MaxRetries = 100*time.Millisecond, 1
	stream := subscribeShreds(t, config, nil)
	for range 4 {
		for _, wanted := range []string{"DeadlineExceeded", "lost"} {
			if got := nextShreds(t, stream); got != wanted {
				t.Fatalf("%s instead of %s", got, wanted)
			}
		}
	}
}

// What comes after a frame that is none belongs to no stream, so it must not reach the
// application while a transaction that stopped on its way holds up the end.
func TestAFrameThatIsNoneEndsTheConnectionAtOnce(t *testing.T) {
	config := serveShreds(t, func(number int, _ []byte, answer io.WriteCloser, connection *quic.Conn) {
		accept(answer)
		if number > 0 {
			_ = connection.SendDatagram(shredsFrameOf(9, []byte{0}))
			return
		}
		stalled, _ := connection.OpenUniStream()
		_, _ = stalled.Write(shredsFrameOf(1, make([]byte, 2000))[:1500])
		time.Sleep(50 * time.Millisecond)
		broken, _ := connection.OpenUniStream()
		_, _ = broken.Write([]byte("no frame"))
		_ = broken.Close()
		for connection.Context().Err() == nil {
			time.Sleep(50 * time.Millisecond)
			_ = connection.SendDatagram(shredsFrameOf(2, []byte{0}))
		}
	})
	stream := subscribeShreds(t, config, nil)
	for _, wanted := range []string{"Internal", "lost", "9"} {
		if got := nextShreds(t, stream); got != wanted {
			t.Fatalf("%s instead of %s", got, wanted)
		}
	}
}

func TestAWrongShredsConfigIsAnErrorAtOnce(t *testing.T) {
	long := make([]string, 2000)
	for i := range long {
		long[i] = strings.Repeat("a", 44)
	}
	for _, wrong := range []struct {
		config  ShredsConfig
		request *shredstream.SubscribeEntriesRequest
	}{
		{config: ShredsConfig{Endpoint: "quic://"}},
		{config: ShredsConfig{Endpoint: "quic://host/secret"}},
		{config: ShredsConfig{Endpoint: "quic://host", XToken: strings.Repeat("a", 513)}},
		{config: ShredsConfig{Endpoint: "quic://host"}, request: ShredsFor(long...)},
	} {
		if _, err := SubscribeShreds(t.Context(), wrong.config, wrong.request); err == nil || strings.Contains(err.Error(), "secret") {
			t.Errorf("%s: %v", wrong.config.Endpoint, err)
		}
	}
	// A provider may write the address of Shreds QUIC like this.
	_, err := SubscribeShreds(t.Context(), ShredsConfig{Endpoint: "shreds.example.com:443"}, nil)
	if err == nil || !strings.Contains(err.Error(), "quic://host for Shreds QUIC") {
		t.Error(err)
	}
}
