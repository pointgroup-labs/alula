# Formal verification

The market and the Chainlink and RedStone oracle adapters carry a formal verification suite for the Certora Prover
for Soroban.
Scope, results and assumptions are in [docs/verification.md](../docs/verification.md).

| Path | Holds |
|---|---|
| `market/spec`, `*_adapter/spec` | rules, summaries and models, compiled into each crate under its `certora*` features |
| `market/confs`, `*_adapter/confs` | one prover run each: its rules, the build it reads and the solver settings |
| `../tests/src/certora_*.rs`, `../contracts/*_adapter/src/certora_props.rs` | native twins: each rule's claim replayed against the real code |
| `summary-macro/` | `#[summarized]`: replaces a function's body by its summary and keeps the original as `<name>_unsummarized` |
| `vendor/soroban-sdk-macros/` | soroban-sdk-macros 29.0.1 (Apache-2.0), modified in `Cargo.toml`, `build.rs` and `src/derive_struct.rs` for prover builds only: exact map unpacking and conversion hooks, behind `CERTORA_*` variables |
| `prover/` | the patches the verdicts need on top of CertoraProver 8.22.0 |
| `scripts/check_artifacts.py` | builds every flavor of the wasm and checks what separates them |
| `scripts/run_local_prover.sh` | runs confs against a local prover build |

## The prover

Verdicts come from CertoraProver 8.22.0 with the patches in `prover/`, applied in order. The committed confs name
the hosted prover, which lacks them; `scripts/run_local_prover.sh` drops that setting and runs them on a local build.

| Patch | Changes |
|---|---|
| `01-soroban-memory-model.patch` | wasm memory: a sized store covers only its own bytes, so a value stored in pieces reads back whole and no load reads a store of another width or offset as its own; signed narrow loads sign-extend; `memset` writes its low byte; I256 `obj_cmp` orders by value; `i256_rem_euclid` is Euclidean. Also front-end speedups: reaching definitions, value numbering, an indexed qualifier map |
| `02-vacuity-check-sanity-settings.patch` | a wasm rule's vacuity check runs on the `-sanity*` depth, splitter and solvers |
| `03-vacuity-check-precise-bitwise.patch` | `-sanityPreciseBitwiseOps`: the vacuity check alone uses exact bitwise operations |

```sh
git clone --recurse-submodules https://github.com/Certora/CertoraProver.git && cd CertoraProver
git checkout 8.22.0 && git submodule update --init --recursive
for p in /path/to/alula/certora/prover/*.patch; do git apply "$p"; done
python3 -m venv .venv && .venv/bin/pip install -r scripts/certora_cli_requirements.txt
export CERTORA="$PWD/target/installed"
./gradlew assemble
```

CertoraProver's README lists the Java and solver requirements.

## Running

`make certora` runs no prover; it needs `stellar`, `wasm-tools` and `rustfilt` on the PATH.

```sh
make certora                                                # clippy on each certora build, the I256 test, artifacts
python3 certora/scripts/check_artifacts.py                  # builds target/certora/<flavor>/market.wasm
PROVER_HOME=/path/to/CertoraProver certora/scripts/run_local_prover.sh conversion price
PROVER_HOME=/path/to/CertoraProver certora/scripts/run_local_prover.sh --all
cargo nextest run --workspace --lib -E 'test(/certora_/)'   # the native twins
```
