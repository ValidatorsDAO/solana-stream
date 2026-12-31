package solanastream

import (
	"testing"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

func TestTheWordsOfEachServerForASlotItCannotStartAt(t *testing.T) {
	for _, test := range []struct {
		code    codes.Code
		message string
		oldest  uint64
		refused bool
	}{
		{codes.OutOfRange, "broadcast from 100 is not available, last available: 250", 250, true},
		{codes.Internal, "from_slot is not supported", 0, true},
		{codes.InvalidArgument, "first available slot: 250", 250, true},
		{codes.InvalidArgument, "failed to get replay position for slot 100", 0, true},
		{codes.InvalidArgument, "replay `from_slot` available only for `processed` commitment", 0, true},
		{codes.InvalidArgument, "blocks are not possible to replay", 0, true},
		{codes.OutOfRange, "ERPC [ERPC_GRPC_REQUEST_FAILED]: The requested range cannot be served.", 0, true},
		{codes.DataLoss, "", 0, true},
		{codes.DataLoss, "lagged", 0, false},
		{codes.OutOfRange, "lagged", 0, false},
		{codes.Internal, "lagged to send an update", 0, false},
	} {
		oldest, refused := refusedPosition(outcome{err: status.Error(test.code, test.message)})
		if oldest != test.oldest || refused != test.refused {
			t.Errorf("%v %q: %d, %v", test.code, test.message, oldest, refused)
		}
	}
}

func TestOutOfRangeAfterAnUpdateIsAboutSomethingElse(t *testing.T) {
	end := outcome{err: status.Error(codes.OutOfRange, ""), accepted: true}
	if oldest, refused := refusedPosition(end); refused {
		t.Error(oldest)
	}
}

func TestARefusedRequest(t *testing.T) {
	now := time.Now()
	refused := outcome{err: status.Error(codes.ResourceExhausted, "too many streams")}
	dropped := outcome{err: status.Error(codes.Unavailable, "")}
	worked := outcome{err: dropped.err, accepted: true}

	if _, again := new(retries).next(refused, false, now); again {
		t.Error("the server never took the request")
	}
	r := new(retries)
	if _, again := r.next(worked, true, now); !again {
		t.Error("a cut is no refusal")
	}
	// The server can count the old connection for a while.
	for _, second := range []time.Duration{1, 60, 119} {
		if _, again := r.next(refused, false, now.Add(second*time.Second)); !again {
			t.Errorf("gave up after %d s", second)
		}
	}
	if _, again := r.next(refused, false, now.Add(121*time.Second)); again {
		t.Error("the server has refused for two minutes")
	}
	r.next(dropped, false, now.Add(130*time.Second))
	if _, again := r.next(refused, false, now.Add(200*time.Second)); !again {
		t.Error("the two minutes start with the first refusal in a row")
	}
	changed := refused
	changed.changed = true
	if _, again := r.next(changed, false, now); again {
		t.Error("the server refuses the new request")
	}
	moved := outcome{err: status.Error(codes.OutOfRange, ""), moved: true}
	if _, again := new(retries).next(moved, false, now); !again {
		t.Error("the next connection has another position")
	}
}

func TestTheDelayGrowsUntilABankIsWhole(t *testing.T) {
	r := &retries{max: 12}
	dropped := outcome{err: status.Error(codes.Unavailable, "")}
	for _, wanted := range []time.Duration{100, 200, 400, 800, 1600, 3200, 6400, 12800, 25600, 30000, 30000, 30000} {
		if delay, again := r.next(dropped, false, time.Now()); delay != wanted*time.Millisecond || !again {
			t.Errorf("%v, not %d ms", delay, wanted)
		}
	}
	if _, again := r.next(dropped, false, time.Now()); again {
		t.Error("12 is the limit")
	}
	r.max = 0
	moved := outcome{err: status.Error(codes.OutOfRange, ""), moved: true}
	if delay, _ := r.next(moved, false, time.Now()); delay != firstDelay {
		t.Errorf("%v, and the oldest slot of the server is gone by then", delay)
	}
	if delay, again := r.next(dropped, true, time.Now()); delay != firstDelay || !again {
		t.Errorf("%v after progress", delay)
	}
}
