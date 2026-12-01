#!/bin/sh
# Keeps only the newest incremental session for each crate under a Cargo
# target directory, so a cached target/ does not grow with every commit.
# Usage: prune-incremental.sh <target-dir>
set -eu

if [ "$#" -ne 1 ]; then
  echo "usage: prune-incremental.sh <target-dir>" >&2
  exit 2
fi

inc="$1/debug/incremental"
[ -d "$inc" ] || exit 0

for crate in "$inc"/*; do
  [ -d "$crate" ] || continue
  newest=$(ls -1td "$crate"/s-*/ 2>/dev/null | head -n 1 | sed 's:/$::' || true)
  [ -n "$newest" ] || continue
  # Each session directory `s-<ts>-<id>-<hash>` has a sibling lock `s-<ts>-<id>.lock`.
  keep_prefix=$(basename "$newest" | sed 's/-[^-]*$//')
  for entry in "$crate"/s-*; do
    [ -e "$entry" ] || continue
    base=$(basename "$entry")
    case "$base" in
      "$keep_prefix"-*|"$keep_prefix".lock) continue ;;
    esac
    rm -rf "$entry"
  done
done
