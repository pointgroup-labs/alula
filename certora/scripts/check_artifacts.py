#!/usr/bin/env python3
"""Builds every flavor of the market wasm and checks, on the built bytes, what separates them.

1. No rule name appears in the deploy artifact.
2. Each rule outside the builds of 6 appears by name in the default prover artifact, or in the summarized one
   if `mod.rs` mounts its module under `certora-summaries`.
3. The default prover artifact and each adapter's prover artifact carry a `name` section, and the default one
   holds the strings `__multi3` and `__divti3`: the prover applies its compiler-rt summaries by name.
4. Enabling the oracle model changes the artifact. The feature leaves no marker of its own, and a default build
   that enabled it would equal the modeled one, so this one comparison also catches a leak.
5. The summarized artifact holds an `_unsummarized` original, and the default prover and modeled artifacts
   hold none; the steps and shares artifacts hold functions of `certora_spec::steps` and
   `certora_spec::shares`, which the artifact below each lacks.
6. The steps, shares and modular builds each stack on the one before. Each build's rules (the modules
   `mod.rs` gates on its feature, `*_over_*` wrappers included) are in its artifact, the steps ones in
   the shares artifact too, and in neither the artifact below it nor the deploy artifact.
7. No prover artifact, outside `core::fmt` and `stellar_xdr` functions, loads at an offset inside a data segment
   from an address other than an `i32.const`: the usual form of a `.rodata` table read at a symbolic index.
8. Each oracle adapter with a `certora/<package>/spec` gets the same split for its own package: its rules
   in its prover artifact, none in its deploy artifact.
9. The modular and summarized artifacts hold the decoders of every conversion hook the build sets.
10. Each processor that `processors.rs` replaces with a refusal on the entry build is absent from the entry
    artifact and present in the default prover and summarized artifacts.
11. Each conf's `msg` holds only the characters the prover's CLI accepts, which refuses the run otherwise.
12. Each witness (a rule with `cvlr_satisfy!`, or a restatement of one) runs under `rule_sanity: none` and every
    other rule under `advanced`, as the documentation states.
13. No witness reaches a `cvlr_assert!` in its conf's artifact: the prover refuses a rule holding both, even
    where the assert is unreachable.
14. No prover artifact holds the path of cargo's home or of an installed `rust-src`, which the build maps to
    `/cargo` and `/rustc/<commit>`, so a host of the same triple, toolchain and lock builds the same bytes.

Run from the repository root, with `stellar`, `wasm-tools` and `rustfilt` on the PATH.
"""

import hashlib
import json
import os
import re
import shutil
import string
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
SPEC = ROOT / "certora"
OUT = ROOT / "target" / "certora"
RULE_RE = re.compile(r"#\[rule\]\s*\n\s*(?:pub\s+)?fn\s+(\w+)", re.MULTILINE)
RULE_BODY_RE = re.compile(r"#\[rule\]\s*\n\s*(?:pub\s+)?fn\s+(\w+)\s*\(\)\s*\{(.*?)\n\}", re.DOTALL)
RESTATEMENT_RE = re.compile(r"^\s+(\w+) => crate::certora_spec::\w+::(\w+)", re.MULTILINE)
COMPILER_RT = ["__multi3", "__divti3"]
VENDORED_MACROS = SPEC / "vendor" / "soroban-sdk-macros"
CONVERSION_HOOKS = [("PoolHealthConfig", "health"), ("KinkedIRConfig", "curve"), ("PoolFeeConfig", "fees"),
                    ("PoolConfig", "config"), ("PoolData", "pool_data")]
# `validate_msg` in the CLI's `Shared/certoraValidateFuncs.py`.
MSG_CHARS = set(string.ascii_letters + string.digits + "( ,/['-\"_].):\\=*$")


def rule_names(package: str = "market") -> list[str]:
    names: list[str] = []
    for path in sorted(SPEC.glob(f"{package}/spec/*.rs")):
        names.extend(RULE_RE.findall(path.read_text()))
    if not names:
        sys.exit(f"FAIL no rules found under certora/{package}/spec")
    return names


def witness_rules() -> dict[str, bool]:
    """Whether each rule is a witness; a restatement takes its original's kind."""
    kinds: dict[str, bool] = {}
    restated: dict[str, str] = {}
    for path in SPEC.glob("*/spec/*.rs"):
        text = path.read_text()
        kinds.update((name, "cvlr_satisfy!" in body) for name, body in RULE_BODY_RE.findall(text))
        restated.update(RESTATEMENT_RE.findall(text))
    kinds.update((name, kinds[original]) for name, original in restated.items() if original in kinds)
    return kinds


def witnesses_reaching_an_assert(path: Path, witnesses: list[str]) -> list[str]:
    """The witnesses whose direct calls in `path` reach the prover's `CVT_assert`; indirect calls are not followed."""
    wat = subprocess.run(["wasm-tools", "print", str(path)], capture_output=True, text=True, check=True).stdout
    assert_fn = re.search(r'\(import "env" "CVT_assert" \(func (\$\S+)', wat)
    if not assert_fn:
        return []
    calls: dict[str, set[str]] = {}
    current = None
    for line in wat.split("\n"):
        head = re.match(r"  \(func (\$\S+) ", line)
        if head:
            current = head.group(1)
            calls[current] = set()
        elif current and (call := re.search(r"\bcall (\$\S+)", line)):
            calls[current].add(call.group(1))
    exports = dict(re.findall(r'\(export "(\w+)" \(func (\$\S+)\)\)', wat))
    found = []
    for rule in witnesses:
        seen: set[str] = set()
        stack = [exports[rule]] if rule in exports else []
        while stack:
            function = stack.pop()
            if function not in seen:
                seen.add(function)
                stack.extend(calls.get(function, ()))
        if assert_fn.group(1) in seen:
            found.append(rule)
    return found


def adapter_packages() -> list[str]:
    """Every other `certora/<package>/spec` belongs to the contract package of that name, built alone."""
    return sorted(p.parent.name for p in SPEC.glob("*/spec") if p.parent.name != "market")


def steps_gated_rules(feature: str = "certora-steps") -> set[str]:
    """Rules `mod.rs` mounts only under `feature`, their `*_over_steps` and `*_over_modular` wrappers included."""
    names: set[str] = set()
    for mod in SPEC.glob("*/spec/mod.rs"):
        gated = re.findall(rf'#\[cfg\(feature = "{feature}"\)\]\s*pub mod (\w+);', mod.read_text())
        for module in gated:
            text = (mod.parent / f"{module}.rs").read_text()
            names.update(RULE_RE.findall(text))
            names.update(re.findall(r"(\w+_over_(?:steps|modular)) =>", text))
    return names


def summary_gated_rules() -> set[str]:
    """Rules in modules `mod.rs` mounts under `certora-summaries`, alone or with `certora-modular`; their conf
    runs them on the summarized artifact."""
    names: set[str] = set()
    for mod in SPEC.glob("*/spec/mod.rs"):
        gated = re.findall(
            r'#\[cfg\((?:any\()?feature = "certora-summaries"(?:, feature = "certora-modular"\))?\)\]\s*pub mod (\w+);',
            mod.read_text(),
        )
        for module in gated:
            names.update(RULE_RE.findall((mod.parent / f"{module}.rs").read_text()))
    return names


TARGET = "wasm32v1-none"


def rustc(*args: str) -> str:
    return subprocess.run(["rustc", *args], cwd=ROOT, capture_output=True, text=True, check=True).stdout


# Panic locations carry source paths; these maps leave no trace of where cargo and rust-src live on the host.
HOST_PATHS = {
    os.path.abspath(os.environ.get("CARGO_HOME") or Path.home() / ".cargo"): "/cargo",
    os.path.join(rustc("--print", "sysroot").strip(), "lib", "rustlib", "src", "rust"):
        "/rustc/" + re.search(r"^commit-hash: (\w+)$", rustc("-vV"), re.M).group(1),
}


def holds_a_host_path(data: bytes) -> bool:
    return any(f"{host}/".encode() in data for host, mapped in HOST_PATHS.items() if host != mapped)


def build(name: str, features: list[str], strip: bool, package: str = "market") -> Path:
    """The deploy artifact comes from `stellar contract build`, because that is what ships. The prover
    artifacts come from cargo: `stellar contract build` emits no `name` section, so the prover would see
    every function as `FunctionIndex_<n>`, apply no compiler-rt summary, and fail to decode the module."""
    out_dir = OUT / name
    out_dir.mkdir(parents=True, exist_ok=True)

    if strip:
        cmd = ["stellar", "contract", "build", "--package", package, "--out-dir", str(out_dir)]
        for feature in features:
            cmd += ["--features", feature]
        env = {k: v for k, v in os.environ.items() if k != "CERTORA_EXACT_UNPACK"}
        produced = out_dir / f"{package}.wasm"
    else:
        # SDK 29 decodes structs with sparse_map_unpack, which the prover does not model; with
        # CERTORA_EXACT_UNPACK set the vendored macros emit map_unpack. The patch is scoped to these builds
        # because a patched source re-hashes soroban-sdk's symbols, which reorders the deploy artifact.
        patch = f'patch.crates-io.soroban-sdk-macros.path="{VENDORED_MACROS}"'
        cmd = ["cargo", "build", "--release", "-p", package, "--target", TARGET, "--config", patch]
        for feature in features:
            cmd += ["--features", feature]
        # Prover builds turn off three LLVM transforms whose output the prover reads imprecisely: store
        # merging (a u32 inside a merged i64 store), switch lookup tables (a `.rodata` read at a symbolic
        # index, the form `rodata_table_reads` looks for) and common-code sinking (the joined stores that
        # end a derived `try_from_val`).
        build_dir = ROOT / "target" / "certora-build"
        env = {
            **os.environ,
            "CARGO_PROFILE_RELEASE_STRIP": "none",
            # One argument per flag even with a space in a path, and no inherited flags take over.
            "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(
                ["-C", "llvm-args=-combiner-store-merging=0", "-C", "llvm-args=-switch-to-lookup=false",
                 "-C", "llvm-args=-simplifycfg-sink-common=false"]
                + [f"--remap-path-prefix={host}={mapped}" for host, mapped in HOST_PATHS.items()]
            ),
            "CARGO_TARGET_DIR": str(build_dir),
            "CERTORA_EXACT_UNPACK": "1",
            # The modular and summarized builds take these structs' conversions from the summaries in
            # `spec/conversions.rs`, whose round trip `conversion_fact_rules.rs` states; every other build
            # keeps the derived ones.
            "CERTORA_CONVERSION_HOOKS": ",".join(
                f"{t}=crate::certora_spec::conversions::{m}" for t, m in CONVERSION_HOOKS
            ),
            # SDK 29 refuses a wasm build outside `stellar contract build`, which would strip the names;
            # the unshaken contract spec it then keeps is metadata the prover never reads.
            "SOROBAN_SDK_BUILD_SYSTEM_SUPPORTS_SPEC_SHAKING_V2": "1",
        }
        produced = build_dir / TARGET / "release" / f"{package}.wasm"

    # The patch re-resolves one package, so `--locked` cannot hold; the lock is restored instead, and any
    # change beyond the patched package fails the build as `--locked` would have. Builds in one tree take
    # turns, so none restores a lock another has patched.
    import fcntl

    lock = ROOT / "Cargo.lock"
    with open(OUT / ".lock-guard", "w") as guard:
        fcntl.flock(guard, fcntl.LOCK_EX)
        locked = lock.read_bytes()
        try:
            result = subprocess.run(cmd, capture_output=True, text=True, env=env)
            drift = lock_packages(lock.read_bytes()) ^ lock_packages(locked)
        finally:
            lock.write_bytes(locked)
    if result.returncode != 0:
        sys.exit(f"FAIL building {name}:\n{result.stderr[-2000:]}")
    if any(not entry.startswith('name = "soroban-sdk-macros"') for entry in drift):
        sys.exit(f"FAIL building {name}: the lock moved beyond the patched macros:\n{sorted(drift)}")

    target = out_dir / f"{package}.wasm"
    if produced != target:
        target.write_bytes(produced.read_bytes())
    return target


def lock_packages(lock: bytes) -> set[str]:
    return {entry.strip() for entry in lock.decode().split("[[package]]")[1:]}


def named_functions(path: Path) -> int:
    """How many functions the WASM `name` section names, or -1 if `wasm-tools` fails. Zero means the
    prover sees only indices, which the symbol check refuses."""
    result = subprocess.run(
        ["wasm-tools", "print", str(path)], capture_output=True, text=True
    )
    if result.returncode != 0:
        return -1
    return len(re.findall(r"^\s*\(func \$", result.stdout, re.M))


def data_segments(wat: str) -> list[tuple[int, int]]:
    """(start, end) of each data segment `wasm-tools` prints with a name and an `i32.const` offset, counting an
    escape as one byte."""
    spans = []
    for start, body in re.findall(r'\(data \$\S+ \(;\d+;\) \(i32\.const (\d+)\) "((?:[^"\\]|\\.)*)"', wat):
        size = len(re.findall(r"\\[0-9a-fA-F]{2}|\\u\{[0-9a-fA-F]+\}|\\.|[^\\]", body))
        spans.append((int(start), int(start) + size))
    return spans


def rodata_table_reads(path: Path) -> list[str]:
    """Functions with a load whose offset lies in a data segment and whose address is not an `i32.const` on
    the line before: the prover reads a segment only at a constant address. `core::fmt` and `stellar_xdr`
    functions are allowed: number formatting and XDR error names only feed panics."""
    wat = subprocess.run(["wasm-tools", "print", str(path)], capture_output=True, text=True, check=True).stdout
    spans = data_segments(wat)
    lines, current, found = wat.split("\n"), None, set()
    for i, line in enumerate(lines):
        head = re.match(r"\s+\(func \$(\S+) ", line)
        if head:
            current = head.group(1)
        load = re.search(r"\.load\S*\s+offset=(\d+)", line)
        if not load or re.match(r"\s*i32\.const \d+$", lines[i - 1]):
            continue
        offset = int(load.group(1))
        if any(lo <= offset < hi for lo, hi in spans):
            found.add(current)
    names = subprocess.run(["rustfilt"], input="\n".join(sorted(found)), capture_output=True, text=True, check=True)
    allowed = ("<u32 as core::fmt", "<i32 as core::fmt", "core::fmt", "stellar_xdr::")
    return [n for n in names.stdout.split("\n") if n and not n.startswith(allowed)]


def refused_processors() -> list[str]:
    source = (ROOT / "contracts" / "market" / "src" / "processors.rs").read_text()
    return re.findall(r"crate::refusals::\w+\)\)\]\s*pub fn (\w+)", source)


def symbols(path: Path) -> bytes:
    return path.read_bytes()


def main() -> None:
    missing = [tool for tool in ("stellar", "wasm-tools", "rustfilt") if shutil.which(tool) is None]
    if missing:
        sys.exit(f"FAIL: {', '.join(missing)} not on the PATH")
    rules = rule_names()
    problems: list[str] = []
    witnesses = witness_rules()
    for conf in sorted(SPEC.glob("*/confs/*.conf")):
        settings = json.loads(conf.read_text())
        refused = set(settings.get("msg", "")) - MSG_CHARS
        if refused:
            problems.append(f"the prover refuses {sorted(refused)} in the msg of {conf.relative_to(ROOT)}")
        sanity = settings.get("rule_sanity")
        for rule in settings.get("rule", []):
            if rule in witnesses and witnesses[rule] != (sanity == "none"):
                kind = "witness" if witnesses[rule] else "assertion rule"
                problems.append(f"{conf.relative_to(ROOT)} runs the {kind} {rule} under rule_sanity {sanity}")

    deploy = build("deploy", [], strip=True)
    prover = build("prover", ["certora"], strip=False)
    modeled = build("modeled", ["certora-oracle-model"], strip=False)
    summarized = build("summarized", ["certora-summaries"], strip=False)
    entry = build("entry", ["certora-entry"], strip=False)
    steps = build("steps", ["certora-steps"], strip=False)
    shares = build("shares", ["certora-shares"], strip=False)
    modular = build("modular", ["certora-modular"], strip=False)

    by_artifact: dict[Path, list[str]] = {}
    for conf in sorted(SPEC.glob("*/confs/*.conf")):
        settings = json.loads(conf.read_text())
        listed = [rule for rule in settings.get("rule", []) if witnesses.get(rule)]
        if listed:
            by_artifact.setdefault((conf.parent / settings["files"][0]).resolve(), []).extend(listed)
    for path, listed in by_artifact.items():
        for rule in witnesses_reaching_an_assert(path, listed):
            problems.append(f"the witness {rule} reaches a `cvlr_assert!` in {path.relative_to(ROOT)}")

    deploy_bytes, prover_bytes = symbols(deploy), symbols(prover)
    modeled_bytes, summarized_bytes = symbols(modeled), symbols(summarized)
    entry_bytes, steps_bytes, shares_bytes = symbols(entry), symbols(steps), symbols(shares)
    modular_bytes = symbols(modular)

    gated = summary_gated_rules()
    stepped = steps_gated_rules()
    shared = steps_gated_rules("certora-shares")
    moduled = steps_gated_rules("certora-modular")
    for rule in sorted(stepped):
        if rule.encode() in deploy_bytes:
            problems.append(f"rule {rule} is present in the DEPLOY artifact")
        if rule.encode() not in steps_bytes or rule.encode() not in shares_bytes:
            problems.append(f"steps rule {rule} is missing from the steps or the shares artifact")
        if rule.encode() in prover_bytes:
            problems.append(f"steps rule {rule} leaked into the default prover artifact")
    for rule in sorted(shared):
        if rule.encode() not in shares_bytes:
            problems.append(f"shares rule {rule} is missing from the shares artifact")
        if rule.encode() in steps_bytes or rule.encode() in deploy_bytes:
            problems.append(f"shares rule {rule} leaked out of the shares artifact")
    for rule in sorted(moduled):
        if rule.encode() not in modular_bytes:
            problems.append(f"modular rule {rule} is missing from the modular artifact")
        if rule.encode() in shares_bytes or rule.encode() in deploy_bytes:
            problems.append(f"modular rule {rule} leaked out of the modular artifact")
    stepped |= shared | moduled
    for rule in rules:
        if rule in stepped:
            continue
        if rule.encode() in deploy_bytes:
            problems.append(f"rule {rule} is present in the DEPLOY artifact")
        home = summarized_bytes if rule in gated else prover_bytes
        if rule.encode() not in home:
            problems.append(f"rule {rule} is missing from the artifact its conf runs on")
        if rule in gated and rule.encode() in prover_bytes:
            problems.append(f"summary rule {rule} leaked into the default prover artifact")

    for flavor in (prover, modeled, summarized, entry, steps, shares, modular):
        for name in rodata_table_reads(flavor):
            problems.append(f"{flavor.parent.name} reads a .rodata table at a symbolic index in {name}")
        if holds_a_host_path(flavor.read_bytes()):
            problems.append(f"{flavor.parent.name} holds a host path of cargo's home or rust-src")

    # A hook name the derive does not match leaves the conversion unhooked, silently: each checked hook's
    # decoder must be present.
    for _, hook in CONVERSION_HOOKS:
        for flavor, data in (("modular", modular_bytes), ("summarized", summarized_bytes)):
            if f"conversions{len(hook)}{hook}12try_from_val".encode() not in data:
                problems.append(f"the {flavor} artifact does not decode through `conversions::{hook}`")

    # An `_unsummarized` original shows that a summary was applied; none may reach the artifacts that run
    # the real code.
    if b"_unsummarized" not in summarized_bytes:
        problems.append("no `_unsummarized` original in the summarized artifact: no summary was applied")
    # The steps summaries are functions of `certora_spec::steps` (legacy mangling), absent from the default
    # prover artifact.
    if b"12certora_spec5steps" not in steps_bytes:
        problems.append("no `certora_spec::steps` function in the steps artifact: nothing was summarized")
    if b"12certora_spec5steps" in prover_bytes:
        problems.append("a steps summary leaked into the default prover artifact")
    if b"12certora_spec6shares" not in shares_bytes or b"12certora_spec6shares" in steps_bytes:
        problems.append("the share steps are absent from the shares artifact or leaked into the steps one")
    if b"_unsummarized" in prover_bytes or b"_unsummarized" in modeled_bytes:
        problems.append("a summary leaked into an artifact that runs on the real code")
    # The refusal is inlined and the unused original dropped, so a replaced processor leaves no name.
    refused = refused_processors()
    if not refused:
        problems.append("no processor is replaced by a refusal: the entry check reads the wrong source")
    for processor in refused:
        if processor.encode() in entry_bytes or processor.encode() not in prover_bytes:
            problems.append(f"the entry artifact still runs the real `{processor}`")
        if processor.encode() not in summarized_bytes:
            problems.append(f"the refusal for `{processor}` leaked into the summarized artifact")

    # The prover reads function names from the `name` section, so it must name at least one function; the
    # compiler-rt check below is a byte match, which `.debug_str` alone could satisfy.
    named = named_functions(prover)
    if named == -1:
        problems.append("wasm-tools cannot print the prover artifact, so the name section cannot be measured")
    elif named == 0:
        problems.append(
            "the prover artifact has no `name` section: every function is FunctionIndex_<n>, no "
            "compiler-rt summary applies, and the prover fails to decode the module"
        )

    for symbol in COMPILER_RT:
        if symbol.encode() not in prover_bytes:
            problems.append(
                f"{symbol} is not named in the prover artifact: symbols were stripped, so the "
                "prover's summary for it will not apply"
            )

    if prover_bytes == modeled_bytes:
        problems.append("the oracle model changes nothing: it is not applied, or the default build enables it")

    deploy_hash = hashlib.sha256(deploy_bytes).hexdigest()
    prover_hash = hashlib.sha256(prover_bytes).hexdigest()
    if deploy_hash == prover_hash:
        problems.append("the two artifacts are identical, so the certora feature does nothing")

    modeled_hash = hashlib.sha256(modeled_bytes).hexdigest()
    print(f"deploy    {deploy_hash}  {len(deploy_bytes)} bytes")
    print(f"prover    {prover_hash}  {len(prover_bytes)} bytes")
    print(f"modeled   {modeled_hash}  {len(modeled_bytes)} bytes  (oracle decimals modeled)")
    summarized_hash = hashlib.sha256(summarized_bytes).hexdigest()
    print(f"summarized {summarized_hash}  {len(summarized_bytes)} bytes  (pass-through summaries)")
    entry_hash = hashlib.sha256(entry_bytes).hexdigest()
    print(f"entry     {entry_hash}  {len(entry_bytes)} bytes  (processors as refusals)")
    steps_hash = hashlib.sha256(steps_bytes).hexdigest()
    print(f"steps     {steps_hash}  {len(steps_bytes)} bytes  (storage as a record, loops as steps)")
    shares_hash = hashlib.sha256(shares_bytes).hexdigest()
    print(f"shares    {shares_hash}  {len(shares_bytes)} bytes  (and the share conversions as steps)")

    adapter_rules = 0
    for package in adapter_packages():
        names = rule_names(package)
        adapter_rules += len(names)
        built = build(f"{package}-deploy", [], strip=True, package=package)
        proved = build(f"{package}-prover", ["certora"], strip=False, package=package)
        shipped, carried = symbols(built), symbols(proved)
        for rule in names:
            if rule.encode() in shipped:
                problems.append(f"rule {rule} is present in the {package} DEPLOY artifact")
            if rule.encode() not in carried:
                problems.append(f"rule {rule} is missing from the {package} prover artifact")
        if named_functions(proved) <= 0:
            problems.append(f"the {package} prover artifact has no `name` section")
        for name in rodata_table_reads(proved):
            problems.append(f"{package} prover reads a .rodata table at a symbolic index in {name}")
        if holds_a_host_path(proved.read_bytes()):
            problems.append(f"{package} prover holds a host path of cargo's home or rust-src")
        print(f"deploy    {hashlib.sha256(shipped).hexdigest()}  {len(shipped)} bytes  ({package})")
        print(f"prover    {hashlib.sha256(carried).hexdigest()}  {len(carried)} bytes  ({package})")

    if problems:
        for problem in problems:
            print(f"FAIL {problem}")
        sys.exit(1)

    print(
        f"OK {len(rules) + len(stepped - set(rules))} rules in their artifacts ({len(gated)} summary-only, "
        f"{len(stepped)} steps-only), none in the deploy artifact; {adapter_rules} adapter rules likewise"
    )


if __name__ == "__main__":
    main()
