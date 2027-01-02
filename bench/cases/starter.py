"""Runs a starter, in any language, against the cases of this folder.

    cargo build -p stream-cases
    python bench/cases/starter.py client/geyser-go/geyser-go
    python bench/cases/starter.py python client/geyser-py/main.py
    python bench/cases/starter.py --shreds client/shreds-go/shreds-go
    python bench/cases/starter.py --shreds python client/shreds-py/main.py

It starts the command with GEYSER_ENDPOINT and SHREDS_ENDPOINT set and reads what it prints. The
starter has to print the signature of each transaction, once, and a line with "may be missing" when
that is so. The cases run at the same time. The one with the silence takes half a minute.
"""

import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import threading
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

CASES = Path(__file__).parent
TARGET = CASES.parents[1] / "target"
ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"
SIGNATURE = re.compile(f"[{ALPHABET}]{{80,88}}")
SECONDS = 60


def server_path() -> str:
    paths = [
        os.environ.get("STREAM_CASES"),
        TARGET / "release/stream-cases",
        TARGET / "debug/stream-cases",
    ]
    for path in filter(None, paths):
        if os.path.exists(path):
            return str(path)
    sys.exit("build the server first: cargo build -p stream-cases")


def slot_and_index(signature: str) -> tuple[int, int]:
    number = 0
    for char in signature:
        number = number * 58 + ALPHABET.index(char)
    data = number.to_bytes(64)
    return int.from_bytes(data[:8], "little"), data[8]


@contextmanager
def running(command: list, **options) -> Iterator[subprocess.Popen]:
    with subprocess.Popen(command, stdout=subprocess.PIPE, text=True, **options) as process:
        try:
            yield process
        finally:
            process.kill()


def address(cases: subprocess.Popen) -> dict[str, str]:
    endpoint = "http://" + json.loads(cases.stdout.readline())["listening"]
    return {
        **os.environ,
        "GEYSER_ENDPOINT": endpoint,
        "SHREDS_ENDPOINT": endpoint,
        "X_TOKEN": "",
    }


def play(server: str, command: list[str], file: Path) -> str | None:
    """What is wrong, or None."""
    case = json.loads(file.read_text())
    result = case["result"]
    wanted = {
        (slot, index)
        for first, last in result["slots"]
        for slot in range(first, last + 1)
        for index in range(3 if case["service"] == "geyser" else 1)
    }
    seen: set[tuple[int, int]] = set()
    missed = False
    lines: list[str] = []
    with (
        tempfile.TemporaryDirectory() as folder,
        running([server, file]) as cases,
        running(command, cwd=folder, stderr=subprocess.STDOUT, env=address(cases)) as starter,
    ):
        timer = threading.Timer(SECONDS, starter.kill)
        timer.start()
        try:
            for line in starter.stdout:
                lines = [*lines[-9:], line]
                missed = missed or "may be missing" in line
                if match := SIGNATURE.search(line):
                    transaction = slot_and_index(match[0])
                    if transaction in seen:
                        return f"transaction {transaction} was handled twice"
                    seen.add(transaction)
                if wanted <= seen:
                    break
            else:
                return f"{len(wanted - seen)} transactions are missing after:\n{''.join(lines)}"
            if missed != result["missed"]:
                return f"it said that some may be missing: {missed}, and not {result['missed']}"
            starter.send_signal(signal.SIGINT)
            try:
                starter.communicate(timeout=10)
            except subprocess.TimeoutExpired:
                return "it still runs 10 seconds after Ctrl+C"
            return None if starter.returncode == 0 else f"exit status {starter.returncode}"
        finally:
            timer.cancel()


def main() -> None:
    server = server_path()
    # The starter runs in an empty folder, so the paths have to hold from there.
    shreds = sys.argv[1:2] == ["--shreds"]
    arguments = sys.argv[2:] if shreds else sys.argv[1:]
    command = [os.path.abspath(part) if os.path.isfile(part) else part for part in arguments]
    if not command:
        sys.exit(__doc__)
    # The long list of addresses is for the SDK. A starter has a filter of its own.
    files = [
        file
        for file in sorted(CASES.glob("shreds-*.json" if shreds else "geyser-*.json"))
        if "addresses" not in json.loads(file.read_text())
    ]
    with ThreadPoolExecutor(len(files)) as pool:
        problems = list(pool.map(lambda file: play(server, command, file), files))
    for file, problem in zip(files, problems, strict=True):
        print(f"{file.stem}: {problem or 'ok'}")
    sys.exit(any(problems))


if __name__ == "__main__":
    main()
