package solanastream

import (
	"context"
	"errors"
	"io"
	"time"

	"google.golang.org/grpc"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
	"google.golang.org/protobuf/proto"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

var errSilent = errors.New("nothing received, not even a ping")

// run makes one connection after the other, until there is no point in another one.
func (s *GeyserStream) run(start uint64) error {
	tracker := newTracker(start)
	var lost *UpdatesLost
	for {
		sealed := tracker.sealed
		from := tracker.connect()
		end := s.receive(tracker, from, &lost)
		if err := s.ctx.Err(); err != nil {
			return err
		}

		partial := tracker.disconnect()
		if oldest, refused := refusedPosition(end.err); refused && from != 0 {
			tracker.lose(oldest, time.Now())
			lost = &UpdatesLost{ReplayFromSlot: tracker.fromSlot()}
			end.moved = true
		} else if end.started && tracker.fromSlot() == 0 {
			// Nobody knows where the stream was.
			lost = &UpdatesLost{}
		}

		delay, again := s.retries.next(end, tracker.sealed > sealed, time.Now())
		if !again {
			return end.err
		}
		event := Event{Disconnected: &Disconnected{
			PartialBanks: partial, ReplayFromSlot: tracker.fromSlot(), Err: end.err,
		}}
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

// receive reads one connection to its end.
func (s *GeyserStream) receive(tracker *tracker, from uint64, lost **UpdatesLost) (end outcome) {
	ctx, cancel := context.WithCancelCause(s.ctx)
	defer cancel(nil)
	silence := time.AfterFunc(s.idle, func() { cancel(errSilent) })
	defer silence.Stop()

	// A connection of its own each time. The last one can be dead without gRPC knowing it.
	connection, err := grpc.NewClient(s.target, s.options...)
	if err != nil {
		end.err = status.Error(codes.InvalidArgument, err.Error())
		return end
	}
	defer connection.Close()
	defer func() { end.changed = s.requests.close() }()

	call, err := s.requests.open(ctx, geyser.NewGeyserClient(connection), from)
	for err == nil {
		var update *geyser.SubscribeUpdate
		if update, err = call.Recv(); err != nil {
			break
		}
		silence.Reset(s.idle)
		end.started = true
		if _, ping := update.UpdateOneof.(*geyser.SubscribeUpdate_Ping); ping {
			s.requests.pong()
		}
		// The time that the application takes to make room is no silence of the server.
		silence.Stop()
		err = s.deliver(tracker, update, &end, lost)
		silence.Reset(s.idle)
	}
	switch {
	case context.Cause(ctx) == errSilent:
		end.err = status.Errorf(codes.DeadlineExceeded, "nothing received for %v, not even a ping", s.idle)
	case errors.Is(err, io.EOF):
		end.err = status.Error(codes.Unavailable, "the server ended the stream")
	default:
		end.err = err
	}
	return end
}

// deliver hands an update to the application, if one of its filters asked for it.
func (s *GeyserStream) deliver(tracker *tracker, update *geyser.SubscribeUpdate, end *outcome, lost **UpdatesLost) error {
	// Told now, and not at the cut. What the application loads must not be older than where
	// the stream goes on.
	if *lost != nil {
		if err := s.buffer.put(s.ctx, Event{UpdatesLost: *lost}, 0); err != nil {
			return err
		}
		*lost = nil
	}
	switch update.UpdateOneof.(type) {
	case *geyser.SubscribeUpdate_Ping, *geyser.SubscribeUpdate_Pong:
	default:
		end.accepted = true
		if tracker.observe(update, s.requests.commitment()) {
			return s.buffer.put(s.ctx, Event{Update: update}, proto.Size(update))
		}
	}
	return nil
}
