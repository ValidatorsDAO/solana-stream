package solanastream

import (
	"bufio"
	"context"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

// The cases of bench/cases, which every SDK of this repository has to pass. The server that
// plays them is the program in STREAM_CASES, or the one that cargo built:
//
//	cargo build -p stream-cases

type streamCase struct {
	Service   string
	Addresses int
	Result    struct {
		Slots  [][2]uint64
		Missed bool
	}
}

func casesServer(t testing.TB) string {
	if server := os.Getenv("STREAM_CASES"); server != "" {
		return server
	}
	for _, build := range []string{"debug", "release"} {
		server := filepath.Join("../../target", build, "stream-cases")
		if _, err := os.Stat(server); err == nil {
			return server
		}
	}
	t.Skip("no case server: cargo build -p stream-cases")
	return ""
}

// play starts the server with a case, and returns its URL.
func play(t testing.TB, server, file string) string {
	command := exec.Command(server, file)
	output, err := command.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := command.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = command.Process.Kill(); _ = command.Wait() })
	lines := bufio.NewScanner(output)
	lines.Scan()
	var first struct{ Listening string }
	if err := json.Unmarshal(lines.Bytes(), &first); err != nil {
		t.Fatal(err)
	}
	go func() {
		for lines.Scan() {
		}
	}()
	return "http://" + first.Listening
}

func addresses(count int) []string {
	list := make([]string, count)
	for i := range list {
		list[i] = fmt.Sprintf("%044d", i)
	}
	return list
}

func TestCases(t *testing.T) {
	server := casesServer(t)
	files, _ := filepath.Glob("../../bench/cases/geyser-*.json")
	if len(files) < 8 {
		t.Fatalf("%d cases", len(files))
	}
	for _, file := range files {
		t.Run(strings.TrimSuffix(filepath.Base(file), ".json"), func(t *testing.T) {
			t.Parallel()
			var wanted streamCase
			text, err := os.ReadFile(file)
			if err != nil {
				t.Fatal(err)
			}
			if err := json.Unmarshal(text, &wanted); err != nil {
				t.Fatal(err)
			}
			playCase(t, play(t, server, file), wanted)
		})
	}
}

func playCase(t *testing.T, url string, wanted streamCase) {
	ctx, cancel := context.WithTimeout(t.Context(), time.Minute)
	defer cancel()
	request := &geyser.SubscribeRequest{
		Accounts:     map[string]*geyser.SubscribeRequestFilterAccounts{"accounts": {Account: addresses(max(wanted.Addresses, 1))}},
		Transactions: map[string]*geyser.SubscribeRequestFilterTransactions{"transactions": {}},
	}
	stream, err := SubscribeGeyser(ctx, GeyserConfig{Endpoint: url, IdleTimeout: time.Second}, request)
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()

	missing := map[[2]uint64]bool{}
	for _, slots := range wanted.Result.Slots {
		for slot := slots[0]; slot <= slots[1]; slot++ {
			for index := range uint64(3) {
				missing[[2]uint64{slot, index}] = true
			}
		}
	}
	missed := false
	for len(missing) > 0 {
		event, err := stream.Recv()
		if err != nil {
			t.Fatalf("%v, and %d transactions are missing", err, len(missing))
		}
		missed = missed || event.UpdatesLost != nil
		if transaction := event.Update.GetTransaction(); transaction != nil {
			signature := transaction.Transaction.Signature
			if slot := binary.LittleEndian.Uint64(signature); slot != transaction.Slot {
				t.Fatalf("slot %d in the signature, and %d in the update", slot, transaction.Slot)
			}
			delete(missing, [2]uint64{transaction.Slot, uint64(signature[8])})
		}
		for _, name := range event.Update.GetFilters() {
			if name == reconnectFilter {
				t.Fatal("the application sees a filter of the stream")
			}
		}
	}
	if missed != wanted.Result.Missed {
		t.Fatalf("heard that updates may be missing: %v", missed)
	}
}

func TestAWrongFilterEndsTheStreamAtOnce(t *testing.T) {
	url := play(t, casesServer(t), "../../bench/cases/geyser-long-list.json")
	stream, err := SubscribeGeyser(t.Context(), GeyserConfig{Endpoint: url}, transactions())
	if err != nil {
		t.Fatal(err)
	}
	defer stream.Close()
	if event, err := stream.Recv(); status.Code(err) != codes.InvalidArgument {
		t.Fatalf("%v, %v", event, err)
	}
}

func transactions() *geyser.SubscribeRequest {
	return &geyser.SubscribeRequest{
		Transactions: map[string]*geyser.SubscribeRequestFilterTransactions{"all": {}},
	}
}
