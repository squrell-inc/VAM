#!/usr/bin/env python3
"""Writes e2e/public/bfcl-slice.yaml: the pinned BFCL slice of the VAM baseline benchmark.

Run it with the pinned bfcl-eval installed (see requirements-bfcl.txt):

    python3 -I e2e/public/make_bfcl_slice.py [--out PATH]

The output is the same, byte for byte, on every run: the case pick uses a fixed seed and the
categories and counts below (design/bench-baseline-part-1.md section 4). Standard library only.
"""

import argparse
import importlib.metadata
import importlib.util
import json
import os
import random
import sys

BFCL_VERSION = "2026.3.23"
SEED = 20261218
SLICE_VERSION = "bfcl-2026.3.23-s1"

# (category, Lite count, Beast count), in the design's table order.
CATEGORIES = [
    ("simple_python", 25, 12),
    ("multiple", 20, 10),
    ("parallel", 15, 8),
    ("parallel_multiple", 15, 8),
    ("live_simple", 15, 8),
    ("live_multiple", 20, 10),
    ("live_parallel", 5, 2),
    ("live_parallel_multiple", 5, 3),
    ("irrelevance", 15, 8),
    ("live_irrelevance", 15, 7),
    ("live_relevance", 5, 2),
    ("multi_turn_base", 20, 10),
    ("multi_turn_miss_func", 10, 5),
    ("multi_turn_miss_param", 10, 5),
    ("multi_turn_long_context", 5, 2),
]

# The longest BFCL function name a VAM tool name can carry: `bench__` plus 56 is 63.
MAX_NAME = 56
EXCLUDED_CLASSES = {"WebSearchAPI", "MemoryAPI_kv", "MemoryAPI_vector", "MemoryAPI_rec_sum"}

REASON_TURN = "a turn that is not exactly one user message"
REASON_NAME = "a function name over 56 characters"
REASON_CLASS = "a web search or memory class"


def bfcl_root():
    spec = importlib.util.find_spec("bfcl_eval")
    if spec is None or not spec.submodule_search_locations:
        raise SystemExit("make_bfcl_slice: bfcl-eval is not installed (see requirements-bfcl.txt)")
    return list(spec.submodule_search_locations)[0]


def check_version():
    got = importlib.metadata.version("bfcl-eval")
    if got != BFCL_VERSION:
        raise SystemExit(f"make_bfcl_slice: bfcl-eval {got} installed, the slice pins {BFCL_VERSION}")


def read_jsonl(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def class_functions(root, cls):
    from_file = {
        "GorillaFileSystem": "gorilla_file_system.json",
        "MathAPI": "math_api.json",
        "MessageAPI": "message_api.json",
        "TwitterAPI": "posting_api.json",
        "TicketAPI": "ticket_api.json",
        "TradingBot": "trading_bot.json",
        "TravelAPI": "travel_booking.json",
        "VehicleControlAPI": "vehicle_control.json",
    }.get(cls)
    if from_file is None:
        return []
    return read_jsonl(os.path.join(root, "data", "multi_turn_func_doc", from_file))


def exclusion(root, entry):
    """The reason a case can't be in the slice, or None. Rules in BB-R21's order."""
    for turn in entry["question"]:
        if turn and (len(turn) != 1 or turn[0].get("role") != "user"):
            return REASON_TURN
    if "involved_classes" in entry:
        if any(c in EXCLUDED_CLASSES for c in entry["involved_classes"]):
            return REASON_CLASS
        functions = [f for c in entry["involved_classes"] for f in class_functions(root, c)]
    else:
        functions = entry.get("function", [])
    if any(len(f["name"].replace(".", "_")) > MAX_NAME for f in functions):
        return REASON_NAME
    return None


def pick(root):
    """Returns (ordered cases, exclusion counts)."""
    rng = random.Random(SEED)
    picked = {}
    excluded = []
    for cat, lite, _beast in CATEGORIES:
        entries = read_jsonl(os.path.join(root, "data", f"BFCL_v4_{cat}.json"))
        counts = {}
        eligible = []
        for e in entries:
            why = exclusion(root, e)
            if why is None:
                eligible.append(e["id"])
            else:
                counts[why] = counts.get(why, 0) + 1
        for why in (REASON_TURN, REASON_CLASS, REASON_NAME):
            if counts.get(why):
                excluded.append((cat, why, counts[why]))
        if len(eligible) < lite:
            raise SystemExit(f"make_bfcl_slice: {cat} has {len(eligible)} eligible cases, needs {lite}")
        picked[cat] = rng.sample(eligible, lite)
    beast = [(cat, picked[cat][:b]) for cat, _l, b in CATEGORIES]
    rest = [(cat, picked[cat][b:]) for cat, _l, b in CATEGORIES]
    order = []
    for block in (beast, rest):
        i = 0
        while any(i < len(ids) for _c, ids in block):
            for cat, ids in block:
                if i < len(ids):
                    order.append((ids[i], cat))
            i += 1
    return order, excluded


def render(order, excluded):
    lines = [
        "# The BFCL slice of the VAM baseline benchmark (BB2). Made by e2e/public/make_bfcl_slice.py:",
        "# do not edit by hand. The first 100 cases are Squrell Beast's; all 200 are Squrell Lite's.",
        "# Cases left out before the pick (category: reason: count):",
    ]
    for cat, why, n in excluded:
        lines.append(f"#   {cat}: {why}: {n}")
    lines += [
        f'bfclVersion: "{BFCL_VERSION}"',
        f"seed: {SEED}",
        f"sliceVersion: {SLICE_VERSION}",
        "cases:",
    ]
    for case_id, cat in order:
        lines.append(f"  - {{ id: {case_id}, category: {cat} }}")
    return "\n".join(lines) + "\n"


def main(argv=None):
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--out", default=os.path.join(here, "bfcl-slice.yaml"))
    a = ap.parse_args(argv)
    check_version()
    order, excluded = pick(bfcl_root())
    with open(a.out, "w", encoding="utf-8", newline="\n") as f:
        f.write(render(order, excluded))
    print(f"make_bfcl_slice: wrote {len(order)} cases to {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
