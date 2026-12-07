#!/usr/bin/env python3
"""mem0 retrieval runner (MBM-R12). Operator venv only; never run in CI.

Adds each scope's turns to mem0 (OSS, `mem0ai` pinned in requirements.txt) as
`[<said_at date>] <text>` with `user_id` = the scope user, then runs `search(question, user_id,
limit=10)` per question and writes `retrieved.jsonl` in the shape `vam-memory-bench` reads:

    {"question_id", "system": "mem0-oss@<version>", "items": [{"date", "text"}],
     "context_bytes", "latency_ms"}

The same `turns.jsonl` and `questions.jsonl` that `vam-memory-bench adapt` wrote feed both systems.
The API key comes from the environment (whatever the config's provider reads) and is never written.
Calling this makes paid model calls (mem0's LLM and embedder); the owner approves a run first.
"""
import argparse
import json
import re
import sys
import time
from importlib import metadata
from pathlib import Path

LIMIT = 10
HERE = Path(__file__).resolve().parent


def pinned_version():
    for line in (HERE / "requirements.txt").read_text().splitlines():
        m = re.match(r"^\s*mem0ai==([^\s#]+)", line)
        if m:
            return m.group(1)
    raise SystemExit("requirements.txt pins no mem0ai version")


def read_jsonl(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def item_of(hit):
    """One search hit as {date, text}; the date is the `[YYYY-MM-DD]` prefix we added, if any."""
    text = hit.get("memory") or hit.get("text") or ""
    m = re.match(r"^\[(\d{4}-\d{2}-\d{2})[^\]]*\]\s*", text)
    return {"date": m.group(1) if m else "", "text": text}


def hits_of(result):
    """mem0 returns `{"results": [...]}` in current releases and a bare list in older ones."""
    if isinstance(result, dict):
        return result.get("results", [])
    return result or []


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--turns", required=True, type=Path)
    ap.add_argument("--questions", required=True, type=Path)
    ap.add_argument("--config", required=True, type=Path, help="copy of config.example.yaml")
    ap.add_argument("--out", required=True, type=Path, help="retrieved.jsonl to write")
    args = ap.parse_args(argv)

    want = pinned_version()
    have = metadata.version("mem0ai")
    if have != want:
        raise SystemExit(f"mem0ai {have} is installed; requirements.txt pins {want}")
    try:
        import yaml
    except ImportError:
        raise SystemExit("PyYAML is needed to read the config file")
    from mem0 import Memory

    memory = Memory.from_config(yaml.safe_load(args.config.read_text()))
    for t in read_jsonl(args.turns):
        memory.add(f"[{t['said_at'][:10]}] {t['text']}", user_id=t["user"])

    system = f"mem0-oss@{have}"
    with open(args.out, "w", encoding="utf-8") as out:
        for q in read_jsonl(args.questions):
            started = time.monotonic()
            result = memory.search(q["question"], user_id=q["user"], limit=LIMIT)
            latency_ms = int((time.monotonic() - started) * 1000)
            items = [item_of(h) for h in hits_of(result)][:LIMIT]
            row = {
                "question_id": q["id"],
                "system": system,
                "items": items,
                "context_bytes": sum(len(i["text"].encode("utf-8")) for i in items),
                "latency_ms": latency_ms,
            }
            out.write(json.dumps(row) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
