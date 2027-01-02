"""Reads SHREDS_ENDPOINT and X_TOKEN from the environment, or from the file .env."""

import logging
import os
from urllib.parse import urlsplit

from dotenv import load_dotenv


def load() -> tuple[str, str | None]:
    load_dotenv()
    endpoint = os.environ.get("SHREDS_ENDPOINT", "").strip()
    token = os.environ.get("X_TOKEN", "").strip()
    if not endpoint:
        raise ValueError("SHREDS_ENDPOINT is not set: copy .env.example to .env and fill it in")
    url = urlsplit(endpoint)
    if token and url.scheme == "http" and url.hostname not in ("localhost", "127.0.0.1", "::1"):
        logging.warning(
            "X_TOKEN is sent unencrypted: use a quic:// or https:// endpoint, or leave X_TOKEN "
            "out if your provider knows you by your IP address"
        )
    return endpoint, token or None
