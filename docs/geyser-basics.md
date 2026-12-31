# Geyser basics

For developers who know Python, Go or TypeScript and are new to Solana. It has what you need to read a stream, and no more.

**Geyser** is how a Solana validator hands out what it sees, while it sees it. A server with the Yellowstone plugin offers that as a gRPC stream: you send filters, and it sends every match until you stop. You do not poll, and you do not run a validator. You need the address of such a server, from [ERPC](https://dashboard.erpc.global/en) or another provider.

## Words

| Word | What it is |
| --- | --- |
| **Transaction** | One change to the ledger. It happens as a whole or not at all, and has a **signature** that names it, like a primary key |
| **Account** | A record with an address, a balance and some bytes of data. Wallets, tokens and programs are accounts |
| **Program** | Code on the chain. A transaction calls programs, and "follow a program" means all transactions that name it |
| **Slot** | A fraction of a second in which one validator makes a block. Slots are numbered, so they are the clock of the chain |
| **Lamport** | The smallest unit of SOL. 1 SOL is 1,000,000,000 lamports. Tokens have a smallest unit too. Calculate with whole numbers |
| **Vote** | A transaction with which validators agree. Most applications leave them out |

Addresses and signatures are bytes in the stream. Explorers show them in Base58, and each SDK has a function for that.

## Commitment: how sure is it?

| Level | What it means | Use it for |
| --- | --- | --- |
| `PROCESSED` | The validator has just run it. A small part is undone later | Prices, alerts, anything where being early counts |
| `CONFIRMED` | A large majority of the stake voted for it | Most applications |
| `FINALIZED` | It stays. This takes the longest | Payouts, bookkeeping |

You choose one in the request.

## What a stream does when the connection breaks

It will break: servers restart, and networks fail. The SDKs for Python and Go, `subscribe_with_reconnect` in Rust and `subscribeWithReconnect` in TypeScript connect again and ask for the slots since the last settled one. Three things remain for your program:

1. **An update can arrive twice.** The server sends whole slots again, also what you had. Make your handling safe for that: make the signature a unique key, for example.
2. **A slot can break off in the middle.** The stream says which ones (`Disconnected` with the partial banks). It matters if you add something up for each slot: drop those sums, because the slot comes again as a whole.
3. **Updates can be lost.** A server keeps slots for about a minute. After a longer cut the stream goes on with what is there and says that updates may be missing (`UpdatesLost` in Python and Go, and in the starters of TypeScript and Rust). If you keep a state, load it again then, over RPC.

If you only show or forward what arrives, the first one is all you need. The starters do it for you.

## Next

Pick your language in [Languages](languages.md). Each starter runs as it is.

[Back to README](../README.md)
