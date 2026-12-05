#!/usr/bin/env python3
"""M24 T4 — coverage ratchet: the workspace Rust line coverage never
decreases. Reads `cargo llvm-cov --lcov` output (a file or stdin), compares
the line rate against `docs/coverage-baseline.txt` and (a) fails below the
baseline, (b) rewrites the baseline on a raise.

Usage: cargo llvm-cov --workspace --lcov > /tmp/coverage.lcov
       python tools/coverage_ratchet.py /tmp/coverage.lcov
"""
import sys
from pathlib import Path

BASELINE = Path(__file__).resolve().parent.parent / "docs" / "coverage-baseline.txt"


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


def main() -> None:
    raw = Path(sys.argv[1]).read_text() if len(sys.argv) > 1 else sys.stdin.read()
    rate = line_rate(raw)
    print(f"rust line coverage: {rate * 100:.2f}%")
    if not BASELINE.exists():
        BASELINE.write_text(f"{rate:.4f}\n")
        print(f"baseline seeded at {rate * 100:.2f}% (M24 T4 first run)")
        return
    current = float(BASELINE.read_text().strip())
    if rate + 1e-9 < current:
        raise SystemExit(
            f"coverage ratchet: {rate * 100:.2f}% is below the "
            f"{current * 100:.2f}% baseline (never decreases)"
        )
    if rate > current:
        BASELINE.write_text(f"{rate:.4f}\n")
        print(f"baseline raised to {rate * 100:.2f}%")
    else:
        print("ratchet holds")


if __name__ == "__main__":
    main()
