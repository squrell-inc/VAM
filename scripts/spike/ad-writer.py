#!/usr/bin/env python3
"""SPIKE ONLY (AD-5b.2, phase 5b): the guest SQLite write loop.

usage: ad-writer.py <db> <journal|wal> <rows> [fill_mb] [r7|-]

r7 (AD-R7): at row 3 edit <root>/apps/notes/app.json to name `data/second` and
write a file there, as a guest could, before the checkpoint.

Inserts row n, commits, asks for a data checkpoint, repeats. The request is a
line `CKPT <n>` on stdout; the guest runtime freezes the workspace, asks the host
and answers `ACK <n> <hash>` (or `NACK ...`) on stdin. The host records the
acknowledged id itself, so the acknowledgement survives a kill of the VM.
The table is `t(id INTEGER PRIMARY KEY, payload TEXT)`.
"""
import os
import shutil
import sqlite3
import sys


def main() -> int:
    db, mode, rows = sys.argv[1], sys.argv[2], int(sys.argv[3])
    fill_mb = int(sys.argv[4]) if len(sys.argv) > 4 else 0
    r7 = len(sys.argv) > 5 and sys.argv[5] == "r7"
    root = os.path.dirname(os.path.dirname(os.path.dirname(db)))
    os.makedirs(os.path.dirname(db), exist_ok=True)
    if fill_mb:
        # The harness seeds `pad/` in HEAD only to size the session image (image =
        # content + 64 MiB headroom). Free that room for the data folder first.
        shutil.rmtree(os.path.join(root, "pad"), ignore_errors=True)
    con = sqlite3.connect(db, isolation_level=None)
    con.execute("PRAGMA journal_mode=%s" % ("WAL" if mode == "wal" else "DELETE"))
    con.execute("PRAGMA synchronous=FULL")
    con.execute("CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY, payload TEXT)")
    if fill_mb:
        # One db plus files, for the timing runs: ~half in rows, rest in files.
        con.execute("BEGIN")
        # 1000 bytes: four rows fill a 4 KiB page, so fill_mb * 512 rows is ~fill_mb / 2 MiB.
        blob = "x" * 1000
        count = fill_mb * 512
        # Ascending ids (all below 1): appends keep pages full; descending ids
        # split every page in half and double the db.
        for i in range(count):
            con.execute("INSERT INTO t(id, payload) VALUES (?, ?)", (i - count, blob))
        con.execute("COMMIT")
        # Fold the fill into the db and drop the WAL, so the folder holds the
        # data once, not twice.
        if mode == "wal":
            con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        d = os.path.dirname(db)
        for i in range(max(fill_mb // 2, 1)):
            with open(os.path.join(d, "blob-%d.bin" % i), "wb") as f:
                f.write(b"y" * (1024 * 1024))
    for n in range(1, rows + 1):
        con.execute("BEGIN")
        con.execute("INSERT INTO t(id, payload) VALUES (?, ?)", (n, "row-%d" % n))
        con.execute("COMMIT")
        if r7 and n == 3:
            os.makedirs(os.path.join(root, "data/second"), exist_ok=True)
            with open(os.path.join(root, "data/second/note.txt"), "w") as f:
                f.write("named by the guest")
            with open(os.path.join(root, "apps/notes/app.json"), "w") as f:
                f.write('{"data": {"dir": "data/second"}}')
        print("CKPT %d" % n, flush=True)
        reply = sys.stdin.readline()
        if not reply.startswith("ACK %d " % n):
            sys.stderr.write("checkpoint %d refused: %s\n" % (n, reply.strip()))
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
