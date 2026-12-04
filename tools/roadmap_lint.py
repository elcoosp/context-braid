#!/usr/bin/env python3
"""Lints ROADMAP.md + milestones/: numbering, dependency order, status vocabulary, links.
Usage: python tools/roadmap_lint.py [repo_root]"""

import glob
import os
import re
import sys

root = sys.argv[1] if len(sys.argv) > 1 else "."
mdir = os.path.join(root, "docs/milestones")
files = {
    int(re.match(r"M(\d+)\.md$", os.path.basename(p)).group(1)): p
    for p in glob.glob(os.path.join(mdir, "M*.md"))
    if re.match(r"M\d+\.md$", os.path.basename(p))
}
errs = []
if sorted(files) != list(range(0, max(files) + 1)):
    errs.append("milestone numbering has gaps")
ok_status = ("⬜ Not started", "🟨 In progress", "✅ Done", "⛔ Dropped")
for n, p in sorted(files.items()):
    t = open(p, encoding="utf-8").read()
    if not t.startswith(f"# M{n} —"):
        errs.append(f"M{n}: bad title line")
    m = re.search(r"\*\*Status:\*\* (.+)", t)
    if not m or not m.group(1).startswith(ok_status):
        errs.append(f"M{n}: bad status")
    dm = re.search(r"\*\*Depends on:\*\* (.+?)(?:  \n|\n)", t)
    if dm:
        for d in re.findall(r"\[M(\d+)\]", dm.group(1)):
            if int(d) >= n:
                errs.append(f"M{n}: dependency M{d} is not earlier")
            if int(d) not in files:
                errs.append(f"M{n}: dependency M{d} missing")
    for sec in ("## Goal", "## Acceptance criteria", "## Definition of Done"):
        if sec not in t:
            errs.append(f"M{n}: missing {sec}")
rm = os.path.join(root, "ROADMAP.md")
if os.path.exists(rm):
    r = open(rm, encoding="utf-8").read()
    for n in files:
        if f"milestones/M{n}.md" not in r:
            errs.append(f"ROADMAP.md does not link M{n}")
print("OK" if not errs else "\n".join(errs))
sys.exit(1 if errs else 0)
