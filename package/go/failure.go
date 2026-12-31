package solanastream

import (
	"regexp"
	"strconv"
	"strings"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

const (
	firstDelay = 100 * time.Millisecond
	maxDelay   = 30 * time.Second

	// refusalTime is how long a server may refuse a request that it took before. It can still
	// count the old connection against a limit, or be starting up.
	refusalTime = 2 * time.Minute
)

// outcome is how a connection went.
type outcome struct {
	err      error // Why it ended. Never nil.
	started  bool  // The server sent something. Yellowstone sends a ping at once.
	accepted bool  // It sent more than pings, so it takes the request.
	changed  bool  // The application changed the request while it was open.
	moved    bool  // The server refused the position, and the next connection has another one.
}

// retries decides whether there is another connection, and when.
type retries struct {
	max          int // 0 is no limit.
	failed       int // Connections in a row that brought no whole bank.
	accepted     bool
	refusedSince time.Time
}

// next returns how long to wait for the next connection, or false to give up.
func (r *retries) next(end outcome, progress bool, now time.Time) (time.Duration, bool) {
	if progress {
		r.failed = 0
	}
	if end.accepted {
		r.accepted = true
		r.refusedSince = time.Time{}
	}
	if end.moved || !refusesRequest(end.err) {
		r.refusedSince = time.Time{}
	} else if !r.accepted || end.changed {
		return 0, false
	} else if r.refusedSince.IsZero() {
		r.refusedSince = now
	} else if now.Sub(r.refusedSince) >= refusalTime {
		return 0, false
	}
	if r.max > 0 && r.failed >= r.max {
		return 0, false
	}
	delay := min(firstDelay<<min(r.failed, 10), maxDelay)
	if end.moved {
		// The server works, and its oldest slot is gone in a few seconds.
		delay = firstDelay
	}
	r.failed++
	return delay, true
}

// refusesRequest says whether the server gives the same answer when it gets the request again.
func refusesRequest(err error) bool {
	switch status.Code(err) {
	case codes.InvalidArgument, codes.NotFound, codes.PermissionDenied, codes.ResourceExhausted,
		codes.FailedPrecondition, codes.OutOfRange, codes.Unimplemented, codes.Unauthenticated:
		return true
	}
	return false
}

// The status code of a refused position differs between servers and between their versions, so
// the words decide.
var (
	oldestSlot = regexp.MustCompile(
		`is not available, last available: (\d+)` + // Yellowstone gRPC
			`|first available slot: (\d+)`) // Richat
	refusedPositions = []string{
		"from_slot is not supported", // Yellowstone gRPC that keeps no slots
		"failed to get replay position for slot",
		"replay `from_slot` available only for",
		"blocks are not possible to replay",
	}
)

// refusedPosition says whether the server cannot start at the slot it was asked for, and the
// oldest slot it has. 0 when it names none.
func refusedPosition(end outcome) (oldest uint64, refused bool) {
	message := status.Convert(end.err).Message()
	if match := oldestSlot.FindStringSubmatch(message); match != nil {
		oldest, _ = strconv.ParseUint(match[1]+match[2], 10, 64)
		return oldest, true
	}
	for _, words := range refusedPositions {
		if strings.Contains(message, words) {
			return 0, true
		}
	}
	if message == "lagged" || message == "closed" {
		// Richat, to a client that reads too slowly.
		return 0, false
	}
	// LaserStream has a code of its own for it. ERPC has words of its own, and like any refused
	// position, they come before the first update.
	code := status.Code(end.err)
	return 0, code == codes.DataLoss || code == codes.OutOfRange && !end.accepted
}
