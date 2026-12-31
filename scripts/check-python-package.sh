#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# Builds the Python package and uses it the way a user gets it: from the wheel, in an empty
# environment, without the source next to it.
#
#   scripts/check-python-package.sh [folder for the sdist and the wheel]
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

python="${PYTHON:-python3}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
dist="${1:-$work/dist}"

"$python" -m venv "$work/build"
"$work/build/bin/pip" install --quiet 'build>=1.2,<2' 'twine>=6,<8'
# The wheel is made from the sdist, so this shows too that nothing is missing in it.
"$work/build/bin/python" -m build --outdir "$dist" package/python
"$work/build/bin/twine" check --strict "$dist"/*

"$python" -m venv "$work/user"
"$work/user/bin/pip" install --quiet "$dist"/*.whl
cd "$work"
user/bin/python - <<'PYTHON'
import asyncio
from importlib.metadata import version
from importlib.resources import files

import solana_stream_sdk as sdk

assert "site-packages" in sdk.__file__, sdk.__file__
assert files(sdk).joinpath("py.typed").is_file()

request = sdk.SubscribeRequest(slots={"slots": sdk.geyser.SubscribeRequestFilterSlots()})


async def main() -> None:
    # Nobody listens there. One try, and the stream says so.
    async with sdk.subscribe_geyser("http://127.0.0.1:9", request, max_retries=1) as stream:
        try:
            async for event in stream:
                assert isinstance(event, sdk.Disconnected), event
        except sdk.GeyserError as error:
            print("solana-stream-sdk", version("solana-stream-sdk"), "works:", error.code.name)
            return
    raise AssertionError("the stream ended without an error")


asyncio.run(main())
PYTHON
