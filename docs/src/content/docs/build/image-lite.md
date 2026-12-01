---
title: Vamfile Lite and VAM images
description: How a recipe becomes a machine image on a node, who may build one, and how to write, lock, check and release it.
status: planned
---

Vamfile Lite is the small recipe language a node builds into a machine image (`vamfile-lite/1`). It
ships ahead of the full Vamfile described in the rest of this section, which stays planned.

## The recipe

An image is a directory:

| File | What it is |
|---|---|
| `image.json` | `urn`, `version`, `description`, `from`, `runtimes`, `vm` (least vCPU and memory) |
| `Vamfile` | The recipe: `FROM`, `RUNTIME`, `PACKAGES`, `COPY`, `ENV`, `LABEL`, `VM`, `TEST` |
| `Vamfile.lock` | Every file the build fetches, with its hash. Written by `vam image lock` |
| `packages.txt` | The expected resolved package list. Written by `vam image lock` |
| `files/` | The sources of any `COPY` |

```
# syntax=vamfile-lite/1
FROM vam/base:2
PACKAGES apt poppler-utils=24.08.0-3
VM min-vcpu=1 min-memory=1024
TEST pdftotext -v
```

`RUN` and the other full-Vamfile directives are refused with the directive named. Every pip and npm
package is pinned exactly. apt packages come from Debian main through one `snapshot.debian.org`
timestamp.

## The lock

A Docker image has no lock file because its `FROM` tag moves and `apt-get install` takes whatever the
mirror has that day. VAM images are meant to be the same on every node and every rebuild, so the
recipe is resolved once, by the author, and the result is committed:

```
vam image lock ./pdf-tools          # writes Vamfile.lock and packages.txt
vam image check ./pdf-tools         # the checks a node and marketplace CI run
```

For apt, `vam image lock` reads the signed `InRelease` of the snapshot, checks it against the Debian
archive keys shipped with the CLI, checks the `Packages` index against the hash `InRelease` gives, and
takes the dependency closure. Locking again reuses the snapshot, so the result does not change. An
update is a new lock in a new version, never a silent change under an old one.

## Who may build one

A node builds an image only from a marketplace listing at its pinned tag, or from a draft uploaded by
a member with the publish right. A recipe URL is refused.

```
vam image build ./pdf-tools          # uploads a draft; the node builds it
vam image release acme/pdf-tools:1   # releases it once status.images shows it ready
```

## How the node builds it

The node fetches every file in the lock itself and checks each hash, then boots a builder microVM
that has no network device and installs from a read-only copy of those files. The recipe's `TEST` runs
in a fresh microVM, also without a network. The image is admitted only if `TEST` exits 0 and the
installed package list matches the lock. `status.images` shows the image as `building`, `failed` or
`ready`. One build runs at a time; limits are set with `VAMD_IMAGE_BUILD_VCPU`, `_MEM_MIB`,
`_TIMEOUT_SECS`, `_WORK_BYTES` and `_IMAGE_MAX_BYTES`.

Builds need a microVM node; a process node marks the image `failed`.
