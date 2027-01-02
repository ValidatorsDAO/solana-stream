"""What the server sends to you. Everything else stays on the server."""

from solana_stream_sdk import shreds_for, shredstream

PUMP_FUN = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"


def subscribe_request() -> shredstream.SubscribeEntriesRequest:
    """The transactions that name one of these addresses."""
    return shreds_for([PUMP_FUN])
