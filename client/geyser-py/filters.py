"""What the server sends to you. Everything else stays on the server."""

from solana_stream_sdk import SubscribeRequest, geyser

PUMP_FUN = "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P"


def subscribe_request() -> SubscribeRequest:
    return SubscribeRequest(
        # The name in front of a filter is yours. An update says which filters it matched.
        transactions={
            "pump_fun": geyser.SubscribeRequestFilterTransactions(
                vote=False, failed=False, account_include=[PUMP_FUN]
            ),
        },
        # accounts={
        #     "my_accounts": geyser.SubscribeRequestFilterAccounts(account=["..."]),
        # },
        # PROCESSED is the fastest, and a few of its updates are later undone. CONFIRMED comes
        # a little later, and is what most applications want before they act on money.
        commitment=geyser.PROCESSED,
    )
