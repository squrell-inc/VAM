---
title: Skill packages (lockfiles)
description: How a skill brings Python or JavaScript packages from a hashed lockfile, what is refused, the size caps, and how the node caches them.
status: shipped
proves:
  - skill-imports-a-package-from-its-hashed-lockfile
  - skill-imports-an-npm-package-from-its-lockfile
  - skill-with-a-source-only-package-is-refused-when-published
  - second-agent-with-the-same-lockfile-reuses-the-cached-packages
---

Nothing installs inside the guest. A skill that needs a Python or JavaScript package ships a lockfile; `vamd` fetches the packages on the host when the skill is uploaded, keeps them in a cache, and links them into the skill before each run.

## Lockfiles

Put the lockfile at the skill root, beside `manifest.json`.

| Ecosystem | Lockfile | Notes |
|---|---|---|
| Python | `requirements.txt` with a `--hash=sha256:...` on every line, or `pylock.toml` | Ship one, not both. Wheels only. |
| JavaScript | `package-lock.json` (v2 or v3) with its `package.json` | Scripts never run. Ship the lockfile or `node_modules`, not both. |

`uv.lock`, `bun.lock`, `yarn.lock` and `pnpm-lock.yaml` are refused with the command that writes a supported file (`uv export --format pylock.toml -o pylock.toml`, `npm install --package-lock-only`).

## What is refused

The upload fails with a 4xx that names the package or file, and nothing is published:

- A requirement without a hash, or a file whose bytes do not match its hash.
- A package the mirror holds only as a source archive (a build would run its code on the host). The text names the project and says it is a source package.
- An install script or a build step in the lockfile.
- A skill over 384 MiB of unpacked packages, or an agent whose skills together bring more than 512 MiB.

A mirror that is down answers 502 and can be retried.

## Where packages come from

The lockfile chooses what; the operator chooses where. A URL inside a lockfile is never fetched. `VAMD_PACKAGE_MIRRORS` names the Python and npm mirrors (public PyPI and npm by default, `https` on public addresses or `file://` for an air-gapped node). A value that does not parse stops the node from using the mirrors instead of falling back to the public ones.

## The cache

The node keeps each resolved tree under its drive9 root, addressed by a hash of the lockfile bytes, the ecosystem and the image's Python and glibc. A second skill with the same lockfile is served from the cache; its package record says `packages[].source: cache` (the first fetch says `mirror`). The record also carries `ecosystem`, `count`, `bytes` and `cacheKey`.

At run start the node hard-links the cached tree into the staged skill (`.vam/python/` or `node_modules/`) and writes `.vam/deps.key`. If the cache was wiped, the run start fetches the packages again. The packages are not part of a turn commit; they are staged again on every run.

## In the guest

A Python tool runs with `PYTHONPATH=<skill>/.vam/python` and its bytecode cache in `/tmp/pycache`. Bun and Node find `node_modules` beside the tool.
