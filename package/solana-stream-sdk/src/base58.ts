import library from 'bs58'

const ALPHABET = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz'
const PAIRS = [...ALPHABET].flatMap((first) =>
  [...ALPHABET].map((second) => first + second),
)

/** Four digits. With three more bytes below it, a group is still an exact number. */
const GROUP = 58 ** 4

function encode(data: Uint8Array | number[]): string {
  if (!(data instanceof Uint8Array)) return library.encode(data)
  let zeros = 0
  while (data[zeros] === 0) zeros++
  const groups: number[] = [] // Lowest first.
  // Only the first step takes fewer than three bytes.
  for (
    let at = zeros, end = at + ((data.length - at) % 3 || 3);
    at < data.length;
    end += 3
  ) {
    let carry = 0
    for (; at < end; at++) carry = carry * 256 + data[at]
    for (let i = 0; i < groups.length; i++) {
      carry += groups[i] * 2 ** 24
      const rest = Math.floor(carry / GROUP)
      groups[i] = carry - rest * GROUP
      carry = rest
    }
    for (; carry > 0; carry = Math.floor(carry / GROUP))
      groups.push(carry % GROUP)
  }
  let text = ''
  for (const group of groups) {
    text =
      PAIRS[Math.floor(group / PAIRS.length)] +
      PAIRS[group % PAIRS.length] +
      text
  }
  // The highest group can begin with zeros that are not in data.
  let start = 0
  while (text[start] === ALPHABET[0]) start++
  return ALPHABET[0].repeat(zeros) + text.slice(start)
}

/** The package `bs58` with a faster `encode`. An address or a signature gives the same text. */
export const bs58: typeof library = { ...library, encode }
