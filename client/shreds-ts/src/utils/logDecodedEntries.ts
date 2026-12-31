import { bs58, type DecodedEntry } from '@validators-dao/solana-stream-sdk/shreds'

export function logDecodedEntries(entries: DecodedEntry[]) {
  entries.forEach(({ hash, numHashes, transactions }, entryIdx) => {
    console.log(`\n✅ Entry #${entryIdx + 1}`)
    console.log(`  - Hash: ${bs58.encode(hash)}`)
    console.log(`  - Num Hashes: ${numHashes}`)

    transactions.forEach(({ signatures, message }, txIdx) => {
      const { version, accountKeys, instructions, config } = message
      console.log(`\n📄 Transaction #${txIdx + 1}`)
      console.log(
        '  - Signatures:',
        signatures.map((signature) => bs58.encode(signature)),
      )
      console.log(`  - Version: ${version}`)
      if (config) console.log('  - Transaction config:', config)

      console.log('  🔑 Account Keys:')
      accountKeys.forEach((key, idx) => {
        console.log(`    [${idx}] ${bs58.encode(key)}`)
      })

      console.log('  ⚙️ Instructions:')
      instructions.forEach(({ programIdIndex, accounts, data }, idx) => {
        console.log(`    [${idx}]`)
        console.log(
          `      - Program: ${bs58.encode(accountKeys[programIdIndex])}`,
        )
        console.log(`      - Accounts: ${accounts.join(', ')}`)
        console.log(`      - Data: ${bs58.encode(data)}`)
      })

      console.log(
        `  📌 Recent Blockhash: ${bs58.encode(message.recentBlockhash)}`,
      )
    })
  })
}
