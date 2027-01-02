package solanastream

import (
	"crypto/tls"
	"crypto/x509"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"google.golang.org/grpc"
	"google.golang.org/grpc/credentials"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

func TestEndpoints(t *testing.T) {
	for endpoint, wanted := range map[string]string{
		"http://127.0.0.1:10000":    "dns:///127.0.0.1:10000 insecure",
		" http://example.com/ ":     "dns:///example.com:80 insecure",
		"https://example.com":       "dns:///example.com:443 tls",
		"https://[::1]:2":           "dns:///[::1]:2 tls",
		"example.com:443":           "",
		"":                          "",
		"grpc://example.com":        "",
		"https://example.com/token": "",
		"https://a:b@example.com":   "",
	} {
		target, transport, err := parseEndpoint(endpoint)
		if wanted == "" {
			if err == nil || strings.Contains(err.Error(), "example") || strings.Contains(err.Error(), "token\"") {
				t.Errorf("%q: %v", endpoint, err)
			}
		} else if err != nil || target+" "+transport.Info().SecurityProtocol != wanted {
			t.Errorf("%q: %s %v", endpoint, target, err)
		}
	}
}

func TestRequestsThatCannotWork(t *testing.T) {
	taken := transactions()
	taken.Transactions[reconnectFilter] = &geyser.SubscribeRequestFilterTransactions{}
	for _, request := range []*geyser.SubscribeRequest{nil, {}, taken} {
		if _, err := SubscribeGeyser(t.Context(), GeyserConfig{Endpoint: "http://localhost"}, request); err == nil {
			t.Errorf("%v was taken", request)
		}
	}
}

func TestTLS(t *testing.T) {
	server := grpc.NewServer()
	geyser.RegisterGeyserServer(server, &fakeServer{script: func(_ int, _ *geyser.SubscribeRequest, stream geyser.Geyser_SubscribeServer) error {
		if err := stream.Send(transaction(1)); err != nil {
			return err
		}
		return wait(stream)
	}})
	web := httptest.NewUnstartedServer(http.HandlerFunc(server.ServeHTTP))
	web.EnableHTTP2 = true
	web.StartTLS()
	t.Cleanup(web.Close)
	roots := x509.NewCertPool()
	roots.AddCert(web.Certificate())
	own := grpc.WithTransportCredentials(credentials.NewTLS(&tls.Config{RootCAs: roots}))

	stream := subscribe(t, GeyserConfig{Endpoint: web.URL, DialOptions: []grpc.DialOption{own}})
	if event := next(t, stream); event.Update == nil {
		t.Fatalf("%+v", event)
	}
	// The certificate is not from a public authority, so this one must not connect.
	stream = subscribe(t, GeyserConfig{Endpoint: web.URL})
	if cut := next(t, stream).Disconnected; cut == nil || !strings.Contains(cut.Err.Error(), "certificate") {
		t.Fatalf("%+v", cut)
	}
}

func TestBase58(t *testing.T) {
	for text, data := range map[string][]byte{
		"":                                 {},
		"11111111111111111111111111111111": make([]byte, 32),
		"2NEpo7TZRRrLZSi2U":                []byte("Hello World!"),
		"11233QC4":                         {0, 0, 0x28, 0x7f, 0xb4, 0xcd},
	} {
		if got := Base58(data); got != text {
			t.Errorf("%s, not %s", got, text)
		}
	}
}

func TestBase58OfEverySize(t *testing.T) {
	const alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
	const digits = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ" // Of math/big.
	for size := 1; size <= 64; size++ {
		for zeros := range size {
			data := make([]byte, size)
			for i := zeros; i < size; i++ {
				data[i] = byte(255 - 7*(i-zeros)*size)
			}
			want := strings.Repeat("1", zeros) + strings.Map(func(digit rune) rune {
				return rune(alphabet[strings.IndexRune(digits, digit)])
			}, new(big.Int).SetBytes(data).Text(58))
			if got := Base58(data); got != want {
				t.Fatalf("%x: %s, not %s", data, got, want)
			}
		}
	}
}
