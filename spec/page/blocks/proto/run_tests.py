#!/usr/bin/env python3
"""Runs every tests/NN_*.blocks file with the arguments in its '# args:' line and checks that
the exit code and the reported error codes match its '# expect:' line ('ok' or a list of codes).
Run from the proto folder: python3 -I run_tests.py"""
import glob, json, os, shlex, subprocess, sys
here = os.path.dirname(os.path.abspath(__file__))
fails = 0
for f in sorted(glob.glob(os.path.join(here, "tests", "[0-9][0-9]_*.blocks"))):
    if f.endswith("_edit.blocks"):
        continue
    head = open(f, encoding="utf-8").read().splitlines()[:2]
    expect = head[0].split(":", 1)[1].strip()
    args = shlex.split(head[1].split(":", 1)[1]) if head[1].startswith("# args:") else []
    args = [a if not a.startswith("tests/") else os.path.join(here, a) for a in args]
    args = [a for a in args if a != "--print-merged"]
    out = subprocess.run([sys.executable, "-I", os.path.join(here, "blocks_check.py"), f, "--json"] + args,
                         capture_output=True, text=True)
    res = json.loads(out.stdout)
    codes = sorted({d["code"] for d in res["diagnostics"] if d["severity"] in ("error", "warning")})
    errs = sorted({d["code"] for d in res["diagnostics"] if d["severity"] == "error"})
    if expect == "ok":
        good = out.returncode == 0
    else:
        want = [c.strip() for c in expect.split(",")]
        good = out.returncode == 1 and all(c in codes for c in want)
    fails += not good
    print(f"{'PASS' if good else 'FAIL'} {os.path.basename(f)}: exit {out.returncode}, errors {errs or '-'}")
print(f"{fails} failing")
sys.exit(1 if fails else 0)
