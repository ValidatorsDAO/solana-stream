#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# Copies the starters of client/ to temp-release/, where `slv bot init` takes them from. Change
# a starter in client/ and run this. With --check it copies nothing and fails if something differs.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

# A starter in temp-release/ stands alone and installs the published SDK, so these are its own.
# The benchmark of the handlers is only for work on this repository.
own='(^|/)(Cargo\.toml|package\.json|pnpm-workspace\.yaml|README\.md|handlers\.bench\.ts)$'

# Starters whose code in client/ needs an SDK that is not published yet. The release takes them out.
waiting=()

files() { git ls-files --cached --others --exclude-standard -- "$1" | sed "s|^$1/||" | grep -vE "$own" || true; }

status=0
for starter in geyser-rs geyser-ts shreds-rs shreds-ts shreds-udp-rs; do
  if [[ " ${waiting[*]-} " == *" $starter "* ]]; then
    echo "$starter waits for a release of the SDK"
    continue
  fi
  from=client/$starter to=temp-release/$starter
  while IFS= read -r file; do
    if [[ -f $from/$file ]] && cmp -s "$from/$file" "$to/$file"; then
      continue
    fi
    if [[ ${1-} == --check ]]; then
      echo "$to/$file is not the file of $from. Run scripts/sync-starters.sh" >&2
      status=1
    elif [[ -f $from/$file ]]; then
      mkdir -p "$(dirname "$to/$file")"
      cp "$from/$file" "$to/$file"
    else
      rm -f "$to/$file"
    fi
  done < <({ files "$from"; files "$to"; } | sort -u)
done
exit "$status"
