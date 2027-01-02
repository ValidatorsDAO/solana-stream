ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
PAIRS = [first + second for first in ALPHABET for second in ALPHABET]


def base58(data: bytes) -> str:
    """Bytes the way Solana shows them.

    Addresses and signatures arrive as bytes, and an explorer or an RPC call wants this text.
    """
    number = int.from_bytes(data, "big")
    digits = ""
    while number:
        number, pair = divmod(number, len(PAIRS))
        digits = PAIRS[pair] + digits
    # The highest pair can begin with a zero that is not in data.
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + digits.lstrip("1")
