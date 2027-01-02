package solanastream

import (
	"context"
	"sync"
)

// bufferBytes is how much may wait for the application, as bytes on the wire. When it is full
// the stream stops reading, and the server has to wait.
const bufferBytes = 64 << 20

// buffer holds the events that the application has not taken yet.
type buffer[E any] struct {
	limit   int
	mu      sync.Mutex
	events  []E
	bytes   int
	end     error
	filled  chan struct{}
	emptied chan struct{}
}

func newBuffer[E any]() buffer[E] {
	return buffer[E]{limit: bufferBytes, filled: make(chan struct{}, 1), emptied: make(chan struct{}, 1)}
}

// put adds an event, once there is room for it.
func (b *buffer[E]) put(ctx context.Context, event E, bytes int) error {
	for !b.offer(event, bytes) {
		select {
		case <-b.emptied:
		case <-ctx.Done():
			return ctx.Err()
		}
	}
	return nil
}

// offer adds an event if there is room for it now.
func (b *buffer[E]) offer(event E, bytes int) bool {
	b.mu.Lock()
	defer b.mu.Unlock()
	if b.bytes >= b.limit {
		return false
	}
	b.events = append(b.events, event)
	b.bytes += bytes
	signal(b.filled)
	return true
}

// take waits until there are events, and takes them all. The error comes after the last one.
func (b *buffer[E]) take() ([]E, error) {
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
func (b *buffer[E]) close(end error) {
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
