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

/** A message version travels as this bit plus its number; a legacy message has no version. */
const VERSION_BIT = 0x80

/**
 * The native decoder writes a compact array with its encoded length (1 to 3 bytes, as an
 * array) in front of the items. Items are numbers, objects, or keys and signatures of 32 and
 * 64 bytes, so the length cannot be mistaken for one.
 */
const items = (list: any[]): any[] =>
  Array.isArray(list[0]) && list[0].length <= 3 ? list.slice(1) : list

const bytes = (list: number[]): Uint8Array => Uint8Array.from(list)

const toMessage = (raw: any[]): DecodedMessage => {
  const versioned = typeof raw[0] === 'number'
  const message = versioned ? raw[1] : raw[0]
  const version = versioned ? raw[0] - VERSION_BIT : 'legacy'
  if (version !== 'legacy' && version !== 0 && version !== 1) {
    throw new Error(`Unknown transaction message version ${version}`)
  }
  const { header, config } = message
  return {
    version,
    header: {
      numRequiredSignatures: header.numRequiredSignatures,
      numReadonlySignedAccounts: header.numReadonlySignedAccounts,
      numReadonlyUnsignedAccounts: header.numReadonlyUnsignedAccounts,
    },
    accountKeys: items(message.accountKeys).map(bytes),
    recentBlockhash: bytes(
      message.recentBlockhash ?? message.lifetimeSpecifier,
    ),
    instructions: items(message.instructions).map((instruction) => ({
      programIdIndex: instruction.programIdIndex,
      accounts: items(instruction.accounts),
      data: bytes(items(instruction.data)),
    })),
    addressTableLookups: items(message.addressTableLookups ?? []).map(
      (lookup) => ({
        accountKey: bytes(lookup.accountKey),
        writableIndexes: items(lookup.writableIndexes),
        readonlyIndexes: items(lookup.readonlyIndexes),
      }),
    ),
    config: config
      ? {
          priorityFee:
            config.priorityFee === null ? null : BigInt(config.priorityFee),
          computeUnitLimit: config.computeUnitLimit,
          loadedAccountsDataSizeLimit: config.loadedAccountsDataSizeLimit,
          heapSize: config.heapSize,
        }
      : null,
  }
}

/** Turns what the native `decodeSolanaEntries` returns into {@link DecodedEntry} objects. */
export const toDecodedEntries = (raw: any[]): DecodedEntry[] =>
  raw.map((entry) => ({
    numHashes: entry.num_hashes,
    hash: bytes(entry.hash),
    transactions: entry.transactions.map((transaction: any) => ({
      signatures: items(transaction.signatures).map(bytes),
      message: toMessage(transaction.message),
    })),
  }))
