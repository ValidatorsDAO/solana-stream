package solanastream

import (
	"context"
	"sync"
)

// bufferBytes is how much may wait for the application, as bytes on the wire. When it is full
// the stream stops reading, and the server has to wait.
const bufferBytes = 64 << 20

// buffer holds the events that the application has not taken yet.
type buffer struct {
	limit   int
	mu      sync.Mutex
	events  []Event
	bytes   int
	end     error
	filled  chan struct{}
	emptied chan struct{}
}

func newBuffer() buffer {
	return buffer{limit: bufferBytes, filled: make(chan struct{}, 1), emptied: make(chan struct{}, 1)}
}

// put adds an event, once there is room for it.
func (b *buffer) put(ctx context.Context, event Event, bytes int) error {
	for {
		b.mu.Lock()
		if b.bytes < b.limit {
			b.events = append(b.events, event)
			b.bytes += bytes
			b.mu.Unlock()
			signal(b.filled)
			return nil
		}
		b.mu.Unlock()
		select {
		case <-b.emptied:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
}

// take waits until there are events, and takes them all. The error comes after the last one.
func (b *buffer) take() ([]Event, error) {
	for {
		b.mu.Lock()
		events, end := b.events, b.end
		b.events, b.bytes = nil, 0
		b.mu.Unlock()
		if len(events) > 0 {
			signal(b.emptied)
			return events, nil
		}
		if end != nil {
			return nil, end
		}
		<-b.filled
	}
}

// close sets the error that comes after the last event.
func (b *buffer) close(end error) {
	b.mu.Lock()
	b.end = end
	b.mu.Unlock()
	signal(b.filled)
}

// signal wakes the one that waits, now or next.
func signal(channel chan struct{}) {
	select {
	case channel <- struct{}{}:
	default:
	}
}
