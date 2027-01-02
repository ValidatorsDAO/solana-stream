#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 ELSOUL LABO B.V.
# SPDX-License-Identifier: Apache-2.0
#
# Copies the starters of client/ to temp-release/, where `slv bot init` takes them from. Change
# a starter in client/ and run this. With --check it copies nothing and fails if something differs.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
cd "$root"

case ${1-} in
  '' | --check) ;;
  *)
    echo "usage: scripts/sync-starters.sh [--check]" >&2
    exit 2
    ;;
esac

# A starter in temp-release/ stands alone and installs the published SDK, so these are its own.
# The benchmark of the handlers is only for work on this repository.
own='(^|/)(Cargo\.toml|package\.json|pnpm-workspace\.yaml|README\.md|handlers\.bench\.ts)$'

# Starters whose code in client/ needs an SDK that is not published yet. Take a starter out when
# its temp-release/ moves to that SDK.
waiting=()

# The files of a directory that Git tracks, and with --others the new ones too.
files() {
  local directory=$1
  shift
  git -c core.quotePath=false ls-files --cached --exclude-standard "$@" -- "$directory" |
    sed "s|^$directory/||" | grep -vE "$own" || true
}

status=0
for starter in geyser-rs geyser-ts shreds-rs shreds-ts shreds-udp-rs; do
  if [[ " ${waiting[*]-} " == *" $starter "* ]]; then
    echo "$starter waits for a release of the SDK"
    continue
  fi
  from=client/$starter to=temp-release/$starter
  while IFS= read -r file; do
    if [[ -f $from/$file ]]; then
      cmp -s "$from/$file" "$to/$file" && continue
    elif [[ ! -f $to/$file ]]; then
      continue
    fi
    if [[ ${1-} == --check ]]; then
      echo "$to/$file is not the file of $from. Run scripts/sync-starters.sh" >&2
      status=1
    elif [[ -f $from/$file ]]; then
      mkdir -p "$(dirname "$to/$file")"
      cp "$from/$file" "$to/$file"
      echo "copied $to/$file"
    else
      rm "$to/$file"
      echo "removed $to/$file"
    fi
  done < <({ files "$from" --others; files "$to"; } | sort -u)
done
exit "$status"
