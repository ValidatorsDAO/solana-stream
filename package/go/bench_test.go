package solanastream

import (
	"os"
	"path/filepath"
	"testing"
)

// BenchmarkUpdates receives transactions from the server of bench/cases, as fast as it can. The
// server is another process, and its time is not in ns/op when it is the faster one.
func BenchmarkUpdates(b *testing.B) {
	file := filepath.Join(b.TempDir(), "case.json")
	text := `{"about": "", "service": "geyser", "streams": [{"live": 1, "until": 50000000}],
		"result": {"slots": [[1, 1]], "missed": false}}`
	if err := os.WriteFile(file, []byte(text), 0o600); err != nil {
		b.Fatal(err)
	}
	address, _ := play(b, casesServer(b), file)
	stream, err := SubscribeGeyser(b.Context(), GeyserConfig{Endpoint: "http://" + address}, transactions())
	if err != nil {
		b.Fatal(err)
	}
	defer stream.Close()
	b.ReportAllocs()
	for b.Loop() {
		if event, err := stream.Recv(); err != nil || event.Update == nil {
			b.Fatal(event, err)
		}
	}
	b.ReportMetric(float64(b.N)/b.Elapsed().Seconds(), "updates/s")
}

// BenchmarkBase58 writes a signature as text.
func BenchmarkBase58(b *testing.B) {
	signature := make([]byte, 64)
	for i := range signature {
		signature[i] = byte(255 - 7*i)
	}
	b.ReportAllocs()
	for b.Loop() {
		Base58(signature)
	}
}
