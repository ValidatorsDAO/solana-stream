package main

import (
	solanastream "github.com/ValidatorsDAO/solana-stream/package/go"
	"github.com/ValidatorsDAO/solana-stream/package/go/shredstream"
)

const pumpFun = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"

// subscribeRequest says what the server sends to you: the transactions that name one of these
// addresses. Everything else stays on the server.
func subscribeRequest() *shredstream.SubscribeEntriesRequest {
	return solanastream.ShredsFor(pumpFun)
}
