"""Prints the transactions of a program as they happen.

Put your own logic into the functions that start with on_. What arrives is chosen in filters.py.
"""

import asyncio
import logging
import sys

from solana_stream_sdk import (
    Disconnected,
    GeyserStream,
    StreamError,
    SubscribeUpdate,
    UpdatesLost,
    base58,
    geyser,
    subscribe_geyser,
)

import settings
from filters import subscribe_request
from seen import Seen


async def on_transaction(update: geyser.SubscribeUpdateTransaction) -> None:
    """Called once for each transaction, also when the server sends it again."""
    # TODO: Your logic. update.transaction.meta has the balances, the logs and the fee.
    logging.info("slot %d: %s", update.slot, base58(update.transaction.signature))


async def on_account(update: geyser.SubscribeUpdateAccount) -> None:
    """Called for each new version of an account. The same one can come again.

    To keep the newest, compare the slot, and then write_version.
    """
    # TODO: Your logic. update.account.data has the bytes of the account.
    account = update.account
    logging.info(
        "slot %d: %s has %d lamports", update.slot, base58(account.pubkey), account.lamports
    )


async def on_updates_lost() -> None:
    """Called when updates may be missing, after a long cut for example. No one resends them."""
    # TODO: If you keep a state, load it again here, over RPC for example.
    logging.warning("updates may be missing")


async def run(stream: GeyserStream) -> None:
    seen = Seen()
    async with stream:
        async for event in stream:
            match event:
                case SubscribeUpdate(transaction=update) if event.HasField("transaction"):
                    if seen.add(update.slot, update.transaction.signature):
                        await on_transaction(update)
                case SubscribeUpdate(account=update) if event.HasField("account"):
                    await on_account(update)
                case Disconnected(error=error):
                    # The stream connects again by itself.
                    logging.warning("connecting again: %s", error)
                case UpdatesLost():
                    await on_updates_lost()


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
    try:
        endpoint, token = settings.load()
        stream = subscribe_geyser(endpoint, subscribe_request(), x_token=token)
    except ValueError as error:
        sys.exit(f"error: {error}")
    try:
        asyncio.run(run(stream))
    except KeyboardInterrupt:
        pass
    except StreamError as error:
        # The server refuses, so connecting again would not help.
        sys.exit(f"error: {error}")


if __name__ == "__main__":
    main()
