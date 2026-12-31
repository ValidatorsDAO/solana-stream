package solanastream

import "slices"

const base58Alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

// Base58 writes bytes the way Solana shows them. Addresses and signatures arrive as bytes, and
// an explorer or an RPC call wants this text.
func Base58(data []byte) string {
	zeros := 0
	for zeros < len(data) && data[zeros] == 0 {
		zeros++
	}
	var digits []byte // Lowest first.
	for _, value := range data[zeros:] {
		carry := int(value)
		for i, digit := range digits {
			carry += int(digit) << 8
			digits[i] = byte(carry % 58)
			carry /= 58
		}
		for ; carry > 0; carry /= 58 {
			digits = append(digits, byte(carry%58))
		}
	}
	digits = append(digits, make([]byte, zeros)...)
	slices.Reverse(digits)
	for i, digit := range digits {
		digits[i] = base58Alphabet[digit]
	}
	return string(digits)
}
