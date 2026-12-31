package solanastream

import (
	"context"
	"errors"
	"fmt"
	"sync"

	"google.golang.org/grpc/metadata"
	"google.golang.org/protobuf/proto"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

// requests keeps the newest request, and sends it to the connection that is open.
type requests struct {
	token string

	mu     sync.Mutex
	latest *geyser.SubscribeRequest
	// call is the open connection. gRPC wants one sender at a time, so mu is held to send.
	call    geyser.Geyser_SubscribeClient
	changed bool
}

// set checks a request, and makes it the newest.
func (r *requests) set(request *geyser.SubscribeRequest) error {
	names, err := filterNames(request)
	if err != nil {
		return err
	}
	if len(names) == 0 {
		return errors.New("the request has no filter, so no update would arrive")
	}
	for _, name := range names {
		if name == reconnectFilter {
			return fmt.Errorf("the filter name %s is taken by the stream itself", reconnectFilter)
		}
	}
	latest := proto.CloneOf(request)
	latest.FromSlot, latest.Ping = nil, nil
	if latest.Slots == nil {
		latest.Slots = map[string]*geyser.SubscribeRequestFilterSlots{}
	}
	latest.Slots[reconnectFilter] = &geyser.SubscribeRequestFilterSlots{
		FilterByCommitment: proto.Bool(false), InterslotUpdates: proto.Bool(false),
	}
	if latest.BlocksMeta == nil {
		latest.BlocksMeta = map[string]*geyser.SubscribeRequestFilterBlocksMeta{}
	}
	latest.BlocksMeta[reconnectFilter] = &geyser.SubscribeRequestFilterBlocksMeta{}

	r.mu.Lock()
	defer r.mu.Unlock()
	r.latest = latest
	if r.call != nil {
		r.changed = true
		// If this fails the connection is over, and the next one starts with the request.
		_ = r.call.Send(latest)
	}
	return nil
}

func filterNames(request *geyser.SubscribeRequest) ([]string, error) {
	if request == nil {
		return nil, errors.New("the request is nil")
	}
	var names []string
	names = appendKeys(names, request.Accounts)
	names = appendKeys(names, request.Slots)
	names = appendKeys(names, request.Transactions)
	names = appendKeys(names, request.TransactionsStatus)
	names = appendKeys(names, request.Blocks)
	names = appendKeys(names, request.BlocksMeta)
	names = appendKeys(names, request.Entry)
	return appendKeys(names, request.BlockFooter), nil
}

func appendKeys[V any](names []string, filters map[string]V) []string {
	for name := range filters {
		names = append(names, name)
	}
	return names
}

// open starts a subscription at a slot, or at the live one when it is 0. A server takes the
// slot only from the first request of a connection.
func (r *requests) open(ctx context.Context, client geyser.GeyserClient, from uint64) (geyser.Geyser_SubscribeClient, error) {
	if r.token != "" {
		ctx = metadata.AppendToOutgoingContext(ctx, "x-token", r.token)
	}
	call, err := client.Subscribe(ctx)
	if err != nil {
		return nil, err
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	first := proto.CloneOf(r.latest)
	if from != 0 {
		first.FromSlot = proto.Uint64(from)
	}
	r.call, r.changed = call, false
	// If this fails, Recv has the reason.
	_ = call.Send(first)
	return call, nil
}

// pong answers a ping of the server. Some proxies close a connection whose client is silent.
func (r *requests) pong() {
	r.mu.Lock()
	defer r.mu.Unlock()
	_ = r.call.Send(&geyser.SubscribeRequest{Ping: &geyser.SubscribeRequestPing{Id: 1}})
}

// close says whether the request was replaced while the connection was open.
func (r *requests) close() (changed bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.call = nil
	return r.changed
}

func (r *requests) commitment() geyser.CommitmentLevel {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.latest.GetCommitment()
}
