#!/usr/bin/env bash
# Feeds damaged data to everything that reads data from other people.
#
#   fuzz/run.sh SECONDS [SEED]
#
# GitHub's logs are public, so this only says which target failed. Run it again on Linux with SHOW=1
# to see why. The keys are new each time, so the same seed may need longer to find it.
set -euo pipefail
cd "$(dirname "$0")"

seconds=${1:?"how many seconds for each target?"}
seed=${2:-1}
toolchain=$(cat nightly-version)
# cargo-fuzz was built for musl, and would build the targets for that too. The checks for memory
# mistakes do not work there.
if [ "$(uname)" = Linux ]; then
    FUZZ_FLAGS="--target x86_64-unknown-linux-gnu ${FUZZ_FLAGS:-}"
fi
logs=$(mktemp -d)

if ! cargo "+$toolchain" fuzz build ${FUZZ_FLAGS:-} >"$logs/build" 2>&1; then
    tail -n 40 "$logs/build"
    exit 1
fi

# All at once, since each uses one processor.
targets=$(cargo "+$toolchain" fuzz list)
for target in $targets; do
    (
        # The memory and time limits are part of the test.
        if cargo "+$toolchain" fuzz run ${FUZZ_FLAGS:-} "$target" -- -max_total_time="$seconds" \
            -seed="$seed" -max_len=4096 -timeout=10 -rss_limit_mb=2048 >"$logs/$target" 2>&1; then
            echo "$target: passed, $(grep -oE '^Done [0-9]+ runs' "$logs/$target" || echo 'no count')"
        else
            echo "$target: FAILED with seed $seed"
            touch "$logs/failed"
        fi
    ) &
done
wait
if [ -n "${SHOW:-}" ]; then
    for target in $targets; do tail -n 40 "$logs/$target"; done
fi
[ ! -e "$logs/failed" ]
