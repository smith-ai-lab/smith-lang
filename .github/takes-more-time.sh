#!/bin/sh
# Says whether the description of a pull request says that the change is meant
# to take more time: whether it has a line that starts `Takes more time.` and
# goes on with the reason. `slow-tests.sh` passes a slow test then, and the
# `times` workflow marks the merge, as `check-times.sh` says.
# Usage: takes-more-time.sh <file holding the description>
set -eu

[ -f "$1" ] && tr -d '\r' < "$1" | grep -Eq '^Takes more time\. +[^ ]'
