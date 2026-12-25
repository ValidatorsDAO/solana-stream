#!/usr/bin/env bash
# Run in the standalone addon's package directory on the native build host.
set -euo pipefail

case "${1:-}" in
  resolve)
    receipt="${2:?receipt directory required}"
    profile="${3:?Cargo profile required}"
    mkdir -p "$receipt"
    target="$(rustc -vV | sed -n 's/^host: //p')"
    test -n "$target"
    # Resolve before compiling. The portable builds target the same host triple.
    cargo tree --locked --target "$target" --edges normal,build --format '{p} [{f}]' > "$receipt/cargo-tree.txt"
    cp Cargo.lock "$receipt/Cargo.lock"
    {
      node -p 'const p = require("./package.json"); p.name + "@" + p.version'
      echo "commit=$(git rev-parse HEAD)"
      echo "target=$target"
      echo "profile=$profile"
      cargo --version
      rustc -vV
    } > "$receipt/build.txt"
    ;;
  bind)
    receipt="${2:?receipt directory required}"
    binary="${3:?tested native binary required}"
    # A build that changed dependency resolution cannot use the captured tree.
    cmp "$receipt/Cargo.lock" Cargo.lock
    (
      cd "$(dirname "$binary")"
      shasum -a 256 "$(basename "$binary")"
    ) > "$receipt/binary.sha256"
    ;;
  *)
    echo 'Usage: native-build-receipt.sh resolve RECEIPT PROFILE | bind RECEIPT TESTED_BINARY' >&2
    exit 2
    ;;
esac
