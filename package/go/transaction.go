package solanastream

import (
	"encoding/binary"
	"errors"
	"fmt"
)

// Transaction is a decoded transaction. Every version has the same shape.
type Transaction struct {
	// Signatures have 64 bytes each. The first one names the transaction.
	Signatures [][]byte
	// Version is "legacy", "0" or "1".
	Version string
	// The first SignerCount accounts sign it. Of these, the last ReadonlySigners cannot change,
	// and of the others the last ReadonlyOthers.
	SignerCount, ReadonlySigners, ReadonlyOthers int
	// Accounts have 32 bytes each. [Base58] gives the address.
	Accounts [][]byte
	// Blockhash is the recent blockhash, or the durable nonce.
	Blockhash    []byte
	Instructions []Instruction
	// Lookups name accounts that the transaction takes from tables on the chain. Only version 0
	// has them.
	Lookups []AddressLookup
	// Limits is what a version 1 transaction asks for, and nil for the others.
	Limits *TransactionLimits
}

// Instruction calls a program. Program and Accounts are places in the accounts of the
// transaction. In version 0, a place after the last one is an account of the lookup tables: first
// all writable ones, in the order of Lookups, and then all others.
type Instruction struct {
	Program  int
	Accounts []byte
	Data     []byte
}

// AddressLookup takes accounts out of a lookup table, by their places in it.
type AddressLookup struct {
	Table              []byte
	Writable, Readonly []byte
}

// TransactionLimits is what a version 1 transaction asks for. What it does not say is nil.
type TransactionLimits struct {
	PriorityFee        *uint64 // Lamports.
	ComputeUnits       *uint32
	LoadedAccountsData *uint32 // Bytes.
	Heap               *uint32 // Bytes.
}

const (
	signatureBytes = 64
	keyBytes       = 32

	// versionBit is set in the first byte of a message that has a version.
	versionBit = 0x80
	version1   = versionBit | 1
)

var errCutOff = errors.New("not a transaction: it is cut off")

// DecodeTransaction reads a transaction from the wire format of Solana: legacy, version 0 or
// version 1. What it returns points into raw, so do not change raw after.
func DecodeTransaction(raw []byte) (*Transaction, error) {
	reader := wireReader{data: raw}
	transaction := reader.transaction()
	if err := reader.end(); err != nil {
		return nil, err
	}
	return transaction, nil
}

// decodeEntries reads a batch of entries, which is what one message of Shreds gRPC carries, and
// hands over its transactions.
func decodeEntries(batch []byte, take func(entry uint32, index uint16, raw []byte, decoded *Transaction)) error {
	reader := wireReader{data: batch}
	entries := reader.u64()
	if entries == 0 {
		// A block marker of Alpenglow looks like this, with the marker after the 0.
		return reader.err
	}
	for entry := range entries {
		reader.bytes(8 + keyBytes) // The number of hashes, and the hash.
		for index := range reader.u64() {
			start := reader.data
			decoded := reader.transaction()
			if reader.err != nil {
				return reader.err
			}
			size := len(start) - len(reader.data)
			take(uint32(entry), uint16(index), start[:size:size], decoded)
		}
		if reader.err != nil {
			return reader.err
		}
	}
	return reader.end()
}

// firstSignature finds the first signature. In version 1 the signatures are at the end.
func firstSignature(raw []byte) []byte {
	if len(raw) == 0 {
		return nil
	}
	if raw[0] == version1 {
		if len(raw) < 2 || raw[1] == 0 {
			return nil
		}
		start := len(raw) - int(raw[1])*signatureBytes
		if start < 2 {
			return nil
		}
		return raw[start : start+signatureBytes : start+signatureBytes]
	}
	reader := wireReader{data: raw}
	if reader.length() == 0 {
		return nil
	}
	return reader.bytes(signatureBytes)
}

// wireReader reads from the front of data. After an error it returns only zeros.
type wireReader struct {
	data []byte
	err  error
}

// end checks that everything was read.
func (r *wireReader) end() error {
	if r.err == nil && len(r.data) > 0 {
		r.err = errors.New("not a transaction: there is more after its end")
	}
	return r.err
}

func (r *wireReader) bytes(count int) []byte {
	if r.err == nil && count > len(r.data) {
		r.err = errCutOff
	}
	if r.err != nil {
		return nil
	}
	taken := r.data[:count:count]
	r.data = r.data[count:]
	return taken
}

func (r *wireReader) u8() int {
	if taken := r.bytes(1); taken != nil {
		return int(taken[0])
	}
	return 0
}

func (r *wireReader) u32() uint32 {
	if taken := r.bytes(4); taken != nil {
		return binary.LittleEndian.Uint32(taken)
	}
	return 0
}

func (r *wireReader) u64() uint64 {
	if taken := r.bytes(8); taken != nil {
		return binary.LittleEndian.Uint64(taken)
	}
	return 0
}

// length reads the length of a list: 7 bits in each byte, in 1 to 3 bytes.
func (r *wireReader) length() int {
	length := 0
	for shift := 0; shift < 21; shift += 7 {
		next := r.u8()
		length |= next & 0x7f << shift
		if next < 0x80 {
			// Only the shortest way to write a length is valid.
			if length > 0xffff || next == 0 && shift > 0 {
				break
			}
			return length
		}
	}
	if r.err == nil {
		r.err = errors.New("not a transaction: invalid length")
	}
	return 0
}

func (r *wireReader) list(count, size int) [][]byte {
	taken := r.bytes(count * size)
	if taken == nil {
		return nil
	}
	list := make([][]byte, count)
	for i := range list {
		list[i] = taken[i*size : (i+1)*size : (i+1)*size]
	}
	return list
}

func (r *wireReader) transaction() *Transaction {
	if len(r.data) > 0 && r.data[0] == version1 {
		return r.version1()
	}
	transaction := &Transaction{Version: "legacy"}
	if len(r.data) > 0 && r.data[0]&versionBit != 0 {
		r.err = fmt.Errorf("unknown transaction version %d", r.data[0]&^versionBit)
		return nil
	}
	transaction.Signatures = r.list(r.length(), signatureBytes)
	if len(r.data) > 0 && r.data[0]&versionBit != 0 {
		if version := r.u8() &^ versionBit; version != 0 {
			r.err = fmt.Errorf("unknown transaction message version %d", version)
			return nil
		}
		transaction.Version = "0"
	}
	r.header(transaction)
	transaction.Accounts = r.list(r.length(), keyBytes)
	transaction.Blockhash = r.bytes(keyBytes)
	for range r.length() {
		transaction.Instructions = append(transaction.Instructions, Instruction{
			Program: r.u8(), Accounts: r.bytes(r.length()), Data: r.bytes(r.length()),
		})
		if r.err != nil {
			return nil
		}
	}
	if transaction.Version == "0" {
		for range r.length() {
			transaction.Lookups = append(transaction.Lookups, AddressLookup{
				Table: r.bytes(keyBytes), Writable: r.bytes(r.length()), Readonly: r.bytes(r.length()),
			})
			if r.err != nil {
				return nil
			}
		}
	}
	return transaction
}

func (r *wireReader) header(transaction *Transaction) {
	transaction.SignerCount = r.u8()
	transaction.ReadonlySigners = r.u8()
	transaction.ReadonlyOthers = r.u8()
}

// version1 reads a transaction whose message comes first, and whose signatures come last.
func (r *wireReader) version1() *Transaction {
	r.u8()
	transaction := &Transaction{Version: "1"}
	r.header(transaction)
	settings := r.u32()
	// The fee has two bits, which are equal.
	if settings >= 1<<5 || settings&3 == 1 || settings&3 == 2 {
		r.err = fmt.Errorf("unknown transaction settings %b", settings)
		return nil
	}
	transaction.Blockhash = r.bytes(keyBytes)
	instructions := r.u8()
	transaction.Accounts = r.list(r.u8(), keyBytes)
	limits := &TransactionLimits{}
	if settings&3 != 0 {
		limits.PriorityFee = new(r.u64())
	}
	for bit, limit := range []**uint32{&limits.ComputeUnits, &limits.LoadedAccountsData, &limits.Heap} {
		if settings&(4<<bit) != 0 {
			*limit = new(r.u32())
		}
	}
	transaction.Limits = limits
	headers := wireReader{data: r.bytes(instructions * 4)}
	for range instructions {
		if r.err != nil {
			return nil
		}
		program, accounts, data := headers.u8(), headers.u8(), headers.bytes(2)
		transaction.Instructions = append(transaction.Instructions, Instruction{
			Program: program, Accounts: r.bytes(accounts), Data: r.bytes(int(binary.LittleEndian.Uint16(data))),
		})
	}
	transaction.Signatures = r.list(transaction.SignerCount, signatureBytes)
	return transaction
}
