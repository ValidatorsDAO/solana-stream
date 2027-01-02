#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# Generates the message types of the Python and Go packages: Geyser from proto/yellowstone, and
# the subscription of Shreds from the proto file of the Rust SDK.
#
#   scripts/generate-messages.sh [--check]
#
# It needs Python with `pip install grpcio-tools==1.74.0`, which brings protoc 31.1, and Go.
# PYTHON names another interpreter. protoc 31.1 makes Python code that runs with protobuf 6
# and 7. A newer protoc makes code that protobuf 6 refuses, and many packages still ask for 6.
#
# --check writes nothing. It fails when the files in git are not the ones of the proto files, or
# when these are not the ones of the crate in Cargo.lock (if cargo has it on this machine).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

python="${PYTHON:-python3}"
go_package=github.com/ValidatorsDAO/solana-stream/package/go
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

version="$("$python" -m grpc_tools.protoc --version)"
[ "$version" = 'libprotoc 31.1' ] || { echo "protoc 31.1 is needed, not $version" >&2; exit 2; }

GOBIN="$work/bin" go install google.golang.org/protobuf/cmd/protoc-gen-go@v1.36.12
GOBIN="$work/bin" go install google.golang.org/grpc/cmd/protoc-gen-go-grpc@v1.6.2

# Python imports a generated file by the path of its proto file, so they are put where the
# package has them, and the import between them follows.
mkdir -p "$work/in/solana_stream_sdk/proto" "$work/python" "$work/go"
sed 's|import public "solana-storage.proto"|import public "solana_stream_sdk/proto/solana_storage.proto"|' \
  proto/yellowstone/geyser.proto > "$work/in/solana_stream_sdk/proto/geyser.proto"
cp proto/yellowstone/solana-storage.proto "$work/in/solana_stream_sdk/proto/solana_storage.proto"

# Only what a subscriber needs. The rest is for those who send shreds, and its package `shared` has
# a name that an application can have too.
{
  printf 'syntax = "proto3";\n\npackage shredstream;\n\n'
  sed -n '/^service ShredstreamProxy /,$p' crate/solana-stream-sdk/protos/shredstream.proto
} > "$work/in/solana_stream_sdk/proto/shredstream.proto"

proto=solana_stream_sdk/proto
options=(
  "module=$go_package"
  "M$proto/geyser.proto=$go_package/geyser;geyser"
  "M$proto/solana_storage.proto=$go_package/geyser;geyser"
  "M$proto/shredstream.proto=$go_package/shredstream;shredstream"
)
"$python" -m grpc_tools.protoc -I "$work/in" \
  --python_out="$work/python" --pyi_out="$work/python" \
  --plugin="$work/bin/protoc-gen-go" --plugin="$work/bin/protoc-gen-go-grpc" \
  --go_out="$work/go" "${options[@]/#/--go_opt=}" \
  --go-grpc_out="$work/go" "${options[@]/#/--go-grpc_opt=}" \
  "$proto/geyser.proto" "$proto/solana_storage.proto" "$proto/shredstream.proto"

python_out=package/python/src/solana_stream_sdk/proto
if [ "${1:-}" != --check ]; then
  mkdir -p "$python_out"
  cp -R "$work/go/" package/go/
  cp "$work"/python/solana_stream_sdk/proto/* "$python_out/"
  exit
fi

status=0
for file in "$work"/go/*/*.go; do
  cmp "$file" "package/go/${file#"$work/go/"}" || status=1
done
for file in "$work"/python/solana_stream_sdk/proto/*; do
  cmp "$file" "$python_out/$(basename "$file")" || status=1
done
locked="$(grep -A1 'name = "yellowstone-grpc-proto"' Cargo.lock | sed -n 's/version = "\(.*\)"/\1/p')"
for crate in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"yellowstone-grpc-proto-$locked"/proto; do
  [ -d "$crate" ] || { echo "yellowstone-grpc-proto $locked is not here, so it was not compared"; continue; }
  diff -r --exclude=README.md "$crate" proto/yellowstone || status=1
done
[ "$status" = 0 ] || echo 'Run scripts/generate-messages.sh. If the crate has changed, copy its proto files first.' >&2
exit "$status"
