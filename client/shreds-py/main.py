"""Prints the transactions of a program as the leader sends them out.

Put your own logic into the functions that start with on_. What arrives is chosen in filters.py.
"""

import asyncio
import logging
import sys

from solana_stream_sdk import (
    Disconnected,
    ShredsStream,
    ShredsTransaction,
    StreamError,
    UpdatesLost,
    base58,
    subscribe_shreds,
)

import settings
from filters import subscribe_request


async def on_transaction(transaction: ShredsTransaction) -> None:
    """Called for each transaction, before it ran. It may still fail."""
    try:
        decoded = transaction.decode()
    except ValueError as error:
        logging.warning("slot %d: a transaction cannot be read: %s", transaction.slot, error)
        return
    # TODO: Your logic. decoded has the accounts and the instructions.
    logging.info(
        "slot %d: %s, %d instructions",
        transaction.slot,
        base58(transaction.signature),
        len(decoded.instructions),
    )


async def on_transactions_lost() -> None:
    """Called when transactions may be missing, after a cut for example. No one resends them."""
    # TODO: If you need all of them, get the missing ones over RPC or Geyser here.
    logging.warning("transactions may be missing")


async def run(stream: ShredsStream) -> None:
    async with stream:
        async for event in stream:
            match event:
                case ShredsTransaction():
                    await on_transaction(event)
                case Disconnected(error=error):
                    # The stream connects again by itself.
                    logging.warning("connecting again: %s", error)
                case UpdatesLost():
                    await on_transactions_lost()


def main() -> None:
    logging.basicConfig(level=logging.INFO, format="%(asctime)s %(message)s")
    logging.getLogger("quic").setLevel(logging.WARNING)
    try:
        endpoint, token = settings.load()
        stream = subscribe_shreds(endpoint, subscribe_request(), x_token=token)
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
