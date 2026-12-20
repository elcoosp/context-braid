#!/usr/bin/env python3
"""M24 T4 — coverage ratchet: line coverage never decreases.

Reads an lcov report (a file or stdin) — `cargo llvm-cov --lcov` for the
Rust side, `vitest run --coverage` (v8 provider, lcov reporter) for the
TypeScript side — and compares the line rate against a baseline file:

- rust mode (default): the baseline is `docs/coverage-baseline.txt`, a
  single rate, printed without a label.
- labeled mode (`--label NAME`): the baseline holds one `NAME rate` line
  per surface (`docs/ts-coverage-baseline.txt`), so extension and raycast
  ratchet independently without clobbering each other.

In both modes the run (a) fails below the baseline, (b) rewrites the
baseline on a raise, (c) seeds it on the first run.

Usage: cargo llvm-cov --workspace --lcov > /tmp/coverage.lcov
       python tools/coverage_ratchet.py /tmp/coverage.lcov
       python tools/coverage_ratchet.py packages/extension/coverage/lcov.info \
           --baseline docs/ts-coverage-baseline.txt --label extension
"""
import argparse
import sys
from pathlib import Path

DEFAULT_BASELINE = Path(__file__).resolve().parent.parent / "docs" / "coverage-baseline.txt"


def line_rate(lcov: str) -> float:
    found = total = 0
    for line in lcov.splitlines():
        if line.startswith("LF:"):
            total += int(line[3:])
        elif line.startswith("LH:"):
            found += int(line[3:])
    if total == 0:
        raise SystemExit("no coverage records found (is this an lcov file?)")
    return found / total


def read_labeled(path: Path, label: str) -> tuple[float | None, list[str]]:
    """Return (current rate or None, all lines) for `label`, keeping the
    other labels' lines verbatim."""
    lines = path.read_text().splitlines()
    for line in lines:
        name, _, rate = line.partition(" ")
        if name == label:
            return float(rate), lines
    return None, lines


def write_labeled(path: Path, lines: list[str], label: str, rate: float) -> None:
    out: list[str] = []
    replaced = False
    for line in lines:
        if line.partition(" ")[0] == label:
            out.append(f"{label} {rate:.4f}")
            replaced = True
        elif line:
            out.append(line)
    if not replaced:
        out.append(f"{label} {rate:.4f}")
    path.write_text("\n".join(out) + "\n")


def main() -> None:
    parser = argparse.ArgumentParser(description="lcov coverage ratchet (M24 T4)")
    parser.add_argument("report", nargs="?", type=Path, help="lcov file (default: stdin)")
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--label", default=None, help="surface name for shared baselines")
    args = parser.parse_args()

    raw = args.report.read_text() if args.report else sys.stdin.read()
    rate = line_rate(raw)
    name = args.label or "coverage"
    baseline = args.baseline

    if not baseline.exists():
        if args.label is None:
            baseline.write_text(f"{rate:.4f}\n")
        else:
            write_labeled(baseline, [], args.label, rate)
        print(f"{name} line coverage: {rate * 100:.2f}%")
        print(f"baseline seeded at {rate * 100:.2f}% (M24 T4 first run)")
        return

    if args.label is None:
        current = float(baseline.read_text().strip())
        fail, lines = current, None
    else:
        current, lines = read_labeled(baseline, args.label)

    print(f"{name} line coverage: {rate * 100:.2f}%")
    if current is not None and rate + 1e-9 < current:
        raise SystemExit(
            f"coverage ratchet: {name} {rate * 100:.2f}% is below the "
            f"{current * 100:.2f}% baseline (never decreases)"
        )
    if current is None:
        write_labeled(baseline, lines or [], args.label, rate)
        print(f"baseline seeded at {rate * 100:.2f}%")
    elif rate > current:
        if args.label is None:
            baseline.write_text(f"{rate:.4f}\n")
        else:
            write_labeled(baseline, lines or [], args.label, rate)
        print(f"baseline raised to {rate * 100:.2f}%")
    else:
        print("ratchet holds")


if __name__ == "__main__":
    main()
