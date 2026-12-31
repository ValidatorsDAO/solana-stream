package main

import (
	"google.golang.org/protobuf/proto"

	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

const pumpFun = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"

// subscribeRequest says what the server sends to you. Everything else stays on the server.
func subscribeRequest() *geyser.SubscribeRequest {
	return &geyser.SubscribeRequest{
		// The name in front of a filter is yours. An update says which filters it matched.
		Transactions: map[string]*geyser.SubscribeRequestFilterTransactions{
			"pump_fun": {
				Vote:           proto.Bool(false),
				Failed:         proto.Bool(false),
				AccountInclude: []string{pumpFun},
			},
		},
		// Accounts: map[string]*geyser.SubscribeRequestFilterAccounts{
		// 	"my_accounts": {Account: []string{"..."}},
		// },

		// PROCESSED is the fastest, and a few of its updates are later undone. CONFIRMED comes
		// a little later, and is what most applications want before they act on money.
		Commitment: geyser.CommitmentLevel_PROCESSED.Enum(),
	}
}
