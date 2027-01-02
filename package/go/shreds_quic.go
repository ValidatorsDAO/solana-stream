package solanastream

import (
	"cmp"
	"context"
	"crypto/tls"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net"
	"net/netip"
	"net/url"
	"strings"
	"sync"
	"time"

	"github.com/quic-go/quic-go"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"

	"github.com/ValidatorsDAO/solana-stream/package/go/shredstream"
)

const (
	shredsProtocol    = "erpc-shreds-quic-v1"
	shredsConnectTime = 5 * time.Second

	maxTokenBytes       = 512
	maxFilterBytes      = 48 << 10
	maxAnswerBytes      = 4 << 10
	maxTransactionBytes = 16 << 10

	frameHeaderBytes = 18
)

var errNoShreds = status.Error(codes.DeadlineExceeded, "nothing received for the idle timeout")

// shredsOverQUIC returns what makes one connection to a Shreds QUIC server, and reads it to its
// end. A transaction that fits comes in a datagram of its own, and a larger one in a stream of
// its own, so that none has to wait for another.
func shredsOverQUIC(config ShredsConfig, request *shredstream.SubscribeEntriesRequest) (func(context.Context, *shredsReceiver) error, error) {
	endpoint, err := url.Parse(strings.TrimSpace(config.Endpoint))
	if err != nil || endpoint.Hostname() == "" {
		// An error does not repeat the endpoint, because some have a token in them.
		return nil, errors.New("the endpoint must be a URL such as quic://host")
	}
	if strings.Trim(endpoint.Path, "/") != "" || endpoint.RawQuery != "" || endpoint.User != nil {
		return nil, errors.New("the endpoint must have only a host and a port; a token goes into XToken")
	}
	host, port := endpoint.Hostname(), cmp.Or(endpoint.Port(), "443")
	first, err := shredsRequest(strings.TrimSpace(config.XToken), request)
	if err != nil {
		return nil, err
	}
	secure := config.TLS.Clone()
	if secure == nil {
		secure = &tls.Config{}
	}
	secure.NextProtos = []string{shredsProtocol}
	secure.MinVersion = tls.VersionTLS13
	secure.ServerName = cmp.Or(secure.ServerName, host)

	return func(ctx context.Context, got *shredsReceiver) error {
		connection, err := openShreds(ctx, host, port, secure, first)
		if err != nil {
			return shredsError(err)
		}
		defer connection.CloseWithError(0, "")
		got.start()
		ctx, end := context.WithCancelCause(ctx)
		// A transaction that is still on its way would hold up the end.
		defer context.AfterFunc(ctx, func() { connection.CloseWithError(0, "") })()
		// Both read what arrived before the end, so wait for both.
		var readers sync.WaitGroup
		readers.Go(func() { end(readDatagrams(ctx, connection, got)) })
		readers.Go(func() { end(readStreams(ctx, end, connection, got)) })
		readers.Wait()
		return shredsError(context.Cause(ctx))
	}, nil
}

// openShreds connects, and returns once the server took the request.
func openShreds(ctx context.Context, host, port string, secure *tls.Config, request []byte) (*quic.Conn, error) {
	dial, cancel := context.WithTimeoutCause(ctx, shredsConnectTime, errors.New("the server does not answer"))
	defer cancel()
	address, err := lookUp(dial, host)
	if err != nil {
		return nil, err
	}
	connection, err := quic.DialAddr(dial, net.JoinHostPort(address, port), secure, &quic.Config{
		EnableDatagrams: true,
		// A connection without a sign of life is dead.
		KeepAlivePeriod:       2 * time.Second,
		MaxIdleTimeout:        15 * time.Second,
		MaxIncomingStreams:    -1,
		MaxIncomingUniStreams: 1024,
	})
	if err != nil {
		return nil, cmp.Or(context.Cause(dial), err)
	}
	if err := askForShreds(dial, connection, request); err != nil {
		connection.CloseWithError(0, "")
		return nil, err
	}
	return connection, nil
}

// lookUp finds the address of a server, an IPv4 one if it has both.
func lookUp(ctx context.Context, host string) (string, error) {
	addresses, err := net.DefaultResolver.LookupNetIP(ctx, "ip", host)
	if err != nil {
		return "", err
	}
	for _, address := range addresses {
		if address = address.Unmap(); address.Is4() {
			return address.String(), nil
		}
	}
	return cmp.Or(addresses[0], netip.IPv6Loopback()).String(), nil
}

func askForShreds(ctx context.Context, connection *quic.Conn, request []byte) error {
	control, err := connection.OpenStreamSync(ctx)
	if err != nil {
		return err
	}
	defer context.AfterFunc(ctx, func() { control.CancelRead(0) })()
	if _, err := control.Write(request); err != nil {
		return err
	}
	if err := control.Close(); err != nil {
		return err
	}
	answer, err := io.ReadAll(io.LimitReader(control, maxAnswerBytes))
	if err != nil {
		return cmp.Or(context.Cause(ctx), err)
	}
	return shredsAnswer(answer)
}

func readDatagrams(ctx context.Context, connection *quic.Conn, got *shredsReceiver) error {
	for {
		frame, err := connection.ReceiveDatagram(ctx)
		if err != nil {
			return err
		}
		got.alive()
		transaction, err := shredsFrame(frame)
		if err != nil {
			return err
		}
		got.add(transaction)
	}
}

func readStreams(ctx context.Context, end context.CancelCauseFunc, connection *quic.Conn, got *shredsReceiver) error {
	var readers sync.WaitGroup
	defer readers.Wait()
	for {
		stream, err := connection.AcceptUniStream(ctx)
		if err != nil {
			return err
		}
		readers.Go(func() {
			frame, err := io.ReadAll(io.LimitReader(stream, frameHeaderBytes+maxTransactionBytes+1))
			if err != nil {
				// The end of a connection tells by itself that something is missing.
				if _, reset := errors.AsType[*quic.StreamError](err); reset {
					got.lose()
				}
				return
			}
			got.alive()
			if transaction, err := shredsFrame(frame); err != nil {
				end(err)
			} else {
				got.add(transaction)
			}
		})
	}
}

// shredsRequest writes what a client sends first: its token and its filters.
func shredsRequest(token string, request *shredstream.SubscribeEntriesRequest) ([]byte, error) {
	if len(token) > maxTokenBytes {
		return nil, fmt.Errorf("the token is longer than %d bytes", maxTokenBytes)
	}
	var flags byte
	if token != "" {
		flags |= 1
	}
	var filters []byte
	if request != nil {
		flags |= 2
		var err error
		if filters, err = proto.Marshal(request); err != nil {
			return nil, err
		}
		if len(filters) > maxFilterBytes {
			return nil, fmt.Errorf("the filters are larger than %d KiB", maxFilterBytes>>10)
		}
	}
	message := append([]byte("SQ01"), flags, 0, 0, 0)
	message = binary.LittleEndian.AppendUint16(message, uint16(len(token)))
	message = binary.LittleEndian.AppendUint32(message, uint32(len(filters)))
	return append(append(message, token...), filters...), nil
}

// shredsAnswer reads what the server says to the request. A refusal has the number of a gRPC
// status.
func shredsAnswer(answer []byte) error {
	if len(answer) < 10 || string(answer[:4]) != "SQA1" {
		return status.Error(codes.Internal, "the server did not answer as a Shreds QUIC server does")
	}
	text := answer[10:]
	text = text[:min(len(text), int(binary.LittleEndian.Uint16(answer[8:])))]
	if answer[4] != 0 {
		return status.Error(codes.Code(answer[4]), strings.ToValidUTF8(string(text), "?"))
	}
	return nil
}

// shredsFrame reads a transaction and what the server says about it.
func shredsFrame(frame []byte) (*ShredsTransaction, error) {
	if len(frame) <= frameHeaderBytes || frame[0] != 1 ||
		int(binary.LittleEndian.Uint16(frame[16:])) != len(frame)-frameHeaderBytes {
		return nil, status.Error(codes.Internal, "the server sent something that is not a transaction")
	}
	return &ShredsTransaction{
		Slot:       binary.LittleEndian.Uint64(frame[2:]),
		EntryIndex: binary.LittleEndian.Uint32(frame[10:]),
		Index:      binary.LittleEndian.Uint16(frame[14:]),
		Vote:       frame[1]&4 != 0,
		Raw:        frame[frameHeaderBytes:],
	}, nil
}

// shredsError gives every end of a connection a gRPC status.
func shredsError(err error) error {
	if _, ok := status.FromError(err); ok {
		return err
	}
	if closed, ok := errors.AsType[*quic.ApplicationError](err); ok {
		return status.Error(codes.Unavailable, strings.TrimSpace("the server ended the stream "+closed.ErrorMessage))
	}
	return status.Error(codes.Unavailable, err.Error())
}
