// Geyser-go prints the transactions of a program as they happen.
//
// Put your own logic into the functions that start with on. What arrives is chosen in filters.go.
package main

import (
	"context"
	"log"
	"os"
	"os/signal"
	"syscall"

	solanastream "github.com/ValidatorsDAO/solana-stream/package/go"
	"github.com/ValidatorsDAO/solana-stream/package/go/geyser"
)

// onTransaction is called once for each transaction, also when the server sends it again.
func onTransaction(update *geyser.SubscribeUpdateTransaction) error {
	// TODO: Your logic. update.Transaction.Meta has the balances, the logs and the fee.
	log.Printf("slot %d: %s", update.Slot, solanastream.Base58(update.Transaction.Signature))
	return nil
}

// onAccount is called for each new version of an account. The same one can come again. To keep
// the newest, compare the slot, and then WriteVersion.
func onAccount(update *geyser.SubscribeUpdateAccount) error {
	// TODO: Your logic. update.Account.Data has the bytes of the account.
	account := update.Account
	log.Printf("slot %d: %s has %d lamports", update.Slot, solanastream.Base58(account.Pubkey), account.Lamports)
	return nil
}

// onUpdatesLost is called when updates may be missing, after a long cut for example. Nothing
// sends them again.
func onUpdatesLost() error {
	// TODO: If you keep a state, load it again here, over RPC for example.
	log.Print("updates may be missing")
	return nil
}

func run(ctx context.Context) error {
	config, err := loadSettings()
	if err != nil {
		return err
	}
	stream, err := solanastream.SubscribeGeyser(ctx, config, subscribeRequest())
	if err != nil {
		return err
	}
	defer stream.Close()

	seen := newSeen()
	for {
		event, err := stream.Recv()
		if err != nil {
			// Connecting again would not help: the server refuses, or the program is to stop.
			return err
		}
		if transaction := event.Update.GetTransaction(); transaction != nil {
			if seen.add(transaction.Slot, transaction.Transaction.Signature) {
				err = onTransaction(transaction)
			}
		} else if account := event.Update.GetAccount(); account != nil {
			err = onAccount(account)
		} else if event.Disconnected != nil {
			// The stream connects again by itself.
			log.Printf("connecting again: %v", event.Disconnected.Err)
		} else if event.UpdatesLost != nil {
			err = onUpdatesLost()
		}
		if err != nil {
			return err
		}
	}
}

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx); err != nil && ctx.Err() == nil {
		log.Fatalf("error: %v", err)
	}
}
