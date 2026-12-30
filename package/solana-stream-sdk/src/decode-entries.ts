/** An instruction. Its indexes point into the account keys of the message. */
export interface DecodedInstruction {
  programIdIndex: number
  /**
   * In a `0` message, an index past the end of `accountKeys` points into the addresses that
   * the lookup tables load: all writable ones in table order, then all read-only ones.
   */
  accounts: number[]
  data: Uint8Array
}

export interface DecodedAddressTableLookup {
  accountKey: Uint8Array
  writableIndexes: number[]
  readonlyIndexes: number[]
}

/** What a v1 transaction asks for. A setting it leaves out is null. */
export interface DecodedTransactionConfig {
  /** Lamports. */
  priorityFee: bigint | null
  computeUnitLimit: number | null
  loadedAccountsDataSizeLimit: number | null
  heapSize: number | null
}

export interface DecodedMessage {
  version: 'legacy' | 0 | 1
  header: {
    numRequiredSignatures: number
    numReadonlySignedAccounts: number
    numReadonlyUnsignedAccounts: number
  }
  /** 32 bytes each; `bs58.encode(key)` gives the address. */
  accountKeys: Uint8Array[]
  /** The recent blockhash, or the durable nonce. */
  recentBlockhash: Uint8Array
  instructions: DecodedInstruction[]
  /** Empty unless `version` is 0. */
  addressTableLookups: DecodedAddressTableLookup[]
  /** Null unless `version` is 1. */
  config: DecodedTransactionConfig | null
}

export interface DecodedTransaction {
  /** 64 bytes each; `bs58.encode(signatures[0])` is the transaction's signature. */
  signatures: Uint8Array[]
  message: DecodedMessage
}

export interface DecodedEntry {
  numHashes: number
  hash: Uint8Array
  transactions: DecodedTransaction[]
}

/** Reads the wire format of the ledger. Throws at the end of the data. */
class Reader {
  private at = 0
  private readonly data: Uint8Array
  private readonly view: DataView

  constructor(data: Uint8Array) {
    this.data = data
    this.view = new DataView(data.buffer, data.byteOffset, data.length)
  }

  /** Moves past the next `length` bytes and returns where they start. */
  skip(length: number): number {
    const start = this.at
    if (length > this.data.length - start) {
      throw new Error(`Not a batch of entries: cut off at byte ${start}`)
    }
    this.at += length
    return start
  }

  peek(): number {
    const start = this.skip(1)
    this.at = start
    return this.data[start]
  }

  done(): boolean {
    return this.at === this.data.length
  }

  u8(): number {
    return this.data[this.skip(1)]
  }

  u8At(offset: number): number {
    return this.data[offset]
  }

  u16At(offset: number): number {
    return this.view.getUint16(offset, true)
  }

  u16(): number {
    return this.view.getUint16(this.skip(2), true)
  }

  u32(): number {
    return this.view.getUint32(this.skip(4), true)
  }

  u64(): bigint {
    return this.view.getBigUint64(this.skip(8), true)
  }

  /** A copy, so that the caller can reuse the data. */
  bytes(length: number): Uint8Array {
    const start = this.skip(length)
    return this.data.slice(start, start + length)
  }

  numbers(length: number): number[] {
    const start = this.skip(length)
    const list = new Array<number>(length)
    for (let i = 0; i < length; i++) list[i] = this.data[start + i]
    return list
  }

  /** The length of a list inside a message: 7 bits in each byte, in 1 to 3 bytes. */
  length(): number {
    let length = 0
    for (let shift = 0; shift < 21; shift += 7) {
      const byte = this.u8()
      length += (byte & 0x7f) << shift
      if (byte < 0x80) {
        // Only the shortest way to write a length is valid.
        if (length > 0xffff || (byte === 0 && shift > 0)) break
        return length
      }
    }
    throw new Error(`Not a batch of entries: no length before byte ${this.at}`)
  }

  list<T>(length: number, item: () => T): T[] {
    if (length < 0 || !Number.isSafeInteger(length) || length > this.data.length - this.at) {
      throw new Error(`Not a batch of entries: invalid length ${length} at byte ${this.at}`)
    }
    const list = new Array<T>(length)
    for (let i = 0; i < length; i++) list[i] = item()
    return list
  }
}

const KEY = 32
const SIGNATURE = 64

/** Set in the first byte of a message that has a version. The other bits are its number. */
const VERSION_BIT = 0x80

/** A v1 transaction starts with its message, any other with the number of its signatures. */
const V1 = VERSION_BIT | 1

/** The settings a v1 transaction has, as bits. The fee takes two, which are equal. */
const FEE = 0b11
const COMPUTE_UNITS = 0b100
const LOADED_DATA = 0b1000
const HEAP = 0b10000
const SETTINGS = FEE | COMPUTE_UNITS | LOADED_DATA | HEAP

const readHeader = (reader: Reader): DecodedMessage['header'] => ({
  numRequiredSignatures: reader.u8(),
  numReadonlySignedAccounts: reader.u8(),
  numReadonlyUnsignedAccounts: reader.u8(),
})

const readV1 = (reader: Reader): DecodedTransaction => {
  reader.u8()
  const header = readHeader(reader)
  const settings = reader.u32()
  const fee = settings & FEE
  if ((settings & ~SETTINGS) !== 0 || (fee !== 0 && fee !== FEE)) {
    throw new Error(`Unknown transaction settings ${settings.toString(2)}`)
  }
  const recentBlockhash = reader.bytes(KEY)
  const instructionCount = reader.u8()
  const accountKeys = reader.list(reader.u8(), () => reader.bytes(KEY))
  const config = {
    priorityFee: fee ? reader.u64() : null,
    computeUnitLimit: settings & COMPUTE_UNITS ? reader.u32() : null,
    loadedAccountsDataSizeLimit: settings & LOADED_DATA ? reader.u32() : null,
    heapSize: settings & HEAP ? reader.u32() : null,
  }
  // The fixed 4-byte part of every instruction is contiguous in the buffer,
  // so read each header straight from its offset with zero scratch allocations.
  const headersStart = reader.skip(instructionCount * 4)
  const instructions = new Array<DecodedInstruction>(instructionCount)
  for (let i = 0; i < instructionCount; i++) {
    const at = headersStart + i * 4
    instructions[i] = {
      programIdIndex: reader.u8At(at),
      accounts: reader.numbers(reader.u8At(at + 1)),
      data: reader.bytes(reader.u16At(at + 2)),
    }
  }
  return {
    signatures: reader.list(header.numRequiredSignatures, () =>
      reader.bytes(SIGNATURE),
    ),
    message: {
      version: 1,
      header,
      accountKeys,
      recentBlockhash,
      instructions,
      addressTableLookups: [],
      config,
    },
  }
}

const readTransaction = (reader: Reader): DecodedTransaction => {
  const first = reader.peek()
  if (first === V1) return readV1(reader)
  // This bit makes it a version, so a number of signatures cannot have it.
  if (first & VERSION_BIT) {
    throw new Error(`Unknown transaction version ${first - VERSION_BIT}`)
  }
  const signatures = reader.list(reader.length(), () => reader.bytes(SIGNATURE))
  const versioned = (reader.peek() & VERSION_BIT) !== 0
  if (versioned) {
    const version = reader.u8() - VERSION_BIT
    if (version !== 0) {
      throw new Error(`Unknown transaction message version ${version}`)
    }
  }
  return {
    signatures,
    message: {
      version: versioned ? 0 : 'legacy',
      header: readHeader(reader),
      accountKeys: reader.list(reader.length(), () => reader.bytes(KEY)),
      recentBlockhash: reader.bytes(KEY),
      instructions: reader.list(reader.length(), () => ({
        programIdIndex: reader.u8(),
        accounts: reader.numbers(reader.length()),
        data: reader.bytes(reader.length()),
      })),
      addressTableLookups: versioned
        ? reader.list(reader.length(), () => ({
            accountKey: reader.bytes(KEY),
            writableIndexes: reader.numbers(reader.length()),
            readonlyIndexes: reader.numbers(reader.length()),
          }))
        : [],
      config: null,
    },
  }
}

/**
 * Decodes the `entries` bytes of a Shreds update.
 *
 * Every message version comes back in the same shape, and `programIdIndex` and `accounts`
 * index `accountKeys` directly. An Alpenglow block marker comes back as an empty list:
 * `classifyBlockMarker` tells one from an empty batch. Throws when `data` is neither.
 */
export const decodeEntries = (data: Uint8Array): DecodedEntry[] => {
  if (!ArrayBuffer.isView(data)) {
    throw new TypeError('decodeEntries takes a Uint8Array')
  }
  // Not the Buffer that `data` can be: its `slice` does not copy.
  const reader = new Reader(
    new Uint8Array(data.buffer, data.byteOffset, data.byteLength),
  )
  return reader.list(Number(reader.u64()), () => ({
    numHashes: Number(reader.u64()),
    hash: reader.bytes(KEY),
    transactions: reader.list(Number(reader.u64()), () =>
      readTransaction(reader),
    ),
  }))
}

/**
 * Decodes a single raw Solana transaction (`Legacy`, `V0`, or SIMD-0385 `V1`),
 * such as `rawTx` delivered by `subscribeShredsQuic`.
 */
export const decodeTransaction = (data: Uint8Array): DecodedTransaction => {
  if (!ArrayBuffer.isView(data)) {
    throw new TypeError('decodeTransaction takes a Uint8Array')
  }
  const reader = new Reader(
    new Uint8Array(data.buffer, data.byteOffset, data.byteLength),
  )
  const tx = readTransaction(reader)
  if (!reader.done()) {
    throw new Error('Trailing bytes after serialized transaction')
  }
  return tx
}
