#!/usr/bin/env bash
# Runs the market's and the adapters' confs against a locally built CertoraProver.
#
# The local copy of each conf differs from the committed one, which targets the hosted prover:
#   * no `server`: the CLI goes remote whenever it is set, regardless of `$CERTORA`;
#   * `files` is made absolute against the conf's own directory, since the CLI resolves a relative path
#     against its run directory.
#
# Usage: run_local_prover.sh <conf-name>...      (names, not paths: `conversion` or `conversion.conf`)
#        run_local_prover.sh --all
# Requires PROVER_HOME, a built CertoraProver checkout; its solvers, `llvm-symbolizer`,
# `llvm-dwarfdump` and `rustfilt` must be on PATH. Optional: WORK_DIR, PER_CONF_TIMEOUT (seconds).
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ -n "${PROVER_HOME:-}" ] || { echo "set PROVER_HOME to a built CertoraProver checkout"; exit 1; }
PROVER="$PROVER_HOME"
export CERTORA="$PROVER/target/installed"
export PATH="$CERTORA:$PATH"
PY="$PROVER/.venv/bin/python"
WORK="${WORK_DIR:-/tmp/certora-local-run}"
PER_CONF_TIMEOUT="${PER_CONF_TIMEOUT:-3600}"

[ -f "$CERTORA/emv.jar" ] || { echo "no emv.jar under \$CERTORA=$CERTORA"; exit 1; }

mkdir -p "$WORK/confs"
if [ "${1:-}" = "--all" ]; then
    # `mapfile` is bash 4; macOS ships 3.2 at /bin/bash.
    NAMES=()
    while IFS= read -r line; do NAMES+=("${line##*/}"); done < <(cd "$REPO/certora" && ls */confs/*.conf)
else
    NAMES=("$@")
fi

for raw in "${NAMES[@]}"; do
    name="${raw%.conf}"
    src=$(ls "$REPO"/certora/*/confs/"$name.conf" 2>/dev/null | head -1)
    [ -n "$src" ] || { echo "SKIP   $name (no such conf)"; continue; }

    local_conf="$WORK/confs/$name.local.conf"
    wasm=$(python3 - "$src" "$local_conf" <<'PY'
import json, sys, pathlib
src, dst = map(pathlib.Path, sys.argv[1:3])
c = json.loads(src.read_text())
c.pop("server", None)
c["files"] = [str((src.parent / f).resolve()) for f in c["files"]]
dst.write_text(json.dumps(c, indent=4) + "\n")
print(c["files"][0])
PY
)
    [ -f "$wasm" ] || { echo "SKIP   $name (no artifact at $wasm; run check_artifacts.py first)"; continue; }

    run="$WORK/$name"; mkdir -p "$run"
    start=$SECONDS
    out="$run/output.txt"
    ( cd "$run" && timeout "$PER_CONF_TIMEOUT" "$PY" "$CERTORA/certoraSorobanProver.py" "$local_conf" ) \
        > "$out" 2>&1
    code=$?
    elapsed=$((SECONDS - start))

    verified=$(grep -cE "^Verified: " "$out")
    violated=$(grep -cE "^Violated: |Not violated.*\(sat\).*ERROR" "$out")
    if grep -q "Encountered exception" "$out"; then
        status="PROVER-ERROR"
    elif [ $code -eq 124 ]; then
        status="TIMEOUT(${PER_CONF_TIMEOUT}s)"
    elif [ $code -ne 0 ]; then
        status="FAILED(rc=$code)"
    else
        status="ok"
    fi
    printf "%-14s %-34s %4ds  verified=%s violated=%s  %s %s\n" "$status" "$name" "$elapsed" "$verified" "$violated" \
        "$(basename "$(dirname "$wasm")")" "$(shasum -a 256 "$wasm" | cut -c1-16)"
    grep -E "^(Violated|Verified): " "$out" | sed 's/^/        /'
done
