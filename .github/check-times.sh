#!/bin/sh
# Says which tests of a change became much slower than their own history on
# this kind of runner, and fails when a test is so in two runs.
# Usage: check-times.sh <history> <times> [<second times>]
# <history> is the file of one kind of runner on the `times` branch, a line
# `commit,date,test,milliseconds` for each test of each merge, oldest first,
# after its header, and a line `commit,date,,Takes more time.` for a merge
# whose pull request said it takes more time. <times> is what the harness
# writes with `--times=<file>`, a line `test,milliseconds` for each test that
# passed. A test is slow when its time is more than twice the 75th percentile
# (upper quartile) of its last 20 recorded times, and more than its median by
# more than 100 ms, and a test with fewer than 5 recorded times is never slow.
# For a stable test the 75th percentile equals the median; for a high-variance
# test it accounts for the test's own historical spread. A test's recorded times
# begin again where main accepted it slower: at a marked merge where it was slow
# against the times before, or, unmarked, at the first of two or more
# consecutive merges where it was each time slow against the times before
# them. One slow merge alone is noise, and begins nothing. Each median and 75th
# percentile is first scaled by how much slower than usual the whole first run
# is, when at least 50 tests show it, so a slow machine does not make every test
# slow. With no second file it prints the names of the slow tests, one on each
# line, which the caller runs again. With the file of that second run it prints,
# as Markdown, the tests that are slow in both, with both times and the median,
# and fails when there are any. A test that the second run did not run or that
# passed it is not slow.
set -eu

if [ "$#" -lt 2 ] || [ "$#" -gt 3 ]; then
  echo "usage: check-times.sh <history> <times> [<second times>]" >&2
  exit 2
fi

LAST=20
FEWEST=5
FLOOR=100
SPEED_FLOOR=20
SPEED_FEWEST=50

# With "speed", prints how much slower than usual the whole run $2 is: the
# median, over its tests with a median of at least $SPEED_FLOOR ms, of each
# test's time over its median, and never below 1, or 1 when fewer than
# $SPEED_FEWEST tests have such a median, too few to tell the machine by. A machine slower than usual
# makes every test slower, so the medians are scaled by it. With a number,
# prints `test,milliseconds,median` for each test of $2 that is slow against
# its history scaled by that number.
# Usage: measure <history> <times> speed | <speed>
measure() {
  awk -F, -v last="$LAST" -v fewest="$FEWEST" -v floor="$FLOOR" -v speed_floor="$SPEED_FLOOR" -v speed_fewest="$SPEED_FEWEST" -v given="$3" '
    function median_of(a, n,    i, j, x) {
      for (i = 2; i <= n; i++) {
        x = a[i]
        for (j = i - 1; j >= 1 && a[j] > x; j--) a[j + 1] = a[j]
        a[j + 1] = x
      }
      return (n % 2) ? a[(n + 1) / 2] : (a[n / 2] + a[n / 2 + 1]) / 2
    }
    # The median of the last `last` of the times `from` to `to` of `test`,
    # with how many those are in `taken` and their 75th percentile in `upper`.
    function median_over(test, from, to,    n, i, m, q) {
      n = to - from + 1
      if (n > last) n = last
      taken = n
      if (n < 1) { upper = 0; return 0 }
      for (i = 1; i <= n; i++) w[i] = time[test, to - n + i]
      m = median_of(w, n)
      q = int(3 * n / 4)
      upper = w[q < 1 ? 1 : q]
      return m
    }
    function slow_against(t, m, u) {
      return taken >= fewest && t > 2 * u && t - m > floor
    }
    # The first of the times of `test` that its history begins at, as the comment
    # at the top says. Only the last times can begin it anew, since a median is
    # of the last `last`, so only they are walked.
    function first_of(test,    n, s, i, run, m, t) {
      n = count[test]
      s = n - 4 * last
      if (s < 1) s = 1
      run = 0
      for (i = s + 1; i <= n; i++) {
        t = time[test, i]
        m = median_over(test, s, (run > 0 ? run : i) - 1)
        if (!slow_against(t, m, upper)) { run = 0; continue }
        if (made[test, i] in marked) { s = i; run = 0; continue }
        if (run == 0) { run = i; continue }
        s = run
        run = 0
      }
      return s
    }
    NR == FNR {
      if (FNR == 1) next
      if ($3 == "") { marked[$1] = 1; next }
      count[$3]++
      time[$3, count[$3]] = $4
      made[$3, count[$3]] = $1
      next
    }
    {
      if (count[$1] == 0) next
      m = median_over($1, first_of($1), count[$1])
      if (taken < fewest) next
      tests++
      name[tests] = $1; took[tests] = $2; med[tests] = m; up[tests] = upper
      if (m >= speed_floor) { ratios++; ratio[ratios] = $2 / m }
    }
    END {
      if (given == "speed") {
        speed = (ratios >= speed_fewest) ? median_of(ratio, ratios) : 1
        printf "%g\n", (speed < 1) ? 1 : speed
        exit
      }
      speed = given
      for (k = 1; k <= tests; k++) {
        usual = med[k] * speed
        limit = 2 * up[k] * speed
        if (took[k] > limit && took[k] - usual > floor) printf "%s,%d,%g\n", name[k], took[k], med[k]
      }
    }
  ' "$1" "$2"
}

# Prints the slow tests of $2 against the speed $3 of the first, full run.
slow() {
  measure "$1" "$2" "$3" | sort
}

speed=$(measure "$1" "$2" speed)

if [ "$#" -eq 2 ]; then
  slow "$1" "$2" "$speed" | cut -d, -f1
  exit 0
fi

# The second run's slow tests go through a file, as an `awk -v` value may not
# hold a line break on every awk.
again=$(mktemp)
trap 'rm -f "$again"' EXIT
slow "$1" "$3" "$speed" > "$again"
both=$(slow "$1" "$2" "$speed" | awk -F, '
  NR == FNR { second[$1] = $2; next }
  NF && ($1 in second) { printf "- %s: %d ms and %d ms, where the median of its last times is %g ms\n", $1, $2, second[$1], $3 }
' "$again" -)
note="This run is $speed times as slow as usual, so each median is scaled by $speed first."

if [ -z "$both" ]; then
  echo "No test takes more than twice the median of its last times and $FLOOR ms more in both runs."
  exit 0
fi

echo "These tests take more than twice the median of their last $LAST times on this kind of runner, and $FLOOR ms more, in two runs:"
echo
echo "$note"
echo
echo "$both"
exit 1
