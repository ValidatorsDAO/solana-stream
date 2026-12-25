#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# No tracked .rs or .ts file has more than 400 lines. The files below had more when this
# check was made: they may get shorter, and leave the list when they have 400.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

allowed() {
  case "$1" in
    client/geyser-rs/src/runtime/runner.rs | temp-release/geyser-rs/src/runtime/runner.rs) echo 1097 ;;
    client/geyser-ts/src/lib/geyserRunner.ts | temp-release/geyser-ts/src/lib/geyserRunner.ts) echo 411 ;;
    client/geyser-ts/test/geyserRunner.test.ts | temp-release/geyser-ts/test/geyserRunner.test.ts) echo 623 ;;
    temp-release/trade-app/src/api.rs) echo 782 ;;
    temp-release/trade-app/src/engine.rs) echo 1540 ;;
    temp-release/trade-app/src/i18n.rs) echo 606 ;;
    temp-release/trade-app/src/runtime/runner.rs) echo 583 ;;
    *) echo 400 ;;
  esac
}

status=0
checked=0
while IFS= read -r -d '' file; do
  lines=$(wc -l < "$file")
  checked=$((checked + 1))
  if ((lines > $(allowed "$file"))); then
    echo "$file has $((lines)) lines, more than $(allowed "$file")" >&2
    status=1
  fi
done < <(git ls-files -z -- '*.rs' '*.ts')
((checked > 0)) || { echo "no file was checked" >&2; exit 2; }
echo "checked $checked files"
exit "$status"
