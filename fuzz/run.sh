#!/usr/bin/env bash
# Feeds damaged data to everything that reads data from other people.
#
#   fuzz/run.sh SECONDS [SEED]
#
# GitHub's logs are public, so this says which target failed and how, but not what caused it. Run it
# again on Linux with SHOW=1 to see that. The keys are new each time, so the same seed may need longer to find it.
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

# What went wrong, without the data that did it. A leak is harmless enough to say where it is.
kind() {
    if grep -q "panicked at" "$1"; then
        echo "a check failed"
    else
        grep -m1 -oE "ERROR: [A-Za-z]+: [a-zA-Z -]+" "$1" || echo "unknown"
    fi
    if grep -q "ERROR: LeakSanitizer" "$1"; then
        grep -m12 -oE "#[0-9]+ 0x[0-9a-f]+ in [^ (]+" "$1" | sed 's/0x[0-9a-f]* //'
    fi
}

# All at once, since each uses one processor.
targets=$(cargo "+$toolchain" fuzz list)
for target in $targets; do
    (
        # The memory and time limits are part of the test. `engine` has its own time limit, since it
        # also has slow work to do between tries.
        # The others build their example group before the clock starts, with `init`. That alone can
        # take over 10 seconds on a busy machine.
        limit=10
        if [ "$target" = engine ]; then limit=60; fi
        if cargo "+$toolchain" fuzz run ${FUZZ_FLAGS:-} "$target" -- -max_total_time="$seconds" \
            -seed="$seed" -max_len=4096 -timeout="$limit" -rss_limit_mb=2048 >"$logs/$target" 2>&1; then
            echo "$target: passed, $(grep -oE '^Done [0-9]+ runs' "$logs/$target" || echo 'no count')"
        else
            echo "$target: FAILED with seed $seed: $(kind "$logs/$target")"
            touch "$logs/failed"
        fi
    ) &
done
wait
if [ -n "${SHOW:-}" ]; then
    for target in $targets; do tail -n 40 "$logs/$target"; done
fi
[ ! -e "$logs/failed" ]
