package solanastream

import "github.com/ValidatorsDAO/solana-stream/package/go/geyser"

// Event is what [GeyserStream.Recv] returns. One of its fields is set.
type Event struct {
	// Update is an update that your filters asked for. An update can come more than once,
	// because the server sends the last slots again after a reconnect.
	Update *geyser.SubscribeUpdate
	// Disconnected says that a connection ended or could not be opened.
	Disconnected *Disconnected
	// UpdatesLost says that updates may be missing.
	UpdatesLost *UpdatesLost
}

// Disconnected says that a connection ended or could not be opened, and that the stream
// connects again. You do not have to do anything to go on.
//
// If you keep a state for each slot, such as sums or lists, drop what you made from
// PartialBanks. The server sends the banks from ReplayFromSlot on again, whole.
type Disconnected struct {
	// PartialBanks are the banks that had not arrived whole, in the order of their slots.
	PartialBanks []BankRef
	// ReplayFromSlot is where the next connection starts. 0 is the live slot.
	ReplayFromSlot uint64
	// Err is why. It is a gRPC status: status.Code(Err) gives its code.
	Err error
}

// UpdatesLost says that updates may be missing, and that nothing sends them again. It comes
// when the stream goes on: after a cut that was longer than the server keeps slots, for
// example, which is about a minute.
//
// Load the current state again, over RPC for example. If an update then has an older slot than
// what you loaded, keep what you loaded.
type UpdatesLost struct {
	// ReplayFromSlot is where the stream goes on. 0 is the live slot.
	ReplayFromSlot uint64
}

// BankRef names a bank: one version of a slot. A slot has more than one when the chain forks.
// BankID is the number that the validator behind the server gave it. Another server can give
// the same number to another bank.
type BankRef struct {
	Slot, BankID uint64
}
