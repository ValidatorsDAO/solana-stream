package solanastream

import (
	"bytes"
	"crypto/ed25519"
	"encoding/binary"
	"os"
	"testing"
)

// sampleTransactions are 64 transactions of a mainnet block, 27 of them of version 1.
func sampleTransactions(t testing.TB) [][]byte {
	input, err := os.ReadFile("../../bench/inputs/sample.entries")
	if err != nil {
		t.Fatal(err)
	}
	var transactions [][]byte
	for len(input) > 0 {
		end := 4 + binary.LittleEndian.Uint32(input)
		err := decodeEntries(input[4:end], func(_ uint32, _ uint16, raw []byte, _ *Transaction) {
			transactions = append(transactions, raw)
		})
		if err != nil {
			t.Fatal(err)
		}
		input = input[end:]
	}
	if len(transactions) != 64 {
		t.Fatal(len(transactions))
	}
	return transactions
}

// encode writes a transaction again. The decoder is right when this gives the same bytes.
func encode(from *Transaction) []byte {
	var message, signatures []byte
	length := func(to []byte, length int) []byte { return binary.AppendUvarint(to, uint64(length)) }
	header := []byte{byte(from.SignerCount), byte(from.ReadonlySigners), byte(from.ReadonlyOthers)}
	for _, signature := range from.Signatures {
		signatures = append(signatures, signature...)
	}
	if from.Version == "1" {
		message = append(append(message, 0x81), header...)
		settings := uint32(0)
		var limits []byte
		if fee := from.Limits.PriorityFee; fee != nil {
			settings, limits = 3, binary.LittleEndian.AppendUint64(limits, *fee)
		}
		for bit, limit := range []*uint32{from.Limits.ComputeUnits, from.Limits.LoadedAccountsData, from.Limits.Heap} {
			if limit != nil {
				settings |= 4 << bit
				limits = binary.LittleEndian.AppendUint32(limits, *limit)
			}
		}
		message = append(binary.LittleEndian.AppendUint32(message, settings), from.Blockhash...)
		message = append(message, byte(len(from.Instructions)), byte(len(from.Accounts)))
		message = append(append(message, bytes.Join(from.Accounts, nil)...), limits...)
		for _, instruction := range from.Instructions {
			message = append(message, byte(instruction.Program), byte(len(instruction.Accounts)))
			message = binary.LittleEndian.AppendUint16(message, uint16(len(instruction.Data)))
		}
		for _, instruction := range from.Instructions {
			message = append(append(message, instruction.Accounts...), instruction.Data...)
		}
		return append(message, signatures...)
	}
	if from.Version == "0" {
		message = append(message, 0x80)
	}
	message = length(append(message, header...), len(from.Accounts))
	message = append(append(message, bytes.Join(from.Accounts, nil)...), from.Blockhash...)
	message = length(message, len(from.Instructions))
	for _, instruction := range from.Instructions {
		message = length(append(message, byte(instruction.Program)), len(instruction.Accounts))
		message = length(append(message, instruction.Accounts...), len(instruction.Data))
		message = append(message, instruction.Data...)
	}
	if from.Version == "0" {
		message = length(message, len(from.Lookups))
		for _, lookup := range from.Lookups {
			message = length(append(message, lookup.Table...), len(lookup.Writable))
			message = length(append(message, lookup.Writable...), len(lookup.Readonly))
			message = append(message, lookup.Readonly...)
		}
	}
	return append(append(length(nil, len(from.Signatures)), signatures...), message...)
}

func TestTransactionsOfEveryVersion(t *testing.T) {
	versions := map[string]int{}
	for _, raw := range sampleTransactions(t) {
		decoded, err := DecodeTransaction(raw)
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(encode(decoded), raw) {
			t.Fatalf("not the same when it is written again: %+v", decoded)
		}
		message := raw[1+len(decoded.Signatures)*signatureBytes:]
		if decoded.Version == "1" {
			message = raw[:len(raw)-len(decoded.Signatures)*signatureBytes]
		}
		signature := (&ShredsTransaction{Raw: raw}).Signature()
		if !ed25519.Verify(decoded.Accounts[0], message, signature) {
			t.Fatal("the first signature is not one of the first account")
		}
		versions[decoded.Version]++
	}
	if len(versions) != 3 {
		t.Fatalf("not every version: %v", versions)
	}
}

func TestDamagedTransactionsAreErrors(t *testing.T) {
	for _, raw := range sampleTransactions(t)[:12] {
		for end := range len(raw) {
			if decoded, err := DecodeTransaction(raw[:end]); err == nil {
				t.Fatalf("%d of %d bytes are a transaction: %+v", end, len(raw), decoded)
			}
			// It may return anything here, but it has to return.
			(&ShredsTransaction{Raw: raw[:end]}).Signature()
		}
		if _, err := DecodeTransaction(append(bytes.Clone(raw), 0)); err == nil {
			t.Fatal("a byte after the end is no error")
		}
	}
	// One entry that says it has a transaction, without one, and then with something else.
	entry := make([]byte, 64)
	entry[0], entry[48] = 1, 1
	for _, batch := range [][]byte{nil, bytes.Repeat([]byte{0xff}, 8), entry[:20], entry[:56], entry} {
		if err := decodeEntries(batch, func(uint32, uint16, []byte, *Transaction) {}); err == nil {
			t.Fatalf("%x is no error", batch)
		}
	}
	// A block marker of Alpenglow: no entries, and then the marker.
	if err := decodeEntries(append(make([]byte, 8), 1, 2, 3), nil); err != nil {
		t.Fatal(err)
	}
}
