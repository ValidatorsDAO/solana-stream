package solanastream

const base58Alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"

// base58Group is 58^5, the largest power of 58 that fits in 32 bits.
const base58Group = 58 * 58 * 58 * 58 * 58

// Base58 writes bytes the way Solana shows them. Addresses and signatures arrive as bytes, and
// an explorer or an RPC call wants this text.
func Base58(data []byte) string {
	zeros := 0
	for zeros < len(data) && data[zeros] == 0 {
		zeros++
	}
	groups := make([]uint32, 0, 18) // Five digits each, lowest first. A signature has 18.
	for rest := data[zeros:]; len(rest) > 0; {
		size := (len(rest)-1)%4 + 1 // Only the first step takes fewer than four bytes.
		var carry uint64
		for _, value := range rest[:size] {
			carry = carry<<8 | uint64(value)
		}
		rest = rest[size:]
		for i, group := range groups {
			carry += uint64(group) << 32
			groups[i] = uint32(carry % base58Group)
			carry /= base58Group
		}
		for ; carry > 0; carry /= base58Group {
			groups = append(groups, uint32(carry%base58Group))
		}
	}
	text := make([]byte, zeros+5*len(groups))
	start := len(text)
	for _, group := range groups {
		for range 5 {
			start--
			text[start] = base58Alphabet[group%58]
			group /= 58
		}
	}
	// The highest group can begin with zeros that are not in data.
	for start < len(text) && text[start] == '1' {
		start++
	}
	for range zeros {
		start--
		text[start] = '1'
	}
	return string(text[start:])
}
