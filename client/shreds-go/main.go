// Shreds-go prints the transactions of a program as the leader sends them out.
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
)

// onTransaction is called for each transaction, before it ran. It may still fail.
func onTransaction(transaction *solanastream.ShredsTransaction) error {
	decoded, err := transaction.Decode()
	if err != nil {
		log.Printf("slot %d: a transaction cannot be read: %v", transaction.Slot, err)
		return nil
	}
	// TODO: Your logic. decoded has the accounts and the instructions.
	log.Printf("slot %d: %s, %d instructions",
		transaction.Slot, solanastream.Base58(transaction.Signature()), len(decoded.Instructions))
	return nil
}

// onTransactionsLost is called when transactions may be missing, after a cut for example.
// Nothing sends them again.
func onTransactionsLost() error {
	// TODO: If you need all of them, get the missing ones over RPC or Geyser here.
	log.Print("transactions may be missing")
	return nil
}

func run(ctx context.Context) error {
	config, err := loadSettings()
	if err != nil {
		return err
	}
	stream, err := solanastream.SubscribeShreds(ctx, config, subscribeRequest())
	if err != nil {
		return err
	}
	defer stream.Close()

	for {
		event, err := stream.Recv()
		if err != nil {
			// Connecting again would not help: the server refuses, or the program is to stop.
			return err
		}
		if event.Transaction != nil {
			err = onTransaction(event.Transaction)
		} else if event.Disconnected != nil {
			// The stream connects again by itself.
			log.Printf("connecting again: %v", event.Disconnected.Err)
		} else if event.UpdatesLost != nil {
			err = onTransactionsLost()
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
