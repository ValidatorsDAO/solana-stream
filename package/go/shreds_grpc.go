package solanastream

import (
	"bytes"
	"context"
	"errors"
	"io"
	"slices"
	"strings"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/credentials"
	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/status"

	"github.com/ValidatorsDAO/solana-stream/package/go/shredstream"
)

// voteProgram is Vote111111111111111111111111111111111111111.
var voteProgram = []byte{
	7, 97, 72, 29, 53, 116, 116, 187, 124, 77, 118, 36, 235, 211, 189, 179,
	216, 53, 94, 115, 209, 16, 67, 252, 13, 163, 83, 128, 0, 0, 0, 0,
}

// shredsOverGRPC returns what makes one connection to a Shreds gRPC server, and reads it to its
// end.
func shredsOverGRPC(config ShredsConfig, request *shredstream.SubscribeEntriesRequest) (func(context.Context, *shredsReceiver) error, error) {
	target, transport, err := parseEndpoint(config.Endpoint)
	if err != nil {
		return nil, err
	}
	if config.TLS != nil && transport.Info().SecurityProtocol == "tls" {
		transport = credentials.NewTLS(config.TLS.Clone())
	}
	if request == nil {
		request = &shredstream.SubscribeEntriesRequest{}
	}
	token := strings.TrimSpace(config.XToken)

	return func(ctx context.Context, got *shredsReceiver) error {
		connection, err := grpc.NewClient(target,
			grpc.WithTransportCredentials(transport),
			grpc.WithInitialWindowSize(windowBytes),
			grpc.WithInitialConnWindowSize(windowBytes),
			grpc.WithDefaultCallOptions(grpc.MaxCallRecvMsgSize(maxUpdateBytes)))
		if err != nil {
			return status.Error(codes.InvalidArgument, err.Error())
		}
		defer connection.Close()
		if token != "" {
			ctx = metadata.AppendToOutgoingContext(ctx, "x-token", token)
		}
		stream, err := shredstream.NewShredstreamProxyClient(connection).SubscribeEntries(ctx, request)
		if err != nil {
			return err
		}
		// The server answers with its headers when it takes the request. Without them, the first
		// Recv says why not.
		if header, err := stream.Header(); err == nil && header != nil {
			got.start()
		}
		for {
			batch, err := stream.Recv()
			if errors.Is(err, io.EOF) {
				return status.Error(codes.Unavailable, "the server ended the stream")
			}
			if err != nil {
				return err
			}
			got.alive()
			if err := addEntries(batch, got); err != nil {
				return status.Error(codes.Internal, err.Error())
			}
		}
	}, nil
}

func addEntries(batch *shredstream.Entry, got *shredsReceiver) error {
	return decodeEntries(batch.Entries, func(entry uint32, index uint16, raw []byte, decoded *Transaction) {
		got.add(&ShredsTransaction{
			Slot: batch.Slot, EntryIndex: entry, Index: index, Vote: isVote(decoded), Raw: raw, decoded: decoded,
		})
	})
}

func isVote(transaction *Transaction) bool {
	return slices.ContainsFunc(transaction.Instructions, func(instruction Instruction) bool {
		return instruction.Program < len(transaction.Accounts) &&
			bytes.Equal(transaction.Accounts[instruction.Program], voteProgram)
	})
}
