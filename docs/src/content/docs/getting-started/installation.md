---
title: Installation & Setup
description: Install a VAM node with one command, `vam node init`, and sign in. What the standard base image holds, and how to fix a failed check.
status: shipped
proves:
  - node-init-check-names-what-is-missing
  - node-check-with-no-key-shows-the-local-features-and-changes-nothing
  - node-check-shows-models-and-brokers-to-an-admin
  - node-init-run-twice-changes-nothing-and-shows-the-key-once
  - skill-needing-a-runtime-the-base-lacks-is-refused-at-install
  - skill-uses-python-pandas-and-git-on-the-standard-base
  - node-reports-the-standard-base-it-boots
  - agent-naming-an-image-the-node-lacks-is-refused-at-release
  - skill-needing-a-runtime-the-agents-image-lacks-is-refused
  - receipt-names-the-image-the-run-booted
  - plain-chat-gets-a-reply
  - vamd-refuses-plain-http-by-default
  - node-init-installs-and-registers-the-brokers-asked-for
  - vm-restores-from-the-golden-snapshot
  - node-init-from-a-release-bundle-needs-no-checkout
---

A VAM node is `vamd` running on a Linux host with KVM, plus the `vam` CLI to talk to it. **`vam node init`** takes a bare host to a running, signed-in-ready node in one command.

---

## Requirements

| Needed | Why |
|---|---|
| x86_64 Linux (Ubuntu 22.04+, Debian 12+, Amazon Linux 2023) | The guest kernel and Firecracker are x86_64 builds |
| KVM (`/dev/kvm`) | Each session runs in a Firecracker microVM. On a cloud VM, enable nested virtualization |
| cgroup v2 | The jailer places each microVM in a cgroup |
| root (`sudo`) | The jailer needs mounts and namespaces; `vamd` runs as root under systemd |
| Docker | Builds the base image at install time. Nothing needs Docker at run time |
| A Rust toolchain | Builds `vam` and `vamd`. Only for a source build |

Developer laptops (macOS, Windows) need only the `vam` CLI. See [Remote developer workflow](#remote-developer-workflow-macos--windows) below.

---

## Install a node from a release

Extract the bundle outside `/home`, `/root` and `/run/user` (for example under `/opt`). The `vamd` and broker units run with `ProtectHome=yes`, which hides those three paths, so systemd cannot start binaries from them.

Download the node bundle, check it against `SHA256SUMS`, and run `node init` from inside it. No checkout, no Rust toolchain. See [Releases](/getting-started/releases/) for which archive to take.

```bash
sudo tar xzf vam-node-<V>-x86_64-unknown-linux-gnu.tar.gz -C /opt
cd /opt/vam-node-<V>-x86_64-unknown-linux-gnu
sudo ./vam node init --check
sudo ./vam node init
```

To install the first-party brokers in the same run, add `--broker web,schedule,notify`. See [Install the brokers with the node](/hosted/overview/#install-the-brokers-with-the-node).

The steps below are the same for both ways. With a bundle, Docker builds the base from the bundle's own recipe.

## Install a node from source

```bash
git clone <repository-url> vam && cd vam
cargo build --release -p vam-cli -p vam-orchestrator   # target/release/vam and vamd

# 1. Read-only: names everything the host lacks, with the fix. Changes nothing.
sudo target/release/vam node init --check

# 2. Install.
sudo target/release/vam node init
```

`vam node init` does these steps, each reported as `done`, `unchanged` or an error:

1. Checks the host (the same checks as `--check`).
2. Creates the state directory `/var/lib/vam` (mode 0700).
3. Fetches Firecracker, the jailer and the guest kernel, each verified against a pinned sha256.
4. Builds the standard base image from the checkout (or takes `--base PATH|URL --base-sha256 SHA`).
5. Writes `/etc/vam/vamd.env` (mode 0600, no secrets) and a systemd unit, then starts `vamd`. The unit never turns the jailer off and never turns TLS off.
6. Runs `vamd --init`, which mints the first admin key.

Useful flags: `--no-systemd` (install the files but do not manage a unit), `--base PATH|URL` with `--base-sha256`, `--checkout DIR` (where to build the base from), `--root DIR` (put every host path under DIR, for tests).

### The admin key is shown once

The first run prints the admin key **once, on your terminal**, and tells you to save it. `vamd` stores only its hash and never logs the key; a node that starts without a key mints none and prints nothing. `vamd --init` on a node that already has an admin key prints none. If you lose the key, sign in some other way you set up (for example the headless admin below) and create another with `vam keys create`.

### Re-running is safe

Run `sudo vam node init` again at any time (after an upgrade, or to repair a file). Every step compares first and writes only what differs: a second run says `unchanged` throughout, changes no file and shows no key. It does not run `vamd --init` again when the state and the certificate already exist.

---

## Sign in

The command ends with the lines to use. From this machine or another:

```bash
vam config set-host https://<host>:8080
vam config set-ca /var/lib/vam/tls/ca.pem      # copy ca.pem first when you sign in from another machine
vam config set-key --from-env VAM_API_KEY      # the admin key printed by the first run
vam node status                                # base: vam/base:2 (..., verified), runtimes
```

Or open the app at `https://<host>:8080/` and sign in with the key. `vamd` serves TLS by default with a certificate it makes itself; `set-ca` makes your CLI trust it. To add a password-based admin afterwards, see [Users and roles](/getting-started/users-and-roles/).

### Behind a web server

If a web server such as nginx sits in front of `vamd`, raise its limit on the size of a request. nginx stops at 1 MB unless told otherwise, and then attaching a larger file fails with `413 Payload Too Large`. `vamd` takes workspace files up to 32 MiB, and the desktop app sends them as base64, which is a third larger. In the `server` block that forwards to `vamd`:

```nginx
client_max_body_size 45m;
```

Check the file and reload with `sudo nginx -t && sudo nginx -s reload`.

---

## The standard base: `vam/base:2`

Every microVM boots a root filesystem built at install time from the standard base. It holds:

| Part | Contents |
|---|---|
| Python 3.13 | `requests`, `pydantic`, `pandas`, `numpy`, `python-dateutil`, `openpyxl` |
| Tools | `git`, `curl`, `jq` |
| JavaScript | Bun |
| Shell | busybox, plus the guest init (`vam-runtime`) |

**Nothing installs at run time.** The guest has no package index, and `pip install` is refused. A skill that needs more than this declares it (below) and the node refuses it at install if the base cannot supply it. To change what the base holds, rebuild it with `scripts/build-rootfs.sh` and run `vam node init` again.

The node reports its base at `GET /v1/node` and `vam node status`: the name, whether its manifest matches the image the node actually boots (`verified`), and the runtimes with versions. The agent is told the same facts in its prompt.

A node can hold more images beside the default one: put each in `VAMD_IMAGES_DIR` (default `/var/lib/vam/images`), a folder with `rootfs.ext4` and `rootfs.base.json`. `GET /v1/node` lists every image under `status.images`, the default first and flagged `default`, each with its runtimes and a `state` (`verifying` while the node hashes it, then `ready`, or `unverified` when the manifest does not match). A run boots the image its agent version names (`imageRef`, see [Agent spec](/authoring/agent-spec/)); a version that names none boots the node's default image, the one recorded on its first start. A run whose image the node no longer holds fails before any VM boots. After the node is ready it bakes a golden snapshot (a saved, booted VM) for each extra image in the background, one at a time and never while the node is at its session cap, and shows it as `golden`: `queued`, `baking`, `baked`, `failed` (retried at the next start only), `evicted` or `over_budget`. The snapshots share a disk budget, `VAMD_GOLDEN_MAX_BYTES` (default 8 GiB): leftovers of images the node no longer holds go first, then the least recently used, and the default image's snapshot is never removed. A run's VM size is its agent's `resourceRequirements` rounded up to a size class and capped: `VAMD_VM_SIZES` lists the classes as `vCPUxMiB` (default `2x512,2x1024,4x2048`) and `VAMD_VM_MAX` is the cap (default `4x2048`). A request above the cap runs at the cap and the receipt says so. Each image and size has its own golden snapshot. A snapshot is baked in the background when an agent version naming its image is released, and when a run finds none; that run boots cold and never waits, and the next one restores. Set `VAMD_GOLDEN_BACKGROUND=off` on a small node to skip background bakes. A skill refused for a runtime is told which images the node holds.

To add the curated images, run `vam node init --image vam/python,vam/node`. It builds each from the same kit or checkout as the base (Docker and e2fsprogs needed) into `/var/lib/vam/images/vam-python@1/` and `vam-node@1/`, and writes `VAMD_IMAGES_DIR` to the env file. `vam/python:1` adds scipy, scikit-learn and matplotlib to the base's Python set; `vam/node:1` adds Node.js 24 LTS and npm. Neither installs packages in the guest: a skill brings its own by lockfile. `vam node init --check --image vam/node` verifies that the image is there and matches its manifest.

### `requiresRuntime`

A skill whose scripts need a runtime or version the base may lack sets `requiresRuntime` in its `manifest.json`, for example `{ "python": ">=3.12", "git": "*" }`. The node checks it when the skill package is installed and again at release, and refuses a skill the base cannot run, with a message naming the base and the runtime (for example, a skill needing `java >=21` is refused by `vam/base:2`). So a skill fails at install, not halfway through a run. See [Skills: `requiresRuntime`](/authoring/skill-manifest/#requiresruntime).

### The minimal fallback

For this release only, the old busybox image (`vam/base:1`, Bun only) is still available: `scripts/build-rootfs.sh --minimal` or `VAM_BASE=minimal`. It is deprecated and removed in the next release; skills that need Python or git are refused on it.

---

## Troubleshooting

`vam node init --check` prints one line per check with `ok`, `missing`, `wrong` or `skipped`, and the fix.

| Check | If it fails |
|---|---|
| `kvm` | No `/dev/kvm`: use a host with hardware virtualization, load `kvm_intel` or `kvm_amd`, or enable nested virtualization on a cloud VM. Not openable: run as root or join the `kvm` group |
| `cgroup-v2` | `/sys/fs/cgroup/cgroup.controllers` is absent: boot with cgroup v2 (`systemd.unified_cgroup_hierarchy=1`) |
| `firecracker` | Binary missing or not executable, or its sha256 differs from the pin: run `vam node init`, which fetches and verifies it |
| `jailer` | Same as `firecracker` |
| `kernel` | Guest kernel missing or wrong: run `vam node init` |
| `base-image` | No base, or it does not match its manifest: run `vam node init` (builds it, or pass `--base` with `--base-sha256`). Needs Docker |
| `vamd-preflight` | `vamd --preflight` judges the jailer rules (the jailer's user, chroot base and cgroup, and TLS) once the assets exist. Read its detail line; fix it as named and re-run |

Never work around a failed check with `--no-jailer` or `--insecure-dev` on a real node: they exist for local development only and remove the isolation this system is for.

---

### Check what works: `vam node check`

On a node that is installed, `sudo vam node check` prints one row per feature: `kvm`, `guest kernel`, `folder sandbox`, `suspend`, `document reader`, `page renderer`, `app questions`, `app core`, `main model`, `advisor`, `helper`, `judge`, `vision`, `embedding` and the four brokers. Each row is `working`, `off`, `not checked` or `unknown`, says whether a default run needs it, gives the reason, and under any row that is not working a `fix:` line. It reads local files and the node's routes and changes nothing. The model and broker rows need an admin key (`--token`, `VAM_API_KEY` or `vam login`); without one they say `needs an admin key`, and a member key sees the model rows only. It exits 1 when a needed row is not working, so a setup script can use it as a gate; `--json` prints the same rows as one document. The document reader rows, `app questions` (agents asking an app's data) and `app core` (running apps made of files) read the `tools` record that new base builds write into `rootfs.base.json`; a base built by an older release has none and shows `unknown`.

## Configuration & authentication

The `vam` CLI resolves settings in this order (highest first):

1. **CLI flags**: `--host <URL>` and `--token <API_KEY>`
2. **Environment**: `VAM_HOST` and `VAM_API_KEY` (CI keeps using `VAM_API_KEY` as a Bearer override)
3. **Config file**: `~/.config/vam/config.toml` (mode 0600)

```bash
vam config show    # keys are redacted
```

### Headless first admin (no browser)

To create a loginable admin without SMTP or a UI:

```bash
export VAMD_BOOTSTRAP_ADMIN_PASSWORD='...'
vamd --bootstrap-admin admin
```

Then `vam login --username admin`. Who that user is and when to use publisher or member: [Users and roles](/getting-started/users-and-roles/).

---

## Remote Developer Workflow (macOS / Windows)

You do **not** need a Linux machine or KVM on your local workstation to develop agents and interact with VAM.

```
┌─────────────────────────────────────────┐          ┌─────────────────────────────────────────┐
│     Local Laptop (macOS / Windows)      │          │       Remote Linux Host / Cloud EC2     │
│                                         │          │                                         │
│  [vam CLI] ─── HTTP / REST ─────────────┼──────────┼──▶ [vamd Orchestrator]                  │
│    • vam run                            │  (TLS)   │      • Firecracker MicroVMs             │
│    • vam approve decide                 │          │      • Drive9 Storage Volumes           │
│    • vam secrets set                    │          │      • Host Zero-Trust Egress Proxy     │
└─────────────────────────────────────────┘          └─────────────────────────────────────────┘
```

1. **Host Setup**: Run `vamd` on a Linux host (e.g. EC2 `c6i.metal` or bare-metal KVM instance).
2. **Generate API Key**: On the host, create a key for the laptop with the admin key:
   ```bash
   vam keys create --name "developer-laptop" --scope node:read --scope runs:write
   ```
3. **Configure Laptop**: On macOS/Windows, point your local `vam` binary to the remote host:
   ```bash
   export VAM_HOST="https://vam.example.com:8080"
   export VAM_API_KEY="vam_sec_..."
   vam health
   ```

For a **full local stack** on Apple Silicon (nested KVM, aarch64 rootfs, `vamd`, and microVM runs), see [macOS + Lima](/getting-started/macos-lima/). For remote-only Mac development against EC2 or bare metal, continue below.

---

## Health & Diagnostics

Run the health check command to verify connectivity and daemon status:

```bash
vam health
```

It prints the JSON body of `GET /v1/health`.

---

## Optional performance tuning

For sub-second session create on repeated runs, enable Tier 1 golden snapshot restore:

```bash
# Pin guest artifacts (included in golden snapshot key)
./scripts/fetch-guest-kernels.sh
export VAM_KERNEL_PATH=/var/lib/vam/kernels/vmlinux-6.18.41

# Optional: per-step timing on stderr
export VAM_TIMING=1
mkdir -p ~/.cache/vam
cargo run -p vam-orchestrator --bin vamd 2>>~/.cache/vam/vamd.log
```

Wait for `Golden snapshot ready: {key}` before benchmarking. See [Cold-start & Golden Snapshot](/architecture/cold-start/) for host prep, caveats, and measured numbers.

---

## Next Steps

- Read [Users and roles](/getting-started/users-and-roles/) for the first admin and which login to use.
- Check the [CLI Command Reference](/getting-started/cli/) for all subcommands.
- Read [Quickstart (5 Min)](/getting-started/quickstart/) to run your first workflow.
