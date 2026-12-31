#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# Every tracked .rs, .ts, .js, .mjs, .cjs, .py or .go source file that was not generated stays
# within:
#   - 320 lines
#   - 12,000 bytes
#   - 240 characters per line
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

status=0
checked=0
while IFS= read -r -d '' file; do
  lines=$(wc -l < "$file")
  bytes=$(wc -c < "$file")
  max_len=$(awk 'length > m { m = length } END { print m + 0 }' "$file")
  checked=$((checked + 1))
  if ((lines > 320)); then
    echo "$file has $lines lines, more than 320" >&2
    status=1
  fi
  if ((bytes > 12000)); then
    echo "$file has $bytes bytes, more than 12000" >&2
    status=1
  fi
  if ((max_len > 240)); then
    echo "$file has a line of $max_len chars, more than 240" >&2
    status=1
  fi
done < <(git ls-files -z -- '*.rs' '*.ts' '*.js' '*.mjs' '*.cjs' '*.py' '*.go' ':!*_pb2.py' ':!*.pb.go')

((checked > 0)) || { echo "no file was checked" >&2; exit 2; }
echo "checked $checked files"
exit "$status"
